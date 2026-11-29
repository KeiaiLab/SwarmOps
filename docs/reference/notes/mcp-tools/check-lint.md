It lints the tree of `rev` (default `main`) in the store the server was started on: there is no
directory form here, which `swarmops check lint --dir` serves on the command line. A tree with no
fault answers the result, `vouched: false`, with the `tree` it read and how many `checks` it looked
at. A tree with a fault is `E_CHECK_FILE` with `details.reason` `lint`, the first fault's `line` and
`key`, and every fault, at most 1,000, in `details.lint.faults`. A file that does not read is
`E_CHECK_FILE` with the reason `check_list` gives. Nothing runs a check, and nothing is written.
