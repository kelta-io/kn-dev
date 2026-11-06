# Repaired platform source cohort

[The manifest](../../implemented-platform-cohort-4970.yaml) is byte-for-byte the verified
candidate from successful main preparation [41790680415](https://github.com/kelta-io/kn-dev/actions/runs/41790680415),
first attempt, artifact13303396357. Manifest SHA256:
`c732afdb50d602e79b74c7423e8a1fb727a77236feb7bc0a2be6348bde83ce95`.
The request, receipt and Formula proof are unchanged artifact bytes. Download verification
checked the archive SHA256, exact four-file membership, all three receipt hashes, requested
sources and actual workflow source `bd760a2f14055f1ada84c3eca7c634ee5aaeedfc` on main.
The trusted preparation checked actual source CI/checkouts, locked dependency metadata,
immutable OCI image metadata, installed Node bytes and the six committed Formula assets.

| Component | Exact source | Image publisher run / artifact |
|---|---|---|
| kn | `e0cc8bc8141cc1ad830df02e3736e70f145c0d09` | 41784955321 / 13301330569 |
| kn-core | `4970ac4bbabed6e16631aac14dc1ed0b91921486` | 41784249543 / 13301310384 |
| kn-edge | `68a1088e1cdb66f723065680d195f2973f1dda18` | 41773462679 / 13295603491 |
| kn-identity | `48f22d8695010ee7a52653afa26d2c6a5ad10f86` | 41782292953 / 13299159181 |
| kn-notify | `a1370c13e910728b1cd5639625807c750b091a80` | 41782296148 / 13299801727 |
| kn-shell | `2072b7d5e60fd1d00ed6e9e1a862481b7f3d9bb8` | 41788175496 / 13302670190 |

Rust SDK remains `486678f65065e994133fbd60824094a40ee2e11b`; the69-component catalog is
unchanged. Web source is `d2c4e3a941fe43c236ebd6265bc39b0aec3a7cf6`, Node publisher
41786875684/artifact13300829825. Formula publisher41778806998/artifact13297609536 binds the
actual Core4970 source,365 vectors and six matching SDK Git blobs. Core's successful native
qualification was attempt2 of41778807317:786 passed/one existing skip. The first attempt's
nine pre-test Docker network-allocation failures remain historical failures. Dev main likewise
passed48/48 on attempt2 after three pre-test network-allocation failures. Identity passed369
with one existing skip; Notify49 with zero skips; Edge323 with zero skips; Web486 unit/27
browser cases; Shell357 unit/17 tooling cases, with its browser job skipped.

This graph includes target-only Edge503 catch-up, Core tier-code width and exact Notify error
repairs, matching Web/WASM/Shell consumption and split fault-observer Notify bootstrap wiring.
It deliberately excludes the unfinished17/catalog71/SDKb4 graph. The earlier failed integration
41765559888 remains failed. No result against that old graph certifies these commits/digests.

**Deployed validation pending.** Run the unchanged implemented-platform milestone against
this tracked candidate:1,002 eligible cases on all-in-one or1,003 on split plus64 probes per
run, twice from fresh volumes on each topology, with scans, cleanup seals and retained reports.
This is a partial milestone, not the full Phase2 gate or proof of unfinished slices. Preparation
did not mirror or change staging. Hold all new version tags/releases until whole Phase2 is complete.
