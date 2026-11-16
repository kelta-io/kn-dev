# The Phase 2 candidate on kn-core v0.34.2 (p2-b11)

[The manifest](../../implemented-platform-cohort-p2-b11.yaml) is byte-for-byte the verified
candidate from main preparation
[42473944041](https://github.com/kelta-io/kn-dev/actions/runs/42473944041), first attempt, artifact
`verified-candidate-42473944041-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

Sources: kn-core v0.34.2 (`ab87c94`), kn-identity v0.6.6 (`777b065`), kn-notify v0.1.3
(`f2f9bfa`), kn-edge v0.6.5 (`802020b`), kn-shell `2a33aec` (kn-shell #79, to be tagged v0.6.2),
`kn` at kn-dev `f113e2e` (kn-dev #407), the Node SDK at kn-sdk-web `6d75ac9` (kn-sdk-web #66,
Formula from kn-core v0.34.2). Each has a main-push CI success and a publisher artifact named in
`request.json`.

It is the candidate for the Phase 2 gate (`acceptance/gate/p2.yaml`, both topologies, twice each).
Committing it establishes no gate pass.
