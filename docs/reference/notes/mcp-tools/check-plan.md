It plans landing `head` onto `target` (`main` by default) in the store the server was started on, by
the call `land_check` makes, with `base` and `idempotency_key` as `land` takes them: there is no
workspace or directory form here, which `swarmops check plan` serves on the command line. An
answer from the store says `vouched: false` and names the tree the landing would make, the
target's head it was made on and what the landing would come to.
With `stage`, it plans only the checks of that stage and echoes it; with `checks`, only those.
Each check is `run` or `not_applicable` with one reason, and a plan that cannot tell what changed
makes every check `run` and says why in `widened_by`.
Nothing runs the checks it plans, and nothing is written.
