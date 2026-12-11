It waits until every required check of one stage (`before-land` by default) of a tree has a final
result, and answers the roll-up `check_status` gives for it, the tree named as `check_status`
names it. A required check that failed, or one the `target` defines and the tree dropped, is
`E_CHECK_FAILED` with the failing checks in `details.failed`; a roll-up that is still pending after
`timeout_s`, or in which no result changed for `stall_s`, is `E_CHECK_PENDING`
(`details.reason` `timeout` or `stalled`), which is retryable: call again, or call `check_status`
to see what each check waits on. A tree with no required check is answered at once with the
verdict `none`, which is not a pass.

The server answers nothing else while the call waits, so `timeout_s` is 60 seconds when omitted
and at most 600: more is `E_INVALID_ARG` (`details.reason` `timeout_s`, `details.max` 600) before
the store is opened. `stall_s` is 600 when omitted and at most 86,400. Keep `timeout_s` small and
call again. The rules are those of [`swarmops check wait`](../../commands/check-wait.md). It
changes nothing and needs no identity.
