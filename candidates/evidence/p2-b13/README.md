# The Phase 2 candidate on kn-core v0.35.1 (p2-b13)

[The manifest](../../implemented-platform-cohort-p2-b13.yaml) is byte-for-byte the verified
candidate from main preparation
[42530328291](https://github.com/kelta-io/kn-dev/actions/runs/42530328291), first attempt, artifact
`verified-candidate-42530328291-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

Sources: kn-core v0.35.1 (`098d126`, kn-core #168), kn-identity v0.6.8 (`e4b9d56`), kn-notify v0.1.5
(`8f4bcd7`), kn-edge v0.6.5 (`802020b`), kn-shell `426c93f` (version 0.6.4 with kn-shell #84, not tagged),
`kn` at kn-dev `79751a7`, and the Node SDK from kn-sdk-web with the Formula WASM of kn-core v0.35.1. Each has a main-push CI success and a publisher artifact named in `request.json`.

It is the candidate for the Phase 2 gate (`acceptance/gate/p2.yaml`, both topologies, twice each).
Committing it establishes no gate pass.

It follows the p2-b12 gate run 42504107240. That run's product failures are fixed here: the config
applies list's page links (kn-core #168) and the slots of view routes (kn-shell #84). Its test
failures were fixed in kn-dev #420.
