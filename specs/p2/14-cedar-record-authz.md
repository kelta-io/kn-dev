# P2.14 — Tenant Cedar compiler and record authorization

> **Status:** ⚪ Draft — extracted for Craig and the security reviewer bot; not approved or built.
> **Security slice:** kn-core `crates/core-authz/**`, kn-edge authorization and internal clients,
> kn-protocol authorization contracts. The Phase 2 green-CI merge exception does not mark this
> draft reviewed. Obtain spec review before implementation; do not merge this draft unreviewed.
> **Repos:** kn-core, kn-edge, kn-protocol, kn-dev · **Extractor session:** parallel
> `authz_spec` agent, 2026-11-02 · **Implementer session:** must be a different session.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.

Reference paths: `W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `G/` =
`kelta-gateway/src/main/java/io/kelta/gateway/`, `H/` =
`kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/`. The existing Next access
model is [p2/04](04-profiles-permissions.md#access-model); read scopes are
[p2/03](03-query-breadth.md). Cedar's [authorization rules](https://docs.cedarpolicy.com/auth/authorization.html)
and [validation](https://docs.cedarpolicy.com/policies/validation.html) are the language authority.

## 1. Scope

Inventory rows: `core.authz.policy-sync`, `core.authz.record-authz`. Also closes the **object**
enforcement portion of `core.authz.profiles`; field enforcement keeps that row open until 24.

Compile tenant profiles, object grants, permission catalog `dataActions` and collection
metadata to strictly validated Cedar. Enforce those decisions in process on the record gate,
metadata write hook and every read-scope consumer already built: list/get, include, aggregates,
metadata history/diff/revert and realtime. Replace Phase 1's permission-only authorization with
p2/04's access model. Preserve platform route policies and add tenant-bound edge policy sets.
Add `@p2-14` cases to `acceptance/authz/`; the full gate runs these on both topologies.

Dependencies 03/04 are merged. **04 and 14 must reach the same candidate distribution**: do
not roll out writable object grants while requests ignore them. No tags/releases until all of
Phase 2 passes its gate.

Out of scope: field visibility (24), owner predicates/caller types/guest access (25), field
protection (21), user-record history (30), custom rules/groups/shares/masking/delegated admin
(`later`) and simulator/preview-as (Phase 8). No Cerbos compatibility API, policy-editing API,
permission simulator, policy sidecar or new operator toggle that disables authorization.

### Decision contract

For an authenticated ACTIVE user with a profile, action is one of `read`, `create`, `edit`,
`delete`. Compile **exactly** p2/04 `allowed`, in this order:

1. A read-only collection forbids every write, even with an object grant or global permission.
2. A positive object-grant flag allows that action. False is absence of a grant, not a forbid.
3. On a system collection, an absent permission list allows; a present list requires any held
   name (`readPermission` for read, `writePermission` for writes). Empty present list denies.
4. On a data collection, any held catalog permission with that action in `dataActions` allows.
5. Otherwise deny. No implication between actions; create/edit/delete do not imply read.

`MANAGE_TENANTS` is the effective platform-admin grant, never a profile flag. It does not
implicitly grant data CRUD. `Actor::Platform`/`PlatformAdmin` are trusted internal pipeline
actors under the existing typed elevation rules; a user token cannot choose an actor. API
users never bypass read-only, protected-record or other metadata guards.

### Compiler and policy snapshots (recommended design)

- One immutable compiled snapshot per tenant contains schema, entities and policy sets, with
  a deterministic input fingerprint. Generate from a consistent `TenantTx` read of profiles,
  system/object grants, permission catalog and served collection metadata. Read no foreign
  tenant rows; key all caches by `TenantId`, never profile UUID alone.
- Generate a deterministic strict Cedar schema from the served collection metadata. Declare
  principal/profile/tenant entities, record actions, and collection resource types/identities.
  Mapping collection names to schema identifiers must be injective and escaped; never splice
  untrusted names or values into Cedar source. All generated policies must validate strictly.
  Current grants depend on collection identity, not arbitrary record attributes; do not expose
  unused field values to Cedar. Slice 24/25 extends the schema when those policies need them.
- Reserve `Group` and a typed share relation with empty membership. No rule grants access
  through them in this slice; absence must not accidentally widen a collection.
- The compiler is a pure function of the snapshot, not SQL or NATS. Unit-test its Cedar
  decisions against p2/04 `access::allowed` for the cross-product of flag combinations,
  missing profiles, system/data/read-only collections and catalog actions. This oracle is a
  test, not a second runtime authorization path. `/api/me` reports the same snapshot/model.
- Startup loads tenant snapshots before readiness. Later cache mutation occurs **only** in
  `ConfigChanged` handlers for profiles, system/object grants, permission catalog, collections
  and fields, plus the existing `reloaded`/gap backstop. A new tenant is compiled by its config
  lifecycle delivery before becoming usable. No request-side cache fill and no writing-pod-only
  refresh. A platform enumeration opens distinct `TenantTx`s; no cross-tenant data query.
- A relevant delivered change invalidates that tenant's usable generation before rebuilding.
  Build from current committed data and atomically install the complete successful generation;
  duplicate/out-of-order deliveries cannot install older inputs. Reconnect/gap resync rebuilds
  from authoritative rows. Changed settings or other tenants do not rebuild unrelated sets.
- Missing/unusable snapshots and compilation, entity/request construction, partial-evaluation
  or diagnostic errors fail closed. Do not serve an older permissive generation after a revoke
  was observed. Retain it only for diagnostics, never as authorization fallback. Healthy NATS
  changes converge within the existing acceptance settle budget (default 5 s); readiness and
  reconnect tests must prove an unavailable config follower cannot authorize stale grants.
- Cedar skips an erroring policy. Therefore an apparent Allow with **any** diagnostic error is
  denied. Log bounded internal `authz.error` diagnostics; return the ordinary `403 FORBIDDEN`
  without policy text, profile contents or a credential. No permissive circuit breaker.

### Read/write integration and partial evaluation

`core-authz::read_scope` remains the sole production maker of `ReadScope`. The gate and the
metadata access hook use the same compiled decision, including writes reached through
`collection-definitions`, nested/cascade operations and `_revert`. A granted parent does not
implicitly authorize an independently gated child write. Existing explicitly trusted cleanup
steps keep their actor contract and transaction boundaries.

Partial-evaluate the compiled read policies for the tenant/profile/collection before querying.
For this slice every valid policy reduces to allow-all or deny: grants are collection-level.
Allow yields an all-row scope; deny yields the existing `403` at the primary collection gate.
An unexpected residual is denied and diagnosed, never silently treated as true. This is the
smallest sound row-predicate seam; slice 25 adds the typed, bound SQL conditions its owner
policies require. Do not invent a general Cedar-to-SQL parser for policies no current job uses.

Every query applies the authorization scope **before** filtering, ordering, pagination and
aggregate calculation. No post-filtering pages or count repairs. Include resolves each target
collection through its own scope: denied targets and descendants produce no included resources
and run no query, while the permitted primary data and its ordinary relationship linkage stay.
No include can be used as a permission probe for target attributes. Read scope reaches realtime
subscription and resync as well as HTTP. After a revoke, existing subscriptions must stop
emitting that collection within the same settle budget (existing p2/02 mechanism).

### Tenant-bound edge policies

Keep the Phase 1 platform set and its route permissions/API admission: object access cannot
bypass `API_ACCESS`, PAT scope or route-specific system checks. Core owns compilation; the
edge does not grow its own grant compiler. Add a tenant policy document served at
`GET /internal/tenants/{tenantId}/edge-route-policies`, protected by `KN_INTERNAL_TOKEN`, and
installed only by config handlers. It
contains the tenant identity, generation/fingerprint, generated schema/entities and validated
route policies. Extend the existing route policy contract to represent the tenant/profile
binding without accepting caller-supplied Cedar or a caller-selected tenant.

The platform and matching tenant set must both allow. The tenant set binds the active profile
and tenant to the request's authenticated principal; unknown/foreign profiles fail closed.
It does not independently reinterpret a URL segment as an object grant: Core owns the resolved
collection decision, and unknown collection routing keeps Core's existing not-found contract.
No extra remote call per request. Startup, new tenants, grant invalidation, reconnect and gap
handling follow the snapshot rules above; do not fall back to the platform set alone when a
tenant set is absent. Existing platform policy validation and its `forbid` semantics remain.
The implementer must put the new internal endpoint/schema/event contract in kn-protocol first.

## 2. Behavior to keep

| # | Observable rule | Reference |
|---|---|---|
| R1 | A profile with API_ACCESS and no grant/global data action is refused list/get/create/edit/delete of a data collection with `403 FORBIDDEN`; the detail remains `Insufficient permissions for <action> on <collection>`. | `H/CerbosGeneratedPolicyIT.java:166–171`; `G/authz/RouteAuthorizationFilter.java` object check; p1/08 |
| R2 | Each of four object flags admits only its action; a create-only user may create but may not read, edit or delete even its own record. | `H/CerbosGeneratedPolicyIT.java:145–171`; reference authz/profile-permissions suite |
| R3 | Global data actions grant exactly the catalog actions, and do not grant system-collection permissions. Read-only wins; a positive system object grant may admit without the system override permission. | `W/service/CerbosPolicyGenerator.java:250–283`; p2/04 access model |
| R4 | `/api/me/permissions` CRUD flags and actual requests agree after synchronization, including no-profile denial, absent/empty system permission lists and effective platform-admin treatment. | p2/04 Access model; reference authz/effective-permissions suite |
| R5 | Revoking or granting an object/system grant affects the existing user's token and every service replica without restart or re-login; a new collection is denied until granted. | reference authz/effective-permissions suite; `W/listener/ProfilePermissionSyncHook.java:63–83` |
| R6 | One tenant/profile's grants never authorize another tenant/profile, even for the same collection name or resource ID. | `H/CerbosGeneratedPolicyIT.java:166–182`; reference tenant scoping scenario |
| R7 | Every read path authorizes its own collection; denied primary list/get/aggregate is `403`, denied include targets yield no target attributes; page totals and aggregates derive only from scoped rows. | `W/interceptor/CerbosRecordAuthorizationAdvice.java:32–46,428–474,540`; p2/03 Access contract |
| R8 | Every write path checks its record action before writing; denied writes change no record/history/outbox, including schema definition and metadata revert. | p1/08 CollectionPermission contract; reference CRUD authorization matrix |
| R9 | API_ACCESS and existing PAT/route checks remain necessary even with full object grants. Anonymous requests remain unauthenticated until slice 25; no user-selected trusted actor. | reference authz/profile-permissions suite; p2/01; p1/10 |
| R10 | A Cedar error never turns a deny into allow; missing/invalid/currently rebuilding snapshots fail closed and do not serve stale grants after invalidation. | Next edge `authz::evaluate`; Cedar official authorization semantics; reference fail-closed intent |
| R11 | Only committed config changes rebuild the matching tenant; failed transactions do not change authorization. Duplicate/gap/reconnect deliveries converge without installing older grants. | p1/03 transactional ConfigChanged; p2/04 Events/caches; rule 3 |
| R12 | Existing realtime streams stop receiving data when read authorization is revoked; recovery uses the current read scope. | p2/02; p2/03 shared ReadScope |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Compile and evaluate Cedar in process, with strict validation and tenant-scoped immutable snapshots; no Cerbos sidecar, push API, admin password or leader heartbeat. | Operationally | ROADMAP; isolation, fewer failure modes, no single-pod policy push |
| C2 | Apply read authorization before SQL pagination/count/aggregate; denied include branches never query their targets. | yes | Correct totals/limits and no leaked target data; replaces response filtering |
| C3 | Take global data actions and system permission lists from metadata; no hard-coded System Administrator/VIEW_ALL_DATA shortcuts. | yes | p2/04 reviewed model is the source of truth; tenant/module catalogs can extend it |
| C4 | Read-only is an absolute write denial, false flags do not forbid a global positive grant, and no action implies another. | yes | Explicit p2/04 decision order and predictable independent flags |
| C5 | An observed failed/rebuilding generation denies instead of using its previous allow set. | yes, temporary refusal | Revocation must not fail open; no PDP breaker timeout that admits a request |
| C6 | Partial evaluation is constant for this slice; nonconstant policies are not accepted until a later slice supplies a safe typed lowering. | no currently supported behavior | No owner/custom/ABAC policy exists in this slice; preserve the read-scope seam without unused general machinery |
| C7 | Tenant-bound edge sets supplement platform admission; the edge does not duplicate Core's collection resolver or grant decision. | no for authorized callers | Prevent tenant fallback and avoid two independently drifting object-authorization models |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Cerbos admin/push endpoint, password, coalescing leader/heartbeat, remote batching limit and remote-failure breaker | In-process compilation replaces remote PDP; no unused network retry machinery | `core.authz.policy-sync` inventory; ROADMAP spike b |
| Custom ABAC/CEL rules and own-record restrictions | Respect Phase 2 usage boundary; owner scope is 25; custom rules are `later` | p2 README Not in Phase 2; `H/CerbosGeneratedPolicyIT.java:195–256` |
| Group/share widening and masked fields | Reserved seam only; not used enough to port now | p2 README usage re-decision |
| Permission tester endpoint and browser Cedar | Phase 8; this slice's unit oracle and real requests prove decisions | p2 README slice 38 |
| Reference endpoint-name/collection-ID inconsistencies and post-filtered totals | Replace with one resolved metadata identity and scoped SQL | `W/service/CerbosPolicyGenerator.java:192–210`; C2 |

## 5. Open questions

No unresolved product question is required to preserve the reviewed p2/04 access model.
Engineering recommendations for spec review: accept C5's fail-closed invalidated snapshots,
C6's constant partial evaluation, and C7's edge/Core responsibility boundary. The reviewer may
change them before build. This draft is **not** authorization to implement an unreviewed spec.

## 6. Test map

Public cases are in `acceptance/authz/tests/record-authorization.spec.ts`, gated and tagged by
`forSlice('p2/14')`. They are added as executable specs, not claimed passing against Phase 1 or
an unfinished Phase 2 stack. Fault injection belongs in repository integration tests, never a
production debug authorization endpoint.

| Rules/changes | Required tests | Where |
|---|---|---|
| R1, R2, C4 | no grant denies every verb; independent object action matrix | acceptance/authz |
| R3, C3, C4 | catalog global actions; system-object grant; read-only remains denied | acceptance/authz; core-authz compiler oracle unit |
| R4 | request path matches me permissions | acceptance/authz; compiler oracle unit for all input combinations |
| R5, R11 | live grant/revoke and newly created collection | acceptance/authz; two-Core/two-edge replica integration |
| R6 | different profiles remain isolated | acceptance/authz; cross-tenant identical-ID/compiler-key tests in Core/edge |
| R7, C2 | denied aggregate; unreadable include target omitted | acceptance/authz; existing p2/03 scope propagation/SQL tests with Cedar scopes |
| R8 | denied write leaves record unchanged; denied metadata history/revert | acceptance/authz; pipeline integration for nested/cascade/define/rollback outbox |
| R9, C7 | no API_ACCESS cannot reach records despite object grants | acceptance/authz; edge tenant/platform conjunction unit/integration |
| R10, C1, C5 | invalid generation, unknown principal, diagnostics with an apparent Allow, unlowered residual all deny | compiler/edge unit and outage integration |
| R11, C1, C5 | commit/rollback, duplicate/out-of-order, new tenant, reconnect/gap and cross-tenant rebuild isolation | Core config-handler integration; two-replica acceptance |
| R12 | read grant revoke on an existing subscription stops delivery | existing p2/02 realtime integration extended with Cedar grants |
| C6 | partial decision equals direct Cedar decision and p2/04 oracle; residual cannot return all rows | compiler/ReadScope unit |

Implementer uses descriptive test names for the internal rows in the PR and records actual
runs. ReadScope-constructor source guard remains; do not weaken existing route/body/tenant
checks, increase settle budgets to hide stale grants, or skip deny tests to obtain a green gate.

## 7. Contracts touched

Contract-first PR in kn-protocol before service consumption:

- New `cedar/record.cedarschema` generation contract and a schema/input example for the tenant
  record compiler (actions, entity layout, metadata-name encoding, reserved Group/share seam).
- Internal tenant route-policy endpoint in `openapi/internal/edge.yaml`, with
  `schemas/internal/tenant-edge-route-policies.v1.schema.json`: `tenantId` (UUID),
  `generation` (nonnegative integer), `inputHash` (lowercase SHA-256), `schema` (Cedar text),
  `policies` (Cedar text) and `entities` (Cedar entity JSON). Authenticated by `KN_INTERNAL_TOKEN`,
  never public-routed; 404 for an unknown tenant, 503 until a usable generation exists.
  Validate tenant/profile/generation explicitly; generated data contains no credentials or record values.
- Extend `cedar/edge-route.cedarschema` and its strict `kn-routes` copy for authenticated
  tenant/profile binding. Document bounded validated inputs and failure behavior.
- Existing profiles/grants/permissions schemas and their `ConfigChanged` subjects stay; no
  editable `policies` collection and no manually supplied policy text API. Add only an internal
  generation notification if required to tell the edge a compiled snapshot changed; it must
  use a tenant-scoped transactional ConfigChanged/outbox mechanism, not direct pod RPC.
- Record OpenAPI permission descriptions and 403 examples reflect R1–R9; JSON:API envelopes
  and record action spelling remain unchanged.

## 8. Docs to update

kn-core `CLAUDE.md`, `docs/authorization.md` (new compiler/snapshot lifecycle and all entry
points), kn-edge `CLAUDE.md` and operations docs (tenant set startup/reconnect behavior),
kn-protocol README/contracts. Update p2/04's enforcement seam, p2/03's read-scope status,
authz suite README, the two inventory rows' delivery notes and p2 README only after green
merges and acceptance evidence. Reference inventory `status` is not Kelta Next delivery state.
Do not claim the full Phase 2 gate from repo unit tests. Keep 04+14 together, source commits
for candidates, and the phase-wide tag/release hold.
