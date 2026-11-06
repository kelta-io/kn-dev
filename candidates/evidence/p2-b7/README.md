# P2 source cohort with the authorization convergence fixes (p2-b7)

[The manifest](../../implemented-platform-cohort-p2-b7.yaml) is byte-for-byte the verified
candidate from main preparation
[42122693146](https://github.com/kelta-io/kn-dev/actions/runs/42122693146), first attempt, artifact
`verified-candidate-42122693146-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

It supersedes p2-b6. Changes: kn-core `a85ea49` (a resynchronization survives a superseded tenant
build; a write whose evidence is not ready is retried, not denied; defining an inactive collection
answers 201), kn-edge `f40c430` (a tenant's failed policy reload is retried alone; a config event
the installed policy covers keeps the tenant usable), kn-identity `8bc2b97` (JSON:API error on a
wrong method of its JSON:API routes; pins core), kn-notify `80b54c1` (pins core), kn `bccc020`
(their pins), kn-sdk-web `9694c05` (manifest names Core `a85ea49`) and kn-shell `068ceaa` (pins
that SDK).

**Deployed validation pending.** Preparation is not an integration verdict.
