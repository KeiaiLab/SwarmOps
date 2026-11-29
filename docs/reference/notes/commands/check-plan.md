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
landing makes, as `check list` reads it, and the directory form reads `DIR`'s own. Where a form has
the target's check file to compare with, a check whose definition changed runs (below).

### The changed paths of the directory form

`--changed PATH`, repeatable, and `--changed-from FILE` (`-` is standard input) give the changed
paths; both together are one list, sorted, each path once. In a file, entries are separated by a
newline, or with `--nul` by NUL, as `git diff --name-only -z` writes them; a last empty entry is
dropped, and a list given and empty means nothing changed. At most 16 MiB of a file are read, and
at most 100,000 paths. A file that is not there, or is no regular file, is `E_INVALID_ARG` with
`details.reason` `changed_from`. A path is a repository path: `/`-separated, relative, with no
empty, `.` or `..` component and no control character. With neither flag the changes are not
known.

A rename is two changed paths, the old name (gone) and the new one. List both: a list that
holds only the new name can make a check whose input moved away read `not_applicable`, since
nothing it reads is among the paths. `git diff --name-only --no-renames` writes both.

### The rules

The first rule that holds decides each check:

| Rule | State | Reason |
| --- | --- | --- |
| The check's definition, or its stages, are not those of the check of its name in the target's file | `run` | `definition_changed` |
| The plan is widened (below), or a check it `needs` is no check of the file, or not of the stage asked | `run` | `widened` |
| The check declares no `inputs`, and a path changed | `run` | `whole_tree` |
| The check declares no `inputs`, and no path changed | `not_applicable` | `no_input_changed` |
| A changed path matches one of the check's `inputs` | `run` | `input_changed` |
| No changed path matches | `not_applicable` | `no_input_changed` |

Then, whatever the rule: a check that is `not_applicable` and that a check that runs needs, directly
or through the checks between, is `run`, with the reason `needed` and `needed_by` the first by name
of the checks that run and need it directly. Nothing waits for a result that will not come: a
check `run` for what it declares finds the checks it needs in the plan, `run` for it. A need that
is no check of the file, or not of the stage asked, is no error in a plan: the check that names
it is `run`, `widened`, and the need is not listed. `check run` refuses the same file, as
`E_CHECK_FILE` with `reason` `need`.

A plan never resolves a pattern against the tree: it matches each changed path against the
patterns, which are read as [`check list`](../../commands/check-list.md) gives them. An added, modified, deleted
or merged path matches alike. Each check comes with its definition digest and its stages, as
`check list` gives them. `--stage` keeps the checks of one stage, and leaves out the others
rather than marking them; `--check NAME`, repeatable, keeps the named checks, each of the stage,
and the checks they need, transitively, as `check run` selects them.
A name the file does not define is `E_INVALID_ARG` with `details.reason` `check`, one not of the
stage `stage`. `checks` is empty only when the file defines no check, or none of the stage.

### A definition that changed

A plan compares each check with the one the target's file defines under its name, at the target's
head (`onto`). The check runs, `definition_changed`, whatever its inputs say, when the target's
file defines no check of that name, when the digest of its definition differs (which covers the
command, the directory, the timeout, the reports and the inputs), or when its stages differ: with
`--stage`, the stage asked is not among the target's stages for that check, and without it the two
stage sets are not equal. So a change that narrows a check's own inputs, so that nothing it
changes matches them, still runs that check, a check moved into the stage runs there, and a
renamed check runs under its new name. When the target's file does not read, every check is a
changed definition.

`removed` lists, sorted, the checks the target's file defines (of the stage asked) that the tree
planned for does not: a deleted check, a renamed check's old name, a check moved out of the stage.
A deleted check has none left to widen, so the list is what says it is gone. Where a file is read
from a changeset though its landed bytes are not known (a merged or conflicting change, a list of
paths cut), `removed` can name a check the target added since the change's base: it over-reports,
never under-reports, and the same change rebased onto the target gives the exact list.

The files are those of the tree the landing makes, each from where it comes from: the check file,
the legacy file and `.swarmops` itself are read from the target when the change does not list them,
from the head when it adds or modifies them, as absent when it deletes them. A head behind the
target that changes only `workspaces.json` is planned with the target's check file, and a head and
the same head rebased onto the target, landing one tree, get one plan. A check file that both the
change and the target changed merges into bytes no changeset holds: the head's file is read, and
the plan is widened (`definitions_merged`). In the workspace form an edited definition file is read from the
workspace's directory, unless the target changed it since the workspace's base, which would
merge: then it is widened the same way, as is an edit of `.swarmops` itself. In the directory
form there is no target tree, so a changed path of `.swarmops`, `.swarmops/checks.toml` or
`.swarmops/workspaces.json` makes every check `definition_changed`.

### Failing closed

What a plan cannot read or tell makes the checks run, never skip, and the plan says why in
`widened_by`. When several apply it names the first of this order.

| `widened_by` | When |
| --- | --- |
| `conflict` | The change conflicts with the target: nothing says what it would land. |
| `definitions_merged` | A check file the change and the target both changed would merge into bytes no changeset holds, or the same holds of a workspace's edit of it. |
| `changes_unknown` | The directory form was given no changed paths. |
| `changes_truncated` | The land check lists more than 1,000 paths (the check file is then read from the target for a path before the last one it lists, and from the head after it), the plan reads more than 100,000, or a file of paths is cut at 16 MiB. |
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
