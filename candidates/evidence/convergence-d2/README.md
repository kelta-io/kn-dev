# Tenant-convergence source cohort

[The manifest](../../implemented-platform-cohort-d2.yaml) is byte-for-byte the verified
candidate from main preparation [41764023970](https://github.com/kelta-io/kn-dev/actions/runs/41764023970),
first attempt, artifact13291564046. Manifest SHA256:
`2a3bdbb60246724fc520077d8aad76e479649b373d25e3abf8968b4cf9ce343e`.
The retained request, receipt and Formula proof are unchanged artifact bytes; all three
receipt hashes and actual workflow source `dfbbea7f3be197ac043fd09970133979bb357ee9` were
independently checked on download. Preparation verified all six real image chains, actual
source CI/checkouts, locked dependency metadata, clean installed-Node artifact and exact
native/WASM producer evidence. The initial cohort and staging-preview evidence stay unchanged.

| Component | Exact source | Image publisher run / artifact |
|---|---|---|
| kn | `93a40ebadbbf0e8b9404989ce165c26145728b47` |41763310906 /13290797889 |
| Core | `d2ebd74dae63396c60cca68ff50c13fea65b3f89` |41763304096 /13291870058 |
| Edge | `5f821b2afdc635e71a4deda64b6bed2531bdb189` |41709818362 /13267767795 |
| Identity | `c322372945b030838e0b575955e1ca06464878f6` |41763306847 /13291840198 |
| Notify | `22582bd2791ff6a6f3861dba51f24b85ed264b75` |41763309875 /13290449695 |
| Shell | `599e474d5ca9be79337c1d33e325e1de40895180` |41763805292 /13290853431 |

Rust SDK remains `486678f65065e994133fbd60824094a40ee2e11b`. All four Shell Web references
select `05e149644b70cceb0aac00b8479f76be8e5a2d8c`. Node publisher41763199740/artifact13291017582
has the exact three-file closure and verified archive checksum/source provenance. Its one
installed-package test exercises three obligations, not three separate test cases. Formula
publisher41759581279/artifact13289622957 is the actual Core d2 producer; its six SDK Git blobs
and365-vector proof were strictly verified. No old provenance was relabelled.

This graph includes Core #93's metadata API-name upgrade fix and #94's same-head complete
bundle revalidation. Exact-main Core CI passed785 native tests with one existing skip;
Identity passed369 with one existing skip; Notify49 with zero skips; Web486 unit/27 browser
cases; Shell357 unit/17 bundle/catalog checks plus entrypoint/lint/types/build. Dev #253's
exact merged-source graph passed47/47 native tests with zero skips, including the unchanged
five-second two-process tenant-convergence deadline that previously failed.

**Not a deployed pass.** The next run must use this tracked candidate and the unchanged
implemented-platform milestone's exact eligible case identities, twice from fresh volumes
on each topology, with actual scans, cleanup seals and retained reports. No result against
the earlier graph certifies these new commits/digests. This is a partial milestone, not the
full Phase2 gate or proof of unfinished slices. Staging was not changed by preparation.
Hold all new version tags/releases until the active full Phase2 goal is complete.
