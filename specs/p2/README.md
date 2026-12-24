# Phase 2 — Core breadth

Scope and gate: `ROADMAP.md` → Phases → Phase 2. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). Inventory
rows are the 52 `target.phase: 2` rows of `inventory/features.yaml`; each maps to exactly one
slice (its `planned: slice p2/<n>` note says which).

**Scope.** Today's core jobs beyond the walking skeleton, each with the simplest design that does
the job, plus the foundations the later phases build on: the rest of the field types and the
formula engine, Cedar authorization with field security and owner scope, PATs, realtime and rate
limits at the edge, kn-notify for invites, audit and history, search, the runtime UI (catalog v1,
views, routes, menus, record pages as views, themes, the setup UI as a micro-frontend) and **tenant config as code**: one file
format for a tenant's configuration, one plan/apply engine, bundles, and a git workflow (Guiding
rule 10). Phase 2 builds fewer features than the ROADMAP's first list named: where a general
mechanism already does a job, the special feature is not built (→ Cut or merged). Items the
usage re-decision moved to `later` stay out (→ Not in Phase 2).

**Gate:** every Phase 1 suite again, and every Phase 2 Kelta Next suite (`acceptance/authz/`,
`acceptance/config/`, `acceptance/metadata-contract/` with the round trip, `acceptance/ui-runtime/`, and the slices' cases in
`acceptance/api`, `acceptance/edge`, `acceptance/identity`, `acceptance/platform`, `acceptance/ui`; `include`, PATs and realtime are
Kelta Next cases there, spec ops/acceptance-in-kn-dev §4), green twice in a row on **both** topologies (all-in-one and split), from fresh
volumes, on one pinned `distribution.yaml`. Slice 39 runs it (→ The gate). **Passed on 2026-11-11**: kn-dev `gate.yml` run
[42879191033](https://github.com/kelta-io/kn-dev/actions/runs/42879191033) on the candidate
`implemented-platform-cohort-p2-b13` (spec 39 → 9. The gate result;
[`reports/p2-parity.md`](../../reports/p2-parity.md): 94 of 94 rows green on both topologies).

## Delivery status (2026-11-02)

Phase 2's gate **passed on 2026-11-11** (spec 39 → 9. The gate result); the coordinated Phase 2
release follows it (spec 39 R19). The notes below are the history up to the gate. Merged implementation, published releases, distribution pins and
acceptance evidence are separate milestones. A “Built” label in an individual spec does not
mean the Phase 2 gate has passed. The last completed gate is Phase 2's.

### Live milestone update — 2026-11-04

**Reviewed repairs and next cohort:** [Edge29](https://github.com/kelta-io/kn-edge/pull/29)
is merged (`68a1088`), with323 native tests passed and zero skips. Real HTTP regressions
cover target-only503 catch-up, unchanged second-tenant admission, current revocation,
obsolete tickets/disconnect and bounded failure. Main CI41771556275 and exact-source image
publisher41773462679 passed. [Dev266](https://github.com/kelta-io/kn-dev/pull/266) composes it
and passed47/47 native tests with zero skips, including the unchanged five-second two-process
regression. [Core96](https://github.com/kelta-io/kn-core/pull/96) seeds the operator setting and
is merged after785 native passes/one existing skip. These proofs do not replace deployed
integration. [Core95](https://github.com/kelta-io/kn-core/pull/95) is merged after786 native passes/one
existing skip, including the64-character tier-code boundary and generated-doc freshness.
[Core98](https://github.com/kelta-io/kn-core/pull/98) is merged after785 native passes/one
existing skip on its pre95 head: Notify template failures retain exact protocol error wording
and leave public/internal template state unchanged. Final Core main `4970ac4` includes95/96/98;
its main WASM workflow41778806998 passed. Main native CI41778807317 attempt2 passed786 tests/one existing skip after a verified runner network-headroom repair; the first attempt had nine pre-test Docker network-allocation failures.

[Dev269](https://github.com/kelta-io/kn-dev/pull/269) aligns the four existing Notify error
cases with the authoritative JSON:API constraint contract without changing frozen case IDs.
[Dev270](https://github.com/kelta-io/kn-dev/pull/270) is merged after48 native passes/zero
skips: the split authorization observers now receive Phase2 Notify bootstrap configuration.
The regression compares their complete effective environment to the baseline Edge environment,
except their intentionally distinct Core endpoints. Actual deployed fault cases remain unrun.
[Identity39](https://github.com/kelta-io/kn-identity/pull/39) and
[Notify23](https://github.com/kelta-io/kn-notify/pull/23) are merged with matching final Core source pins after369 native passes/one existing skip and49 passes/zero skips respectively. Their locked all-features
metadata each resolves one Core and one SDK source. The combined `kn` source update now uses
Core `4970ac4`, Identity `48f22d8`, Notify `a1370c1`, Edge `68a1088` and SDK `486678f`;
actual combined locked all-features metadata confirms one source per repository. Combined native
CI passed48/48 with zero skips on main attempt2. All six exact-source image publishers, matching Web Node and Core WASM publishers have succeeded. Strict candidate preparation [41790680415](https://github.com/kelta-io/kn-dev/actions/runs/41790680415) passed. The exact [repair candidate and proofs](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/reports/candidates-evidence/repair-4970/README.md) are tracked; no new deployed integration result is recorded.

**P2/17 implementation:** SDK41/42/43 are merged: sealed writer preparation, distinct
RO-RC observations and bounded shared NATS fixture-network allocation. SDK43 CI passed342
native tests/six existing skips. [Core97](https://github.com/kelta-io/kn-core/pull/97) merged
as `a5ce08b` after independent implementation review and all current-head CI passed:811 native
tests/one existing skip, WASM, wiring, image and quality gate. It adds current same-connection
security decisions, source provenance, guarded credential generations and last-usable-admin
protection, including invalid retained system-grant catalog cases. Earlier raw-SQL fixture
failures were repaired without weakening production guards.

[Identity38](https://github.com/kelta-io/kn-identity/pull/38) and
[Shell39](https://github.com/kelta-io/kn-shell/pull/39) are merged, and
[Identity52](https://github.com/kelta-io/kn-identity/pull/52) adds the native fault proofs.
Acceptance passed on local all-in-one and split stacks with a real Mailpit on 2026-11-06, with a
clean secret scan. That is not gate evidence; [the slice's §6](17-invites-admin-reset.md#6-test-map)
lists the fault rows still open.

**Config export20:** [Dev224](https://github.com/kelta-io/kn-dev/pull/224) merged as
`60f9dca` after independent security review, Craig's approval of both recommendations and all
current-head CI passed. Export requires current VIEW_SETUP + CUSTOMIZE_APPLICATION and
underlying record/field access; hidden required content refuses the whole export. Whole-tenant
export is the default; explicit roots/exclusions use bounded dependency closure. Same-snapshot
catalog/current-authority reads and safe atomic publication remain mandatory. SDK/Core early
transaction/guard prerequisites are starting; export runtime, CLI and all required native-OS
and deployed acceptance remain unimplemented/unproved.

**View runtime29:** Craig approved all three recommendations in
[Dev267](https://github.com/kelta-io/kn-dev/pull/267): explicit draft/publish with optional
existing permission, capability-owned adapter sequencing, and retained component majors with
explicit upgrades. Its40 draft cases and typed-state/control-source contracts are not runtime
implementation. Independent security review closed at exact head `7e86ef8`: separate bounded
reader/writer preparation, current same-transaction ceiling proof, complete writer lock ordering
and all-reason subscription clearing are specified. Runtime G01–G20 security/fault evidence is
still mandatory and pending. New version tags/releases remain
held until whole Phase2 completion. Integration41765559888 remains failed, not a milestone pass.


**Current source preparation:** [Dev273](https://github.com/kelta-io/kn-dev/pull/273) merged as
`e0cc8bc` after all applicable checks passed. Its first native run passed47/48: one NATS
fixture could not allocate a Docker network. The same-source retry after verified runner
network headroom passed48/48, zero skips (41780099576 attempt2). Final Core main4970's first
run passed777/786 with nine identical pre-test network-allocation failures/one existing skip;
its attempt2 passed786 tests/one existing skip (41778807317). Dev main attempt2 also passed48/48. Web41 and Shell40 are merged; Web passed486 unit/27 browser cases, Shell357 unit/17 tooling cases (its browser job was skipped). These are source qualifications, not deployed evidence.
Protocol82 view-watch contracts and Protocol83 generated71-component package examples are
merged after clean CI. SDK42 RO-RC observations and SDK43 bounded fixture-network allocation
are merged followups; neither changes the SDK486 repair cohort before integration.

#### Earlier candidate and implementation evidence

**Previous candidate attempt:** the exact-source `d2` candidate passed strict preparation
[41764023970](https://github.com/kelta-io/kn-dev/actions/runs/41764023970), but integration
[41765559888](https://github.com/kelta-io/kn-dev/actions/runs/41765559888) failed Run1 on both
topologies. No twice-fresh milestone or full Phase2 pass is established. Split retained scanned
diagnostics; all-in-one correctly withheld diagnostics when its secret scan could not finish.
Edge diagnostics show repeated unusable tenant-policy snapshots and Core policy-feed503s;
root cause and fixes are under review. A separate tier-code/edition-width mismatch is being
fixed in [Core95](https://github.com/kelta-io/kn-core/pull/95), without shortening acceptance
fixtures. These failures do not suspend unrelated slice work.

P2/17 approved spec [Dev220](https://github.com/kelta-io/kn-dev/pull/220) and shared contracts
[Protocol74](https://github.com/kelta-io/kn-protocol/pull/74) are merged. Protocol74 passed schema,
generated-type, JSON:API and40 contract tests. SDK transaction support
[SDK41](https://github.com/kelta-io/kn-sdk-rust/pull/41), Core security/trigger work and draft
[Identity38](https://github.com/kelta-io/kn-identity/pull/38) are in progress; runtime acceptance
is not proved. All new tags/releases remain held until whole Phase2 completion.


The initial implemented-platform candidate and its producer proofs are [tracked](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/reports/candidates-evidence/implemented-platform-cohort/README.md), from successful strict preparation [41728300433](https://github.com/kelta-io/kn-dev/actions/runs/41728300433). The frozen milestone selects 1,002 eligible Playwright cases on all-in-one or 1,003 on split, plus 64 probes per run, twice from fresh volumes per topology. This partial milestone is distinct from the unrun full Phase 2 gate.

- **Merged runtime fixes:** [Edge #28](https://github.com/kelta-io/kn-edge/pull/28) fixes startup policy invalidation behind the initial sign-in 403s without weakening fail-closed admission; [Notify #19](https://github.com/kelta-io/kn-notify/pull/19) loads initial relay settings before readiness. [Dev #228](https://github.com/kelta-io/kn-dev/pull/228) integrates Notify on both topologies. Its native integration suite passed 45/45 with zero skips, including immediate sign-in and real SMTP delivery.
- **Merged version preparation:** Core #91 prepares 0.27; Identity #36 and Notify #21 align its source; Web #37–#39 prepare 0.5 and its exact Core/WASM assets; Shell #35–#37 prepare 0.6 with one Web source. [Dev #245](https://github.com/kelta-io/kn-dev/pull/245) composes the Core 0.27 cohort and passed 45/45 native tests with zero skips. These are source preparations, not released tags or deployed milestone passes.
- **Merged execution repairs:** Dev #242 supports the runner's initial Python 3.8 path guard; #243 supplies host-only Node artifact authority; #244/#246 provide closed fixture diagnostics without exporting unscanned logs. [Dev #247](https://github.com/kelta-io/kn-dev/pull/247) updates claim-success checks for the approved tenant-only browser titles, requiring HTTP 200 and the success heading. Earlier attempts failed before suites ran. [41738195142](https://github.com/kelta-io/kn-dev/actions/runs/41738195142) passed platform first access and stack-origin setup, then failed on a new tenant claim-page 404 before suites. [Dev #248](https://github.com/kelta-io/kn-dev/pull/248) is merged after clean CI: only a new tenant claim-page 404 may wait within the existing settlement budget; redemption and 403s are never retried. Replacement [41739335242](https://github.com/kelta-io/kn-dev/actions/runs/41739335242) passed tenant first access, then failed with 403 during platform-settings fixtures before suites. That denial is under diagnosis; no deployed milestone pass is recorded.
- **Merged official gate protection:** [Dev #255](https://github.com/kelta-io/kn-dev/pull/255) requires execution seals after actual secret scanning and first cleanup, with independent Node aggregate and Python parity verification. Linux CI passed 221 gate-tooling tests, 213 distribution tests, the real host failure canaries, parity, typechecks and case counts. This closes the tooling ordering gap; it is not a deployed Phase 2 pass.
- **Earlier authorization diagnosis:** [41743278997](https://github.com/kelta-io/kn-dev/actions/runs/41743278997) failed before suites: Core internal tenant-policy feeds repeatedly returned 503, leaving Edge admission closed and the existing admin at 403. The native two-process regression in [Dev #253](https://github.com/kelta-io/kn-dev/pull/253) reproduces this failure (46/47 tests passed in [41748884385](https://github.com/kelta-io/kn-dev/actions/runs/41748884385)). [Core #92](https://github.com/kelta-io/kn-core/pull/92) adds a focused live-follower regression with an independent SQL compiler oracle. Core #92 is superseded by merged Core #94, which carries the live-follower regression and same-head complete-bundle revalidation fix. [Dev #253](https://github.com/kelta-io/kn-dev/pull/253) is now merged as `93a40eb` after all applicable checks passed:47/47 native tests passed with zero skips on exact merged Core `d2ebd74`, Identity `c3223729` and Notify `22582bd2`. The previously failing two-process tenant-convergence test passes without increasing its five-second deadline. This is native integration evidence, not a deployed milestone or full gate pass.
- **Historical metadata upgrade fix:** [Core #93](https://github.com/kelta-io/kn-core/pull/93) merged as `a832449` after all five CI checks passed: 778 native tests passed, one existing skip, including four rename/conflict regressions. It retains field identity/history/references when an API name changes over the same physical column and rejects ambiguous identities. This is separate from the authorization convergence defect. [Core #94](https://github.com/kelta-io/kn-core/pull/94) merged as `d2ebd74` after all five CI checks passed: 781 native tests passed, one existing skip, including the unchanged five-second live-follower regression and same-head/epoch/race guards. Identity #37 and Notify #22 also merged after all five checks passed (369 native tests/one existing skip and49 tests/zero skips respectively). Dev #253 integrates those merged sources with47/47 native tests passed. New exact-source/WASM provenance, Web/Shell consumption and deployed integration remain pending.
- **Staging preview:** the [exact-source rollout receipt](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/reports/candidates-evidence/staging-preview/README.md) records successful preparation/mirror, the operator-approved disposable-state rebuild and healthy rollout. Fresh browser-origin setup remains an operator step. The preview is not an integrated milestone pass, does not include Core #93/#94, and does not replace either topology's fresh-volume gate.
- **Other slice progress:** [Dev #254](https://github.com/kelta-io/kn-dev/pull/254) records approved generated-editor contracts, nine draft browser and ten draft API cases. Independent technical/security SPEC review closed at `263bef0`; Craig approved VIEW_SETUP + current READ for setup history on2026-11-04. Current field/exposure restrictions still apply. Live keyset pagination has no commit-watermark guarantee. Typechecks/discovery do not establish runtime acceptance; implementation and S01–S12/deployed proofs remain pending, with frozen milestone identities unchanged. [Dev #257](https://github.com/kelta-io/kn-dev/pull/257) drafts field protection21; [Dev #259](https://github.com/kelta-io/kn-dev/pull/259) drafts field security24 with five API contracts. Both remain unapproved and unimplemented. Slice24 now records independent review blockers, including field-grant revision coverage required before same-head field-policy reuse. [Dev #224](https://github.com/kelta-io/kn-dev/pull/224) is approved and merged after independent export20 security review; safe publication, snapshot/catalog coherence, bounds and annotation protocol now remain implementation and validation requirements.
- **Milestone passed (2026-11-06):** [milestone 42159466584](https://github.com/kelta-io/kn-dev/actions/runs/42159466584) passed the [p2-b8 cohort](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/reports/candidates-evidence/p2-b8/README.md) twice from fresh volumes on both topologies, every run sealed with no failed case. It is not the full Phase 2 gate.
- **Milestone passed (2026-11-06, p2-b9):** [milestone 42197310096](https://github.com/kelta-io/kn-dev/actions/runs/42197310096) passed the [p2-b9 cohort](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/reports/candidates-evidence/p2-b9/README.md), which adds the edge invalidation fixes, twice from fresh volumes on both topologies, every run sealed with no failed case. This is not the full Phase 2 gate.
- **Still required:** tag-aligned release graph integration. No new milestone version tags or releases have been created. The [staged release order](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/reports/candidates-evidence/implemented-platform-cohort/README.md#initial-implemented-platform-integration-cohort) is SDK/contracts, Core/Edge/Web, Identity/Notify/Shell, then Dev/distribution; each changed graph needs new passing evidence. All new version tags and releases remain held until the whole Phase2 gate passes. Unimplemented 11 and 17–37 and the complete official deployed gate remain required for whole Phase 2 completion.
- **Phase 2 gate passed (2026-11-11):** [gate 42879191033](https://github.com/kelta-io/kn-dev/actions/runs/42879191033) passed `acceptance/gate/p2.yaml` on the [p2-b13 candidate](https://github.com/kelta-io/kn-dev/blob/d770b32346a51dae3cc4c0708872d28037bf27df/candidates/implemented-platform-cohort-p2-b13.yaml) twice from fresh volumes on both topologies (all-in-one 1662 of 1662, split 1663 of 1663, each run sealed), with the suites at kn-dev `d50134c`. [`reports/p2-parity.md`](../../reports/p2-parity.md) has all 94 rows green on both topologies. This supersedes the bullet above: the coordinated release (spec 39 R19) is next, and a released distribution with other digests needs its own validation.


| Slices | Merged implementation | Remaining before completion |
|---|---|---|
| 01 PATs, 02 realtime, 05 field types, 08 config schemas | Implementations merged; see each spec for releases and local acceptance results. | Complete missing-token/admin cases and validate the final pinned distribution on both topologies. Realtime reliability follow-up [kn-core #60](https://github.com/kelta-io/kn-core/pull/60) merged after green CI. |
| 03 query breadth | [kn-core #59](https://github.com/kelta-io/kn-core/pull/59) merged. | Release integration, distribution pin and acceptance on that pin. |
| 04 profiles and permissions | Profile/catalog APIs and editor merged, including [kn-core #51](https://github.com/kelta-io/kn-core/pull/51). | Slice 14 enforces object grants; slice 24 enforces field grants. Ship 04 and 14 in the same distribution update. |
| 06 quotas and tiers | [kn-core #61](https://github.com/kelta-io/kn-core/pull/61) merged: quota settings/counters, seats, tier administration, cross-tenant settings and seeded-value provenance. Request concurrency and its R12/C12 router tests merged in [kn-core #62](https://github.com/kelta-io/kn-core/pull/62), using Rust SDK `v0.15.2`. | Integrate compatible source-commit service/kn pins, update the candidate distribution and run complete slice acceptance on both topologies. The Phase 2 gate remains open. |
| 07 notify | Approved contracts, durable queue/SMTP/template APIs and service lifecycle are merged through [Notify #16](https://github.com/kelta-io/kn-notify/pull/16). Core templates #81, [Identity #33](https://github.com/kelta-io/kn-identity/pull/33) and [Edge #25](https://github.com/kelta-io/kn-edge/pull/25) are merged. Exact-source candidate publications succeeded for all four services; artifact/lock checks passed. | Dev topology integration #228 and initial-settings readiness fix Notify #19 are merged. Dev probe 41683587036 passed source and immutable image verification after package Actions read access was granted. Craig authorized the separate read-only Notify deploy key; key 168622140 and Dev KN_NOTIFY_DEPLOY_KEY are configured. The initial coherent candidate is tracked; actual deployed Mailpit acceptance on both topologies remains required. |
| 09 component catalog | SDK descriptors [#12](https://github.com/kelta-io/kn-sdk-web/pull/12), shell catalog/detail [#20](https://github.com/kelta-io/kn-shell/pull/20)/[#21](https://github.com/kelta-io/kn-shell/pull/21), contracts and [kn-dev #174](https://github.com/kelta-io/kn-dev/pull/174) skew check merged. Protocol catalog snapshot and generated component config schemas merged in [kn-protocol #49](https://github.com/kelta-io/kn-protocol/pull/49)/[#50](https://github.com/kelta-io/kn-protocol/pull/50). | Backend catalog and route validation merged in [kn-core #63](https://github.com/kelta-io/kn-core/pull/63). Catalog alignment merged in [kn-core #64](https://github.com/kelta-io/kn-core/pull/64) and protocol #51/#53. Integrate source-commit candidates and complete end-to-end acceptance. |
| 09a setup MFE | Shell/edge loading and [kn-core #49](https://github.com/kelta-io/kn-core/pull/49) manifest route merged; the distribution includes the setup MFE stack. | Full Phase 2 gate; the old manifest-route blocker is resolved. |
| 10 typed SDK | Contracts [kn-protocol #43](https://github.com/kelta-io/kn-protocol/pull/43) and definitions API [kn-core #58](https://github.com/kelta-io/kn-core/pull/58) merged. SDK [#15](https://github.com/kelta-io/kn-sdk-web/pull/15)/[#16](https://github.com/kelta-io/kn-sdk-web/pull/16)/[#17](https://github.com/kelta-io/kn-sdk-web/pull/17)/[#18](https://github.com/kelta-io/kn-sdk-web/pull/18)/[#19](https://github.com/kelta-io/kn-sdk-web/pull/19)/[#20](https://github.com/kelta-io/kn-sdk-web/pull/20)/[#21](https://github.com/kelta-io/kn-sdk-web/pull/21)/[#22](https://github.com/kelta-io/kn-sdk-web/pull/22) merged: generator/core types, typed queries/records, document helpers, HTTP/PAT rules, schema sources/CLI and base-URL parsing. [SDK #23](https://github.com/kelta-io/kn-sdk-web/pull/23) and [shell #23](https://github.com/kelta-io/kn-shell/pull/23) split the pure/React entries, make React peers optional and migrate blocks/shell/setup with shared React facades. | Typed records() React hooks merged in [SDK #24](https://github.com/kelta-io/kn-sdk-web/pull/24); generated protocol record contracts and consumers merged in protocol #54, SDK #25 and shell #24/#25. [SDK #26](https://github.com/kelta-io/kn-sdk-web/pull/26) adds a clean private Node candidate with installed-package checks. Candidate integration and live Node/browser acceptance remain. |
| 11 security audit log | Contracts [kn-protocol #35](https://github.com/kelta-io/kn-protocol/pull/35) merged. | Spec and draft acceptance merged and approved in [Dev #221](https://github.com/kelta-io/kn-dev/pull/221), including durable delivery, capacity and availability decisions. Built: kn-protocol, kn-sdk-rust, kn-core, kn-identity, kn-edge, kn-sdk-web and kn-shell (see the spec's status). |
| 12 user-table tenant key | [kn-sdk-rust #24](https://github.com/kelta-io/kn-sdk-rust/pull/24)/[#26](https://github.com/kelta-io/kn-sdk-rust/pull/26), [kn-core #47](https://github.com/kelta-io/kn-core/pull/47) merged; later kn source pins include them. | Distribution still pins older core; run the p2/12 acceptance case on the integrated stack. |
| 13 edge/identity knobs | [Rust SDK #31](https://github.com/kelta-io/kn-sdk-rust/pull/31), [edge #17](https://github.com/kelta-io/kn-edge/pull/17), [Core #65](https://github.com/kelta-io/kn-core/pull/65), [identity #28](https://github.com/kelta-io/kn-identity/pull/28) and [kn-dev #183](https://github.com/kelta-io/kn-dev/pull/183) merged green; contracts #52/#55/#59 merged. Tenant-scoped identity titles use only the tenant display name. See [slice evidence](13-edge-identity-knobs.md#9-merged-implementation-and-validation). | Align final sources to successful main-push merge commits and run runtime slice acceptance on both topologies/full Phase 2gate. Current source pins are development integration; no tags/releases. |
| 14 authorization | [Spec #180](https://github.com/kelta-io/kn-dev/pull/180) approved and merged; strict Cedar contracts and SDK invalidation foundations merged. Combined Core runtime/realtime enforcement [#76](https://github.com/kelta-io/kn-core/pull/76) and enabling Edge [#21](https://github.com/kelta-io/kn-edge/pull/21) merged after green PR CI. | [Core #79](https://github.com/kelta-io/kn-core/pull/79) stronger fault tests are merged after green CI; paired live fixture [Dev #211](https://github.com/kelta-io/kn-dev/pull/211) is merged after green CI. Final candidate alignment and public/fault acceptance on both topologies remain unrun. |
| 15 picklists | Approved spec #181; protocol #60/#62, [SDK-Web #27/#28](https://github.com/kelta-io/kn-sdk-web/pull/28), shell #27/[#28](https://github.com/kelta-io/kn-shell/pull/28), [Rust SDK #36](https://github.com/kelta-io/kn-sdk-rust/pull/36) and [Core #69](https://github.com/kelta-io/kn-core/pull/69) merged. Includes native text-array storage, backend validation/operators and shared controls/editors. Core final PR CI: 660 tests passed, one existing skip; image/wiring passed. | Align exact source commits across split/all-in-one consumers; run all nine deployed slice cases and cumulative gate on both topologies. Merged code is not deployed acceptance. |
| 16 formulas | Approved spec #182; Core runtime/native/WASM and check integration #82–#87, protocol contracts #71–#73, Web shared editor/computed display #32–#35 and Shell field setup #30–#33 are merged. Core #89 aligns the 69-component snapshot. Core #91 prepares 0.27; Web #37–#39 prepare 0.5 with exact Core/WASM source alignment; Shell #35–#37 prepare 0.6 with all four Web pins aligned. | The initial tracked candidate binds Core `aa3c347` to Web `a1b9d29`; the separately prepared 0.27 cohort binds Core `7540406` to Web `12642b2` and Shell `2965938`. Core 0.27 main native CI passed 774 tests with one existing skip; its exact main WASM artifact passed all 365 vectors. Web main unit/browser CI passed. Deployed API/UI acceptance and the final tag-aligned release graph remain unqualified; native/source proofs do not certify those jobs. |
| 17–37 | Planned; implementation is not established by the merges above. Invitations/reset [spec/tests #220](https://github.com/kelta-io/kn-dev/pull/220) are built (see **P2/17 implementation**). Rate-limit spec/alternatives [#213](https://github.com/kelta-io/kn-dev/pull/213) is merged as a draft; Craig selected synchronous shared admission on 2026-11-03; its security review and remaining product decisions are still pending. Craig also approved temporary denial with preserved debt when clock continuity is unknown, pending a provably safe recovery. Generated-editor [spec19 #254](https://github.com/kelta-io/kn-dev/pull/254) is approved after independent SPEC review, with runtime pending; config-tree/export spec and tests [#224](https://github.com/kelta-io/kn-dev/pull/224) are approved and merged after independent security review; runtime prerequisites are starting. | Required spec/security review and decisions precede implementation. Remaining scope includes invitations, rate limits, generated editors, config export/plan/apply/bundles/git, encryption, FLS/owner scope, navigation/themes, saved views/runtime/record pages/builder, history and search. View-runtime29 choices are approved in merged #267, with independent design security review closed at `7e86ef8` and runtime validation pending. Unwritten specs and unresolved reviews in21–37 precede implementation; drafts do not establish completed slices. |
| 38 | Deferred to Phase 8. | Outside Phase 2. |
| 39 gate | Approved spec #184; source graph, evidence binding, phase runner, cumulative parity, strict source/OCI/Node provenance, trusted publishers/artifact reader and candidate-mode schema/construction/check are merged through #210. Private Node candidate and Edge/Shell image publishers passed; independent gate-credential registry probes passed for Edge (41599064020) and Shell (41605235439). | Phase-aware workflow #212, optional Notify-key transport #214, bounded CI budget #215, exact formula evidence #217 and compressed-output secret scanning [#219](https://github.com/kelta-io/kn-dev/pull/219) are merged. Phase-aware compose discovery/runner #216 and Notify metadata export #14/#16 are merged; Notify candidate publication passed; Dev registry probe 41683587036 now verifies Notify image access successfully. The initial coherent candidate #241 and frozen partial milestone list/fixtures #237 are merged. Both twice-fresh milestone topology pairs passed on p2-b8 (milestone 42159466584); The full Phase 2 gate passed on 2026-11-11 ([gate 42879191033](https://github.com/kelta-io/kn-dev/actions/runs/42879191033), p2-b13, both topologies twice; `reports/p2-parity.md`). The coordinated Phase 2 release follows it (spec 39 R19). |
| 40 JSON:API conformance | Implementation/releases merged; see the slice spec. | Update distribution pins and validate the complete integrated stack. |

Realtime follow-up validation: [CI run 41517932601](https://github.com/kelta-io/kn-core/actions/runs/41517932601)
passed all five checks on PR #60 head `269f720`; 605 nextest tests passed (one existing test
skipped), doc tests passed, formatting/clippy/dependency checks and image build passed. Merged
as `0a507f1` on 2026-11-02. The original CI failure was a NATS fixture connection timeout before
the test assertion; the branch was updated with current main and validated again. This CI run
is not the integrated Phase 2 gate.

The enterprise UI foundation is also merged: [kn-sdk-web #14](https://github.com/kelta-io/kn-sdk-web/pull/14),
[kn-shell #22](https://github.com/kelta-io/kn-shell/pull/22) and
[kn-dev #175](https://github.com/kelta-io/kn-dev/pull/175). It supplies dense shared controls,
tables and shell styling; it does not complete the tenant theme editor or saved-view features.
Validation for that change: 675 unit tests, 18 browser checks, 17 shell bundle/catalog tests,
and lint, type and build checks. Package releases and distribution rollout remain.

Slice 06 follow-up: [kn-sdk-rust #27](https://github.com/kelta-io/kn-sdk-rust/pull/27) supplies the
router middleware prerequisite; [#28](https://github.com/kelta-io/kn-sdk-rust/pull/28) released it
as `v0.15.1`. [#29](https://github.com/kelta-io/kn-sdk-rust/pull/29) fixes a connection-state
lost wakeup and releases [`v0.15.2`](https://github.com/kelta-io/kn-sdk-rust/tree/v0.15.2). Core's limiter and eight router
checks are merged in [kn-core #62](https://github.com/kelta-io/kn-core/pull/62), after all five
[CI checks](https://github.com/kelta-io/kn-core/actions/runs/41525075182) passed (613 tests passed,
one existing skip; doc tests, clippy, dependency checks, wiring and image build passed). Next delivery work
is compatible source-commit service/kn integration, followed by candidate distribution and acceptance. All new tags/releases remain held until whole Phase2 completion; no release follows from native CI alone.
Do not update the distribution with profiles slice 04 without enforcement slice 14.

Slice 10 increment validation: [kn-sdk-web #15–#22](https://github.com/kelta-io/kn-sdk-web/pull/22)
are merged after green CI. The latest run passed 426 unit tests and 18 browser checks, plus
lint, TypeScript, production builds and descriptor-free runtime chunk checks. Direct Node 24
CLI smoke checks verified exit codes 0/1/2 and that `--check` does not write stale/missing output.
This covers generated record types, queries, record operations, document helpers, HTTP/PAT
rules, schema sources/CLI and base-URL parsing. The entry split and consumer migration are
covered by the following increment. Typed React bindings, old protocol record-alias retirement
and integrated Node/browser acceptance still remain. This is not Phase 2 gate evidence.

React entry increment: [SDK #23](https://github.com/kelta-io/kn-sdk-web/pull/23) and
[shell #23](https://github.com/kelta-io/kn-shell/pull/23) merged after green required CI.
SDK validation passed 427 unit tests and 18 browser checks; shell passed 335 unit tests,
17 bundle/catalog script checks, startup checks, types/lint and image/build checks.
A real Node loader test rejects React/TanStack/Node built-ins while exercising the core client.
The shell pins all three SDK packages to `a5a4b8976f19d5419fd1334462f887b9fb212ab8` and
shares `@kn/sdk/react` with setup bundles. This completes the entry split and import migration;
typed React bindings on records(), old protocol alias retirement, catalog snapshot convergence
and integrated acceptance remain. No tag/release was created.

Backend catalog increment: [kn-core #63](https://github.com/kelta-io/kn-core/pull/63)
merged as `28afb50` after [CI run 41555822850](https://github.com/kelta-io/kn-core/actions/runs/41555822850)
passed every required check: 623 tests passed, one existing skip, doc tests, formatting/Clippy,
dependency checks, image build, wiring and quality gate. It adds the tenant-isolated read-only
components collection, 68 descriptors, setup routes, descriptor/route/action placement validation
and dependency graph edges. Storage/RLS probes passed locally. The latest shell's table a11y
catalog change still needs protocol/core snapshot alignment; candidate integration and full slice
acceptance remain. This is not the Phase 2 gate.

Component catalog CI prerequisite: [kn-sdk-rust #30](https://github.com/kelta-io/kn-sdk-rust/pull/30)
merged after [CI run 41553116085](https://github.com/kelta-io/kn-sdk-rust/actions/runs/41553116085)
passed (292 tests, six existing skips, doc tests, Clippy, dependency/semver and wiring checks).
The test fixture now verifies the actual NATS client endpoint and matching monitor/server identity;
its fixed host ports use the dynamic/private range. Core #63 consumes exact source commit
`ea8df95e53911c9df421819fa8b3f9c095803608`; no tag or release was created.

### Release and validation order

**Phase 2 release hold (2026-11-02, ended 2026-11-06 by Craig):** tags and releases are allowed
again. Unreleased changes may still be integrated by exact source commits/candidate builds; the
order below is the final coordinated rollout.

1. Finish missing implementation, merging changed contracts in kn-protocol before their consumers.
2. Build candidate SDKs/services from exact source commits. Integrate kn and embedded shell
   assets, then validate matching candidate images/distribution pins on both topologies.
   Preserve the shared SDK before consumer dependency order; ship slices 04 and 14 together.
3. Run slice acceptance and slice 39's full gate against the same candidate distribution and
   kn-dev commit. Commit gate/parity reports; only passing evidence closes Phase 2.
4. After whole Phase2 completion and its full cumulative gate, coordinate contract/SDK tags
   first, then consuming services and shell, then all-in-one and split images and distribution
   tags/digests. Revalidate release pins and restore the ordinary security merge rules.
   Individual blockers do not suspend unrelated implementation, review or candidate validation;
   they do not lift the current hold on every new version tag and release.

At this audit, `distribution.yaml` is still named `phase-1`, with core `v0.24.0`, identity
`v0.5.2`, edge `v0.2.0`, shell `v0.4.0` and web SDK `v0.3.0`. Newer merged source and releases
are not evidence that this pinned distribution includes them.

| # | Slice | Repo | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | PATs (security): core's PAT store (`klt_` + 40, SHA-256 hashed, at most 10 live per user), self-service and admin mint, list and revoke, the internal validate and last-used routes, `pat.<sha256>` revocation markers through the outbox; the edge's PAT path as spec p1/10 specifies it, with its `edge.pat.*` settings; the API-tokens page | kn-core, kn-edge, kn-protocol, kn-shell | `core.identity-data.pats`, `edge.pat-auth` | 09a (the admin action) | [spec](01-pats.md) |
| 02 | Realtime (security): the edge's `/{slug}/ws/realtime` socket (the first `ws` route), subscriptions authorized by the caller's read permission, record-change events as invalidations (never data), checked per event against the subscriber's read access; route changes reach slice 33 as `ui-routes` record events (no separate config channel); the shell's realtime provider | kn-edge, kn-core, kn-protocol, kn-shell | `edge.realtime` | — | [✅ Built](02-realtime.md) |
| 03 | Query breadth (security: the access stage for included resources): `include` on list and get (multi-level, by field name and has-many), aggregate and latest-value queries; child records through a list filter on the reference field instead of sub-resource routes (Cut or merged); the router goldens Phase 1 left | kn-core, kn-protocol, kn-dev | `core.query.includes`, `core.query.sub-resources`, `core.query.aggregate` | — | [🟡 Built](03-query-breadth.md) |
| 04 | Profiles and the permissions catalog (security): the `permissions` catalog (core entries; modules add theirs in Phase 4), profiles with object, field and system grants as editable data (lifts Phase 1's `readOnly`), the profile editor, `/api/me/permissions` filled, the wizard's authorization step. The grants are enforced from slice 14: 04 and 14 reach `distribution.yaml` in the same pin | kn-core, kn-protocol, kn-shell | `core.authz.profiles`, `core.authz.permission-catalog` | 09a (UI part) | [spec](04-profiles-permissions.md) |
| 05 | Extended field types: the `field-types` catalog's remaining plain entries (currency, percent, phone, email, URL, rich text, geolocation, external id, array, vector, …) with companion columns, validation, formatter, masking default and search behavior; tenant-defined field types over a storage type; composite unique constraints as an attribute of the collection; field controls and renderers in `@kn/blocks`; the `ui.map.*` client settings. Picklist, formula, rollup and auto-number entries join the catalog with slices 15, 16 and 27 | kn-core, kn-protocol, kn-sdk-web | `core.metadata.extended-field-types`, `core.metadata.unique-constraints` | — | [✅ Built](05-extended-field-types.md) |
| 06 | Quotas and tiers as settings: each quota key is a setting definition `quota.<key>` with a usage counter, tier values are tier-scope setting values (Phase 1 precedence), enforcement where a quota is consumed (users, collections, fields per collection, API calls per day for slice 18), the tier admin API, a platform admin setting another tenant's protected values (spec p1/04 Q23), `tenancy.request-concurrency` | kn-core, kn-protocol | `core.tenancy.governor-limits` | — | [`06-quotas-tiers.md`](06-quotas-tiers.md) |
| 07 | kn-notify minimal: the new `kn-notify` repo, wired like a system module until protocol v2 (Phase 4); SMTP send from `notify.smtp.*` settings, `message-templates` with locale variants and tenant overrides, the `notify.send` internal port, the send and the email log as `email-messages` (`/api/notify/email-messages`); in `kn` and the split stack; Mailpit in every stack and on staging | kn-notify (new), kn-core, kn-protocol, kn-dev | `notify.email-send`, `notify.internal-email`, `notify.email-templates` | — | [spec](07-notify-minimal.md) |
| 08 | Config type schemas and the dependency graph: one JSON Schema per config type, generated from its collection definition and published in kn-protocol (the validator, editor, file-format, MCP and SDK descriptor in one); references by natural key as a graph, so a delete or rename of a referenced row is refused with its dependants listed; the graph read API; the `acceptance/metadata-contract/` suite iterating every system collection | kn-core, kn-protocol, kn-dev | `core.metadata.dependency-graph` | — | [✅ Built](08-config-schemas-graph.md) |
| 09 | Catalog v1: a descriptor for every `@kn/ui` and `@kn/blocks` component (props JSON Schema, slots, events, bindings, test-id rules), the `components` catalog fed by the shell's descriptors, route targets checked against it, the component catalog page, generated docs; a check that every exported component has a descriptor. No catalog member in `GET /api/ui/manifest` in Phase 2 (spec D1) | kn-sdk-web, kn-core, kn-protocol, kn-shell, kn-dev | — | 08 (Used by), 09a (UI part) | [✅ Built](09-component-catalog.md) |
| 09a | Setup MFE (security: kn-shell `src/boot/**`, `index.html`, `nginx.conf`, its manifests; kn-edge's response headers): first-party micro-frontend loading and the setup UI out of the shell (Craig, Q6): the setup pages, the setup chrome and the setup record action as the `setup` bundle in kn-shell's pnpm workspace (`@kn/shell-api`, `@kn/mfe-vite`), shared singletons through a static import map whose hash the edge adds to `script-src` (`{scriptHashes}`), the bundle loader (manifest pinned by hash, files by SRI, one reload then a notice), `GET /api/ui/manifest` with only the routes the caller may open, build checks and a JavaScript budget for the end-user walk | kn-shell, kn-core, kn-protocol, kn-edge, kn-dev | — | — | [`09a-setup-mfe.md`](09a-setup-mfe.md) |
| 10 | `@kn/sdk` (security: `packages/sdk/src/http/**`): the TypeScript client generated from kn-protocol, typed JSON:API records with the whole query grammar and the error envelope, and types for a tenant's collections generated from their config schemas (slice 08) | kn-sdk-web, kn-protocol, kn-core, kn-shell, kn-dev | `sdk.client` | 08, 40 | [spec](10-sdk.md) |
| 11 | Security audit log (security: kn-identity and kn-edge write events): the `event-types` catalog with the audit types as its first entries (replacing `SecurityAuditLogger` enums and log literals; Phase 3 adds the other topics), audit rows written through the outbox by core, identity and the edge, login history as the log's sign-in events, their read APIs; the first work consumer (the audit writer) | kn-core, kn-identity, kn-edge, kn-sdk-rust, kn-protocol, kn-sdk-web | `core.audit.security-audit-log`, `core.audit.login-history` | — | [spec](11-security-audit-log.md) |
| 12 | User tables without the tenant FK (spec p1/07 §9 item 18): drop `fk_<t>_tenant` from user tables, which the tenant's data schema already isolates, in the storage contract and in reconcile for existing tables, so a collection's `DROP TABLE` no longer waits on every tenant's writes | kn-sdk-rust, kn-core | — | — | [✅ Built](12-user-table-tenant-key.md) |
| 13 | Edge and identity knobs (security): every remaining kn-edge and kn-identity knob that rule 1's test flags becomes a setting (spec p1/04 Appendix A, `identity.authorize.max-request-bytes`, `platform.public-base-url`); the declared-variable follow-ups (kn-edge publishes its own `ServiceVars`, `kn` drops `EDGE_VARS`, the split binary drops `split_vars`, kn-identity-admin takes the caller's declarations so `kn bootstrap` runs in the `kn` container); the edge and `migrate` read `public-api/api-prefixes.yaml`; kn-identity's own `413` envelope; kn-identity's tokio hold dropped | kn-edge, kn-identity, kn-sdk-rust, kn-core, kn-dev | — | — | [spec](13-edge-identity-knobs.md) |
| 14 | Cedar policy compiler and record authz (security): one Cedar policy set per tenant compiled from profiles, grants and system-collection permissions against a schema generated from metadata, recompiled in a `ConfigChanged` handler; in-process record checks; partial evaluation to SQL row predicates on every read path built so far (list, get, include, aggregate); the edge's tenant-compiled sets (spec p1/10's seam); `acceptance/authz/` (profile denies). The schema reserves `Group` and a share relation for the `later` rows | kn-core, kn-edge, kn-protocol, kn-dev | `core.authz.policy-sync`, `core.authz.record-authz` | 03, 04 | [✅ Built](14-cedar-record-authz.md) |
| 15 | Picklists: field-scoped values in the field's own definition, global picklists as one config type, dependencies, the picklist and multi-picklist types (a `many` string) and their filter operators | kn-core, kn-protocol, kn-sdk-web | `core.metadata.picklists` | 05 | [🟡 Spec reviewed](15-picklists.md) |
| 16 | Formula engine and formula fields: `core-formula` (language, type checking, evaluator) built to WASM as `@kn/formula` (spike d's vectors), the formula field type (computed, no storage; filter and sort on it refused until the Phase 8 pgrx extension), a check API for editors | kn-core, kn-sdk-web, kn-protocol | `core.formula.formula-fields` | 05 | [✅ Built](16-formulas.md) |
| 17 | Invites and admin reset (security): an admin invites a user or resets a password; kn-identity issues the claim link (spec p1/09a) and kn-notify mails it; a reset ends the user's sessions (`admin-reset`, spec p1/09b); the first admin's invite at tenant creation; the password-changed and account-locked mails | kn-core, kn-identity, kn-notify, kn-shell | `core.identity-data.invites-resets` | 07 | [built, rows open](17-invites-admin-reset.md) |
| 18 | Rate limits (security): every budget a setting with a seeded default and an override, unlimited by default (Craig, 2026-11-06), no named tiers; synchronous shared admission through Core on finite paths only (selected 2026-11-03; draft technical contract); tenant and member budgets, IP path budgets, a PAT lookup budget, exempt CIDRs, the daily API quota (`quota.api-calls-per-day`, slice 06, with this key's seed changed to unlimited in a kn-core PR), kn-identity's per-IP sign-in limit (`identity.rate-limit.login-page-per-minute`), the guest budget slice 25 waits for (closed until set) | kn-edge, kn-core, kn-protocol | `edge.rate-limiting` | 06 | [built except the fleet and capacity rows](18-rate-limits.md) |
| 19 | Generated admin editors: the generic config editor (list and form from slice 08's schemas through `JsonSchemaForm`, provenance, history with diff and one-click revert), the setup audit trail as the metadata history across collections, the generic settings editor (the quota group shows usage; it replaces `/map-settings` and the governor page), a data dictionary page over the dependency graph, a seeded setup route and category per config type (a second setup group), the platform admin's tenants page; each screen is a block on a seeded view (spec p2/41) | kn-sdk-web, kn-shell, kn-core | `core.audit.setup-audit-trail` | 08, 09, 09a; 29 for its screens, not its server half | not yet |
| 20 | Config tree and export: the canonical file format of a tenant's configuration (Phase 1's package format generalized: one JSON file per config item under `<type>/`, natural keys only, canonical serialization, long text as sidecar files, vault credentials by name only, environment-specific settings in an overlay), the export API and `kn config export`, deterministic output | kn-core, kn-protocol, kn-dev | — | 08 | Q1–Q2 approved; independent SPEC security review closed; built in [kn-protocol #94](https://github.com/kelta-io/kn-protocol/pull/94)/[#95](https://github.com/kelta-io/kn-protocol/pull/95), [kn-core #114](https://github.com/kelta-io/kn-core/pull/114) and kn-dev's `kn config export`; Windows publication stays `unsupported`; [spec](20-config-tree-export.md) lists what ran; gate pending |
| 21 | Field protection (security): encryption as a field attribute over the field's own type (AES-256-GCM, today's ciphertexts readable, spike g), server-only fields as `Secret<T>` on every read path, event and history, data classification on fields (`pii`, `sensitive`, `secret`) with its first uses (`secret` is always server-only, `secret` and `sensitive` excluded from search in slice 32) | kn-core, kn-protocol, kn-sdk-rust | `core.authz.field-encryption`, `core.authz.server-only-fields` | 05 | [built, `kn` pin open](21-field-protection.md) |
| 22 | Menus by route id: `ui-menus` with its item tree by route name (replacing the `navTabs.ts` path grammar), nested menus, regions that drive the app nav, setup sidebar and user menu, personal rows, a user's favorites as a personal menu, the end-user nav and the setup hub's menus and menu groups (spec p1/11 §4), the command palette over route rows | kn-core, kn-protocol, kn-shell, kn-sdk-web | `core.ui-meta.menus` | 09, 09a, 23, 41 | [✅ Built](22-menus.md) |
| 23 | Themes and user settings: `ui-themes` per tenant (tokens, logo, density, dark mode: the tenant branding spec p1/11 Q3 deferred), the theme editor, and the first profile and user setting values (spec p1/04 Q26, Q29): a user's theme choice and UI preferences | kn-core, kn-protocol, kn-shell, kn-sdk-web, kn-sdk-rust | — | 09, 09a, 41 | [draft](23-themes-user-settings.md) |
| 24 | Field-level security (security): hidden and read-only fields as Cedar field checks on every read and write path built so far (records, include, aggregate, events, history), system-maintained fields (API read-only, written by the platform and later by flows); the visibility type leaves room for a masked value (Q1); `acceptance/authz/` FLS cases | kn-core, kn-dev | `core.authz.field-level-security`, `core.authz.system-maintained-fields` | 14 | [decisions recorded 2026-11-06, awaiting approval](24-field-level-security.md) |
| 25 | [Owner scope, caller context, guest access](25-owner-scope-caller-guest.md) (security): owner scope as a policy template compiled to row predicates, the caller types `INTERNAL`, `PORTAL` and `SERVICE` from the principal the assertion names (a PAT carries its owner's type), the built-in `Guest` profile for anonymous callers, admitted by the edge only where it grants; `acceptance/authz/` portal-versus-internal and guest cases | kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev | `core.authz.owner-scope`, `core.authz.caller-context`, `core.authz.guest-access` | 01, 14 | [✅ Built](25-owner-scope-caller-guest.md) |
| 26 | Validation rules: formula-based rules per collection, `422 VALIDATION_RULE_FAILED` with the rule's message, evaluated in the write pipeline and in the browser through `@kn/formula` | kn-core, kn-protocol, kn-sdk-web | `core.metadata.validation-rules` | 16 | [🟡 Built](26-validation-rules.md) |
| 27 | Rollup summary and auto-number: rollup fields over master-detail children (count, sum, average, min, max), kept current in the child write's transaction; auto-number fields with a per-tenant counter and format | kn-core, kn-protocol, kn-sdk-web, kn-sdk-rust | `core.formula.rollup-summary`, `core.formula.auto-number` | 05, 16 | [🟡 Built](27-rollup-auto-number.md) |
| 28 | List views: list views with an owner (none = shared, a user = that user's saved view), list modes (kanban, calendar, gallery, grouping, column chooser), UI preferences as user settings (slice 23) | kn-core, kn-protocol, kn-sdk-web, kn-shell | `core.ui-meta.list-views`, `core.ui-meta.saved-views-favorites`, `shell.list-view-modes` | 09, 15, 22, 23, 41 | [draft](28-list-views.md) |
| 29 | [View runtime](29-view-runtime.md) (security: the per-view check in core and the shell's boot): `ui-views` (versioned JSON:API render contract) with its validator, the shell's view runtime (data sources, actions, formula expressions and visibility, an error boundary per component, a visible placeholder for an unknown type), route targets of kind `view`, custom pages in the app, a denied view answers `404`; `ui-runtime/` cases | kn-core, kn-sdk-web, kn-shell, kn-protocol, kn-dev | `core.ui-meta.page-render`, `core.ui-meta.custom-pages-app` | 09, 10, 16 | Q1–Q3 approved 2026-11-03; independent SPEC security review closed; implemented; acceptance passes on a local all-in-one stack (spec §8), gate pending; not Built |
| 30 | [Record history](30-record-history.md) (security: history is read through the record's authorization): the `_history` and `_diff` routes for user collections (no `/api/record-versions`: spec C1), the record page's history tab and the activity timeline, whose sources are data (record versions and emails now; approvals and flow runs join in Phase 3). The retention sweep waits for Phase 3's job types | kn-core, kn-protocol, kn-sdk-web, kn-shell | `core.audit.record-versions`, `shell.activity-timeline` | 07, 14, 21, 24 | built; local acceptance passed, guest case waits for p2/18 |
| 31 | Plan and apply: one engine that diffs a config tree against a tenant's live config and lists creates, updates and deletes in dependency order (destructive DDL flagged, applied only when allowed), then applies them idempotently through the same pipeline, validators and `ConfigChanged` broadcast as the UI, with an apply record in the metadata history; the plan and apply API and `kn config plan` and `kn config apply` (an API client with a PAT); the `metadata-contract/` round trip (export, apply to an empty tenant, export again: byte-identical) for every config type built so far | kn-core, kn-protocol, kn-dev | `core.storage.schema-migrations` | 01, 20 | [built; A7 dropped](31-plan-apply.md) |
| 32 | Search: a work consumer (slice 11 builds the first, with `events.consumer.*` and the dead-letter tables, spec p1/05 Q11, Q30), a `tsvector` index behind the search-backend trait (spike k), search behavior from the field-types catalog, `secret` and `sensitive` fields left out, `/api/_search` under row predicates and FLS, reindex and search settings, record results in the command palette | kn-core, kn-protocol, kn-sdk-web, kn-shell, kn-dev | `core.search.full-text`, `core.search.search-settings` | 14, 21, 22, 24 | [built](32-search.md) (kn-core #143, local acceptance green; §9.6 latency unmeasured) |
| 33 | Routes & Navigation: `ui-routes` writable (lifts Phase 1's `readOnly`) with its validator (path grammar, reserved prefixes, collisions, target and permission exist, setup routes cannot be disabled), area `portal` (`public` joins in Phase 5), targets `view` and `external`, the Routes & Navigation page (routes and menus), live updates pushed over the realtime socket and rebuilt in place, the manifest version stamp; `ui-runtime/` route cases | kn-core, kn-shell, kn-protocol, kn-dev | — | 02, 09a, 22, 25, 29 | [built except R32/R33's provenance parts](33-routes-navigation.md) |
| 34 | Record pages as views, and slots: a collection's record page is a view of `RecordDetail`, `Section`, `FieldValue` and `RelatedList` blocks (a default one generated when none is assigned), replacing page layouts and the layout tree API (applied by natural key like every config item); slot assignments per collection and profile on record-page slots (`detail.tab`, `detail.rail`, `detail.actions`, `list.toolbar`, `form.section`) and on shell slots (header items, overlays) | kn-core, kn-sdk-web, kn-shell, kn-protocol | `core.ui-meta.page-layouts`, `core.ui-meta.layout-tree-api`, `core.ui-meta.layout-assignments` | 04, 29 | [🟡 Built; R9 and R5 partly met](34-record-pages-slots.md) |
| 35 | View builder: today's page builder generalized to edit any view, record pages included: palette and inspector from the descriptors, validation on every edit with the server's validator, save with history; `ui-runtime/` builder cases | kn-sdk-web, kn-shell, kn-core | `core.ui-meta.page-builder` | 09a, 29 | [✅ Built](35-view-builder.md) |
| 36 | Bundles: a config tree compressed (`tar.gz`) with a manifest (name, version, required platform version, dependencies) and optional seed records; import in the UI as a plan preview, then apply; rows a bundle installs carry provenance `bundle:<name>`, so a bundle upgrade keeps a tenant's edits; a new tenant can start from a bundle; samples, templates and installable packages are bundles; the packages page | kn-core, kn-protocol, kn-shell, kn-dev | `core.tenancy.packages`, `core.tenancy.tenant-templates` | 31 | [36-bundles.md](36-bundles.md) (decisions recorded, awaiting merge) |
| 37 | Git workflow: kn-dev's reusable workflow for a tenant's config repo (`kn config plan` on a pull request as a check with the plan as a comment; `kn config apply` on merge, per environment, with that environment's deploy PAT), drift as a non-empty plan against the repo's head (a scheduled CI run), "managed by git" per tenant (the UI makes config read-only or warns, per Q3), the export-to-a-checkout path for a developer; `acceptance/config/` end-to-end cases | kn-dev, kn-core, kn-shell | — | 01, 31 | [37-git-workflow.md](37-git-workflow.md) (decisions recorded, awaiting merge) |
| 38 | Moved to Phase 8 (Q5): permission simulator and preview-as, Cedar in the browser (`cedar-wasm`). Not built in Phase 2; no slice depends on it | — | — | — | moved to Phase 8 |
| 39 | Gate run: Phase 2's gate list on both topologies, twice; the gate runner, workflow and parity report generalized by phase; parity report v2 | kn-dev | — | all | [✅ Built](39-source-candidate-gate.md): gate passed 2026-11-11 |
| 40 | JSON:API 1.1 conformance (security: kn-core authz paths, kn-identity, kn-edge's error answers, kn-sdk-web `packages/sdk/src/http/**`): rule 2's checks; `kn-jsonapi` in kn-sdk-rust (negotiation with `406`/`415`, query admission, one document and error renderer, links); every built API route fixed (audit: all 37 of kn-core's, the edge's refusals, kn-identity's two JSON:API routes); `/api/me`, `collection-definitions`, settings writes, `_revert` as resources; the kn-protocol lint; the generic conformance suite over every OpenAPI operation | kn-sdk-rust, kn-core, kn-identity, kn-edge, kn-protocol, kn-sdk-web, kn-shell, kn-dev | — | — | [`40-jsonapi-conformance.md`](40-jsonapi-conformance.md) |
| 41 | [Admin as views](41-admin-as-views.md) (security: view admission, the manifest, safe mode, kn-shell `src/boot/**`): no hard-coded admin. Every admin screen, route, menu entry, chrome region and string is a row; the six setup pages become blocks and actions on seeded views; `core.chrome.setup`; `ui-messages` with locale variants; author limits; revert, reset to the seeded default, `kn ui reset`, `kn config refresh`, safe mode; `ui-runtime/` cases | kn-protocol, kn-core, kn-sdk-web, kn-shell, kn-dev | — | 22, 29, 33, 34, 35 | Spec approved 2026-11-06; not Built |
| 42 | [Trees](42-tree.md): the `ui-hierarchies` config type (replaces the `hierarchy-definition` data row); the `ancestorsOf`/`descendantOf` operators on `hierarchical` self lookups, the `HIERARCHY_CYCLE` write check, child counts through `_aggregate`; the lazy, paged, virtualized `kn.tree` block and the `tree` reference renderer; #741's hierarchy page rebuilt on `kn.tree` | kn-protocol, kn-core, kn-sdk-web, kn-shell, acceptance | `core.query.hierarchy`, `shell.tree`, `shell.tree-select` | 22, 28, 29, 33 | 🟡 In progress: parts 1 (server, contracts) and 2 (`kn.tree`, `kn.tree-select`, shell) built; UI cases wait for the gate |
| 43 | [Charts, KPI tiles and date ranges](43-chart-stat-date-range.md): `timeBucket` and `timeZone` on `_aggregate` (calendar buckets in the viewer's zone, required bounds, filled answers, `auto`); the `aggregate` view source with key labels; the runtime blocks `kn.chart` (bar, line, area by paths into any source), `kn.stat` (value with an exact delta) and `kn.date-range-input` (presets as data, `stateInit`, previous range); shared formats and a chart palette token; no chart library on the web. First consumer: kn-observability 1.2.0 (p4/16 C10, G3–G5) | kn-protocol, kn-core, kn-sdk-web, kn-shell, acceptance | `shell.chart`, `shell.stat`, `shell.date-range-input`, `core.query.aggregate` | 03, 23, 29, 35 | ✅ Built (2026-11-28) in one PR; §5 answered (Craig, 2026-11-28) |
| 44 | [Layout and display controls](44-controls-layout-display.md): shared control rules (container size classes, slot `accepts`, typed `x-kn-state`, the canvas's `expand-all`); the runtime blocks `kn.tabs` 2.0.0 with `kn.tab` children, `kn.accordion`, `kn.card` 2.0.0, `kn.alert` (roles by tone, dismissal per user), `kn.stage-path` (a picklist or a lookup to a stages collection, moved by one `PATCH`), `kn.timeline` (record activity or any source's dated rows) and `kn.progress` (progress or meter, thresholds); pure models with shared vectors | kn-protocol, kn-core, kn-sdk-web, kn-shell, acceptance | `shell.tabs`, `shell.accordion`, `shell.card`, `shell.alert`, `shell.stage-path`, `shell.timeline`, `shell.progress`, `shell.activity-timeline` | 29, 30, 34, 35, 43 | ✅ Built (2026-11-30) |
| 45 | [Input and composite controls](45-controls-input-composite.md): host ports `Scanner`, `Location`, `Ink` and `Files.upload`; value inputs `kn.toggle-input`, `kn.slider-input`, `kn.tag-input` (a state entry or a form field); `kn.signature-input` (a kn-files attachment whose proof is kn-files' audit; typed or drawn), `kn.image` (an attachment or an https URL, CSP-bounded), `kn.map` (tile URL settings, no web map library, a points list always), `kn.scan-input` (camera where the host can, manual entry everywhere); composites `kn.wizard` 2.0.0 (runtime; the setup one becomes `kn.collection-wizard`), `kn.split-view` (selection as state, one pane with Back at compact) and `kn.dashboard` (tiles of p2/43's blocks) | kn-protocol, kn-core, kn-sdk-web, kn-shell, acceptance | `shell.toggle-input`, `shell.slider-input`, `shell.tag-input`, `shell.signature-input`, `shell.image`, `shell.map`, `shell.scan-input`, `shell.wizard`, `shell.split-view`, `shell.dashboard`, `core.metadata.collection-wizard` | 29, 34, 35, 42, 43, 44; p6/04 | ✅ Built (2026-11-30); §5 answered 2026-11-30 |
| 46 | [The shared UI core](46-ui-core.md) (security: the bindings, the egress module, the web driver's host): `kn-ui-core`, a pure sans-I/O Rust core (view admission through `core-views`, bindings, `visible`, state, sources, actions as intents, record page rules, list queries, every control model, rich text) that turns metadata plus data into a platform-neutral render tree; `render-tree.v1`, `render-patch.v1` (JSON Patch inside a node), effects and answers as the host ports; `UiCore`/`ViewSession` over uniffi (`kn-ui-core-ffi`) and WASM (`kn-ui-core-wasm`, `@kn/ui-core`); golden render fixtures in four runners; the web switches to the core and the TS controller is deleted. Plan W3; unblocks p8/02 | kn-ui-core, kn-protocol, kn-sdk-web, kn-shell, kn-apple, acceptance | `shell.ui-core` | 29, 34, 42, 43, 44, 45; ops/ui-portability; p8/02 | 🟡 In progress: §7 PR 1 (contracts, fixtures, the TS runner), PR 2 (the Rust core) and PR 2b (the key models) merged; PR 3 (the web switch and the deletion) implemented, awaiting review |
| 47 | [Seal rules](47-seal-rules.md) (security: the pipeline, a permission, an audit event): `seal-rules` config type, a condition on the stored record, allowed fields, an audited override permission, `409 RECORD_SEALED`; `PRIORVALUE` and `ISCHANGED` in validation rules | kn-protocol, kn-core, kn-sdk-rust, kn-sdk-web | `core.metadata.seal-rules`, `core.formula.prior-value` | 26 | 🟡 Built (2026-12-15), awaiting review: [`47-seal-rules.md`](47-seal-rules.md) |
| 48 | [Range keys](48-range-keys.md) (security: tenant DDL): the collection attribute `rangeKeys`, one Postgres exclusion constraint per item, `409 RANGE_OVERLAP` | kn-protocol, kn-core, kn-sdk-rust | `core.metadata.range-keys` | 05 | 🟢 Built: [`48-range-keys.md`](48-range-keys.md) |

**Security slices** (01, 02, 03, 04, 09a, 10, 11, 13, 14, 17, 18, 21, 24, 25, 29, 30, 40, 41) touch the
rule-10 paths of the agent guide. Any PR of any slice that touches a rule-10 path is a security
PR, whatever this table says. During Phase 2 (agent guide rule 10, Craig, 2026-11-02) security
code PRs merge with squash auto-merge once every required check is green, like any other `kn-*`
PR; the PR body names the security paths it touches, and CODEOWNERS stays. Security slice specs
still get the reviewer bot. Slice 39's gate passed on 2026-11-11, which ended the Phase 2 exception;
Craig's Phase 3 exception (2026-11-09) keeps `allow_auto_merge` on for kn-identity and kn-edge
until the Phase 3 gate passes (spec p3/16), and then rule 10's review rule applies again.

**Setup code is bundle code from 09a on; setup screens are views from 41 on** (design call 10,
spec p2/41). Every setup or admin screen is a `ui-views` row of area `setup` on a seeded route.
Its blocks and record actions are code of the `setup` bundle (`mfe/setup/` in kn-shell), never of
the shell's entry: 01's `core.users.api-tokens` action (its self-service API-tokens page is
end-user code and stays in the shell), 04's profile editor and the wizard's authorization step,
05's field-type pickers, 09's component catalog, 17's invite and reset actions, and 19, 22's menu
editor, 23's theme editor, 33, 35, 36 and 37. **Slices 19, 22, 23, 33, 35 and 36 build their admin
screens as views from the start**: each adds blocks and seeds its route and view, so slice 41 has
nothing of theirs to rewrite. The six pages merged in 09a, 04 and 09 are hand-written until 41
turns them into blocks. The UI parts of 01 and 04 depend on 09a; a setup block of another
slice that lands before 09a goes to kn-shell's `src/core/`, which 09a moves; the server halves
never wait for 09a. Specs 01, 04 and 05 carry the same pointer. Slice 09a has no inventory row: today's Kelta has no setup
bundle (it lazy-loads admin pages inside one build), and `core.modules.ui-bundles` (Phase 4)
keeps the module half, on 09a's loader.

## Order and waves

The order follows the dependencies: the rows the gate needs first (PATs, realtime, `include`:
01, 02, 03); profiles (04) before the Cedar compiler (14), and both before field
security, owner scope and guest access (24, 25); field types (05) before picklists, formula,
rollup and validation (15, 16, 26, 27); the config type schemas (08) before the editors and the
config tree generated from them (19, 20), then plan and apply (31), then bundles and the git
workflow (36, 37). JSON:API conformance (40) lands early: 01, 04, 08 and 09a build their routes
on its crate and its resource designs.

| Wave | Slices | Can start when |
|---|---|---|
| 1 | 01, 02, 03, 04, 05, 06, 07, 08, 09, 09a, 10, 11, 12, 13, 40 | now: each needs only Phase 1 |
| 2 | 14 (03, 04), 15 (05), 16 (05), 17 (07), 18 (06), 19 (08, 09, 09a), 20 (08), 21 (05), 22 (09, 09a), 23 (09, 09a) | as soon as its slices in brackets are built |
| 3 | 24 (14), 25 (01, 14), 26 (16), 27 (05, 16), 28 (09, 15, 23), 29 (09, 10, 16), 30 (07, 14), 31 (01, 20) | as above |
| 4 | 32 (14, 21, 22, 24), 33 (02, 09a, 22, 29), 34 (04, 29), 35 (09a, 29), 36 (31), 37 (01, 31), 41 (22, 29, 33, 34, 35) | as above |
| 5 | 39 | every other slice built (38 moved to Phase 8: Q5) |

A slice may start before its wave when its spec can be written against the contracts of the
slices it needs; it lands after them. The authorization chain 04 → 14 → 24 / 25 and the config
chain 08 → 20 → 31 → 36 / 37 are the longest paths: start them first.

## Definition of done (every slice)

The agent guide's operating procedure, plus, in Phase 2:

- **Round trip.** A slice that adds a config type adds its JSON Schema (slice 08's generator) to
  kn-protocol, and the type exports, plans and applies byte-identically in `metadata-contract/`.
  Types built before slice 31 are checked when 31 lands; from then on each slice proves its own.
- **JSON:API.** Every API route a slice adds or changes follows rule 2 through `kn-jsonapi`
  (slice 40 → Design), is in kn-protocol's OpenAPI with `x-kn-caller` (the lint passes), and passes
  the conformance suite's generic checks; a route with a new path parameter adds its resolver.
  Slices that start before 40 lands write their routes to 40's design and adopt the crate when it
  lands.
- **Every read path.** An authorization rule (14, 21, 24, 25) covers every read path built
  before it; a read path built after one (29, 30, 32) applies every rule built before it. Each
  spec lists the paths it covers.
- **Staging.** A slice that adds a service, a public path or an external dependency adds its
  check to `specs/ops/homelab-staging.md` §6 (→ Staging).

## Cut or merged

Same jobs, fewer features: where a general mechanism already does a job, the special feature is
not built. Each row's job is still done, by the slice named. Craig re-decided the inventory rows
(Q1, 2026-11-02): the reviewed `port` rows below are `change` (Q1c), and so are the migration
planner, tenant templates and the dependency graph, in Phase 2 (Q1b); quick actions and field
history stay `later` (Q1a). Each row's `planned:` note or `why` names the slice that does the job.

| Item (ROADMAP or inventory) | Done by | Why the job is still done |
|---|---|---|
| Packages: export, preview, import, history (`core.tenancy.packages`) | 20, 31, 36 | export is the config tree; preview is a plan; import is an apply; history is the apply record in the metadata history |
| Package round trip and environment promotion (metadata contract item 7); four-eyes promotion (`environments.promotions`, `later`) | 20, 31, 37 | a tree moves between environments by plan and apply; four eyes is the pull request's review |
| Migration planner (`core.storage.schema-migrations`, `later`) | 31 | a plan lists every DDL step and flags the destructive ones; apply runs them through Phase 1's reconcile |
| Tenant templates (`core.tenancy.tenant-templates`, `later`), sample apps, sample data | 36 | each is a bundle; a new tenant can start from one |
| MCP and CLI `apply_<type>` descriptors (contract item 4); admin editor descriptors (item 3) | 08, 19, 31 | one JSON Schema per config type is the descriptor; one `apply` of a config file replaces a command per type; kn-mcp and kn-cli (Phase 5) read the same schemas |
| Dependency-graph, impact and deployment-plan endpoints (`core.metadata.dependency-graph`, `later`) | 08, 31 | the graph API lists dependants and refuses a delete in use; the plan is the deployment plan |
| Data dictionary and ER diagram | 08, 19 | a page over the graph API and the collection schemas |
| Access-change analysis (`cedar-policy-symcc` + cvc5) | 31 | the plan of a profile change shows the grants it adds or removes; preview-as shows its effect from Phase 8 (Q5). No SMT solver in the static build |
| Setup audit trail as its own log (`core.audit.setup-audit-trail`) | 19 | the metadata history (Phase 1, contract item 5) already records who changed what; 19 lists it across collections |
| Login history as its own table (`core.audit.login-history`) | 11 | sign-ins are security audit events of the `login` types; the login-history page is a filtered list |
| `audit-event-types` catalog | 11 | the audit types are the first entries of the `event-types` catalog that Phase 3 extends; one catalog |
| `error-messages` catalog | Phase 1 | error text stays the shell's i18n bundle keyed by code (spec p1/08 C26's table is the seed); tenant wording overrides come with translations (`later`) |
| `providers` catalog in Phase 2 | 07 | the one Phase 2 provider (SMTP) is configured by `notify.smtp.*` settings; the catalog arrives with the second provider (Phase 4–5) |
| `profile-templates` catalog | Phase 1, 36 | the built-in profiles ship in core's package; a tenant's own templates are bundles |
| `quotas` catalog | 06 | a quota key is a setting definition with a counter; tier values are tier-scope values (Phase 1 precedence) |
| Unique-constraint endpoints (`core.metadata.unique-constraints`) | 05 | composite unique constraints are an attribute of the collection, reconciled by DDL and carried in its config file |
| Sub-resource routes `/api/{parent}/{id}/{child}…` (`core.query.sub-resources`) | 03 | a list filter on the child's reference field and a create with the reference set do the same; related lists use them; the child's authorization is the list's |
| Personal saved views (`user-ui-preferences`, `core.ui-meta.saved-views-favorites`) | 28 | a saved view is a list view whose owner is a user |
| Favorites | 22 | a personal menu (a menu whose owner is a user) |
| UI preferences | 23 | user-scope setting values |
| Page layouts and the layout tree API (`core.ui-meta.page-layouts`, `core.ui-meta.layout-tree-api`) | 34, 31 | a record page is a view; the view builder edits it; apply by natural key is the idempotent tree apply |
| Layout assignments and shell items (`core.ui-meta.layout-assignments`, `ui-shell-items`) | 34 | slot assignments, on record-page slots and on shell slots |
| Quick actions (`core.ui-meta.quick-actions`, `later`) | 34 | an `ActionButton` assigned to the `detail.actions` slot (navigate now; run a flow from Phase 3) |
| `ENCRYPTED` field type | 21 | encryption is a field attribute over any type, so an encrypted phone stays a phone |
| Field history (`core.audit.field-history`, `later`) | 30 | record versions keep every change of every field |

## Tenant config as code (git-backed tenants)

Metadata-driven systems drift between environments. Kelta Next answers with one canonical file
tree per tenant, one plan/apply engine and git (Guiding rule 10):

- **One format** (20): Phase 1's package format generalized, so core's own package, module
  packages (Phase 4), bundles and a tenant's tree are one format. One JSON file per config item
  under `<type>/`, named by its natural key (names, never database ids), canonical serialization
  (sorted keys, fixed indentation, trailing newline), so export → apply → export is
  byte-identical and diffs are small. Long text (templates, formulas, Cedar) lives in sidecar
  files. JSON, not YAML: canonical output is simple, and YAML comments could not survive a round
  trip. Each type's JSON Schema is slice 08's, published in kn-protocol.
- **What is in the tree** (Q2): every tenant-provenance row of every config type; settings at
  tenant and profile scope; vault credentials by name only. Never secrets, users, records,
  history, logs, per-user items or rows that core, a module or a bundle provides unedited.
  Environment-specific settings (origins, URLs) sit in a per-environment overlay file that apply
  selects.
- **Plan and apply** (31): like `terraform plan`/`apply`. Apply goes through the same pipeline as
  the UI (no back door) and broadcasts `ConfigChanged`. The API and `kn config plan|apply` use one
  engine, so CI can run it with an environment's PAT (01).
- **Bundles** (36): the same tree, compressed, with a manifest. Import is a plan preview, then
  an apply.
- **Git** (37): a tenant's config repo with kn-dev's reusable workflow: plan on a pull request,
  apply on merge, a scheduled plan to catch drift. "Managed by git" per tenant makes the UI
  read-only or warn (Q3).
- **Phase 3, with the vault and job types** (Q4): the per-tenant git connector: a repo, branch and
  path setting, the provider credential in the vault (GitHub first), "save to git" from the UI
  (commit the changes since the last sync to a branch and open a pull request), and drift
  detection as a scheduled job against the repo's head, shown in the UI. Phase 2 needs neither:
  a developer exports to a checkout with `kn config export`, and CI holds the deploy PAT.

## Design calls made by this plan

The slice specs inherit these; an extractor who finds one wrong changes it in its spec with the
reason.

1. **kn-notify before protocol v2.** A new repo, wired like kn-identity and kn-edge (a crate in
   `kn`, a split service, its package vendored in kn-core, an internal route for `notify.send`)
   until Phase 4 moves it onto protocol v2. SMTP authentication needs a vault credential (Phase
   3): until then kn-notify sends through an unauthenticated relay (Mailpit in every stack and
   on staging), and `notify.smtp.auth` set without a credential fails each send with a clear
   error. No tenant uses Kelta Next before Phase 7, after the vault exists.
2. **Grants and Cedar ship together.** Slice 04 stores grants that slice 14 enforces; no
   `distribution.yaml` pin falls between them.
3. **Catalog entries join with their engines.** The picklist, formula, rollup and auto-number
   types join the `field-types` catalog with the slices that build them, so no entry exists
   that cannot work.
4. **Formula fields are computed only.** No storage, no SQL filter or sort until the Phase 8
   pgrx extension; a filter or sort on one answers `400`.
5. **The retention sweep of record versions is a Phase 3 job type.** Slice 30 seeds the
   `history.retention.*` settings (spec p1/03 R32, p1/04 Q22); versions accrue until then.
6. **Activity timeline sources are data**: each source is an API read named by an `activity-sources` row, so Phase 3
   adds approvals and flow runs without a code change in the shell.
7. **Generated editors are blocks on one seeded view** (spec p2/41; this replaces "components, not
   views", Craig, 2026-11-06). The view `core.config-editor` holds `kn.config-editor`, and each
   generated route targets it with a literal `configType`. Slice 19's server half and blocks do
   not wait for the view runtime; its seeded routes land with 29.
8. **A portal caller in the Phase 2 gate** comes from an admin-minted PAT of a `PORTAL` user
   (slices 01, 25): portal sign-in is Phase 5.
9. **Translatable labels (contract item 9) wait for translations** (`later`, Q1): a label's key is
   derived from its natural key, so adding the overlay later needs no data migration. Slice 41
   lands that overlay early for `ui-*` rows and admin copy (`ui-messages`). Tenant data and
   collection labels stay `later`.
10. **The setup UI is a micro-frontend, and `GET /api/ui/manifest` grows by slice** (09a, Q6). The
    shell's entry holds no setup code; the `setup` bundle loads only for a route of the caller's
    table that needs it, and the manifest holds only the routes the caller may open. 09a creates
    the manifest (routes and setup categories); 22 adds menus, 23 the theme, 33
    the version stamp and live rebuild; 41 the messages version; 09 adds nothing in Phase 2 (spec p2/09 D1). Module bundles (Phase 4) use 09a's loader.
    Spec p2/41 supersedes the rest of this call as it stood: the bundle holds blocks and actions,
    not pages, and every screen is a row.

## Not in Phase 2

The ROADMAP's Phase 2 list still names these, but the inventory decided their rows `later` by
prod usage, and its own rule says such rows leave the phase lists (ROADMAP → Phases). Each is one
slice when a tenant needs it; the seam that keeps it cheap is named. Craig confirmed every row's
`later` decision (Q1a, 2026-11-02): each is `decisionSource: reviewed`, and masking is out of the
Phase 2 gate.

| ROADMAP item | Row | Usage | Seam kept |
|---|---|---|---|
| groups | `core.authz.groups` | 2 tenants, 2 groups; a group grants nothing by itself | 14 reserves `Group` in the Cedar schema |
| shares | `core.authz.record-shares` | 1 tenant, 9 shares | 14 reserves a share relation |
| masking (out of the gate: Q1a) | `core.authz.data-masking` | 3 masked fields in 1 tenant | 24's visibility type has room for a masked value; 21's classification is its default |
| delegated admin | `core.authz.delegated-admin` | none | — |
| record types | `core.metadata.record-types` | 1 tenant, 5 rows | 34's slot assignments add a record-type key |
| translations, translatable labels | `core.ui-meta.translations` | none; every user's locale is `en_US`; admin copy has locale variants from slice 41 | design call 9 |
| config health | `core.tenancy.config-health` | 0 requests | — |
| IP allowlist | `edge.ip-allowlist` | 0 requests | 18's settings and CIDR parsing |
| presence | `edge.presence` | no signal | 02's socket |
| custom domains | `core.tenancy.custom-domains`, `edge.custom-domain-routing` | none (Phase 8) | — |
| `_changes` | `core.query.changes-feed` | 0 requests | Phase 1's tombstones |
| atomic operations | `core.query.atomic-operations` | 19 requests | — |
| `/api/docs` | `core.query.openapi` | 0 requests | 08's per-type schemas |
| in-app notifications (`kn-notify` minimal) | `notify.in-app-notifications` | 0 notifications | 07's `notify.send` |
| permission tester | `core.authz.permission-tester` | 0 requests | Phase 8's permission simulator (Q5) |

Tenant database ([spec p8/01](../p8/01-tenant-database.md), Phase 8; Craig, 2026-11-06) needs the
Phase 3 vault, so it is not a Phase 2 slice. Its seams apply now (p8/01 §9): no statement joins a
data-schema table with a `public` table (S1); a table that copies record values says which side it
belongs to (S2, slices 27, 30, 32); a record-path write adds nothing to a control-plane table in the
record's transaction (S4, slices 18, 30).

The `later` rows whose job a Phase 2 mechanism does anyway (migration planner, tenant templates,
dependency graph, quick actions, field history) are in Cut or merged above.

## Carried from Phase 1

| Deferred in Phase 1 | Slice |
|---|---|
| PATs (spec p1/10 Q1; `edge.jwt-auth` deferred line) | 01 |
| `include` (spec p1/08 C33; deferred lines of `core.query.record-crud`, `core.query.list-query`); sub-resource paths (spec p1/08 C2) | 03 |
| Object and field grants, `profiles` writable (spec p1/06 C17, C19, C25, X1) | 04, 14 |
| The user-table FK lock (spec p1/07 §9 item 18) | 12 |
| Edge and identity knobs, declared variables, API prefixes, the `413` envelope, tokio (spec p1/10 §9 follow-ups 3, 4, 5, 12, 15; spec p1/09a follow-ups) | 13 |
| Mailed claim links, invites, admin reset, password-changed and account-locked mails (spec p1/06 C9; p1/09a; p1/09b) | 17 |
| kn-identity's per-IP sign-in limit (spec p1/09a) | 18 |
| Tenant quotas, the tier admin API, another tenant's protected values (spec p1/04 Q8, Q23; p1/06 X10) | 06 |
| `ui.map.*` client settings (spec p1/04 C18) | 05 |
| Profile and user setting values (spec p1/04 Q26, Q29) | 23 |
| Tenant-compiled Cedar sets at the edge (spec p1/10) | 14 |
| Guest admission at the edge (spec p1/10) | 25 |
| The first work consumer and the dead-letter table's tenancy (spec p1/05 Q11, Q30) | 11 (32 reuses it) |
| Menus and menu groups (`shell.setup-hub` deferred line); the command palette (spec p1/11 §4) | 22, 32 |
| The setup hub's filter case (a second setup group; spec p1/12 Q1); `/tenants` and `/map-settings` (spec p1/11 §4) | 19 |
| Favorites on the home page (`shell.end-user-shell` deferred line) | 22 |
| Tenant branding (`shell.end-user-shell` deferred line; spec p1/11 Q3) | 23 |
| The realtime provider (spec p1/11 §4) | 02 |
| `GET /api/ui/manifest` replacing the two generic reads (spec p1/11 Q8); `src/core/` out of the shell's entry (spec p1/11 Q9); import-map loading and its `script-src` hash (spec p1/11 Security headers: was Phase 4) | 09a |
| History retention settings (spec p1/03 R32) | 30 (sweep: Phase 3) |

Not scheduled in Phase 2: DPoP-bound access tokens (a candidate in spec p1/11, not a decision),
browser OpenTelemetry (spec p1/11), the Pingora fork's residual patches, replicas for the
streams and `KN_REVOCATIONS`, and the allocator bench (spec p1/10 §9 follow-ups 9, 10, 13). Each
is an ops or hardening item for Phase 7 readiness.

## The gate

Slice 39 reuses spec p1/12's runner and generalizes it by phase; nothing else about the gate
changes.

- **The gate list** `acceptance/gate/p2.yaml` (kn-dev), with `env: { KN_PHASE: "2" }`:
  - every Phase 1 suite again, so Phase 1's 42 rows stay green;
  - the former `@contract` cases of Phase 2 jobs, now Kelta Next cases in the suites of their
    areas (spec ops/acceptance-in-kn-dev §4): `include` (03), PATs (01) and realtime (02);
  - the new Kelta Next suites: `acceptance/authz/` (14, 24, 25: profile denies, FLS, owner scope, portal
    versus internal, guest), `acceptance/config/` (31, 36, 37: export, plan, apply, bundle import, drift,
    managed by git), `acceptance/metadata-contract/` (08, 31: every system collection, round trip
    included), `acceptance/ui-runtime/` (22, 29, 33, 34, 35, 41), plus each slice's cases in the
    existing suites.
- **Later-phase cases by rule** (Craig, 2026-11-02; spec p1/12 §9 → Later-phase cases by rule):
  a case tagged for a Phase 3+ slice (`forSlice('p3/…')`, tag `@p3-…`) is out of the Phase 2
  gate by rule: recorded as "later phase", counted apart from the exclusions, with no entry in
  `p2.yaml`. Every other exclusion needs Craig's OK. At `KN_PHASE=2` with `KN_SLICES` unset
  every `@p2-…` case is a gate case, so a Phase 2 slice tags its cases with `forSlice('p2/<nn>')`
  and adds no list entry.
- **Phase 1 cases back in**: the setup hub's filter case (19) is an exclusion in `p1.yaml` that
  `p2.yaml` drops. Already tagged, so gate cases at `KN_PHASE=2` with no list change: the
  ported `include` (03), PAT (01) and realtime (02) cases; `tier-precedence.spec.ts` (06); "map
  settings are client settings" (05); "member edits own user value" (23); "portal user cannot
  read admin settings" (25, through a PAT, design call 8); "the search index sees every committed
  create" (32).
- **Exclusions kept**: the topology-bound cases (the issuer on its own origin on all-in-one,
  `edge-lifecycle.sh` on all-in-one and its PROXY group, `settings-propagation.sh` on split).
  The later-phase `@contract` cases (portal and magic-link sign-in, OIDC federation, the SES
  feedback webhook: Phase 5; the availability subject: Phase 6) are no longer in any suite:
  they were not ported (spec ops/acceptance-in-kn-dev §4 rule 3), so they need no exclusion. `streams.spec.ts › the other kept streams…` stays out
  too: none of its four streams is Phase 2's (`KELTA_TRIGGERS`, `KELTA_EVENTS`: Phase 3;
  `KELTA_AVAILABILITY`, `KELTA_VIDEO_SESSION`: Phase 6 modules), so slice 39 splits it by owner
  instead of skipping it by `KN_PHASE`.
- **The stacks**: kn-notify joins `kn` and the split stack; Mailpit joins `compose/infra.yaml`
  and `distribution.yaml`'s infrastructure.
- **The runner**: `scripts/gate.sh`, `gate.yml` and `inventory/gen/parity.py` take the phase
  (`acceptance/gate/p<n>.yaml`, artifacts `p<n>-gate-…`, `reports/p<n>-gate.json`,
  `reports/p<n>-parity.md`); the Phase 1 report stays as committed. Parity report v2 covers every
  row with `target.phase` 1 or 2, and the §3 tables of `specs/p1` and `specs/p2`.
- **Exit**: both topologies pass twice in a row on one `distribution.yaml` hash and one
  kn-dev commit; `reports/p2-gate.json` and `reports/p2-parity.md` committed; tag
  `phase-2`; ROADMAP's Phase 2 status; auto-merge off again on kn-identity and kn-edge.

## Staging

Every Phase 2 release reaches staging the way spec ops/homelab-staging S11 describes: a kn-dev
`distribution.yaml` pin PR, `staging-mirror` copies the images, the homelab-argo pin PR, Argo's
sync. A release is a pin; a pin goes to staging the same day.

- **New pieces**: a kn-notify Deployment (07) and a Mailpit in the staging namespace, so no
  staging mail leaves the cluster; the WebSocket route through the ingress (02).
- **Before setting a finite limit (18)**: `edge.trusted-proxies` lists the pod network (staging Q4),
  or every LAN client shares one budget, and the cluster has the clock provider
  (`clock-provider/README.md`). With no limit set, neither is needed.
- **Checks per release**: V1–V7, plus each slice's own (definition of done): a PAT call (01), a
  record change on a subscribed socket (02), a member's walk requesting nothing under
  `/ui/setup/` while an admin opens setup (09a), an invite mail in staging's Mailpit (17), a
  search hit (32), a sample bundle imported (36).
- **Config as code on staging** (37): staging's sample tenant is applied by CI from a sample
  config tree in kn-dev, so each release also proves plan, apply and drift.
- **Breaking schema changes** are free (ROADMAP → Context): a release whose migration cannot run
  on staging's data rebuilds it (`migrate` + `bootstrap`, staging C2).

## Decisions (Craig, 2026-11-02)

Product calls. Craig accepted every recommendation ("Accept all"); each is the decision below.

- **Q1. Inventory re-decisions this plan implies.**
  - (a) The `later` rows the ROADMAP's Phase 2 list still names (Not in Phase 2) stay out,
    masking included, and the ROADMAP's Phase 2 gate drops masking; their draft decisions become
    reviewed. *Decision:* yes; the seams make each one slice later.
  - (b) Re-decide `core.storage.schema-migrations`, `core.tenancy.tenant-templates` and
    `core.metadata.dependency-graph` as `change` in Phase 2, done by slices 31, 36 and 08.
    *Decision:* yes; Phase 2 does their jobs anyway, and the gate then proves it.
  - (c) The reviewed `port` rows whose job a general mechanism now does (Cut or merged:
    sub-resources, unique constraints, setup audit trail, login history, saved views and
    favorites, page layouts, the layout tree, layout assignments, packages) become `change`.
    *Decision:* yes.
  - (d) `core.identity-data.invites-resets` was a draft decision ("Security baseline:
    Craig re-decides it"). *Decision:* `port`, in Phase 2 (slice 17), reviewed: Phase 1 hands claim
    links over by hand, and a reset must end sessions.
- **Q2. What is in a tenant's config tree.** *Decision:* every tenant-provenance row of
  every config type, tenant and profile setting values, and vault credentials by name; never
  secrets, users, records (seed records only in a bundle, explicitly), history, logs, per-user
  items, or core, module and bundle rows the tenant did not edit; environment-specific settings
  in a per-environment overlay.
- **Q3. "Managed by git": block or warn?** *Decision:* a tenant setting with `off`
  (default), `warn` and `block`. `block` makes the config UI read-only and refuses config writes
  that do not come through apply; `warn` keeps editing with a banner and shows the drift. Use
  `block` for production-like environments and `warn` for development.
- **Q4. The git connector in Phase 3, GitHub first.** *Decision:* Phase 2 builds the
  format, plan/apply, bundles and the CI workflow (no server-side git); the per-tenant connector
  ("save to git", pull-request creation, scheduled drift detection in the UI) lands in Phase 3
  with the vault and job types, GitHub first, plain git over HTTPS later.
- **Q5. Permission simulator and preview-as (slice 38).** Today's Kelta has no such job (its
  permission tester has 0 requests), and nothing needs retrofitting for it. *Decision:* move it
  to Phase 8; the plan of a profile change (31) shows the grants that change. Slice 38 stays in the
  table as moved, so the gate keeps its number 39.
- **Q6. The setup UI as a micro-frontend** (Craig, 2026-11-02, a requirement added after Q1–Q5):
  "we also need to ensure the setup UI is a micro frontend. most users will never have access to
  it and there is no reason for their browsers to even load any of that code". *Decision:* slice
  09a, a security slice in wave 1; first-party MFE loading moves from Phase 4 to Phase 2, module
  and third-party UI stay in Phase 4 (ROADMAP UI §5). Its spec's Q1 (not-found or access denied
  for a page the caller may not open) is open.
- **Q7. No hard-coded admin** (Craig, 2026-11-06, a requirement added after Q1–Q6): "I want to
  make sure that there is no hard coded admin and that all of the admin UI is 100% metadata driven
  and 100% configurable using the same WYSIWYG editor we would use for any other view in the
  system. I want to ensure that the entire platform is configurable and that a database update
  could reconfigure anything in the admin sections." *Decision:* slice 41, a security slice in
  wave 4. It supersedes design calls 7 and 10 as they stood. Its spec's Q1–Q3 and D8 are decided
  as recommended (Craig, 2026-11-06).

The [formula/picklist/Notify milestone integration plan](milestones/formula-picklist-notify.md)
tracks the concrete source alignment, fixture work, both-topology integration evidence and
release order for the first proposed larger milestone. It records no deployed pass.
