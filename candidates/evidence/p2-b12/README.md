# The Phase 2 candidate on kn-core v0.35.0 (p2-b12)

[The manifest](../../implemented-platform-cohort-p2-b12.yaml) is byte-for-byte the verified
candidate from main preparation
[42503569184](https://github.com/kelta-io/kn-dev/actions/runs/42503569184), first attempt, artifact
`verified-candidate-42503569184-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

Sources: kn-core v0.35.0 (`9d80b35`), kn-identity v0.6.7 (`968689a`), kn-notify v0.1.4
(`eac1d71`), kn-edge v0.6.5 (`802020b`), kn-shell `adfccb7` (kn-shell #83, version 0.6.3, not tagged),
`kn` at kn-dev `71f7e58` (kn-dev #415), the Node SDK at kn-sdk-web `2e0d224` (kn-sdk-web #67: the Formula WASM of kn-core v0.35.0). Each has a main-push CI success and a publisher artifact named in `request.json`.

It is the candidate for the Phase 2 gate (`acceptance/gate/p2.yaml`, both topologies, twice each).
Committing it establishes no gate pass.

An earlier preparation,
[42501341261](https://github.com/kelta-io/kn-dev/actions/runs/42501341261), failed: kn-sdk-web's
shipped Formula WASM was stale against kn-core v0.35.0. kn-sdk-web #67 regenerated it, and this
preparation used that source.
