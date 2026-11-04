# P2.24 — Field-level security and system-maintained fields

> **Status:** ⚪ Draft extraction; not approved or implemented. Discovery is not runtime evidence.
> **Repos:** kn-core, kn-protocol, kn-dev; UI consumers kn-sdk-web/kn-shell.
> **Extractor:** root, 2026-11-03. Reference Java read in this session: a different implementer is required.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.

## 1. Scope

Inventory rows `core.authz.field-level-security` and `core.authz.system-maintained-fields`.
Enforce existing profile field permissions in the same immutable, tenant-scoped Cedar bundle
as slice14 object permissions, on every built read/write path. Preserve per-profile hidden
and read-only jobs and platform-owned field maintenance. Slice21 protection is an independent
ceiling: a field-level grant never makes a server-only value public. Slice25 owner scope,
masking, groups/shares, search32, user history30 and future automation are separate slices.
Later consumers must use these same typed policy/projection boundaries when they land.

Existing Next04 stores VISIBLE/READ_ONLY/HIDDEN field grants and exposes restricted fields in
`/api/me/permissions`; 14 deliberately does not enforce fields. Do not mistake that API's
visibility map, a client renderer, or post-serialization redaction for a server access gate.

## 2. Behavior to keep

| # | Rule | Reference / Next authority |
|---|---|---|
| R1 | No explicit restriction means VISIBLE; READ_ONLY allows read and denies caller writes; HIDDEN denies read and write. A field grant cannot confer collection access. | CerbosPolicyGenerator.java:115–188; Next04 field-permissions contract. |
| R2 | Apply a resource's own collection/field policy to primary and every included resource, with typed relationship identity; never infer included policy from the URL parent. A hidden relationship exposes no linkage, related link, count or included traversal. | CerbosFieldSecurityAdvice.java:108–181 and stripDenied; reference authz field-security/included-resources cases. |
| R3 | Hidden fields are absent, not null/masked placeholders, on list/get/create/update responses and sparse fieldsets. Server-only21 is always absent regardless of profile or platform-admin status. | CerbosFieldSecurityAdvice.stripDenied; Next21 draft ceiling. |
| R4 | Caller write admission applies to create and patch, attributes and relationships, and normalizes aliases before testing supplied fields. An allowed object write does not authorize a restricted field. Denial is atomic: no other value, history, schema change, outbox event or quota counter commits. | CerbosFieldWriteSecurityAdvice.java:36–145; deliberate C1 below replaces stripping. |
| R5 | Hidden fields cannot be predicates, sort keys, group keys, aggregate inputs, latest-value selectors, relationship traversal, display-label fallbacks or query diagnostics. Read-only fields remain usable for these operations when otherwise allowed. | Reference field-security.spec.ts hidden filter/sort quarantined gap; Next03 includes/aggregate; C2 fixes leakage. |
| R6 | All caller-driven query-engine users use one policy-bound read scope/write admission, including internal service callers that carry a caller, config19/20 projections, check APIs and metadata history/diff/revert. No controller-only advice or missing-caller allow fallback. | Inventory finding: service QueryEngine callers bypass advice; Next14/19/20/21. |
| R7 | System-maintained fields are caller read-only even for an administrator, SERVICE principal or PAT. Only an explicit typed platform writer may update them; absence of a principal or a raw JSON flag is not authority. Ordinary field policy still controls disclosure. | DefaultQueryEngine.java:775–813; C3 replaces implicit no-CallerContext trust. |
| R8 | Grant/metadata edits, deletion, profile movement, tenant changes and recovery follow14's generation/epoch fences. A request cannot combine a current policy with stale served field definitions. Loss or invalid compiled input refuses admission until authoritative recovery. | Next14 immutable snapshots/current metadata contract; runtime-fault tests. |
| R9 | Error bodies and bounded logs never reveal hidden values, references, defaults, forbidden schema enums or constraint details. A forbidden request's submitted field pointer may identify that submitted path; do not enumerate other hidden fields. | Next JSON:API40 and projection rule; C2 closes query oracles. |
| R10 | Realtime remains invalidation-only and subject to current record admission; it never becomes a field-value channel. Existing history/diff/revert is projected under the reader's current policy, not the historical actor's grant. A revert cannot restore caller-unwritable fields. | Next02 invalidation payload; Next metadata-history routes; C4 closes alternate paths. |

### Proposed enforcement contract (technical/security review required)

Compile field actions into14's tenant policy set, with stable collection and field UUID
identities bound to the same metadata generation. Read scope carries an opaque immutable
field-access projection; callers cannot manufacture one from `/api/me/permissions`. Resolve
requested names/references through the served definition before SQL planning, then intersect
requested projection with allowed fields. SQL projection omits denied values before they can
enter public records or serialization. Keep internal identity/ownership columns needed for
authorized query planning in a distinct nonserializable execution value; they are not public
attributes. JSON:API resource type/id remain structural identifiers, not arbitrary field
exceptions. No new rule makes user-defined audit-like names automatically visible.

For a hidden field explicitly used as a predicate/traversal/aggregate key, reject with one
uniform `403 FORBIDDEN` envelope before evaluating the predicate. Never report counts from a
query that used a denied field, silently ignore a predicate, or return a different status for
matching versus nonmatching values. Unknown-field grammar errors must not become a hidden
catalog enumeration oracle: technical review must fix observable error equivalence at each
metadata-disclosure tier, including sparse fields and include paths.

Recommended caller writes: reject the whole document with `403 FORBIDDEN` and a source
pointer to each caller-supplied restricted path (bounded by existing error limits). Merely
resending the stored hidden/read-only value still counts as supplying that field: no
read-before-compare oracle and no silent no-op. System-maintained fields retain the existing
Next validation vocabulary `400 systemMaintained`; every supplied API value, including null,
is rejected. Do not compare protected stored values to validate an API round trip. An omitted
field receives only its authorized platform default; omission does not grant write access.
Required-field failures for defaults/missing restricted fields must not disclose protected
values or produce partially committed rows. Fix ordering/error precedence in protocol tests
before implementation rather than guessing between FLS and system-maintained failures.

Platform writes require a sealed crate-owned capability tied to a purpose and tenant
transaction. Package installs, maintenance and future flows have explicit entry points with
their own validated field set; HTTP routes cannot mint or deserialize that capability.
They still run storage/coercion/validation/history/outbox rules. SERVICE and PAT remain caller
identities: they never acquire platform-write authority just because automation uses them.
The capability design and all existing writer call sites need independent review.

Projection extends to relationship linkage, included-resource deduplication, filters/sorts,
aggregates, formula inputs/results and metadata-derived defaults. A public formula must not
reveal a hidden input through its computed result, check diagnostic, validation message or
conditional error. Proposed rule: derive required-field read dependencies during compilation
and refuse disclosure/evaluation when a caller cannot read every required input, including
transitive formulas. This is not a timing/noninterference proof; bounded evaluation and
observable errors require separate adversarial tests. Formula dependency scope must agree
with16 and cannot be fixed by client-side masking.

No universal all-fields response exception for admins: object permission bypass and field
projection are different decisions. Preserve04's default-VISIBLE profile semantics; platform
admin treatment of explicit profile restrictions is a product choice below. Server-only21
and API system-maintained guards always win. Neither profile changes nor read scope widening
is performed by this spec draft.

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Recommend atomic refusal instead of silently stripping restricted write fields. | yes | Workers and integrations receive an explicit failed write instead of false partial success. |
| C2 | Uniform refusal of hidden-field query operations and transitive derived disclosure. | yes | Reference quarantine admits filter/sort leaks; projecting the final JSON is insufficient. |
| C3 | Explicit platform-writer capability replaces ambient missing-principal trust and stored-value comparisons. | yes | Prevent service-layer/API bypass and equality oracles; callers must omit maintained values. |
| C4 | Apply projection/admission to all built service/history/config/realtime surfaces. | yes | Advice-only enforcement misses noncontroller paths; later consumers inherit one boundary. |

## 4. Not ported

| What | Why / evidence |
|---|---|
| MASKED values, unmask action and masking configuration | Phase2 usage re-decision leaves masking later. Reserve an extensible visibility type; do not implement placeholders or accept MASKED writes now. |
| ControllerAdvice, permissions-disabled bypass, flat legacy write bodies | Next in-process typed scope plus JSON:API40 replaces these mechanisms. |
| Flow/scheduler implicit superuser through no caller | C3; future automation must use explicit purpose-scoped capability, not an absent identity. |
| Future search/export/history endpoints | Their owning slices must adopt the boundary; no claim they exist today. Existing metadata/config/history paths are in R6/R10 now. |

## 5. Open questions and blockers

No approval request yet. Independent security/technical review must enumerate all current
read/write consumers and prove policy/definition snapshot cohesion, expression dependency
closure, relationship/count behavior, schema disclosure tiers, error precedence and typed
platform-writer ownership. Protocol-first field action/error/scope contracts and concrete
adversarial/race fixtures are required. Do not implement from this draft.

Product decisions after that review: **Q1** recommend atomic refusal C1 rather than legacy
silent stripping. **Q2** recommend explicit restrictions also constrain a platform admin's
ordinary record session; administrative grant editing is a separate authorized action. **Q3**
recommend every supplied system-maintained value is rejected, even an equal value or null,
instead of full-record round-trip comparison. Existing Next system-field behavior must be
audited before presenting Q3 as a migration cost. Server-only ceilings and no callerless
bypass are security requirements, not optional product choices.

## 6. Test map

Draft black-box cases in `acceptance/authz/tests/field-security.spec.ts` cover primary/sparse
projection, readable read-only fields, atomic denied patches/creates, hidden predicates and
grant changes. They are not runtime results. Every broader required test below remains open.

| Rules / changes | Required tests | Where / status |
|---|---|---|
| R1,R3 | two profiles, VISIBLE default, READ_ONLY read, HIDDEN omission and no object-access widening | draft API cases; compiler field-action oracle required |
| R2 | differently restricted parent/child at each include depth, hidden to-one/to-many, sparse linkage/count deduplication | actual Next included-resource tests required |
| R4,C1 | mixed allowed/forbidden create/patch and relationship bodies fail atomically; stored values unchanged | draft API cases; real SQL history/outbox/quota rollback assertions required |
| R5,R9,C2 | hidden match/miss predicates, both sort directions, aggregate/group/latest/include and unknown-tier error equivalence | initial draft filter/sort case; remaining query-engine cases required |
| R6,R10,C4 | generic config19/20, history/diff/revert, schema diagnostics, realtime and direct service callers | per-consumer cross-path security matrix required |
| R7,C3 | caller/PAT/SERVICE/admin cannot write maintained value; sealed platform writer can; absence of caller refuses | native capability/compiler/API tests required |
| R8 | field grant revoke and profile movement across both replicas; concurrent metadata save; loss/recovery and stale build | initial grant-change API case; real runtime fault fixture extension required |
| R3,R5,R6 | formula dependency closure, check/errors/defaults, Secret<T> serialization ceilings |16/21 combined native and API fixtures required |
| C1–C4 | same observable rules on both topologies with no selected skips | full39 gate twice fresh remains unrun |

## 7. Contracts touched

Protocol field visibility/action schema and JSON:API error catalog; collection-definition and
query projection vocabulary consumed by the SDK; current events remain value-free. Preserve
04 grant resource identities and existing field references. Any new wire contract merges in
kn-protocol before implementation. No masking protocol or durable field-value event added.

## 8. Docs to update

Core authorization/query/history/config operator docs and CLAUDE.md, protocol schemas,
SDK field capability/rendering guidance, this spec and inventory links. Reference inventory
`status: complete` describes the source product; do not turn it into Next acceptance evidence.
Do not mark04 enforcement complete or whole Phase2 complete from this draft. No tags/releases.

Extraction validation: strict Node24 TypeScript typecheck passes; all five new cases discover
without load errors. The existing milestone still selects exactly its 51 authz case identities,
compared to the frozen snapshot (unchanged). Gate-list validation, 21 milestone/slice tooling
checks and 22 inventory tests pass. Inventory tests need `python` mapped to the same installed
`python3` on this host; the initial missing-command failure was environmental. No live API,
Cedar/FLS, SQL rollback or fault test was run. No security review or product approval claimed.
