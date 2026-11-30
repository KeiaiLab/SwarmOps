`queue run` drains one target's queue while it holds the target's lane: each round builds the open
entries into a chain on the target's head, checks the prefixes in workspaces of their own and
publishes the green prefix.

### A target the rules mark

On a target [`rules.toml`](../../../operate/serve-over-ssh.md#the-required-list-rulestoml) marks, the
run runs no command and makes no workspace. It prepares each open entry's attempt: the changeset
the land would produce, stacked on the entries ahead of it, which no ref names, and its tree. It
records the attempt of each entry whose recorded one is not the chain's now (none when they are
all current, so a second run writes nothing), then returns, with the entries still open. Anyone
may then write the attempt out with `ws create NAME --base <candidate>`, check it, and record the
results with `check record --tree <tree>`. The landing of a prepared entry follows.
