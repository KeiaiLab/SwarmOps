History runs along first parents, newest first, from `main` unless `rev` names another start.
Pass a `limit` of 100 or less and page on with the `cursor` the result gives.
Each entry's id is a full changeset id, which `ref_set`, `ref_delete` and `commit` with `advance`
take.
Pass `signed` to have each entry's signature checked against the signing file as well: each entry then has `signed`.
