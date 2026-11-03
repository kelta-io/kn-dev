# Implemented platform cohort: post-tag release-scope audit

Prepared 2026-11-03, live refs sampled by 18:47:26 UTC. This is a reviewable scope amendment,
not a deployed acceptance result, frozen candidate or release approval. The original five
slices04/07/14/15/16 cannot certify release of the entire proposed binary/library cohort.

## Immutable baseline observations

[Machine-readable observations](evidence/2026-11-03-release-scope.json) retain full tag-object,
peeled-commit and sampled-main identities plus first-parent changes. Lightweight tags have
the same object/commit; annotated tags have separate immutable object and peeled commit.
These are observed refs pinned by content identity, not a claim about protected-tag settings.
Shared checkout branches were left unchanged; histories were read from the actual Git objects.

| Repository | Latest live stable tag → peeled commit | Sampled main | Public changes after that tag |
|---|---|---|---|
| kn-core | [v0.26.0 →4b0c88499364c1bd0d7c7cea10c1761531188a49](https://github.com/kelta-io/kn-core/tree/4b0c88499364c1bd0d7c7cea10c1761531188a49) | c2822a14c2fd00a645e62150ee7d2a8de6f7f3f1 | 02 realtime correction(#60);06 quotas/tiers+concurrency(#61/#62);09 catalog(#63/#64);13 knobs(#65);07 templates/Notify integration;14 authorization/realtime enforcement;15 picklists;16 formulas/check/native+WASM/catalog. |
| kn-sdk-rust | [v0.15.2 →35baebf60f92f27d9d0749cd1940d4b7220fd8fc](https://github.com/kelta-io/kn-sdk-rust/tree/35baebf60f92f27d9d0749cd1940d4b7220fd8fc) | 486678f65065e994133fbd60824094a40ee2e11b | 13 owner-prefix/settings contracts;07 new template/service support;14 observed-loss/initial-reload/startup lifecycle;15 native text arrays;40th PR's JSON numeric template correctness. Endpoint-fixture/CI-only changes are not new user jobs. |
| kn-sdk-web | [v0.4.0 →e6f4cbc0498b98e01161ef4b72c0eb520b5c61ae](https://github.com/kelta-io/kn-sdk-web/tree/e6f4cbc0498b98e01161ef4b72c0eb520b5c61ae) | 9b2d5117a33ff8c0eec5ce83dfdf8009ad6bf9ca | Shared dense UI/table styling;10 typed records/query/document/HTTP/React/codegen/Node package and alias retirement;15 controls/contracts;16 editor, exact decimals, readonly diagnostics and native/WASM facade. |
| kn-shell | [v0.5.0 →f4af31cf6532665aaeeca0082428c25535040d3f](https://github.com/kelta-io/kn-shell/tree/f4af31cf6532665aaeeca0082428c25535040d3f) | 6f1483689228c12dd72593058985de3a738beeef | Dense workspace chrome;10 typed/React imports and generated contracts;15 field authoring;16 formula editor/check/preview wiring; shared package pins. |
| kn-edge | [v0.3.1 →eeb76e179dfbef7ab9b9b7ce4cb1fb15767d37fc](https://github.com/kelta-io/kn-edge/tree/eeb76e179dfbef7ab9b9b7ce4cb1fb15767d37fc) | 6888c670f83fa931bca70607539c4be2211e83bd | 06 forwarded-call usage;13 live limits/robots/owner-prefix rules;14 tenant policy/principal epoch enforcement;07 forwarding/error audience;16 WASM-only CSP permission. |
| kn-identity | [v0.5.5 →bf76a5be989e5fd9b4ccc711bb995512465ce828](https://github.com/kelta-io/kn-identity/tree/bf76a5be989e5fd9b4ccc711bb995512465ce828) | 7828c934a5a0b2095d070101a31abc355b29437a | 13 tenant-only page titles, body/password-worker/sweep/client deadline knobs; later dependency cohorts.07 dependencies do not implement17 invitation/reset delivery. |
| kn-notify | No tag refs exist | 7ed43a92afbbcd18f3d8a71c6127eaa02b81fb41 | Entire first public07 service: durable ID-only queue, SMTP, templates, locale/override/revert, API authorization/JSON:API, lifecycle/limits and sanitized delivery state. |
| kn-protocol | No tag refs exist | b479aebdc9a4fcfc8f4c3ed438ff7f51a89f9cbc | First tagged contract snapshot would include Phase1 and implemented Phase2 contracts, generated types/config schemas and new formula/Notify/Cedar contracts.11 audit contracts exist without a served audit implementation; do not represent them as a completed runtime job. |

Core90's SDK-only successor and matching consumer/WASM publications were still pending when
this audit began. Refresh the final graph after their trusted main CI/publishers complete;
these sampled mains are evidence of scope, not instructions to keep obsolete dependency pins.
No new version number or tag is chosen here. Docker target-cache fixes and publisher metadata
are supply-chain prerequisites, not substitutes for testing the new public behaviors.

## Proposed closed release-validation scope

Use a newly named **implemented-platform-cohort**, before any real manifest exists. Declare
`p2-01,02,03,04,05,06,07,08,09,09a,10,13,14,15,16,40` as the implemented public/regression set.
Several were already released in some repositories; they remain necessary integration
regressions where typed clients, generated schemas, shared controls or14 change their path.
The claim is the implemented cohort only, not completion of every Phase2 slice.

Keep11 and17–37 draft/unimplemented runtime cases out of this milestone. Do not hide them
with selected skips, KN_SLICES or altered global sliceBuilt semantics.12 has no Playwright tag:
cover its already-shipped storage rule with native tests and the actual11-PASS phase2
user-tables probe, rather than inventing a tag/case.39 is explicit source/distribution/runner
proof plus native/tooling canaries; the official execution-seal follow-up remains necessary
before a complete Phase2 gate can be accepted.

| Job / why included | Existing native/producer evidence to bind to final source | Required real candidate selection |
|---|---|---|
| 01 PAT regression under14 and new SDK HTTP rules | Core PAT store/transactional revocation; Edge lookup/cache/lifetimes; SDK unauthorized/no-retry and tokenSession tests | API `pats.spec.ts`; Edge `pat.spec.ts`; UI `end-user/api-tokens.spec.ts`, `admin/user-api-tokens.spec.ts`;02's real PAT handshake denial. |
| 02 post-tag recompute/refusal fix and14 realtime enforcement | Core realtime/hub recompute serialization and held-subscription tests; Edge socket protocol checks | Platform, Edge and UI `realtime.spec.ts`; retain subscribe/unsubscribe/isolation, policy loss/revoke, expiry, reconnect and no unauthorized invalidation.14 destructive fixture remains additional evidence. |
| 03 query/include regression with arrays/computed fields | Core query/include/aggregate/Postgres tests | API `include.spec.ts`, `aggregate.spec.ts`;16 computed-field sparse/read/filter/sort restrictions. |
| 04 configuration API must ship with14 enforcement | Core profile/catalog/grant CRUD and compiler input tests; shell profile editor tests | Full ordinary authz config(51 existing cases, rediscover after changes) plus UI `admin/profiles.spec.ts`. Do not claim field enforcement24 from field-grant storage tests. |
| 05 shared field/control and precision regressions | Core type/constraint tests; SDK shared controls/formatters/codecs; browser stories and current table a11y checks | API `field-types`, `field-type-records`, `unique-constraints`; platform settings05; P1 collection/form/list/detail UI;16 currency-companion edit exact-penny regression. |
| 06 new quotas/tiers/concurrency/forwarded usage | Core router concurrency tests and SDK middleware; atomic quotas/seats/counters; Edge usage batching/drop/UTC tests | API `quota-enforcement.spec.ts`; platform `quotas`, `tiers`, `tier-precedence`, `tenant-values`; read effective counters and actual forwarded usage. Concurrency timing stays a native/router requirement, not falsely inferred from reading a setting. |
| 07 entire new service and SDK40 numeric correction | Notify store/SMTP/lease recovery/idempotency/isolation/diagnostic limits; Core template lower-bound/locale tests; kn-template numeric, escaping/fuel/allocation/secrecy tests | All18 email cases from reviewed231: actual Mailpit, numeric comparisons/rendering, public JSON:API create/list/get, roles/tenant isolation, template validation/override/revert. All-in-one loopback delivery evidence must be real, not the route-table unit test. |
| 08 new config schemas/items/graph types | Core canonical schema/graph/guard/natural-key tests; Protocol strict schema/resource validation | Full `acceptance/metadata-contract`08 cases: types, schemas, items, validator, graph, guards, including new writable global-picklists/message-templates. Existing missing builders must be fixed before running, not excluded. |
| 09 post-tag Core catalog + changed descriptors | SDK descriptors; Core read-only catalog, placement/route validation and graph edges; exact catalog skew proof | API `components.spec.ts`; UI `admin/component-catalog.spec.ts`, including descriptor-free chunks, member denial and a11y. |
| 09a cross-effect of React split/new facade/CSP/WASM | Shell manifest/import-map/version/integrity/singleton/bundle tests; Edge CSP/native route checks | UI `shell/setup-mfe.spec.ts` plus P1 shell/security/access-denied regressions. Keep the current approved750000-byte member budget; do not widen it to pass a new cohort. |
| 10 new public typed/browser/Node/codegen surface | SDK typed-query/records/documents/HTTP/PAT, NodeNext, no React/DOM, CLI0/1/non-write installed-package tests; Core collection-schema/hash tests | Metadata-contract `collection-schemas.spec.ts`; real installed verified Node artifact→Core probe(assigned separately); browser UI through same SDK. Archive verification alone is not that deployed probe. |
| 13 new Edge/Identity knobs | Native DNS TTL/password-worker/sweep/client timeout, prefix owner, direct body limit/title escaping and declaration tests; kn bootstrap/process tests | Platform settings13; Edge robots/routing+identity413 in `routing.spec.ts`,`limits.spec.ts`; Identity tenant-title cases in `sign-in.spec.ts`. Run both topologies. |
| 14 authority/principal/config loss | Core real Postgres/NATS fault tests; SDK startup/reload/observed-loss lifecycle; Edge epoch/current policy tests | Ordinary authz plus explicit runtime config last on each fresh topology: actual loss→revoke→queued production replay→fresh revoked resync, guaranteed cleanup. |
| 15 new choices/dependency/history/array semantics | Core validation/operators/native text-array DDL/read-write; SDK scalar/multi codecs and schema/editor tests | API picklists(all9); reviewed231 UI four scalar/multi/retired/unrestricted/dependent/global-label jobs. Store machine values, not displayed labels. |
| 16 new formula runtime/editor/native+WASM | Core engine limits/decimals/dates/graph/read-write/include/check real PG tests; exact native/WASM proof corpus; SDK editor/display/readonly/codegen tests | API formulas(all10); UI formula-fields3; real lazy WASM preview, server Check, forward-reference atomic wizard save, exact decimals and typed-null diagnostics. |
| 40 new operations and shared serializer regressions | Protocol JSON:API lint/contracts; SDK HTTP/parser/error security tests; Core/Identity/Edge direct response tests | API/Edge tagged40, projected to every implemented public operation; refresh the operation table from the selected Protocol source. Keep231's dedicated actual Notify conformance case. Exclude contract-only11 before test generation, never via runtime skip. |
| Baseline platform/UI +12 +39 | Existing P1 native/service suites, all11 Rust SDK crate identity, all four web package refs, installed Node proof, catalog skew, source CI/OCI/build metadata, frozen case/receipt checks | Existing P1 regression selectors and approved topology exclusions; exact phase2 probe counts(user-tables11); same real candidate graph on split/all-in-one, twice fresh, with scan+cleanup seals. |

Producer/native checks must be on the exact selected source with trusted checkout proof; a
historical green PR or fake transport test is not deployed evidence. This audit does not
rerun those services or claim the required candidate results exist.

## Concrete prerequisites revealed by widening scope

1. **JSON:API operation ownership.** The current40 file maps audit paths to11, but computes
   SERVED with global sliceBuilt. KN_PHASE=2/unset therefore includes unimplemented11 inside
   both per-operation and aggregate cases. A grep for40 alone is unsafe. Apply the explicit
   operation projection below; refresh the old vendored operations table from final Protocol.
2. **Config builders.** Current08 asserts every writable config type has a builder. Main's
   schemas now have writable global-picklists(required name/values) and message-templates
   (required key/locale/name/subject/html/variables); builders.ts has neither. Add ordinary
   valid create/cleanup fixtures using served schemas, no parallel validator or app endpoint.
   Align collection-schema fixture grants with14 and keep schema canonicality/ref checks.
3. **Realtime credentials.** Current env.sh exports none of PAT_TOKEN,
   SOCKET_REVOCABLE_TOKEN, SHORT_LIVED_TOKEN; existing02 cases require them or skip. Provision
   actual ordinary-API sign-ins/PATs with bounded expiry, private inventory registration,
   revocation/cleanup and restoration. Mint the short-lived token just before its case: its
   asserted remaining lifetime is30–240s when the case starts, so minting once at the start of
   a long platform pass is not sufficient. Do not stretch TTL/assertions to hide setup delay.
   No fabricated JWT, secret bypass or selected skip.
4. **Explicit grants.**231 covers its audited selected positive helpers. Expanded02/08/10
   and any newly selected03/05 fixtures need the same per-call owned-collection/profile
   capability audit, preserving negative cases and tenant isolation. No generic POST autogrant.
5. **Installed Node.** SDK's installed-package test uses a real Node HTTP fixture; the current
   candidate_node verifier checks bytes/provenance without executing. The separately owned
   real Core probe must use the same verified private archive/full commit/checksum, no React
   runtime or app build, actual metadata/discovery/query/CRUD/docs and real PAT identity.
6. **Scope/count freeze.** Rename/expand the closed policy and workflow inputs only after this
   mapping is reviewed. Rediscover every selected file/tag/project with the actual scope;
   user-tables has10 base cases plus its12 CHECK case=11 in Phase2. Do not reuse P1 raw counts
   or the original five-slice counts. Missing prerequisites fail before any pass; no .only,
   selected skip, retry, guessed count or incomplete secret inventory is acceptable.

## Exact operation-owner projection design

Keep global KN_PHASE=2 and KN_SLICES unset/forbidden. Do not change default full-phase
sliceBuilt or JSON:API behavior. Extract the existing SLICE_OF classification into one pure,
framework-free helper used by conformance; add tested exact method/path ownership for current
config reads(08), definitions reads(10), catalog(if explicitly listed,09) and formula-checks(16).
The generated Protocol table remains the operation universe; never keep a second route list.

The milestone planner derives a closed test-only operation scope from its reviewed slice set
and raw manifest hash. Pass that proof only to the conformance test process; reject arbitrary
subsets, unknown/draft owners or inconsistent scope. Ambient operation-scope overrides must
be refused by the official host/list tooling so they cannot shrink a complete phase gate.
The shared helper returns every operation whose owner belongs to that exact declared scope.
Generate per-operation cases and every aggregate loop from the SAME projection before --list;
there is no selected11 case to skip and no aggregate accidentally probing it. Default mode
without this explicit milestone proof keeps the original whole-phase operation generation.

Retain the projected operation IDs/owners, omitted contract-only IDs/reasons and source-table
hash with milestone evidence. Frozen discovery/result binding must match the projected case
IDs and tags on both topologies. Reject an operation missing an owner/resolver rather than
silently dropping it; ensure each declared slice still has eligible real cases per topology.
Canaries must prove default full-phase equivalence, complete selected-owner closure, draft11
absence from per-operation AND aggregate paths, tampered/missing scope rejection, and no
KN_SLICES/selected-skip escape. This is test-tooling selection, not a new application policy.

## Rollout boundary

The renamed expanded milestone can certify only the exact implemented cohort that actually
passes these native/installed/deployed jobs twice fresh per topology. Root must refresh all
source pins and native/WASM artifacts after pin-only successors, retain original evidence,
then repeat against final release pins. The Protocol first-tag notes must distinguish
contract-only11 from served APIs. No publication/tagging follows from this audit alone.
Full Phase2, unimplemented11/17–37 and the official39 execution-ordering fix remain separate.
