It records a check's result on the tree of `rev`, or on `tree` by its full id (one of them), in the
store the server was started on, as the server's identity: the request names none, as `commit` and
`land` name none. The check must be one the tree's `.swarmops/checks.toml` defines
(`no_such_check` otherwise); the store computes its key, and `expect_key` refuses another
(`key_mismatch`, `details.key` the store's). `state`, `summary`, `stage` (default `before-land`),
`completed_at` (0: the record's own time) and `report` (version 1, at most 1,000 findings and
1 MiB, no unknown field) follow the rules of
[`swarmops check record`](../../commands/check-record.md). The same record twice is written once:
the second answer is the first record, `replayed: true`. The store must be FORMAT 3. Nothing runs a
check. Once the record is written, the landing queue's runner starts, detached, for each target
with open entries, as `queue_status` starts it: an entry whose attempt's results now pass lands
with no other call, and the answer is the record's either way.
