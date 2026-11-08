# The Phase 2 candidate on kn-core v0.34.1 (p2-b10)

[The manifest](../../implemented-platform-cohort-p2-b10.yaml) is byte-for-byte the verified
candidate from main preparation
[42447331338](https://github.com/kelta-io/kn-dev/actions/runs/42447331338), first attempt, artifact
`verified-candidate-42447331338-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

Sources: kn-core v0.34.1 (`26959cc`), kn-identity v0.6.5 (`e6501ac`), kn-notify v0.1.2
(`8a11607`), kn-edge v0.6.4 (`77c3037`), kn-shell v0.6.1 (`8c2a4f6`), `kn` at kn-dev `8586d3c`
(kn-dev #390), the Node SDK at kn-sdk-web `a3f6786` (Formula from kn-core v0.34.1). Each has a
main-push CI success and a publisher artifact named in `request.json`.

It is the candidate for the Phase 2 gate (`acceptance/gate/p2.yaml`, both topologies, twice each).
Committing it establishes no gate pass.
