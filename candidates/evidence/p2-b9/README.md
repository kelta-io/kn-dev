# P2 source cohort with the edge invalidation fixes (p2-b9)

[The manifest](../../implemented-platform-cohort-p2-b9.yaml) is byte-for-byte the verified
candidate from main preparation
[42173928564](https://github.com/kelta-io/kn-dev/actions/runs/42173928564), first attempt, artifact
`verified-candidate-42173928564-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

It supersedes p2-b8. Changes: kn-edge `801b6bd` (a route-policy event closes only the platform
set; an invalidation cancels only the bindings it covers) and kn `1db16e8` (its pin). kn-core,
kn-identity, kn-notify, kn-shell and kn-sdk-web stay at p2-b8's sources and artifacts.

**Deployed validation pending.** Preparation is not an integration verdict.
