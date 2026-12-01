`queue status` lists a target's queue, or one entry, as the facts say now: its place in line, its
latest `candidate` and the `tree` of that candidate, the `verdict` recorded for the tree, and how
it ended.

Each entry names who enqueued it, `enqueued_by`, and when, `enqueued_at`, in Unix seconds by the
enqueuing host's clock: both are read from the entry's own enqueue record. On a target
[`rules.toml`](../../../operate/serve-over-ssh.md#the-required-list-rulestoml) marks, the
`candidate` and `tree` are the entry's prepared attempt, which no ref names; its results are read
with `check status --tree <tree> --target <ref>`. The entry waits while a required result for
that tree is missing or pending, and lands once they pass.
