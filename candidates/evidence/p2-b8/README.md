# P2 source cohort with the realtime subscribe answer (p2-b8)

[The manifest](../../implemented-platform-cohort-p2-b8.yaml) is byte-for-byte the verified
candidate from main preparation
[42149847920](https://github.com/kelta-io/kn-dev/actions/runs/42149847920), first attempt, artifact
`verified-candidate-42149847920-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

It supersedes p2-b7. Changes: kn-core `36e6a72` (a subscribe outrun by scope changes is still
answered: retried, then closed with 1013), kn-identity `82d66ee` and kn-notify `14e9907` (pin
core), kn `b18045d` (their pins), kn-sdk-web `1f55ee2` (manifest names Core `36e6a72`) and kn-shell
`3a71fb7` (pins that SDK). kn-edge stays at `f40c430`.

**Milestone passed.** [Milestone 42159466584](https://github.com/kelta-io/kn-dev/actions/runs/42159466584)
ran this manifest from kn-dev `06d8d94`, first attempt, twice from fresh volumes per topology.
Every run is sealed with no failed case: all-in-one 1,022 passed and 47 excluded each run; split
1,023 passed and 48 excluded each run. Its report artifact
`milestone-implemented-platform-cohort-42159466584-1` holds `report/milestone.json` (SHA-256
`a77608b1c4c6c6c9e2dc0596c2863ab0b6d6730d79811a66235f4020d394aba4`, `passed: true`).

This is the frozen implemented-platform milestone, not the full Phase 2 gate. It lifts no tag or
release hold.
