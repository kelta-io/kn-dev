# P2 source cohort with the edge invalidation fixes (p2-b9)

[The manifest](../../implemented-platform-cohort-p2-b9.yaml) is byte-for-byte the verified
candidate from main preparation
[42173928564](https://github.com/kelta-io/kn-dev/actions/runs/42173928564), first attempt, artifact
`verified-candidate-42173928564-1`. The SHA-256 of `candidate.yaml`, `request.json` and
`formula-proof.json` equal the hashes in `receipt.json`.

It supersedes p2-b8. Changes: kn-edge `801b6bd` (a route-policy event closes only the platform
set; an invalidation cancels only the bindings it covers) and kn `1db16e8` (its pin). kn-core,
kn-identity, kn-notify, kn-shell and kn-sdk-web stay at p2-b8's sources and artifacts.

**Milestone passed.** [Milestone 42197310096](https://github.com/kelta-io/kn-dev/actions/runs/42197310096)
ran this manifest from kn-dev `e344f1b`, first attempt, twice from fresh volumes per topology.
Every run is sealed with no failed case: all-in-one 1,022 passed and 47 excluded each run; split
1,023 passed and 48 excluded each run. Its report artifact
`milestone-implemented-platform-cohort-42197310096-1` holds `report/milestone.json` (SHA-256
`8e5a47bb506966f1ec021f9c9aaf8dc2a67bf400758f4dc0ab7f91728ed97d06`, `passed: true`).

Two earlier milestones on this manifest failed. [42186415253](https://github.com/kelta-io/kn-dev/actions/runs/42186415253)
lost one case to a test password that the personal-data rule refused, fixed in
[#324](https://github.com/kelta-io/kn-dev/pull/324). [42177255547](https://github.com/kelta-io/kn-dev/actions/runs/42177255547)
stopped in split run 2's `forced-change` fixture with no `FAIL` line and no retained logs. That
cause is unknown; it has not recurred, and [#323](https://github.com/kelta-io/kn-dev/pull/323) makes
the fixture report how the command ended.

This is the frozen implemented-platform milestone, not the full Phase 2 gate. It lifts no tag or
release hold.
