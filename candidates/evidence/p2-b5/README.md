# P2 source cohort with the edge refresh wait and the Notify broker-outage fix (p2-b5)

[The manifest](../../implemented-platform-cohort-p2-b5.yaml) is byte-for-byte the verified
candidate from main preparation
[41842544387](https://github.com/kelta-io/kn-dev/actions/runs/41842544387), first attempt, artifact
`verified-candidate-41842544387-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

It supersedes p2-b4 ([run 41822352889](https://github.com/kelta-io/kn-dev/actions/runs/41822352889)
failed on both topologies). Cause found by reproducing the run locally: a test stopped NATS, the
Notify delivery worker returned `Notification delivery broker unavailable`, and as a critical task
that shut every `kn` replica down; later suites got `Connection reset by peer`. kn-notify PR 25
makes the worker wait for the broker. The only changes against p2-b4 are kn-notify `af15037`
(that fix) and kn `03d23ea` (its pin).

**Deployed validation pending.** Preparation is not an integration verdict.
