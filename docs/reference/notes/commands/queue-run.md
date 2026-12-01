`queue run` drains one target's queue while it holds the target's lane: each round builds the open
entries into a chain on the target's head, checks the prefixes in workspaces of their own and
publishes the green prefix.

### A target the rules mark

On a target [`rules.toml`](../../../operate/serve-over-ssh.md#the-required-list-rulestoml) marks, the
run runs no command and makes no workspace. It prepares each open entry's attempt: the changeset
the land would produce, stacked on the entries ahead of it, which no ref names, and its tree. It
records the attempt of each entry whose recorded one is not the chain's now (none when they are
all current, so a second run writes nothing). Anyone may write the attempt out with `ws create
NAME --base <candidate>`, check it, and record the results with `check record --tree <tree>`.

Each attempt's tree is then judged by the landing gate onto the head the chain is on, on the
results recorded for it, as `check status --tree <tree> --target <ref>` reads them:

| The judgement | The entry |
| --- | --- |
| Every required result passed | Lands, with the entries ahead of it, in one publish, on the gate's admission of the tip's tree |
| A required result failed, ran out of time, or a required check was removed | Its verdict names the check, then it is removed: `check_failed` or `timed_out`, with `check` and `tree` |
| The change alters a required check's definition, which the rule refuses | Removed the same way |
| A required result missing, pending or expired | Waits; nothing is written |
| No result can count (no `access.toml`), or `rules.toml` does not read | The run's error; nothing is written |

An entry is removed only when the entries ahead of it passed. A pending or passed judgement writes
nothing: the publish judges the tip's tree again onto the head it moves from, and lands it on that
admission alone, never on a `passed` verdict of the queue's. A run of the queue's own, after the
operator unmarks the target, so finds no verdict to land on and runs its check first. Each round
reads `rules.toml` once, at its start, and keeps that reading for the whole round: its attempts,
its judgements, the removal of an entry and the publish, whose admission the gate makes with the
same reading. A change to the file takes effect at the next round: a round that began with the
target marked lands on its judgement even if the file changed since, and the next round, which
reads the file again, is the queue's own once the target is no longer marked. A target that moved
makes another chain on the new head, judged before anything lands.
The run returns once a round lands and removes nothing, after looking once more, with that round's
reading, at the trees it judged when it let the lane go, for a result recorded meanwhile. `check
record` starts a run by itself.
