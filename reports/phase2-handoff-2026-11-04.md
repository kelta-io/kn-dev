# Phase 2 handoff — paused 2026-11-04

Work is paused at Craig's explicit request to save tokens. Do not resume implementation,
merge PRs, dispatch tests, or create tags/releases until Craig asks to resume. Hosted CI
already running may finish; its eventual outcome is not recorded as passed here.
The objective remains **all Phase 2**, with the full cumulative Phase 1+2 gate twice fresh
on both topologies. The full gate has not passed. **Hold all new Git tags/releases.**

## Merged and verified recently

- Core97: `a5ce08bc4868559efa0de15db3707c7b7d9a7dd5`, P2/17 Core security/trigger
  foundations. Independent review closed; tested head0fd247f passed811 native tests with
  one existing skip, plus WASM/wiring/image/quality gate. This is not whole17 acceptance.
- SDK42 RO-RC observations and SDK43 bounded NATS fixture networks are merged.
  SDK43 main source `b4be2b696bc929db8c49cbd84407fce2f49393f7`; tested342 native passes,
  six existing skips. No daemon-wide network prune or infrastructure redesign was made.
- Dev224 export20 spec: `60f9dca41f5cab5e13b614bd3d86f20cb7c42d48`. Both product
  recommendations approved, independent SPEC security review closed, all applicable CI passed.
- Dev254 editor19 spec: `739ba8e66e1b7a43a875cd0470b5750f85c26bca`. Approved current
  VIEW_SETUP + current READ/field access for nonportal setup history. Independent SPEC review
  closed; all18 applicable checks completed successfully or were explicitly skipped.
  Live audit pagination is not a commit watermark. Runtime S01–S12 remain unproved.
- Dev275 linkless17 notice expiry clarification, Dev276 truthful status update, and Dev277
  exact repaired source candidate are merged. Current repair graph remains SDK486/catalog69,
  separate from the unfinished17 SDKb4/catalog71 graph.
- Protocol84: `4966907895f03df776baeec67dd1df4e0e936908`, exact historical presence/delta
  contract;56 tests passed. Protocol85: `9e2105779905a5e3fdadc5514def07c6d4e90433`,
  stable config-record projection CRUD/types/preconditions;62 tests passed, independent wire
  review closed and hosted CI clean. These are contracts, not served editor/history APIs.

## Integration result: failed, no milestone pass

Strict candidate preparation [41790680415](https://github.com/kelta-io/kn-dev/actions/runs/41790680415)
passed on first attempt. Its exact manifest is
[`candidates/implemented-platform-cohort-4970.yaml`](../candidates/implemented-platform-cohort-4970.yaml),
with unchanged request/receipt/Formula proof in
[`candidates/evidence/repair-4970`](../candidates/evidence/repair-4970/README.md).
Manifest SHA256 `c732afdb50d602e79b74c7423e8a1fb727a77236feb7bc0a2be6348bde83ce95`.

[Integration41791575780](https://github.com/kelta-io/kn-dev/actions/runs/41791575780)
is terminal **failure**. Both jobs failed Run1, so neither twice-fresh pair is established.
Preflight and initial fixture setup advanced successfully and actual suites ran; this is
progress beyond the previous fixture-stage403, but is not a passing platform result.
All-in-one ended with fixtures0/secret-scan0 and a failed verdict. The frozen selection
reported40 problems: retired Phase1 router-golden cases skip when JSON:API40 is built.
Other failures include metadata/fixture403s, settings/query contract mismatches, UI sign-in,
Node/user-table probes and authorization cases. These need source-based triage; do not drop
cases, reduce assertions, refresh frozen hashes/counts to manufacture a pass, or infer that
all403s have the same cause. Full split failure classification remains unfinished.

Artifacts: all-in-one13304921605; split13305135991. ZIP digests and safe membership were
verified before private local retention. The coordination workspace holds private evidence
under `work/cohort-4970/integration/`; do not commit raw logs, fixture credentials or backups.
The earlier failed integration41765559888 remains failed historical evidence.

## Open PRs and exact pause state

| PR | Exact head at pause | Validation and remaining work |
|---|---|---|
| [Identity38](https://github.com/kelta-io/kn-identity/pull/38) | `2af6e2d41f57381af5618dbc1fb0956b43fa99ff` | Draft; current Rust/aggregate failed. Earlier be72aa3 passed419 native tests/one existing skip and3 doctests. New regression failures expose actual lifecycle ABA; do not merge. |
| [Core99](https://github.com/kelta-io/kn-core/pull/99) | `48cf2838661b7ccac10d3c63b4e3d69e5a598e75` | Draft additive guarded lifecycle timestamp facts. Targeted real PG15 pool1 test and local check/Clippy/fmt passed. Full hosted Rust/Image live at pause; independent review still required. |
| [SDK44](https://github.com/kelta-io/kn-sdk-rust/pull/44) | `3ee8512350d480ed57c377af17d8697292228b3b` | Distinct export RO-RR transaction/guard prerequisites. Local65 native,20 trybuild,five compile-fail doctests and workspace Clippy passed. Hosted Rust live; review/clean current CI required. |
| [Protocol86](https://github.com/kelta-io/kn-protocol/pull/86) | `7bc334ab60542d59416836f80c2ee0f8fde181e1` | Draft export20 wire/errors/limits/annotations/vectors.70 local tests and hosted validation passed. Independent wire review OPEN; not merge-ready. |
| [Dev213](https://github.com/kelta-io/kn-dev/pull/213) | `bf1eeaeb0f572b6f8df465a1a664bec01d907e22` | Draft rate-limit clock comparison integrated with current main. Shared synchronous admission remains approved; no native provider or private clock service selected, no benchmark/active-clock proof. |
| [Shell39](https://github.com/kelta-io/kn-shell/pull/39) | See current PR | Draft71-component invitation UI; clean earlier unit/tool/build CI, browser/API17 acceptance pending. Keep separate from repair catalog69. |

### Confirmed Identity security defect and fix boundary

Actual paused-hash regression runs retained:
- ae368be /41792517062:419 passes,2 failures,one existing skip. User/tenant
  deactivate-reactivate after authentication admitted self-password change201 and changed hash.
- bb63c07 /41792914407:419 passes,5 failures,one existing skip. Forced ticket email,
  user-status and tenant-status ABA also changed password and returned303.

Core99 supplies current user/tenant status timestamps only; it does not itself fix Identity.
Status timestamps use PostgreSQL transaction-start time, not commit order. A delayed-start
lifecycle writer is an additional required schedule: timestamps alone are not a proved epoch.
Identity must finish current grant/ticket/generation checks under the final same-connection
metadata/user fences, preserve original deadlines and avoid Core RPC/second pool checkout
under locks. Preserve existing PORTAL own-password/linkless-notice behavior; ordinary
invitations/admin-reset/manual-FIRST/automatic issuance remain INTERNAL-only.
Current2af6e2d preserves PORTAL behavior; the ABA fix is **not completed**.

## Local branches preserved

- Identity: coordination workspace `work/p2-17-identity-runtime`,
  `feature/p2-17-claim-delivery`, clean at2af6e2d.
- SDK20: `~/Github/p2-20-sdk`, `feat/p2-20-export-snapshot`, clean at3ee8512.
- Core20: `~/Github/p2-20-core`, `feature/p2-20-export-snapshot`, clean atCorea5ce08b;
  no Core20 runtime changes published. Next migration allocated0021 (verify current main first).
- Protocol20: `~/Github/p2-export-protocol`, `feat/p2-config-export-contract`, published86.
- Protocol19: `~/Github/p2-editor-protocol`, `feat/p2-editor-record-projection`, published85.
- Dev18: coordination workspace `work/p2-18-clock-contract`, published213; never write Rust18
  from its Java-reading extractor session. Likewise extractor sessions must not implement
  their Java-read slices. Root has read Java17/24/07 and must not implement their Rust.

SDK20 tests caught and fixed cancellation during an initial blocking utility LOCK: an owned
armed pool lease now discards an uncertain backend rather than returning privileged transaction
state. Core integration must still create/verify owned export guards and integrate **every**
writer at the complete early prefix; do not assume the SDK PR supplies Core enforcement.
Export API/strict codec/CLI, safe atomic publication on Linux/macOS/Windows, field projector,
source annotations and all required snapshot/native-OS/deployed proofs remain pending.

## Resume order and whole-phase remainder

1. Read this handoff and current PR/Actions/worktree state; do not treat live-at-pause checks
   as success. Retain failing repros and resume the existing worktrees without resetting them.
2. Review/qualify Core99, complete the Identity ABA fix and PORTAL regressions, then obtain
   independent review/current clean CI. Complete the17 fault matrix and deployed API/browser/
   Mailpit proof before labeling17 Built. Only then integrate the coherent catalog71 graph.
3. Triage both integration artifacts, correct actual production/fixture/contract defects,
   preserve job coverage and frozen identities, construct any changed exact-source graph
   through the strict publisher flow, and run both fresh topology pairs again.
4. Independently review SDK44/Protocol86 and merge only after current clean CI; implement
   Core20 lifecycle/every-writer guards, then export codec/API/CLI and native publication.
5. Continue editor19 full wire publication (type/form/reference/history/audit/revert), shared
   SDK forms, Core current field/history projection and same-pipeline writes, shell integration.
6. Finish rate-limit18 active clock feasibility/benchmarks and any actual operational product
   choice. Audit11/encryption21/field-security24 drafts still require closure/approval;
   remaining17–37 implementations/specs and all cumulative acceptance are still required.
   Approved view29 spec/protocol is not its runtime. This handoff is not an exhaustive
   completion claim for those slices: consult Phase2 README/inventory/spec test maps.
7. Pass the full cumulative Phase1+2 gate twice fresh on both topologies on one pinned final
   distribution before any new Git tags/releases. No staging changes or new releases were
   performed during this wrap-up. The goal is paused, not completed.
