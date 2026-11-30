It rolls up the checks of one stage (`before-land` by default) of the tree `rev` names, or `tree`
by its full id, or `git_commit` by its full oid through the store's external id index (a commit the
store neither imported nor exported is `E_REV_NOT_FOUND`, `git_commit_unknown`): at most one of
them, else `E_INVALID_ARG` (`subject`); with none, the head of `target`, or of `main`. Each
required check comes with its latest counting result, the record, who recorded it and its age, and
the verdict is `passed` only when something is required and all of it passed. Given `target`, a
check of the stage that its head's check file defines and the tree's does not is `removed` and
fails the verdict. A record counts only while the store's `access.toml` grants its recorder the
check: with no usable file nothing counts, and `uncounted_because` says why instead of the call
failing. A pass older than the check's `max_age_s`, a result recorded under a replaced definition
and one dated more than 300 seconds ahead of the clock read `expired`, and records older than the
file's `retention_days` (90 by default) leave the answer. `checks` lists only the names given; the
verdict and `required_count` cover every required check. The rules are those of
[`swarmops check status`](../../commands/check-status.md). It changes nothing and needs no
identity; a red verdict is an answer.
