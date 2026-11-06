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

**Deployed validation pending.** Preparation is not an integration verdict.
