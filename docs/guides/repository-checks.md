# Describe a repository's checks

Every repository describes its checks in `.swarmops/checks.toml`. This guide walks through listing them, running one before-land check, contrasting a manual check, and diagnosing a file that does not parse.

**You need:** SwarmOps 0.13.0 or newer and a checkout.

## The check file

This repository's `.swarmops/checks.toml` defines seven checks across two stages: `before-land` (the gate, what CI's `check` job runs) and `manual` (run on GitHub in their own jobs). Here is the first check, verbatim:

```toml
[check.check]
argv = ["just", "check"]
timeout_s = 1420
stages = ["before-land"]
```

Each `[check.<name>]` table names one check. The `argv` is the command and its arguments, run with no shell. The `timeout_s` is the maximum seconds it may run. The `stages` say when its answer is wanted.

## List the checks

From the repository root, list every check:

```sh
so check list --dir .
```

This reads the check file from the current directory, not from a store, and prints the checks sorted by name with their `argv`, `dir`, `timeout_s`, `stages` and the line each table starts on. A file that does not parse fails with `E_CHECK_FILE`.

To list only the checks of one stage:

```sh
so check list --dir . --stage before-land
```

This prints only the checks whose `stages` include `before-land`.

## Run a before-land check

The `check` entry runs `just check` as a before-land check. To run all before-land checks from the repository root:

```sh
so check run --dir . --stage before-land
```

This runs each before-land check in order, respecting the 1420-second timeout declared for `check`.

## Contrast a manual check

Manual checks run on GitHub in their own jobs, not as part of the gate. For example, `lint-workflows` runs `just lint-workflows`:

```toml
[check.lint-workflows]
argv = ["just", "lint-workflows"]
timeout_s = 600
stages = ["manual"]
```

To run a manual check on demand:

```sh
so check run --dir . --stage manual
```

Unlike the before-land gate, manual checks run in their own CI jobs with their own tools. The `lint-workflows` check, for instance, downloads a Linux x86_64 actionlint that the check job's runners do not carry.

## Diagnose an unknown key

A check file that holds a key version 1 does not take is refused with `E_CHECK_FILE`. The error names the reason, the line and the key at fault:

- `details.reason`: `unknown_key` for a key the build does not recognize.
- `details.line`: the line the fault is on (1 is the first).
- `details.key`: the dotted path of the key at fault.

For example, a build up to 0.13.0 refuses a file that names `inputs`, `needs`, `always` or `group` as `unknown_key`, at the key's line. To lint the file without running anything:

```sh
so check lint --dir .
```

This reports what the file names that cannot work — undefined needs, patterns that match nothing, missing directories — and exits 0 when the file is clean. A file that does not parse is refused the same way `check list` refuses it.

## Next

**Next:** [Check list](../reference/commands/check-list.md): the full reference for `check list`, its options, the check file format and every refusal it can return.
