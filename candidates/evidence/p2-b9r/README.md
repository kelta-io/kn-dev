# p2-b9's sources on today's infrastructure (p2-b9r)

[The manifest](../../implemented-platform-cohort-p2-b9r.yaml) is byte-for-byte the verified
candidate from main preparation
[42428537328](https://github.com/kelta-io/kn-dev/actions/runs/42428537328), first attempt, artifact
`verified-candidate-42428537328-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

Its request is p2-b9's, renamed: the same service commits, publisher artifacts, Node SDK and
Formula WASM artifacts. Only `infrastructure.postgres` differs, because the compose files now run
`kn-postgres-clock` instead of `postgres:15`, and the gate's `distribution.py check` refuses p2-b9
on today's stacks (gate run 42428333510's preflight).

It exists for an early diagnostic Phase 2 gate run (`acceptance/gate/p2.yaml`). It is not the final
Phase 2 candidate, which waits for kn-core v0.34.0 and its pin cascade.
