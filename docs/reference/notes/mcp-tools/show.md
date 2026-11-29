Pass `max_changes` of 100 or less: a changeset's change list can be long, and a result holds the
envelope twice.
The result gives the changeset's parents, author, message, changes and signatures.
Pass `signed` to have the changeset's signature checked against the signing file as well: the result then has `signed`.
