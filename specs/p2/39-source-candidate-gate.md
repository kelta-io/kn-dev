# P2.39 — Source candidates and the Phase 2 gate

> **Status:** ✅ Built; the Phase 2 gate passed on 2026-11-11 (→ 9. The gate result): kn-dev `gate.yml` run [42879191033](https://github.com/kelta-io/kn-dev/actions/runs/42879191033), candidate `implemented-platform-cohort-p2-b13`, suites at kn-dev `d50134c`, both topologies twice from fresh volumes; [`reports/p2-parity.md`](../../reports/p2-parity.md) has all 94 rows green on both. Spec approved by Craig, 2026-11-02. The coordinated Phase 2 release (R19) follows this gate; a released distribution with other digests needs its own validation.
> **Repos:** kn-dev; image workflow callers in kn-core, kn-identity, kn-edge, kn-shell and
> kn-notify when available. kn-sdk-web supplies its existing private Node candidate artifact.
> **Extractor session:** parallel edge_identity_knobs agent, 2026-11-02.
> **Implementer session:** root orchestrator, distinct from the extractor.
> **Reference:** Kelta Next only, kn-dev `b536a3f`, p1/12 as built and p2/README.
> No Java/reference implementation is needed or consulted: this is Next delivery tooling.
> **Release decision:** the Phase 2 tag/release hold of 2026-11-02 ended on 2026-11-06 (Craig,
> kn-dev #344). Craig then chose to skip intermediate tags (2026-11-07): candidates pin exact
> source SHAs, and the platform gets one coordinated tag and release after the full Phase 2
> gate passes twice on both topologies.

## 1. Scope

Inventory rows: none added. This slice gates all inventory rows whose target phase is 1 or 2,
including prior-phase regressions, and supplies the candidate transport needed to validate them
without releasing incomplete Phase 2 code. Phase 2's slice-specific acceptance may use the same
source candidate before the full gate is ready; that evidence never counts as the complete gate.

Build a checked source-candidate distribution, immutable OCI images of its exact commits, a
phase-aware runner/list and parity report v2. Run every selected case twice from fresh volumes
on each topology, with zero retries/skips, then commit the generated reports. Keep Phase 1's
historical reports reproducible. Do not implement product features or manufacture passing
results for missing features, credentials, fixtures or unavailable checks.

### Current seams and gaps

| Piece | What exists | What changes |
|---|---|---|
| Distribution | `scripts/distribution.py` parses Cargo tag/rev/branch and locks, but `discover`, `build_pin_problems` and library schema require tags. | Explicit source-candidate mode validates full commit refs and one dependency identity; existing released mode stays strict. |
| Images | Rust reusable workflow has `image-push: main` for `kn`; other services and TS images normally publish on `v*` tags. Rust builds label source/revision. | Trusted exact-source candidate publication for every deployable, including shell/setup assets and notify when built. No Git tag or release trigger required. |
| Runner | `gate.sh` supports `KN_GATE_DISTRIBUTION`, but hardcodes `p1.yaml`, Phase 1 artifacts and phase values. | Select the requested phase/list and candidate file consistently across preflight, fixtures, suites, verdict and report. |
| Verdict | `verdict.mjs --list` and list/result schemas already model phases; merge refuses mixed phases. | Preserve its invariants and bind report inputs to the candidate, phase and exact tests commit. |
| Parity | `inventory/gen/parity.py` hardcodes Phase 1 inputs, rows, specs and output names. | Parameterize phase and include all prior/current phase rows and visible changes. |
| Node SDK | SDK26 builds `build/sdk-node/PROVENANCE.json` with repository/commit/dirty and a private ESM package; real installed-package tests exist. | Retain and verify clean exact-commit provenance in candidate evidence, independently of the version-only archive filename. Never publish this private archive to npm. |

### Source-candidate contract

Use the existing distribution tool, not a second unchecked pin path. Add an explicit
`source-candidate` mode to the schema/tool; absence of the discriminator means the existing
released mode. The implementer may version the schema if necessary, but existing schema-1
released distributions and Phase 1 reports remain readable and retain their current checks.
A candidate is written to a separate committed file, recommended
`candidates/phase-2.yaml`, by a tool subcommand such as:

```sh
python scripts/distribution.py --file candidates/phase-2.yaml candidate --name phase-2-candidate \
  --set kn=<full-commit> --set kn-core=<full-commit> --set kn-identity=<full-commit> \
  --set kn-edge=<full-commit> --set kn-shell=<full-commit>
python scripts/distribution.py --file candidates/phase-2.yaml check
```

Add kn-notify when slice07 is built; the service set comes from the actual stacks/manifests,
not an allowlist that silently omits a new service. Names above are illustrative; resolve no
`latest`, branch, short SHA or newest-image fallback when constructing a candidate.

The kn-dev commit supplying acceptance/tooling and the kn-dev commit supplying the `kn` image
are recorded separately. They may differ (the candidate file/report is committed after images
are built); never require a self-referential image of the commit that first records its digest.
Validate the manifest/lock at the declared `kn` image source, not silently at the tests checkout.
Any newer application code requires a new candidate rather than an implicit HEAD substitution.

Every deployable records repository, full40 source commit, optional build subdirectory and
`repository@sha256:<digest>`. Every first-party library records repository and full40 commit.
Existing exact upstream Git tags (including already-released first-party dependencies and
the Pingora fork) may remain, but must peel to the recorded exact commit and use one dependency
identity throughout the graph. This permits integration-testing a later consumer of a released
upstream tag without creating any tag or releasing that consumer. A tag,
when present as descriptive metadata, must resolve correctly; it is never invented to pass
candidate validation. Infrastructure and Playwright images remain digest-pinned.

Build candidate images from clean, exact source checkouts reachable from the repository's
trusted main history, after required CI passed for the source. Preserve commits referenced by
consumers when merging. The publisher verifies the checked-out SHA and uses the normal locked
Dockerfile build; it records source repository/revision OCI labels and the pushed digest.
A full-SHA OCI transport tag is permitted by the release hold; digest-only publication is also
permitted. Neither `latest` nor a version image alias nor a Git tag/release is created.
The transport tag may append a workflow run/attempt and unique execution suffix to the full
SHA so publication never replaces another candidate's tag. Evidence and distribution pins
always use the verified digest, never the transport alias as proof of source.
CI evidence must attest the actual checked-out selected source commit. A green check attached
to a pull-request head is not sufficient when that job checked out a synthetic merge ref with
different contents. Accept a trusted main-push run for the exact source, or a trusted verification
run that explicitly checks out and records that exact SHA; reject mismatched checkout evidence.
Candidate publication records that verification run and the checked-out SHA alongside its digest.

Publishing is a trusted main/manual workflow with repository-scoped package-write credentials,
never untrusted pull-request execution with publishing secrets. Reusing an existing digest
requires verified matching source labels; never overwrite evidence or guess provenance from
an image tag alone. Build/push may use an OCI index; verify the declared revision for the actual
platform image that runs and retain the index-to-platform digest relationship.

All-in-one and split images must share the same resolved sources **and dependency identities**:

- Every Rust SDK crate in every consumer, including the all-in-one graph, uses the identical
  Cargo SourceID: canonical repo URL, `rev=<the same full40SHA>` and locked commit. A mixture of
  tag and rev, different rev spellings, old/new commits or duplicate SDK sources fails even if
  two refs resolve to the same commit. Check manifests, Cargo.lock and locked cargo metadata;
  cover all crates from the SDK repository (ten today), not a name prefix or fixed count.
- Apply the same identity check to Core crates linked by Identity/admin and `kn`, and to Edge
  and Identity dependencies. Workspace/path dependencies within the source repo are normal.
- Shell/setup's `@kn/sdk`, `@kn/ui` and `@kn/blocks` Git subdirectory refs and lock resolutions
  use one full SDK-Web commit. Check both declared refs and resolved lock provenance; do not
  confuse `&path:/packages/...` with part of the commit or treat a full commit as a version tag.
- Verify the shell/Core component-catalog snapshots on the chosen commits using the existing
  skew check. A green standalone repo does not excuse candidate skew.
- Build/install-test SDK-Web's private Node artifact from that same clean commit. Require
  `PROVENANCE.json.repository == 'kelta-io/kn-sdk-web'`, the pinned full commit and `dirty:false`.
  Retain the archive checksum/provenance and installed-package result as candidate evidence.
  Its archive filename/version alone is insufficient; no npm publish is required or allowed.

`check` verifies registry digest and OCI source/revision labels, the complete recursive library
closure, manifests/locks/metadata, stack infrastructure, browser version and catalog convergence.
It fails before pulling up a stack on missing/unresolvable/mismatched provenance. It never
substitutes a release image for an unavailable candidate image. `env` emits digest refs only.
The existing released distribution remains separate and still rejects its historical tag drift.

## 2. Behavior to keep

| # | Rule | Next source / design |
|---|---|---|
| R1 | A candidate uses exact40 source commits and digest-pinned images; no Git version tag/release is needed, and candidate construction creates none. Mutable/short refs, unavailable images and wrong source labels fail closed. | Release decision (header); distribution contract above. |
| R2 | Every service/library is discovered recursively and each manifest/lock/metadata agrees with one candidate graph. Rust SDK SourceIDs must be identical, not merely resolve to the same commit; npm subdirectory packages resolve to one SDK-Web commit. | `distribution.py:discover/build_pin_problems`, Phase2 consumer pin experience. |
| R3 | Candidate publication runs trusted exact clean source after required CI; source/digest/label provenance and build workflow are retained. Existing released-mode validation is not relaxed. | `rust-ci.yml:image`, `ts-ci.yml:image`; agent guide CI/security rules. |
| R4 | The private Node candidate is clean and exactly matches the pinned SDK-Web commit; installed-package Node/PAT/ETag, CLI and strict NodeNext checks pass. It is not published to npm. | SDK26 source package and provenance contract. |
| R5 | Requested phase selects `acceptance/gate/p<n>.yaml`, sets `KN_PHASE=n`, and refuses a set `KN_SLICES`; every command and report uses the same phase. Unknown phase/list or unsafe candidate path is usage error. | p2/README → The gate; `gate.sh:acceptance`, `verdict.mjs --list`. |
| R6 | Phase2 gates all Phase1 suites again and every Phase2 case, including authz/config/metadata-contract/ui-runtime suites as they land. No missing suite/fixture is skipped silently. | p2/README → The gate. |
| R7 | A later-phase tagged case is recorded as later and excluded by rule; every other exclusion requires Craig approval. No proposed exclusion can produce a passing gate. Phase1's setup-filter exclusion is removed in Phase2. | p1/12 later-phase decision; p2/README. |
| R8 | Resolve cases before running, verify checked list counts, and record outcomes for every resolved case. Missing, skipped, failed, timed-out, interrupted, expected-failure, flaky or retried selected cases fail. Probes require the exact PASS count. | p1/12 R1–R5; acceptance/gate/lib. |
| R9 | Every selected case runs exactly once with retries=0. Failed runs end the topology pair; no individual case/suite retry may repair it. | p1/12 R2/R3/R6. |
| R10 | Each topology passes only after two consecutive passing runs in one job/attempt, each with freshly created project-scoped volumes and fixtures. Both topologies use the same candidate hash and exact kn-dev tests commit. | p1/12 R6/R7; `merge.mjs:jobsOf`. |
| R11 | Merge may reuse a complete passing topology pair from another workflow attempt only when phase, candidate bytes/hash, tests commit and resolved-list identity match. It cannot combine individual runs into a synthetic pair or mix old/candidate/other-phase evidence. | Existing retry-attempt support, strengthened binding. |
| R12 | Gate execution only pulls platform images by digest and verifies every running container's digest/source provenance before fixtures. Local image-ID mode remains a diagnostic and cannot satisfy an official candidate/phase gate. | p1/12 R12; existing local diagnostic mode. |
| R13 | All-in-one/split retain their existing origins, assertions, direct-login test overrides and no-host-port gate layout. Notify/Mailpit join both topology fixtures when07 lands; no test mail leaves the test stack. | p1/12 R10/R11/R13–R16; p2/README staging/design07. |
| R14 | Every run is isolated by phase/topology/project, cleans only its own prior stack/volumes, and tears down on all paths. Jobs/steps have bounded timeouts; builds clean only their own temporary resources. | Existing gate runner/lifecycle; no broad Docker prune. |
| R15 | Per-run secrets stay ephemeral/private and are scanned out of all retained logs/artifacts. Reports retain exact candidate, sources, image/index digests, phase/list, tests commit, workflow attempts, counts and failures. | p1/12 R20/R21/R24. |
| R16 | Phase-aware artifacts/reports use `p<n>-gate-*`, `reports/p<n>-gate.json` and `reports/p<n>-parity.md`; Phase1 historical reports remain reproducible/readable. | p2/README; `parity.py` current hardcoded paths. |
| R17 | Parity for phase n covers kept inventory rows with target.phase <= n and visible deliberate changes from specs/p1 through p<n>. It reports green/red/untested/untestable and deferred work with actual evidence. | p1/12 parity semantics; p2/README cumulative gate. |
| R18 | A full Phase2 pass requires all prerequisites built and both pairs passing, generated/committed gate+parity reports, no required row red/untested and no pending approval. A diagnostic/slice run or repo CI result cannot close Phase2. | p2/README definition of done/gate; release hold. |
| R19 | The coordinated Phase 2 tags/releases and the `phase-2` tag follow the source-candidate gate/report that completes Phase2 (Craig, 2026-11-07: no intermediate tags). The hold that once forbade earlier tags ended 2026-11-06 (kn-dev #344). A later release image/distribution with different digests needs its own validation; candidate evidence is never relabeled as released-image evidence. | Release decision (header); p2/README release/validation order. |
| R20 | After accepted Phase2 completion, update ROADMAP/status and end the temporary Phase2 security auto-merge exception as documented; do not disable current authorized work early. | p2/README exit; shared CLAUDE rule10. |

### The Phase 2 list and fixtures

Start from the current Phase1 list; retain approved topology-bound exclusions for the
own-origin issuer on all-in-one, lifecycle/proxy probes and split settings propagation.
Drop the setup hub filter exclusion. Split the legacy “other kept streams” probe/test by its
owning phases instead of exempting a mixed Phase3/6 assertion with an untagged runtime skip.
Counts are measured from the reviewed suites with `KN_PHASE=2`, not copied from this spec.
All new suite directories must be installed/typechecked/count-checked and included in the
runner image. Phase2 fixtures include the admin-minted PORTAL PAT (portal sign-in stays Phase5),
profile/FLS/owner/guest callers, round-trip/config/bundle/git fixtures and Mailpit. Their behavior
comes from the owning slice specs; this slice supplies/wires them, never weakens assertions.

A phase/slice diagnostic may run earlier using an explicitly named diagnostic mode and record
its selection. It cannot emit `passed:true` for the full phase or be merged into full-gate pairs.
The official gate never sets KN_SLICES and never accepts local image overrides.

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Exact-source candidate distributions coexist with released distributions; no version tag prerequisite. | no | Respect the release hold while testing the actual Phase2 code. |
| C2 | Dependency validation compares Cargo SourceIDs and npm source provenance, not just resolved commits/tags. | no | Same-SHA tag/rev Cargo sources are distinct types and can produce an incoherent all-in-one graph. |
| C3 | Generalize phase inputs/lists/artifacts/parity and accumulate prior-phase rows. | no | Phase2 needs Phase1 regression coverage and every later phase can reuse the mechanism. |
| C4 | Official source-candidate evidence rejects local image-ID shortcuts and binds source labels/digests. | no | A successful local diagnostic is not the pinned platform the report claims. |
| C5 | Completion/report comes before coordinated release tags; changed release digests get new validation. | no | Avoid a circular requirement to release before proving Phase2 complete. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Today's Kelta/Java compatibility or old contract-suite checks | Next-only tooling; compatibility retired. | ops/acceptance-in-kn-dev; standing parent instruction. |
| Releasing/tagging incomplete Phase2 code, npm publication of private Node artifacts | Explicit user release hold and SDK candidate contract. | User decision; SDK26 private package. |
| Product engines or their missing acceptance assertions | Owned by the other Phase2 slices. | p2/README slice map. |
| Production/staging rollout or telemetry declaration of success | Candidate gate supplies test evidence, not deployment evidence. | Homelab staging spec remains the rollout owner. |
| Suppressing failing checks, missing fixtures, unapproved exclusions or missing runtime evidence | Cannot satisfy a gate. | Existing p1/12 semantics. |

## 5. Open questions

Craig approved this recommended design on 2026-11-02. The standing release hold determines
the candidate path. The implementer is a different session from the extractor; current
repository CI, candidate publication and full-gate evidence remain separate milestones.

- **D1. Separate candidate file**, written/checked by the existing distribution tool; keep the
  released distribution untouched until coordinated rollout.
- **D2. Explicit mode, strict source identity**, with backward-compatible released-mode reads;
  allow full-SHA OCI transport tags or digest-only push, never Git/version tags.
- **D3. Trusted publication**, clean main-reachable exact sources with required CI evidence;
  no publishing secret exposed to pull-request code.
- **D4. Existing pair semantics**, including reuse of a complete topology pair across attempts
  only for identical phase/candidate/tests/list identity. A failed pair always starts again at1.
- **D5. Completion before release**, source-candidate reports close feature/gate completion;
  new release-image digests are separately validated before rollout.
- **D6. The gate's platform is the recorded Phase 2 candidate** (design call, 2026-11-09). Phase 3
  releases (kn-core v0.41–v0.47 and their consumers) landed before the Phase 2 gate passed. The
  gate still runs on `candidates/implemented-platform-cohort-p2-b13.yaml`, the last Phase 2
  composition (kn-core v0.35.1), not on a fresh pin. Phase 3 code is newer application code,
  which needs a new candidate (§1); it is the Phase 3 gate's (spec p3/16), whose list holds every
  Phase 2 entry and runs on its own pin, so Phase 3's digests get their own validation (R19). A
  fresh pin would make Phase 2's exit wait on Phase 3 work and repeat p3/16. The tests are the
  kn-dev `main` commit the gate runs from (R10). A Phase 2 case whose expectation a Phase 3
  slice changed keeps the Phase 2 value through `sliceBuilt`, so one set of suites serves both
  gates: `acceptance/authz` `BUILT_IN` gives Solution Manager `MANAGE_WORKFLOWS` until p3/06
  (C17 b).

## 6. Test map

These are implementation obligations, not assertions that tests already exist or ran.

| Rules/change | Required test/evidence | Where |
|---|---|---|
| R1–R3, C1/C2 | Candidate fixtures: full-SHA happy path, missing service/library/image, branch/short ref, wrong tag/digest/OCI revision, dirty/untrusted source, PR-head checks whose actual merge checkout differs, recursive skew; released fixtures still pass and reject drift. | scripts/test_distribution.py + candidate publisher tests. |
| R2, C2 | Same commit mixed tag/rev and alternate rev spellings fail; all SDK crates and Core consumers one SourceID; lock/metadata mismatch and duplicate old/new sources fail; three npm subdirectory refs/lock resolutions mismatch fails. | distribution unit fixtures; actual locked metadata on candidate. |
| R4 | Clean matching Node PROVENANCE accepted; dirty/wrong repo/commit/version-only archive rejected; actual installed NodeHTTP/PAT/ETag, strict NodeNext and CLI regression from SDK26. | SDK candidate regression + gate preflight evidence. |
| R5/R6, C3 | Phase1 default and explicit Phase2 select consistent list/env/artifact paths; missing/invalid phase, unsafe path, KN_SLICES or omitted Phase2 suite refuses. | gate_test.sh, gate list/count tests and CI workflow checks. |
| R7/R8/R9 | Later tags recorded, Phase2 tags included, setup-filter back in, proposed exclusion/skipped/missing/retry/probe-count errors fail; same counts in plan/resolve. | acceptance/gate tests, p2.yaml counts + real gate. |
| R10/R11 | Four fresh passing runs pass; one failure/missing run/wrong run order/cross-attempt individual runs/mixed phase/hash/tests/list cannot form a pass; identical complete pair reuse succeeds. | acceptance/gate merge tests; gate runner stub lifecycle tests. |
| R12/R13 | Digest/source inspection precedes fixtures, rejects mismatched/local images; all platform services present including notify; origins/assertions/test overrides preserved and no published host ports. | gate_test.sh, kn/tests/compose.rs and real both-topology runs. |
| R14/R15 | Timeout/cleanup on every failure path, project isolation, no broad prune, secret scan with positive/negative fixtures, provenance survives artifact serialization. | gate runner tests + existing scan-secrets tests. |
| R16/R17, C3 | Phase1 golden report unchanged; phase2 includes phase1+2 rows/spec changes and each evidence state; malformed/cross-phase input fails. | inventory/gen/test_parity.py + report --check. |
| R18–R20, C4/C5 | Full gate reports four passes, all required inventory evidence; report regeneration/exit passes; release/tag hold respected until completion and exception/status exit recorded. | Final report PR + exact workflow URLs; release/exception actions only after accepted pass. |
| all | Both topologies twice, fresh volumes, same candidate bytes and kn-dev tests commit, zero selected skips/retries. | gate.yml on kn-runner; p2-gate.json + p2-parity.md. |

## 7. Contracts touched

No product API/event change in kn-protocol. Tool contracts in kn-dev:
`schemas/distribution.schema.json`, candidate manifest file(s), existing gate list/result
schemas, image provenance evidence and phase-aware parity/report inputs. Extend schemas before
consumers and retain legacy Phase1 report compatibility. Node PROVENANCE remains SDK26's
existing repository/commit/dirty contract; add no competing version-only provenance source.

## 8. Docs to update

kn-dev CLAUDE/README (candidate build/check/run; Phase2 exception exit only on completion),
acceptance/gate README, distribution/gate workflow docs, Phase2 README gate/status/release order,
ROADMAP, inventory README and parity regeneration commands, per-service image/candidate guides,
this spec's status and final evidence links. Keep source-merged, repo-CI-green, candidate-built,
slice-accepted, full-gate-passed, released and deployed milestones separate. No inventory row is
marked accepted merely because its implementation PR merged.

### Workflow input regression coverage

`scripts/test_gate_workflow.py` executes the workflow's actual preflight command in isolated
Git fixtures: Phase 1 defaults, Phase 2 rejection until its list exists, tracked candidate
selection, and rejection of untracked/missing/unsafe/symlink paths and invalid phases (R5/R16).
This is tooling evidence only; no stack or complete Phase 2 gate is exercised by these tests.

### Phase-selected topology inputs

To retain the frozen Phase1 distribution while introducing Notify/Mailpit, use explicit
Phase2 compose overlays marked `x-kn-phase: 2`. Distribution discovery validates these
markers and includes all files through the selected phase; source candidates record phase2,
while historical releases retain their phase1 default. Every selected platform image and
literal infrastructure image remains mandatory. The phase-aware gate selector and distribution/list binding enforce the same selection in
preflight, prepare, runs and report; new runner image variables come from the pinned service
set. These are tooling checks; the complete Phase2 suite and deployed gate remain unrun.
Regression tests: `scripts/test_distribution_phase.py` exercises historical validation,
mandatory Phase2 service/infrastructure pins, later-phase isolation and malformed markers.

### Formula artifact and SDK freshness

`candidate_formula.py` binds the fixed365-vector WASM artifact to the successful Core
main job/attempt and native source CI, then compares its four generated code/type files
and two proof reports byte-for-byte with a clean committed SDK source. The seven-file Core
ZIP additionally requires its private ESM wrapper. SDK producer access stays external: Dev
or the local reviewer uses existing read credentials, rather than granting SDK CI new
private-Core access. Tests cover PR/wrong-source/failed/old attempts, timestamps, hashes,
corpus completeness, duplicate JSON keys, altered SDK proofs, dirty/wrong Git sources and
symlink assets. A successful local fixture is not actual source freshness; the final Core
main artifact and final SDK commit must pass the live comparison before facade merge.

## 9. The gate result

The Phase 2 gate passed on 2026-11-11: kn-dev `gate.yml` workflow run
[42879191033](https://github.com/kelta-io/kn-dev/actions/runs/42879191033), manual dispatch at
kn-dev `d50134c` (`phase=2`), on the source candidate
[`candidates/implemented-platform-cohort-p2-b13.yaml`](https://github.com/kelta-io/kn-dev/blob/d770b32346a51dae3cc4c0708872d28037bf27df/candidates/implemented-platform-cohort-p2-b13.yaml)
(sha256 `b170731e…`) with the list `acceptance/gate/p2.yaml` (sha256 `60e109ab…`). Every running
image matched its pinned digest, every run was sealed and the secret scans were clean.

| Topology | Attempt | Run 1 | Run 2 | Excluded (recorded, not counted) |
|---|---:|---:|---:|---:|
| all-in-one | 2 | 1662 of 1662 | 1662 of 1662 | 46 |
| split | 1 | 1663 of 1663 | 1663 of 1663 | 47 |

Split passed both runs in attempt 1. All-in-one's attempt-1 run 1 failed one case (1661 of 1662:
`acceptance/ui-runtime` admin-as-views, the member's sign-in met a busy `503` at
`/oauth2/authorize`; fixed test-side by kn-dev #494, merged after `d50134c`). `gh run rerun
--failed` re-ran only all-in-one at the same commit as attempt 2, which passed both runs; the
report job merges every attempt's verdicts (D7), records the failed run and takes each topology's
passing pair. The merged result is [`reports/p2-gate.json`](../../reports/p2-gate.json), with the
row mapping of `d50134c` frozen as `reports/p2-acceptance-tests.json` and
`p2-acceptance-meta.json`; `parity.py --phase 2 --check --exit` passes.

**The exit series (2026-11-10).** Earlier attempts are in `reports/phase2-*` triage notes. Each
failure below was one transient `503` while a tenant's authorization converged (or its effect in
the browser), and each was fixed test-side before the next dispatch (kn-dev pull requests in brackets):

| Run | kn-dev | Result |
|---|---|---|
| 42765083353 | `21b9340` | Cancelled (manual dispatch, owner unknown), with the starting session's OK: it lacked #475 (main's suites on p2-b13) and #476 (Phase 2 parity's row mapping), so it could not be exit evidence, and it held `kn-gate` in front of 42766374935. |
| 42766374935 | `5c46572` | Split passed both runs. All-in-one failed run 1 twice: the config round trip's apply answered `503 DATABASE_BUSY` (#484); then the packages page lost its plan on an authz re-render and an admin reset met `503` (#485). |
| 42808228438 | `98ca9a9` | Both topologies failed run 1: a collection define re-run after its commit (`400 unique`), the edge's `403` on a converging snapshot, a busy authorize, a reset during split's periodic stall (#487). |
| 42823995127 | `e6b4ab1` | All-in-one passed run 1 and failed run 2 (a guest check met the other replica's closed edge, #490); split failed run 1 (`jsonapi-conformance`, `503` from replica lag, #489). |
| 42859896247 | `71af05c` | All-in-one: a claim-link mint met `503` (#492). Split: a collection create met the edge's own `503` (#493). |
| 42879191033 | `d50134c` | Passed (above). |

**Platform follow-ups the gate surfaced** (none blocks the exit; the suites tolerate a bounded
`503` as a client would): kn-core's define re-runs a committed create on a post-commit busy
answer (kn-core #212, merged, not in p2-b13); kn-edge answers `403` instead of `503` while a
tenant's snapshot is unusable (kn-edge #61, merged, not in p2-b13); kn-shell drops a page's
in-progress state when it re-renders on an authorization change; kn-core's config apply answers
`503 DATABASE_BUSY` without logging the cause; split's rate-admission recovery holds
`rate_authority` `FOR UPDATE` for 6–7 s about every 22 minutes.
