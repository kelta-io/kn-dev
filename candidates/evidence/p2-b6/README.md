# P2 source cohort with cross-replica read-your-writes (p2-b6)

[The manifest](../../implemented-platform-cohort-p2-b6.yaml) is byte-for-byte the verified
candidate from main preparation
[42018810175](https://github.com/kelta-io/kn-dev/actions/runs/42018810175), first attempt, artifact
`verified-candidate-42018810175-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

It supersedes p2-b5. Changes: kn-core `7c47f44` (a request waits for the durable authorization
head; spec p2/14), kn-edge `79cc2bf` (confirms the head with core before denying), kn-identity
`5b0d6ea`, kn-notify `dd787cb`, kn `d20bac9` (their pins), kn-sdk-web `eb9839b` (manifest names
Core `7c47f44`) and kn-shell `bdce098` (pins that SDK).

**Deployed validation pending.** Preparation is not an integration verdict.
