# Tenant authorization

P2/14 is being implemented against the approved kn-dev specification. This first increment
adds the publication state machine in `core-authz::snapshot`; it does not yet replace the
Phase 1 record gate. Object-grant runtime enforcement and the full acceptance gate remain pending.

`Generation` accepts only nonnegative JSON-safe durable revisions. `Snapshots` starts closed.
The startup/config follower observes an authoritative tenant revision, marks the tenant invalid,
then captures a build ticket. The complete compiler input must be read in one
`Db::begin_tenant_read` transaction, and the served collection/field registry must publish the
same revision/fingerprint before the compiled schema/entities/policies can be published.

A delivered change takes the maximum revision and closes admission before asynchronous work.
Publication checks the captured follower epoch, current readiness, invalidation watermark,
installed revision and exact served registry pair under one lock. Failed or older work cannot
restore admission. Request evaluation runs inside `with_current`, which checks readiness and
the resolved metadata pair while holding the read lock for the whole decision; no usable
snapshot handle escapes the gate. An observed disconnect or replay gap invalidates all tenants.
Reconnect only opens compilation: every tenant still needs a complete authoritative rebuild.

The lifecycle unit regressions cover old-build/revoke ordering, exact registry pairing,
disconnect-before-revoke and obsolete epochs, duplicate/out-of-order watermarks, safe integer
bounds and cross-tenant invalidation isolation. Repository SQL/NATS, two-replica and realtime
integration tests are still required before P2/14 is complete. They must exercise actual health
transitions, transactional revision/outbox behavior and every entry point named by the spec.
No Phase 2 tag/release is created before the full phase gate passes.

The revision input set also includes field-types and global-picklists, since they change the
served field metadata pinned with the authorization bundle. A same-revision metadata rebuild
would not order concurrent old/new builds; these dependencies therefore participate in the
same once-per-transaction row update/outbox notification. Settings and foreign tenants remain
outside this input set. This is the metadata dependency seam shared with P2/15.

The next pure compiler increment (`core-authz::compiler`) constructs typed JSON Cedar schema,
policies and entities; it never interpolates metadata names or values into Cedar source.
Collection resource types use injective UTF-8 hex names. Strict validation precedes immutable
snapshot construction. Current profile grants generate exactly the independent record actions;
read-only collection identities enter no write grant set. Missing/foreign/inactive principals deny, and
cached principal permission names do not participate. Effective platform-admin status is a
separate authenticated fact. Read partial evaluation admits only constant Allow with zero
residuals/errors; diagnostic errors also deny an apparent direct Allow.

The compiler tests compare generated decisions with p2/04 `access::allowed` over all16
object-flag combinations, all16 catalog action sets, held/missing system/global permissions,
system/data/read-only collection variants and absent/empty/present permission lists. Additional
fixtures cover missing/unknown/foreign/inactive principals, platform-admin separation, metadata
name encoding/fingerprints, apparent-Allow diagnostics and residual denial. These tests still
require successful CI execution; the compiler is not yet wired to request paths or NATS.

The record compiler follows the constant-policy identity-set contract (kn-protocol #61):
exactly four action policies consult generated Profile sets of collection UUID identities.
Separate extra system sets require the trusted platform-admin fact; ordinary grant sets never
infer it. Resource identity attributes are built solely by the compiler, with the UUID matching
the entity UID. No record values enter Cedar. This keeps policy evaluation independent of the
size of the profile/collection grant matrix while preserving every oracle case.

`core-authz::loader::load` opens its own repeatable read-only tenant transaction and reads
revision first, then all profiles/grants/catalog, collection identities, field descriptors and
user registry definitions in that same transaction. The returned `Loaded` carries both pure
compiler input and the exact user definitions for the registry publication barrier. No external
transaction can silently reduce isolation to READ COMMITTED. Private repository fixture hooks
pause after the revision read while a revoke/field change commits, proving the old input is
complete at the old revision and a new load is complete at the new one. Another fixture checks
that identical names in a foreign tenant do not enter the bound input. These additions still
need full CI execution and lifecycle wiring; no request path uses a loader fallback.

Runtime seams prepare atomic metadata/policy bundles: an internal revision/hash stamp follows
each resolved Collection, and Engine can read immutable tenant metadata through a typed source.
A request-local Pipeline/Engine clone can carry immutable verified user evidence into nested
hooks. Actor::User and Request stay unchanged; this evidence cannot elevate an ordinary API
actor or skip read-only/protected metadata guards. The shared pipeline retains no caller facts.
An interleaved-user fixture asserts that each clone retains only its own identity/admin fact.
The runtime candidates now wire these seams into production. Actual forged/missing/mismatched
evidence, concurrent caller and read-only guard tests are implemented and await exact CI;
full controller/realtime integration remains required before P2/14 completion.

## Complete approved-spec test map

This ledger covers every row in spec14 §6, including fault fixtures. `Observed pass` is scoped
to the named test/run; it never means the unfinished runtime or public acceptance passed.

| Spec rules | Repository evidence | Remaining integration / public gate |
|---|---|---|
| R1/R2/C4 | Compiler full action/flag oracle observed pass in Core68 required CI. | All verbs through Cedar-wired HTTP; public no-grant/independent-flags cases. |
| R3/C3/C4 | Oracle covers all catalog action masks, system positive grants, read-only and permission-list precedence. | Actual metadata-defined global permissions/system-object/read-only requests. |
| R4 | Same compiler decision is available for current system/object report maps. | Request-versus-me parity after sync, no-profile/admin and empty-list API cases. |
| R5/R11 | Transactional revisions/outbox merged Core67; loader concurrency fixture observed pass in Core73's failed run. | Grant/revoke/new-collection convergence on two Core and two edge replicas. |
| R6 | Compiler foreign/missing-profile tests and tenant-bound loader fixture observed pass. | Identical-name/resource-ID cross-tenant HTTP and edge cache-key integration. |
| R7/C2 | Constant partial/direct oracle observed pass. Existing query scopes remain the sole SQL seam. | Cedar-bound list/get/count/aggregate/include/history/diff/version and realtime reads. |
| R8 | Core67 transactional revision tests passed; data/log revision assertion added to pipeline fixture. | Nested/cascade/define/revert deny must preserve record/history/outbox; forged/missing evidence and protected/read-only API guards. |
| R9/C7 | Edge18 principal epoch/profile-move and refresh-failure fixtures merged green (306 tests). Core-generated tenant document stale-name/mismatch unit observed pass in Core73. | Edge current-profile API_ACCESS + matched route permission + platform policy/PAT checks, existing-token public cases. |
| R10/C1/C5 | Diagnostic-Allow, residual, missing entity/profile, integer-bound and state-machine fail-closed tests observed pass. | Inject invalid/rebuilding documents and follower loss through actual Core/edge request paths. |
| R11/C1/C5 | Core67 row-lock/revision/outbox and pure old-build/watermark/tenant-isolation tests passed. | Real config-handler duplicate/order/new-tenant/gap/reconnect and two-replica delayed-build tests. |
| R12 | No Cedar realtime acceptance claim. | Existing subscription revoke, immediate observed-loss suspension, failed/obsolete recompute and current-scope recovery. |
| C6 | Full catalog/flag oracle compares direct and partial decisions; diagnostic/residual denials observed pass. | Production ReadScope wiring and route-level assertions. |

| Mandatory fault/race row | Actual fixture / state |
|---|---|
| `revision_is_transactional_and_serializes_writers` | Core `authz_it::revisions`: initialization/rollback/dedup, concurrent writer serialization, exhaustion/settings exclusion and all compiler inputs; merged green67. Installer outbox counts assert matching revision notifications. API/apply/cascade path-specific revision assertions still required. |
| `compiler_reads_one_revision_and_matching_metadata` | `core_authz::loader::tests::compiler_reads_one_revision_and_matching_metadata_during_concurrent_revoke` and tenant isolation observed pass in73 run41578775363; full loader72 gate pending. Complete-bundle atomic publication unit observed pass in the same failed73 run. |
| `older_build_cannot_reopen_revoked_generation` | Pure snapshot delayed-build, unknown-watermark cancellation, follower-epoch and atomic metadata tests observed pass. Actual paused lifecycle builds on two Core replicas pending. |
| `out_of_order_snapshot_replies_never_lower_watermark` | Edge tenant policy client/registry delayed-reply fixture pending. |
| `current_grants_override_cached_permission_names` | Core-generated tenant document unit observed pass in73; actual edge platform-and-tenant evaluation with warm cached names pending. |
| `profile_move_rejects_pre_invalidation_rpc_answer` | Edge18 fake Core pauses real principal RPC; epoch-guard rejects old profile and failed refresh. Merged all required green. |
| `disconnect_before_revoke_denies_until_resync` | SDK33 direct observed-loss callback outage regression merged green; pure Core loss/epoch test passed. Actual two-Core/two-edge grants, requests and active realtime stream outage/reconnect/gap fixture pending. |

Public cases remain the 14 executable specs in kn-dev acceptance/authz; none is claimed passing
for P2/14 yet. No settle budget, deadline, route/body/tenant assertion or denied case is relaxed.
No production fault/debug API is added. Final source-graph exact-commit CI and the joint04+14
distribution gate remain mandatory; no Phase2 release/tag is created here.

The integration candidate explicitly wires the production Core record Engine, access stage,
common user-write hook, collection definition API, settings API evidence bridge, permission
reports and internal tenant edge-document feed to one controller. The existing settings
subscription starts as a supervised before-ready follower after its own initial-load latch;
it invalidates synchronously on observed loss and before relevant config handlers. Recovery
captures the local loss epoch before checking the connected transport and authoritative SQL,
so a later disconnect cannot be undone by an old reload completion. The tenant policy feed
checks internal-token authentication before parsing/querying and requires an unambiguous,
bounded minGeneration plus the authoritative revision head. This candidate still needs full
CI and the edge/realtime/two-replica integration rows above; it is not an acceptance result.

## Combined runtime candidate

Core76 now includes the request, metadata, current document and realtime enforcement together.
Normal row-event builders superseded by a newer observation discard publication without
reporting a global reload failure; the tenant remains closed until newer work publishes.
Full reload failures and compiler diagnostics still fail closed and cannot signal readiness.
Committed authorized write responses are built from their own committed record, with no
post-commit authorization recheck. New requests use the current epoch.

P2 startup waits for the bounded pending outbox prefix before subscribing and taking the
initial snapshot. The strict readonly startup fixture first drains migration-produced events
through the actual Relay/NATS while writable, then turns every new DB session readonly and
keeps its existing readiness/clean-exit assertions. No pending row is deleted as fixture
cleanup. Ordinary relay catch-up is the explicit P2 startup prerequisite; registry/metadata
initialization still performs no writes.

P1 anonymous/realtime control fixtures now create explicit custom profile/object grants
through production API transactions. Built-in profiles remain fixed; absence of an object
grant is never treated as read/create access merely to make an unrelated fixture pass.

The combined-runtime follow-up preserves anonymous unknown-collection404 ordering while
access to an existing protected collection still requires a caller. Tenant lifecycle input
accepts the production pipeline's matching tenant-bound resource identity, as well as explicit
platform delivery, and rejects a foreign tenant/record mismatch. This keeps a different
tenant's lifecycle transition from spuriously closing the whole follower.

Realtime queue entries now distinguish protocol controls from record notifications by type.
Known input/principal suspension closes the same epoch immediately and drops queued records;
resync is requested when a record was discarded, arrives while suspended, or fails its final
send guard. Actual loss/gap always requests resync. Required403/404 controls are retained,
including in a capacity-one queue where resync waits for the next free slot. Existing exact
realtime error/event assertions remain unchanged, with added bounded-queue and missed-event
regressions. Latest prior full run:666 passed,4 failed,1 existing skip; current CI pending.

## Runtime fault regression candidate

`authz_it::tenant_documents::tenant_policy_rpc_requires_token_minimum_and_current_authoritative_head`
uses actual Core HTTP to check token-before-parse, minGeneration validation/ahead refusal,
no request-side fill, authoritative revision and suspension checks, and unaffected tenant admission.
`authz_it::runtime_faults::two_core_replicas_close_on_observed_loss_and_recover_to_committed_revoke`
starts two production-wired Core processes on the same PostgreSQL/NATS graph, warms reads,
stops NATS, requires unavailable reads before a durable revocation, restarts NATS and rejects
any temporary successful read during recovery until both replicas enforce the revoked grant.
Both are implemented candidates awaiting their exact full CI results; the combined two-edge
and active realtime stream outage row remains pending.

`authz_it::lifecycle_builds::actual_replica_dispatchers_ignore_pending_duplicates_and_discard_revoked_snapshot_builds`
pauses two real repeatable-read loaders using a PostgreSQL relation lock after each revision
read. It runs the actual config dispatcher handlers, verifies exact pending-duplicate events
do not cancel their own builds, commits a revocation, observes a newer invalidation and
requires both obsolete snapshot builds to fail publication. Both metadata sources stay
closed until the new builds install; cached principal permission booleans cannot restore
revoked read decisions in their report maps. This fixture is implemented, CI pending.

The strengthened lifecycle-race fixture runs two actual ConfigSubscriptions and real
committed config outbox receipts. Test-only instrumentation increments at the successful
snapshot install point under the existing lock; it never influences admission or scheduling
and is absent from normal production builds. After obsolete completion, both served sources
must remain unavailable, counters must show no transient stale publication, retained stamps
cannot authorize, and actual successful-resync callbacks must remain at zero. Releasing the
queued genuine revision event permits exactly one new revoked-generation install per replica;
all four actions remain denied even with cached old principal permission booleans. A genuine
subsequent broker restart must invoke the real resync callbacks and retain that revoked
revision/hash. These stronger assertions replace delivery-return-value coupling; exact CI
and live combined topology acceptance are still pending.

### Ordinary event bursts at one committed head

Provisioning/package installs commit many config rows at one durable authorization revision.
Normal config lifecycle still invalidates synchronously for each relevant delivery. Before
recompiling it reads tenant status and authz_revision in one authoritative RR read transaction.
**Durable-head races (2026-12-25, p2/14):** a request uses `Snapshots::require_generation`
to raise its verified SQL head atomically. A matching lifecycle build keeps its ticket, and a
build below the new watermark cannot publish. Ordinary config events still supersede builds;
only the primary follower may resynchronize after loss. `settings::priority_authorization_dispatcher`
receives generation-only live events on a separate subscription, invokes the same shared
observe/apply and realtime path, and ignores reloads or an unready follower. An atomic
`ConfigRegistry::observe_unseen` avoids duplicate invalidation after publication. Identity
admissions and internal edge documents fence the actual durable head. No wait budget or
security decision changes. The next formal Phase 5 pair must verify the convergence fix.

Only an installed **complete** bundle at that exact head, with the same follower epoch and
unchanged ticket/build epoch/watermark/served metadata, can be atomically reopened. It retains
the identical immutable bundle, including full served user definitions; this is not a compiler
input-hash memo or a request-side fill. Missing/invalid head, SQL errors and unroutable status
leave admission closed. Different head performs the full SQL load and strict compilation.
`UserCollections` follows the same head for its whole-tenant reload of `field-types` and
`global-picklists` events (spec p2/31 R35): it reloads only when the head moved since its last
reload. The event stays per row. Registries still change only in these handlers.
Startup, explicit full rebuild, full reload and loss recovery always load/compile all inputs;
a pre-loss installed bundle cannot be reused in a new follower epoch.
The periodic backstop (`reloaded` on a ready follower, `Snapshots::is_ready`) closes nothing:
`TenantAuthorization::refresh` compiles each tenant again in the same follower epoch and keeps
its bundle usable until the new one publishes, so unchanged inputs keep the stamp. Every observed
loss closed the follower before its `reloaded`, so that `reloaded` still closes every tenant and
resynchronizes; an event during a refresh bumps the build epoch and the older build is refused
(spec p2/14, amendment 2026-12-02).

This relies on the existing transactional writer contract: Pipeline Config writes and package
Loader publication bump authz_revision once and enqueue its invalidation in the same SQL
transaction. Collections/fields, profile/system/object grants, permission catalog, custom
field types and global picklists participate; definition and cascading effects run through
those owning writes. User profile membership/platform grants remain fresh principal facts.
Direct SQL repair or migration is not an ordinary same-head notification contract and must
use a full lifecycle reload/restart. No grace window, ignored event, weakened minimum revision
or stale authorization fallback is introduced.

Regression coverage includes the actual post-readiness provisioning/public policy feed with
an authoritative SQL oracle and the running follower's full-build counter (the new tenants
compile once per committed head, the existing tenants never, so no full reload converged it;
the follower's wall-clock catch-up is the acceptance settle budget's, not this test's);
committed provisioning receipt replay
with a test-only full-build counter; real Pipeline revision/outbox commit and rollback; pure
obsolete-ticket/higher-head/loss/partial/metadata guards; and missing-head/current-status SQL
reads. Native PostgreSQL/NATS CI is required; formatting or metadata inspection alone is not
runtime acceptance evidence.

## Field security (spec p2/24)

Field grants (`profile-field-permissions`, `VISIBLE`, `READ_ONLY`, `HIDDEN`) compile into the same
per-tenant Cedar bundle as object grants. `core-authz::field_access` computes one `FieldAccess` per
profile and collection in that compile; Cedar's `field.read` and `field.write` policies are fed the
same sets, and a test compares them for every field. An absent grant is `VISIBLE`. A companion
column follows its parent, and a computed field is hidden with any field of its static closure.

- **Stored-value closure.** Every hook declares `reads()`. A declared stored field the caller
  cannot see, or whose collection it cannot read, closes the hook's trigger for that caller: a
  field becomes `READ_ONLY`, and `AnyCreate`, `AnyUpdate` and `Delete` close that operation with
  the uniform `403`. `/api/me/permissions` reports derived restrictions as `READ_ONLY`, so a caller
  without VIEW_SETUP sees `fields.picklist` as read-only. A caller with MODIFY_ALL_DATA and no
  READ pays this cost and can add READ.
- **Reads.** `ReadScope` carries the field set and the row conditions (and, for the run record
  scope of kn-dev spec p3/12 C6, a field reduced to its `type`: `read_scope::run_record_scope`,
  `docs/flows.md`). Hidden columns are not selected. Naming a hidden field in `filter`, `sort`, a group, a measure or `include` is
  `403`, before the grammar runs; `fields[...]` intersects. `_history`, `_diff` and `_version`
  project by field identity (`record_version.field_ids`), and write responses are projected reads,
  or a receipt for a caller without READ. A user collection's history (`data_record_version`,
  spec p2/30) reads the record through the scope first, then projects by field id with
  `scope.admits_field`, a companion by its parent's name. Version author and time are field
  values, and a platform admin's session obeys the same restrictions.
- **Writes.** The name pass in `core-api::field_gate` refuses the whole write, one error per
  restricted path. `Request::caller` is the one way an API write enters the pipeline, and an
  `Actor::User` with no admission entry is refused there. `PlatformWriter` is a closed set of
  constants; `field_access::scans` checks who uses each.
- **Definitions.** Disclosure tiers D1 to D5: outside the governance tier (any `writePermission` of
  `profile-field-permissions`), hidden fields leave schemas, `fields` rows and config reads. A
  config export is refused whole while a definition is withheld.
- **Cohesion.** Each write stamps the bundle's revision and compares it at the fence: under the
  exclusive lock on the bumping path, otherwise before commit with `FOR SHARE`. A mismatch is `503`
  and the retry runs under the new bundle.
- **Copies.** A catalog entry's `copies` lists qualified fields its route serves as stored copies;
  `HIDDEN` on one loses the permission, in `principal::read` at once and in the compile. A copying
  permission cannot gate a collection.
- **System-maintained fields.** Every supplied value is `400 systemMaintained`, null and equal
  values included, from every writer but a `PlatformWriter` that holds the field.

## Owner scope and the guest principal (spec p2/25)

Three collection attributes narrow what a caller holding a grant may touch: `ownerField`,
`ownerScope` (`ALL`, `PORTAL`) and `ownerScopeReads`. They compile into the tenant's bundle
beside object and field grants, so a write of them alone moves the revision and the outbox.
`core-metadata::owner_rules` is their validator: the owner field is `createdBy` or a `LOOKUP` to
`users`, and it can be neither deactivated nor deleted while it is named
(`INVALID_OWNER_FIELD`, `INVALID_OWNER_SCOPE`). Inside a config or package apply the collection is
written before its fields, so an owner field that does not exist yet is accepted there and judged
when its row is created (kn-dev spec p4/12 C4); a field the apply never creates leaves the
collection closed (C17).

- **The decision.** `compiler::decide` takes the `Subject` (user type, held permissions, guest)
  and the `OwnerRule` and answers a row condition or all rows, per action. `ALL` scopes every
  caller; `PORTAL` scopes only `PORTAL` callers and guests, and `VIEW_ALL_DATA` or
  `MODIFY_ALL_DATA` do not lift it for them. For anyone else each permission lifts its own action.
  A collection a module's package created (provenance `module:<id>`, `CREATED`) is not scoped for
  that module's install principals, its `custodians` (kn-dev spec p6/02 C7b): their consented object
  grants decide each action alone; every other caller, a delegated side included, stays scoped
  (`loader::MODULE_CREATED`). C24's target check treats such a target as unscoped for its
  custodian: a required reference to a row it may only read is not refused
  (`TargetDecision::custodian`, `Compiled::custodian_of`). An administrator with `MODIFY_ALL_DATA` may also grant explicit `ownerCustodian` on an `ALL`-scoped user collection to a regular profile with read access. That profile receives only its configured CRUD actions, within its organization reach. Portal and guest callers remain owner-scoped.
  The user type comes from the principal row; a value outside the closed set refuses the principal.
- **Reads** carry the condition in `ReadScope`, so counts, includes, aggregates and realtime images
  see only the scoped rows. A row with no owner is outside every scope.
- **Writes.** The pipeline's owner stage stamps a `LOOKUP` owner on create (`OWNER_MISMATCH` for
  another value) and refuses a scoped caller's change (`OWNER_IMMUTABLE`). `core_query::scope::in_scope`
  runs before `If-Match`, so a foreign row answers the `404` of a missing row on get, update and
  delete. A write outside the caller's read scope is a receipt: type and id, no `ETag`.
- **Cascades.** `BundleCascadeAuthority` judges every row of a delete's cascade set. One row
  outside the caller's delete scope, or a child collection without a delete grant, refuses the
  whole delete with the `403` that names only the root. A foreign parent answers as a missing one.

**Guests** are the built-in `Guest` profile, held by no person. A tenant has guests only while
`Guest` holds a grant: `guest_enabled` follows the compiled bundle, and `PolicyDocument.guest`
carries that to the edge, which forwards a `tid`-only assertion on `guest` routes. Today only the
routes the package marks `guest` qualify: `core.api` stays `required` until spec p2/18's ledger
carries the budgets (C23), so no production route admits a guest yet.

- **Preflight.** `guest_preflight` decides from the installed bundle, before any transaction:
  `Admit`, `Refuse` (`401`, the edge's `Missing Authorization header`, for any refusal, so a probe
  learns nothing), or `Closed`. A head above the installed bundle is `503` at once, with no wait.
  A guest refusal never takes the security lock.
- **Grants.** `GuestRules` limits `Guest` to read and create on non-system collections, and refuses
  it as a user's profile. `Portal User` and `Guest` are built-in names (`BUILT_IN_PROFILE_NAME_TAKEN`).
- **Names.** A guest's hidden and absent names are one set: reads answer `grammar::guest_names`'
  single pass, one `INVALID_QUERY` per parameter, sorted; writes answer `field_gate::guest_names`'
  one sorted `unknownAttribute` list. A required field `Guest` cannot write closes the create with
  a `400` and no pointer. Audit columns and owner fields are hidden from guests (C25).
- **Concurrency.** Guest requests count against `GUEST_KEY`, a separate limit from the tenant's.

## Collections only their module writes (kn-dev spec p4/12 C32)

`collections.writableBy` (`collection.writable_by`, migration `0084`) is `module` or absent. It is
package-only: core-metadata's `writable_by` validator refuses a write that sets, changes or clears
it outside a module's package apply (`400 WRITABLE_BY_IMMUTABLE` at `writableBy`), so a tenant can
neither mark a collection nor open a marked one.

The loader gives each marked collection its `writers` (`CollectionAccess::writers`): the profiles of
the service principals of the installs of the module whose package created it (its
`package_resource` row, `module:<id>`). In the compile, a profile outside that set enters none of
the collection's create, edit or delete sets, whatever object grant, data permission
(`MODIFY_ALL_DATA`) or platform-admin grant it holds, so such a write is `403 FORBIDDEN`. Reads
are untouched. The writers are in the bundle's input hash. `access::CollectionAccess::may_write` is the one
rule: the compile, `/api/me/permissions`, a config plan and a module's consent all ask it, so none
tells a caller they may write what the gate refuses. A marked collection whose module is no
longer installed (an uninstall that kept its data) has no writer: it stays readable and nobody
writes it until the module is installed again.

A cascade is not a caller's write here either (kn-dev spec p4/13 C2, p6/05 R1): deleting a record
the caller may delete takes its `MASTER_DETAIL` details in a marked collection with it, and clears
a marked row's reference to it. `BundleCascadeAuthority` answers `All` for such a member and
`CedarPermission` admits its delete (`HookContext::in_cascade`) and its clear (`cascade_clear`),
both read from the bundle's `writers` (`TenantAuthorization::module_written`). A direct write of
the same row stays `403`. DB test: `authz_it::module_installs::a_master_delete_takes_its_module_written_details`.

## Core collections only modules write (kn-dev spec p4/13 C2, C3)

`writableBy: modules` is a member of a core-package collection's definition
(`CollectionSpec::writable_by`, `core_model::WritableBy`), not a `collections` row: a row that holds
it is refused whoever writes it (`400 WRITABLE_BY_IMMUTABLE`, `core-metadata`'s `writable_by`
validator), so only core's own package declares one.

The loader gives such a system collection `writers` = the profiles of the service principals of
every module install (`loader::all_module_writers`). In the compile, any other profile (a profile's
object grant, `MODIFY_ALL_DATA`, a platform admin, so also a personal access token) is clamped to
read, and a writer needs an **object grant** on the collection to write: no permission list or
catalog action opens it (`grants_action`), so the consent's grant decides what each install may
do. The service-grant rule (`Grantable::of`) keeps those write bits, where it withholds them on
every other system collection; a plan's `SYSTEM_COLLECTION_WRITE` refusal and the consenting
admin's own-access bound (`CONSENT_EXCEEDS_CALLER`) skip such a collection's writes
(`CollectionFacts::writable_by_modules`).

Core's cascades are not callers' writes: `BundleCascadeAuthority` answers `All` for a member of
such a collection (`cascade_unclamped`, and `module_written` for `writableBy: module` above), so
deleting a user deletes their rows though no caller may.

**One writer per tenant** (C3, `core_modules::contributors::permissions`). An install's consent
may hold `create`, `edit` or `delete` on `user-entitlements` or `node-entitlements` (kn-dev spec
p9/11 R15: one writer for both kinds) only when no other install's consent holds such a write on
either, enabled or not. The plan reads every install in its own transaction (`store::all`), which is
the apply's, under the tenant guard, so two applies cannot both pass; otherwise the blocker
`ENTITLEMENTS_WRITER_CONFLICT` at `/permissions/objects/<n>` with `meta.writer`.

**What the one writer does to the rows** (`core_modules::entitlements`, **security path**). The hook
`Provider` is bound to `user-entitlements` (access and defaults stages): core stamps `provider`
with the writing principal's module id on every create, so a body that names `provider` is `400
systemMaintained`; an edit or delete is `403` unless the stored row's `provider` is the writer's own
module, or the body moves it; anyone who is not a module's principal, and not core's own writer
(`Actor::Platform`, the user cascade), is `403` too (the bundle already clamps every person to read,
so this is the second lock). The `Entitlements` contributor deletes the rows `provider = <module>`
in the apply's transaction when the module is uninstalled, or upgraded to a consent that holds no
write on the collection; the plan counts them in `destructive` as `{type: "user-entitlements", key:
<module id>, count}`, so the apply needs the admin's allowance. Disabling keeps the rows.

**Node entitlements** (kn-dev spec p9/11 R13–R16). `node-entitlements` (table `node_entitlement`,
a root collection: one row per org node, `values` of type `ENTITLEMENTS`) is written the same way
by the same one module, with the same `provider` stamp and uninstall delete. A node quota reads
its cap from the node's own row (R3). A tenant admin overrides a value per node through
`org-nodes.entitlementOverrides`; a writer below the root may set an override only within its
own node's cap (`core_authz::node_admin::overrides_within`, `403 ORG_NODE_OVERRIDE_EXCEEDS`).
`VIEW_NODE_USAGE` (not setup grade, delegation grantable and readable) reads `GET /api/org-node-usage`.

## Setup grade and author limits (spec p2/41)

- **Setup grade.** Every row of the permissions catalog states `setupGrade` (the package check
  refuses a row without it). All are setup grade except `API_ACCESS`, `MANAGE_LISTVIEWS` and
  `VIEW_CREDENTIALS` (`MANAGE_APPROVALS` is admin-grade, kn-dev spec p3/11 C17); kn-notify's `SEND_EMAIL` is not, `VIEW_EMAIL_LOG` is.
  `core_model::registry::setup_grade_permissions` reads the set from the embedded catalog;
  `no_ordinary_profile_holds_a_setup_grade_permission` keeps every seeded profile but the
  administrator's off it. A setup route (`area: setup`) lists at least one permission and only
  setup-grade ones (`routeSetupPermission`); the manifest keeps only a setup row's setup-grade
  names and drops a row left with none, so a row opened to a member by SQL stays closed.
  `MANAGE_TENANTS` opens only through a platform grant.
- **Author limits** (`core-authz::author`). A write of `ui-views`, `ui-routes` or
  `ui-slot-assignments` by an API caller is refused `403 VIEW_AUTHOR_NOT_PERMITTED` when it places
  something the author could not do themselves: a component whose catalog row names an
  `authorPermission` they do not hold, or a component prop marked `x-kn-writes` whose target
  collection's write permission they lack (a bound target needs `MODIFY_ALL_DATA`). Only new or
  changed nodes, actions and targets are checked; a view target counts the props the target view
  binds to `$route`. Package installs and resets are trusted.
- **Reserved names and the chrome outlet** (`core-authz::views`). An API caller cannot create or
  rename a view to a name under `core.` or an embedded module's prefix (`viewNameReserved`). A
  `kn.outlet` is allowed only in a setup view, at most once; `core.chrome.setup` must keep exactly
  one, visible and outside a conditional slot (`VIEW_CHROME_OUTLET`, `core_views::chrome`).

## Runs (spec p3/06)

- **Run identity** (C2). A record tool presents `RecordGate::run_identity(tenant, actor)`: the
  run's actor, never a platform admin (`principal.platform_admin` is `false`, so the Cedar
  principal holds no `MANAGE_TENANTS`), never a guest; no `amr` (a PAT), no client, no credential,
  no prepared slot or view ceilings. `refresh_identity` reads no grant for it, `begin_write`
  refuses it, and `admit_view` answers `Reauthenticate`. Tests:
  `kn_core::authz_it::run_identity::cedar_principal_is_never_platform_admin`, the scan
  `core_authz::run_identity::only_the_record_tools_build_it`.
- **No wait** (C3). `Gate::ready` checks convergence with a zero wait for a run: a bundle behind
  the durable head is `503 DATABASE_BUSY` at once
  (`…::unconverged_authorization_is_busy_without_sleeping`).
- **Flow access** (C12) is data: `collections.flowAccess` (`…::flow_access_is_data`).
- **Acting as another user** (C17). `MANAGE_WORKFLOWS` is admin-grade ("a flow acts as other
  users"); kn-core's package grants it to the System Administrator only.

## Member flow launches (kn-dev spec p8/19)

The one place a collection's write permission is not the whole answer: a user without
`MANAGE_WORKFLOWS` may create a `flow-runs` row when the flow's `launchers` name their profile.
The access stage (`read_scope::cedar_access`) lets that one create through for a signed-in user
(never a guest, never another operation or collection); `records::CedarPermission`'s deny branch
then asks `flow_launch::decide` in the write's transaction, which refuses everything R5–R12 do not
admit (`docs/flows.md` → Member launches). A delegated request needs both sides: R7 for the
user's own profile and `MANAGE_WORKFLOWS` on the delegation profile (`flow_launch::reach`). Under
an apply the branch never runs. The member's `flow-runs` write admission keeps creates open
(`FieldAccess::launch_open` in `TenantAuthorization::subject_admissions`): the launch hooks'
declared reads of `flows`, `event-types` and `users` would otherwise close a create for a caller
who cannot read those (spec p2/24 §1). Nothing leaks: `decide` refuses at stage 1a, with one
`403`, before any of those hooks read, and a launchable flow's read names are what
`launchable-flows` serves the caller. A launcher reads their own runs only through
`read_scope::own_run_scope`, by id or as the create's answer, never as a list. Tests:
`core_authz::flow_launch::tests`, DB tests `authz_it::flow_launch`, `authz_it::launchable_flows`,
`authz_it::run_record_scope::{a_member_launch_answer_is_projected, own_run_by_id_is_projected,
another_actors_run_is_404, steps_and_signals_stay_admin}`, `authz_it::delegated::{a_delegated_member_launch_needs_both_sides,
a_delegated_member_run_records_actor_via}`.

## Delegated requests (kn-dev spec p5/01 C11, C12, C17, C21)

A request whose assertion has `amr` `delegated` is a module acting for its `sub` through the
install whose service principal is the verified `act` claim. Core decides it **two-sided**: the
caller's grants and the install's delegation profile (`tenant_module.delegation_profile_id`, a
service profile with `delegation`, held by no user) must both permit it.

- **One choke point.** `principal::delegate` builds the delegated `Principal` once per read:
  `Principal.delegation` names the principal and the delegation profile. The profile id comes from
  the install row, never from the token. The install must be enabled. Its principal must be an
  `ACTIVE`, unretired `SERVICE` user. `system_permissions` become the intersection
  (`principal::intersect`). `API_ACCESS` always holds on the delegation side. `platform_admin` is
  always `false`. A caller who is a service principal, or whose `act` is `sub`, is refused. A missing
  or disabled install, or a missing delegation profile, is `403 FORBIDDEN`.
- **Where it applies.** It is called from `caller::Authenticator::signed_in` (every settings and
  admin route), from the record gate's `caller()`, and from every re-read of the writer in a hook
  (`VerifiedUser::read_principal`, which carries `via`). It is also called from config plan, apply
  and export (`config_plan::active_principal`, `config_export::build`, `principal::read_caller`).
  `delegated::tests::no_raw_profile_read_for_delegated` fails on any new raw profile read until it
  is reviewed.
- **Views prove the caller's own profile.** A delegated caller renders no view and validates
  none: the record pages' view decision is `Denied` (`records.rs`), `GET /api/ui-views/{name}/render`
  answers `404 VIEW_NOT_FOUND` and `POST /api/ui-view-validations` `403 FORBIDDEN`, before the
  admission (`views.rs`; kn-dev spec p8/05 §10 N9).
- **The delegation profile in the bundle.** The loader compiles a delegation profile apart from
  the service profiles (`loader.rs`, `service_grants::Grantable::delegation`). A system grant
  compiles only while the catalog marks it `delegationGrantable` and it is not `platformOnly`. Its
  object grants keep what the plan admitted. `principal::delegate` reads the same rule
  (`DELEGATED_PERMISSIONS`). So a catalog change that withdraws a delegable permission withdraws it
  at the next compile on every pod.
- **Hook reads follow both sides.** A hook's declared read that the delegation side cannot see
  closes the write as it does for the caller (spec p2/24 N8). For example, a flow's run-as hook
  reads `users`, so a module that saves flows for a caller also declares `users` read.
- **The decision.** `Compiled::decide` decides the caller first. When that allows, it decides
  `delegated::side` (the delegation profile, never platform admin) and conjoins the two
  (`delegated::conjoin`). Rows, owner scope, the owner exemptions, sharing and create scope stay
  the caller's. A delegation side that denies the action denies every row. Field visibility is the
  stricter of the two (`ProfileFields::meet`, `FieldAccess::meet`, `access::load`'s
  `meet_fields`). A field is writable only if both sides may write it. Held permissions are
  `delegated::held` and `delegated::holds`. Guest admission never applies: a delegated assertion
  always names a user.
- **Every user collection** (kn-dev spec p5/14 C5). A version's
  `permissions.delegated.userCollections: {actions}` is stored on the delegation profile as
  `profiles.delegatedUserCollections` (migration `0099`, written only by `MODULE_HOST`). The loader
  reads it into `ProfileInput::user_collections`, and `compiler::grants_action` grants those
  actions on every collection with `system = false`, so a collection created later is covered at
  the next compile. It never covers a system collection, which keeps needing an `objects` entry.
  It adds no field grant, so every field is `VISIBLE` on the delegation side and each field's
  visibility is the caller's. Rows, owner scope and sharing stay the caller's as above. The plan
  bounds it by the consenting admin's data-wide permissions (`installs::grants::bound_delegated`:
  a catalog permission whose `dataActions` has each action, `VIEW_ALL_DATA` or
  `MODIFY_ALL_DATA` in the shipped catalog); field bounds (c) and (d) do not apply to it.
- **Refused outright** (C12, or a proof that reads the caller's profile in SQL): views (record
  writes and render; a config apply opens them, below), security preparation (`users`, profile grants), the generic `setting-values` route,
  module routes (`module_routes::admit`), a queued git push (`config_export::export_caller`), and
  every `amr != Oidc` rule (session-only routes, PAT mint, guards, plan approval). The PAT opt-in
  `config.apply.destructive-by-pat` is checked as `== Pat`, so it never extends to `delegated`.
- **Direct module actions** (kn-dev spec p5/16 C6). `core_authz::delegated::may_call_direct` is
  the one decision of `GET /api/module-actions` and `POST /api/module-action-calls`: the caller's
  own profile holds the action's permission (read without the intersection), and on a delegated
  request the delegation side holds it, or has `delegatedDirectActions` and the permission is
  delegation-grantable (`ProfileInput::direct_actions`, compiled by the loader through
  `delegated::direct_action_grants`). It never passes `MANAGE_TENANTS`, a flow's module task or any
  other permission check, and `delegatedDirectActions` never enters the profile's permissions. It
  is the one reviewed exception of `no_raw_profile_read_for_delegated`.
- **Flow runs** (kn-dev spec p5/16 C8). A delegated test run (`test: true`) is `403 FORBIDDEN`
  `meta.reason` `delegatedTestRun`, and a delegated retry (`retryOf`) `delegatedRetry`, whatever
  both sides hold (`core_flow_runs::hooks::delegated_launch`, `WriteError::Denied`). A cancel
  stays allowed.
- **Saved inactive** (C12, Q3). The normalize hook `delegated-draft`
  (`delegated::DelegatedDraft`, on `flows` and `scheduled-jobs`) sets `active` to `false` on every
  delegated create and update. A session activates it.
- **Attribution** (C17, C18, C21). `Actor::User.via` is set only from a verified `act`. A write
  records `data_record_version.changed_via`. The history serves the `changedVia` relationship
  exactly when `changedBy` is readable. The record event's payload carries `via`. An audit event's
  `actor.via` is stored in `audit_event.actor_via_id`. A run a delegated request starts records
  `flow_run.actor_via` (migration `0093`); its steps are decided two-sided through
  `RecordGate::run_identity(tenant, actor, via)`. When the install is disabled, the next step's
  read is `403` and the run fails. An approval answered with a delegated token writes its outcome
  with `via`.
- **Module routes** (kn-dev spec p8/06 R7, p8/05 C9). A delegated token reaches only a
  `delegatedCallers` route's `GET` that the calling install consented to
  (`permissions.delegated.moduleRoutes`), and the route's permission is decided through the
  delegated principal. The target module never sees the token: the assertion carries
  `caller.via`, and `POST /internal/modules/record-access` decides a `via` caller two-sided
  (`record_tools::principal_record_access`; the delegation side is the `via` install's profile).
  See [modules](modules.md) → Delegated reads of another module's route.

### Read-only delegated grants (kn-dev spec p8/06 R3, R4)

A module may use some permissions for a caller's reads only. The catalog flags each such
permission `delegationReadable` (seeded on `MANAGE_USERS`, `MANAGE_CONNECTED_APPS`,
`MANAGE_SANDBOXES` and `MANAGE_EGRESS`). The manifest lists the names in
`permissions.delegated.readOnlySystem` (core-modules `installs::grants`: `PERMISSION_NOT_GRANTABLE`
with `meta.reason: delegated-read` otherwise, the consent's `readOnlySystem` entry, the widening, the
consenting admin's bound). The module host stores them as the delegation profile's
`delegatedReadOnlySystem`. Each decision keeps only the names the catalog still flags and that are
not `platformOnly`.

- **Admission** (`principal::delegate`). `Principal.read_only_system` is the stored names the caller
  holds in full, less the names both sides hold in full. `Authenticator::signed_in` sets
  `Principal.read_intent` from the verified method and path: `GET`, `HEAD`, or a `POST` to a path in
  `delegated::COMPUTE_ONLY` (`delegated::read_intent`).
- **Principal checks.** `Principal::has` passes a read-only name only under read intent.
  `Principal::has_write` and `Principal::granted` never do. A write-permission check calls
  `has_write` (`config_plan`'s writability of a type).
- **Bundle.** `ProfileInput.read_only` (the loader, filtered by the same catalog) passes the
  delegation side of a system collection's `readPermission` only, never a write permission or a
  data action. `delegated::holds_for_read` is the bundle's read check.
- **`/api/me/permissions`** reports `readOnlySystemPermissions` for a delegated caller, apart from
  `systemPermissions` (`access::Grants.read_only` opens the reads in `objectPermissions`).
- **Internal principal read.** `GET /internal/principals/{tenantId}/{userId}?via=<act.sub>` answers
  the two-sided principal, with `readOnlySystemPermissions` and `via`, for kn-identity and
  kn-notify. A `via` that is no enabled install's active principal is `404`.
- The scan `delegated::tests::no_reader_merges_the_sets` lists every source that reads the set; a
  new reader fails it until it is reviewed.

### Config reads, plans and applies of a delegated caller (kn-dev spec p5/15 C6–C11)

kn-mcp's config tools reach the config read API and the config engine with a delegated token, so
the engine decides on the meet as the record API does, and never one-sided.

- **Reads** (C6). `config_api::Reach` is computed once per request in the read's own tenant
  transaction. For a delegated caller a type is readable only when the meet passes the type's
  collection `readPermission` (`access::allowed(Read)`); `…/types/{type}`, its items,
  `packaged`, `dependants`, `dependencies` and the graph's `filter[type]` answer `403 FORBIDDEN`
  (`TYPE_NOT_READABLE`) otherwise, and the graph drops the nodes and edges of unreadable types
  (`Reach::narrow`). A caller who is not delegated keeps the `VIEW_SETUP` rule. Every
  `config-types` resource serves the caller's `readable` and `writable`; `writable` is `readOnly`
  false, `allowed(Edit)` on the meet, and not a type in `delegated::REFUSED_TYPES` for a delegated
  caller.
- **One list per refusal** (C7 (c)). `delegated::REFUSED_TYPES` (`setting-values`) is refused to a
  delegated caller on every path: the record gate, the plan (`reason: "delegated"`) and
  `writable`. `delegated::PROFILE_PROOF_TYPES` (`ui-views`, `ui-slot-assignments`) is refused on
  the record routes only (`delegated::record_route_refuses`): their record writers' proofs read
  the caller's own profile. On a config apply their hooks decide on tenant data and the evidence
  pinned at admission (`VerifiedUser::pinned_permissions`, the meet), so they are opened there.
  `author.rs` reads the pinned permissions first, and a delegated write without pinned evidence
  holds nothing. `field_access::scans::apply_hooks_on_opened_types_read_the_pinned_principal` pins
  the raw-profile readers. `run_as.rs` is exempt: a delegated flow is saved inactive, and
  activation is the person's own write.
- **Reasons** (C8). Each `unwritable` entry and each `ITEM_NOT_WRITABLE` `meta.items[]` entry
  carries `reason`: `delegated`, `setting`, `permission` (decided per step action with
  `access::allowed`, object grants included; a grant row of a platform profile too), then
  `activation-needs-session`, or `read-only` for the engine's own refusal (a package, platform or
  read-only row). An apply checks writability before destructive consent.
- **Flows and schedules** (C9). `delegated::DRAFT_TYPES` (`flows`, `scheduled-jobs`) is the one
  list `DelegatedDraft` binds and the plan reads. A delegated plan whose expected row is active is
  unwritable (`activation-needs-session`): the hook would save it inactive and the apply would not
  converge. A delegated step that turns a stored active row inactive is destructive. A delegated
  apply records the install's service user in `config_apply.actor_via_id` (migration `0103`),
  served as the `actorVia` relationship, and its writes and audit events carry `via`.
- **Consent** (C10). A delegated destructive apply needs a live approval its own user made in a
  session; an approval made by anyone else is not used. `config.apply.destructive-by-pat` never
  covers it. A PAT apply keeps any approver's approval.
- **What a plan compares** (C11). With a plan in hand, a `merge` plan's visibility rule
  (`check_visibility`, `compared_kinds`) covers the types it names, its steps' and their cascade
  members'; a `full` plan, and the check before planning, covers every in-tree type. So a
  delegated merge plan is not refused for an unrelated type its meet cannot read.

## Work at a node (kn-dev spec p9/06)

Queued and continued work carries a **node context** (`kn_jobs::NodeContext`: node, assignment,
`boundAt`), made only by `bound` (the enqueuing transaction's binding, checked), `narrowed` (a node
in the transaction's reach) or `system` (the root, no assignment). Every hop (a queue job, a flow
step, a resume, a bulk batch) runs `core_org_tree::hop::check` before it acts, in a transaction
bound at the context's node: the node exists (a), neither it nor an ancestor is suspended and no
cutoff passed `boundAt` (b), the assignment is live and the actor's (c), and the node is in the
assignment's reach (d). An ended context ends the work for good (`org-context-ended: <reason>`,
`Flow.OrgContextEnded`, a bulk job's `ORG_CONTEXT_ENDED`); a resume never revives it.

- **Flow runs** are tree-scoped `node` (`flow_run`, `flow_run_step`, `flow_signal`): a launch
  binds the caller's assignment, a record run the record's node as the writer's covering
  assignment, an event run the event's node, a webhook or schedule the root; `runAs` acts through
  its nearest live assignment covering the run's node (`Flow.RunAsOutOfReach` when none). A flow
  may opt in to `runAt: root` only with a `runAs` holding a live root assignment.
- **Schedules** run at the root unless `fanOut: {nodeType}` starts one run per active node of the
  type (`jobs.fan-out.batch-size` per batch, idempotent per node).
- **Approvals, bulk jobs and documents** sit at their record's or creator's node; operation plans
  are the drafting assignment's own (`409 PLAN_MISMATCH` reason `binding`).
- **Record tools** act as the run's assignment; a root-only collection below the root is
  `Record.Forbidden` with `details.reason` `root-collection`.
- **Unfinished runs and bulk jobs hold their node** against a delete (`409 IN_USE`).

## Assignments and bound credentials (kn-dev spec p9/02)

A signed-in request is bound to one **org assignment** (the assertion's `nid` and `aid`,
`kn_service::assertion::Binding`). The caller's profile is the bound assignment's, read live in the
request's transaction (core-authz `caller`, `records`, `views::bound_profile!`, `config_plan`'s
`ACTOR`): an assignment that is not `ACTIVE`, whose node or an ancestor is `SUSPENDED`, or whose user
is not `ACTIVE`, answers `401`. The platform-admin bit needs a binding at the root
(`Binding::is_root`). The principal read (`/internal/principals/{tenantId}/{userId}`) takes
`?orgAssignment=<uuid|root>`; `/api/me` names `orgAssignment` and `orgNode`, and
`GET /api/me/org-assignments` lists the caller's live assignments.

- **Writes** of `org-assignments` need `MANAGE_USERS` or `MODIFY_ALL_DATA`; they are prepared as a
  profile write (the admin lock and the commit's `LAST_PLATFORM_ADMIN` minimum,
  `records::UserWritePlan`). On a root row, `users::RootAssignmentHolders` keeps spec p1/06 C23: only a
  platform admin changes a platform-admin grant holder's root assignment.
- **Readers of `platform_user.profile_id`** are classified (`kn_core::scans`): the caller's profile
  reads the bound assignment; "who holds this profile" reads `org_assignment` at any node
  (`profiles::BuiltInProfiles`, `409 REFERENCED_RECORD`); tenant-wide authority keeps the projection,
  which is the live root assignment's.
- **PATs** are bound at mint to the minting assignment (self-service) or to the root or a named
  assignment of the owner (admin route); removing or suspending the assignment revokes them
  (`pats::revoke_bound`), and a node's suspension enqueues `org-node-pat-revoke`
  (`core_org_tree::node_events::PatRevoke`), which revokes the subtree's PATs in batches.
- **Realtime**: the hub recomputes a tenant's sockets on `kn.inval.org-node.>` as on
  `kn.inval.principal.>`; a socket whose assignment stops being live closes `4001`.

Tests: `authz_it::org_assignments`, `authz_it::federated_users::auth_methods_lockout_is_kept`,
`org_tree_it::assignments`, `realtime::it::{a_suspended_assignment_closes_the_socket,
a_node_event_recomputes}`, `schema::tests::{profile_id_has_one_writer,
another_trigger_cannot_write_profile_id}`, `scans`, `wiring::tests::agent_tiers_match_the_write_permission`.

## Node administration (kn-dev spec p9/07)

A caller bound below the root administers its subtree through the `subtree-admin` operations of
kn-protocol's `openapi/core/org-admin.yaml`, `core/tokens.yaml` and `identity/*.yaml`. The tree gate
records the matched scope (`tree_gate::admitted_scope`); a `delegated` caller is refused on every
`subtree-admin` operation (`403 FORBIDDEN`, `meta.reason: delegated`, R31). Node admin is
`core_authz::node_admin` (`admits`, pipeline hooks `node-admin` on `users`, `org-nodes`,
`org-assignments`) and `read_scope::node_admin`:

- **Permissions** are the bound profile's, read on the assignment, never `platform_user.profile_id`
  (R2): `users` and `org-assignments` need `MANAGE_USERS`; `org-nodes` reads `MANAGE_ORG_TREE` or
  `VIEW_SETUP`, writes and `org-node-types` `MANAGE_ORG_TREE`. `MODIFY_ALL_DATA` administers nothing
  below the root.
- **Reach.** `org-nodes` are read in the binding's subtree and written strictly below it
  (`403 ORG_NODE_NOT_BELOW`; a parent out of reach is `400 orgNodeNotInReach`). `users` are read as a
  directory: users with a live assignment in the subtree, with `DIRECTORY_FIELDS` only.
  `org-assignments` are `treeScope: node`, `treeReads: down` (migration
  `0133_delegated_node_admin.sql`): a binding reads the subtree's rows and, through
  `app.current_user_id` (`kn_db::NodeBinding::node_of_user`), the caller's own rows at every node.
- **The ceiling** (R5, R6): a node admin grants only a profile its own profile lists in
  `profiles.assignableProfiles`, whose permissions its own hold, and whose own ceiling is within its
  own: `403 PROFILE_NOT_ASSIGNABLE` at the `profile` relationship, `meta.reason` `not-listed`,
  `exceeds-permissions` (`meta.permissions`) or `exceeds-ceiling` (`meta.profiles`).
  `GET /api/assignable-profiles` lists the caller's set.
- **Owned users** (R8–R10): account changes (`firstName`, `lastName`, `locale`, `timezone`,
  `status` `ACTIVE`↔`INACTIVE`) need every live assignment of the user strictly below the binding
  and no service or platform-admin user: `403 USER_NOT_OWNED`. A node admin never changes itself or
  its own assignment (`403 NODE_ADMIN_SELF`) and never creates a user except by invitation.
- **Suspensions** a node admin makes record their node (`suspended_by_node`,
  `deactivated_by_node`); only an admin at or above that node undoes them (R12).
- **Invitations** (`POST /api/org-node-invitations`, `core_authz::org_invitations`): an existing or
  new user gets an assignment at a node in reach with a ceiling-checked profile, written as
  `PlatformWriter::ORG_INVITATIONS`, `org_node_invitation` row, audit `org-node-invitation.sent`,
  limit `org-tree.invitations.max-per-hour` (`429 INVITATION_LIMIT_EXCEEDED`). The internal read
  answers `existingUser`: kn-identity mails a `PENDING_ACTIVATION` user the invitation created a
  link that activates it, through `core_identity_data::signin::activate_invitee` in its
  redemption transaction, and brands the mail at the invited node (R22, decided 2026-12-13).
- **Branding** (R28–R30): `/api/admin/setting-values` is `subtree-admin`. A node admin writes,
  reads and deletes `org-node` values of definitions marked `nodeAdminEditable`, at its binding node
  and below, with the definition's write permission held by its bound profile
  (`core_settings::node_admin::check_write`; another scope or key `403 FORBIDDEN`
  `meta.reason: nodeAdmin`, a node out of reach `400 orgNodeNotInReach`). A key with
  `nodeAdminChoices` takes only a name the effective choice list at that node holds
  (`400 notAChoice`); `GET /api/setting-choices` lists them (`.claude/docs/settings.md` → Node
  admins).
- **Tokens** (R27): `/api/admin/users/{userId}/tokens` lists and revokes only tokens bound strictly
  below the binding, of a user in the directory; minting stays `root-only`.
- **kn-identity** asks core's admission for every other-user branch
  (`core_authz::identity_security::decide`, `schemas/internal/identity-security.v1`), so its MFA,
  federation, device-session and delivery routes follow the same ownership (R24, R25).
- **UI**: `ui-routes.nodeAdmin` routes (`core.org.*`) are the only setup routes a non-root manifest
  lists (`ui_manifest::at_binding`, R35), and a `setup` view renders below the root only as the
  target or chrome of one of them (kn-dev spec p9/13 R2, `views::Views::offered_at_node`).
- **Definitions** (kn-dev spec p9/13 R4): below the root, `GET /api/collection-definitions[/{name}]`
  serves a `root` collection only when the tree table tags its `GET /api/<name>` `subtree-admin`
  (owner core) and the bound profile holds that collection's read permission
  (`node_admin::definition_served`); `users` is served projected to `DIRECTORY_FIELDS`
  (`node_admin::member_fields`), the fields 07 R17 lists. Today that opens `org-nodes`,
  `org-node-types` and `users`.
- **Child counts** (kn-dev spec p9/13 R7): `GET /api/org-nodes/_aggregate` is a literal
  `subtree-admin` operation. Below the root it is a count (`node_admin::aggregate_count_only`,
  through `Gate::aggregate_refused`): `groupBy` among `parent`, `nodeType`, `status`; `filter` with
  `eq`, `neq` or `in` on those and `id`; any other parameter (a measure, `timeBucket`, `timeZone`,
  another field, `ancestorsOf`/`descendantOf`, `page`) is `400 INVALID_QUERY` at itself. It reads
  as `GET /api/org-nodes` does (`MANAGE_ORG_TREE` or `VIEW_SETUP`, else `403`; the subtree only);
  a delegated request is refused by the gate. A root binding keeps the generic `_aggregate`.
- **Trees** (kn-dev spec p9/13 R3): `ui-hierarchies` is `treeScope: root-write` (migration
  `0190_ui_hierarchy_root_write.sql`): every binding reads tree definitions, only the root writes
  them (`403 ORG_NODE_READ_ONLY`). A level filter may use `{"$user": "orgNode"}` (the binding
  node's id) on `org-nodes`' `id` or a lookup to `org-nodes`, with `eq` or `neq` (core-views
  `relative`, `invalidToken` elsewhere); a menu count refuses it.

Tests: `core_authz::node_admin::tests` (`org_node_aggregate_is_count_only`),
`core_authz::collections::tests::definitions_follow_the_tree_table`,
`core_authz::views::tests::setup_view_at_a_node_needs_an_offered_route`,
`core_views::relative::tests::org_node_placements`, `core_metadata::menus::tests::org_node_token_refused`,
`core_authz::tree_gate::tests::literal_operations_are_subtree_admin`,
`core_authz::identity_security::tests`, `core_settings::definitions::tests::{node_admin_editable_needs_org_node_scope,
packaged_marked_keys, node_admin_choices_names_a_list_setting}`,
`core_settings::node_admin::tests::a_node_admin_sees_marked_values_in_reach`, DB tests
`authz_it::node_admin` (`a_node_admin_brands_its_reach`, `a_value_outside_the_choices_is_refused`,
`choices_follow_the_node`); black-box
`acceptance/org-tree/tests/node-admin.spec.ts`, `node-invitations.spec.ts`.

## Offboarding (kn-dev spec p9/12)

Offboarding a subtree is root-only: the routes of `openapi/core/org-lifecycle.yaml` are tagged
`root-only`, so a node admin gets `403 ORG_NODE_NOT_ENFORCED` from the tree gate, and the caller
needs `OFFBOARD_ORG_NODES` (System Administrator holds it; setup grade, never delegation- or
service-grantable). `MANAGE_ORG_TREE` alone is refused.

- **Start and cancel** admit a PAT (R58). The start records the requester's user and assignment
  (`requested_assignment_id`: the bound assignment, else the user's root assignment).
- **The export is the requester's alone** (R35): the manifest, the parts and the early erase are
  served only to the requester at its assignment in a signed-in session (`amr` `oidc`, not
  delegated; else `403 OFFBOARDING_NEEDS_SESSION`); anyone else, another System Administrator
  included, gets `404`. Every fetch is audited (`org-node.export-downloaded`) before the body is
  sent. The export job reads each content through the record read as the requester, so the
  export holds no more than the requester may read; a row or field it may not read makes the
  manifest incomplete (R33) and the confirm `409 EXPORT_INCOMPLETE`.
- **Confirm and resume** are the requester's, in a session, with the fetched manifest's digest
  (R39, R45): another caller is `403 FORBIDDEN` `meta.reason: requester`.
- **Writers.** The purge runs at the root under the labelled binding `org-node-purge`
  (`scans::root_bindings`); it anonymizes users as `PlatformWriter::ORG_NODE_PURGE` (scope: `users`
  updates), which `users::GrantHolders` admits as it does `FEDERATION`, and it refuses to anonymize
  a grant holder. A provision writes the template's node settings as
  `PlatformWriter::ORG_NODE_PROVISION` (scope: `setting-values` creates), since R3 checked the
  template's author at save.
- **Composed calls.** A provision's node and seeds go through core-api's record entry as the
  caller (`Origin::Composed`); a composed call gets the node-admin exemption the HTTP route has.

## Relationship reach (kn-dev spec p10/10)

- **Extra nodes.** `org-assignment-nodes` (table `org_assignment_node`) adds nodes to one
  assignment's reach: the bound node's subtree plus the subtree of each live extra node
  (`expires_at` null or future, node not under a suspended node). `access: read` widens reads;
  `access: write` widens reads and writes. RLS only: `kn_db::policy::extras_expression` is the one
  text (policies, `NodePredicate::extras_on`, `core_query` reach conditions, `core_org_tree::reach`
  and `placement` writes). The reach is read per request from the database, never carried in a
  token; a write drops the user's principal entry (`kn.inval.principal.<userId>`).
- **Policies.** Every `treeScope: node` table has `org_node_reach` (extras in USING and CHECK) plus
  `org_node_reach_update` and `org_node_reach_delete` (migration 0302; user tables through
  `DdlOp::ReplaceTreePolicies`). `org_assignment_node` has no extras branch of its own.
- **Approvals only.** A `{reach, subject}` approver entry resolves a `reach-relations` item to users
  and counts them as covering a node through `core_org_tree::hop::covering_with_extras`; a `runAs`
  run keeps `hop::covering` (own assignment subtree only). A reach relation's collection is
  `treeScope: tenant` (`reachRelationScope`), read in the caller's transaction, at most
  `reach.resolve.max-rows` rows (`REACH_TOO_WIDE`), `activeWhen` evaluated in the application.
- **Limit.** `org-assignment-nodes` is written by root-bound callers only (system collections below
  the root are refused); `org_assignment` is read in the bound subtree only.

## Reports (kn-dev spec p11/01)

A report runs as the person who reads it. It has no access of its own:

- **Every collection it touches is read through that caller's `ReadScope`**, one access decision per
  collection per run, inside the statement that groups the rows. A total never counts a record the
  caller could not list.
- **`CREATE_REPORTS`** admits a caller to the check and preview routes and grants no data. Core seeds
  it on the profiles that hold `GENERATE_DOCUMENTS`, not on Portal User, Minimum Access or Guest.
  A guest is `401`.
- **Names are not told.** A hidden field, a closed collection and a name that does not exist get the
  same problem (`REPORT_FIELD_UNAVAILABLE`, `REPORT_COLLECTION_UNAVAILABLE`) in the same words. The
  check reads no record and gives no estimate.
- **A delegated caller** is decided on the meet of the person and the assistant; the two paths are in
  `COMPUTE_ONLY` (`delegated.rs`), so a read-only token may call them.

What each kind of hidden value does to a table is in [`query.md`](query.md) → Reports.

## Sharing (kn-dev spec p11/02)

A system collection may declare that its rows have an owner who chooses who else opens them
(`core_model::sharing::SharingSpec`): `sharing: {owner, shares, createPermission, sharePermission,
editable}`. `reports` is the first. No code names `reports` to decide access.

- **Who opens a row** is one condition, `Condition::Shared`, which only `core_authz::sharing` makes and
  the read scope carries: a row without an owner (internal members only), the caller's own, or one
  that a share names them in, by their user, by the profile of the assignment they work in, or by the
  org node they are bound to (`includeBelow`: a node above theirs too). A share with a node never
  reaches a portal user. Lists, reads, includes, counts and search all ask it, for administrators and
  holders of `VIEW_ALL_DATA` as for anyone.
- **Who writes one** is `sharing::judge`, never the read condition:

  | Row | Create | Change | Delete |
  |---|---|---|---|
  | owned | `createPermission` | the owner; a person with an `edit` share, `editable` fields only; both while they hold `createPermission` | the owner, never through an assistant or an app |
  | without an owner | never by a request | `writePermission`, at the root | `writePermission`, at the root |

  A row the caller cannot open is `404`, one they can open and not change `403`. Below the root a node
  writes owned rows alone: the write checks of `root-write` collections admit a `sharing` collection
  and its shares, `judge` answers `403 ORG_NODE_READ_ONLY` for a row without an owner, and kn-db's
  `org_root_write_*` policies hold the same line in the database.
- **The owner changes only through `POST /api/report-transfers`** (`Request::transferring`, which a scan
  keeps to that route): publish needs the owner and `PUBLISH_REPORTS`; taking a row out of the workspace
  `PUBLISH_REPORTS` and `CREATE_REPORTS`; any other hand-over `MANAGE_REPORTS`, at the root.
- **An owned row is not configuration**: no config tree, export, plan, version, `ConfigChanged`, setup
  audit or `record.*` event. The one question is `Collection::is_owned`. While a person owns a row,
  its versions from when it was the workspace's answer `404` (`Engine::unowned`).
- **A share gives away the report, never data.** A run reads as its reader. A reader who may not see
  something the definition names gets the page made for them and `definition: null` with
  `meta.definitionWithheld`; `definition` is in no list, include, filter, sort, fieldset or version. A
  definition that no longer passes the check is withheld too, and a parameter that only a condition on
  a hidden field uses is on no page (`Checked::withheld`).
- **Earlier versions are the owner's alone** (kn-dev spec p11/04 R6–R8): an old definition may name what its owner
  took out before sharing. `GET /api/report-versions` and `…/{id}` answer the owner, and for a workspace report the
  holders of `PUBLISH_REPORTS` at the root; anyone else, an editor and an administrator included, gets the `404` of a
  report that is not there. Only the person themself: a connected app, an assistant or staff acting as them is `403`.
  The rows are in no collection, so there is no list, export, search or history over them. A transfer of any kind
  leaves the present version only, and erasure deletes them.
- **A run in the background** has the identity of the person who asked for it, read again when it starts
  (`RecordGate::bound_run_identity`), and asks again whether they may open the report. A delegated
  caller runs live only.
- **A report as a file** (kn-dev spec p11/05 R14–R19): `EXPORT_REPORTS`, and for rows of records also
  `EXPORT_RECORDS`; without the second they are left out and the file says so, and a report of nothing else is
  `403`. A data set grouped by a unique field counts as rows of records (`core_reporting::sound::Sound::records`).
  Only the person themself asks for one and reads one: a connected app, an assistant or staff acting as them is `403`,
  an administrator `404`. Every read checks again the file's person, what they could see when it was made (the
  fingerprint of a kept result) and both permissions. `GET /internal/report-files/{tenantId}/{id}/content`, for
  kn-notify, rebuilds the person from the file's own row, runs the same checks, and answers one `404` for every refusal.
- **A report on a schedule** (kn-dev spec p11/06) is read as each of its recipients, while nobody is there:
  - The job acts for no one. Each message is made in the identity of its recipient at one place
    (`calculations::acting::acting_at`): the place they used last, the schedule's place for its owner. Whether they
    may open the report, `EXPORT_REPORTS` and `EXPORT_RECORDS` are asked then, and again each time kn-notify fetches
    a file.
  - **A condition is an oracle** for whoever writes the report and the line. So an owner never learns what became of a
    message with another person's own figures: every one reads `handled`, but for what no record decides (`stopped`,
    `switchedOff`, `left`, `noAccess` for whoever keeps the report), and no time, count or pause gives it away.
  - **A copy** (`data: copy`) is the owner's own view, sent to people who may not open the report. It needs
    `SEND_REPORT_COPIES` and `EXPORT_REPORTS` (rows of records also `EXPORT_RECORDS`) when it is saved, at each run and
    at each fetch, and a confirmation by the person themself: a hash of the definition, recipients, values, files and
    line. Anything else, an editor's change included, pauses it. An outside address needs its domain in
    `reports.copies.allowed-domains` at each message.
  - No seeded profile holds `SEND_REPORT_COPIES`. `MANAGE_REPORTS` stops any schedule
    (`/api/admin/report-schedule-registrations`) and can neither start nor read one.
- **A figure from a few minutes ago** (kn-dev spec p11/07 R5, `reports/reuse.rs`): only for the person it was made
  for, and only while the fingerprint of their access is the one worked out now, in the snapshot of the request. The
  key (values, day, zone, language, limits) says that it is the same question and decides nothing about access. For
  one who acts for the person nothing is kept and nothing is reused. An erasure counts up `report_result_epoch`, so a
  run that read before it keeps nothing.
- **Reports in flows** (p11/07 R15–R18, `reports/report_tools.rs`, `reports/schedules/flow_sends.rs`): both tools act
  as the run's person at its node, over workspace reports, and need flow access `read` on every collection whose fields
  the report reads. `report.run`'s figures stay in the flow's run for whoever may read that. `report.send` tells the
  flow the run's id and nothing else, now or later. A run someone started through an assistant or app sends nothing.
  A copy needs `SEND_REPORT_COPIES` of the run's person and a flow that names them as `runAs`: saving such a flow already
  takes a superset of their access (`run_as`), so nobody mails another person's figures by starting a flow.
- **Reports in packages** (p11/07 R19, `reports/packaged.rs`): written with no owner, as the person who installs, who
  needs `PUBLISH_REPORTS`, to remove one too. A definition is checked as them. A dotted name is written by that
  module's own install alone (`reports/rules.rs`).
- **`GET /api/admin/report-usage`** (`MANAGE_REPORTS`, the root): runs, failures and times by report. Never who ran
  it or with which values, and no count of people below three.
- **`GET /api/admin/report-registrations`** (`MANAGE_REPORTS`, the root) says that every report exists,
  with its name and owner and no content. `GET /api/report-grantees` (`SHARE_REPORTS`) finds active
  people, profiles and nodes by name; below the root only people in the directory of the caller's
  node, the nodes in reach and no profile.

## Formulas over related records (kn-dev spec p8/40)

A formula reveals only what its reader could read directly. Two decisions, both made for the caller:

- **From definitions** (`field_access`, the closure of p2/24's contract §5.1): a caller who may not
  read the target collection, or any field on a path, gets no formula field, no expression and no
  error. The same closure closes a write whose validation rule reads such a field. A delegated
  caller's two sides must both hold it; a guest needs the target opened to guests.
- **From rows** (`core_api::related`): the target rows are read with the caller's `ReadScope` on the
  target, the decision `GET /api/{target}/{id}` makes. A row outside it is `RELATED_NOT_READABLE`,
  also when the branch that names it would not run, so which branch ran is not told. A rule over such
  a row is `403` `ruleSourceHidden`. A platform writer reads as the platform.

An author can only name what they may read (`UNKNOWN_FIELD` otherwise). A collection that the same
write creates is not in the pinned bundle yet, and is the author's to read
(`Admissions::can_author_over`, `AdmissionSource::knows`): the write holds the revision fence.
