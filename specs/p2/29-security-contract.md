# P2/29 — Proposed technical security contract and proof map

> **Status:** Technical proposal; independent SPEC security review **CLOSED** (2026-11-03). Craig approved product
> Q1/Q2/Q3 on 2026-11-03; those choices are settled. This annex is not implementation approval,
> a Built marker or runtime/deployed evidence. Runtime security proof remains pending.
> **Owner boundary:** extractor/design only; this session MUST NOT implement Rust for29.
> Read with [the main contract](29-view-runtime.md), including typed state/control-read semantics.

## 1. Source audit: what exists, what does not

Inspected committed Next sources, not reference implementations:

| Source identity / path | Actual mechanism and gap |
|---|---|
| SDK `0cbcce171056d22e8191ca1e7db140fbf94fe2b6`, `crates/kn-db/src/tx.rs`, `begin_tenant_with` | `begin_tenant_read` starts RR READ ONLY and executes `SELECT set_config(...)` before returning. That SELECT can establish an RR snapshot BEFORE a subsequently acquired metadata fence. Waiting for a writer and then using that old snapshot is unsound here. Ordinary `begin_tenant` is RC; its post-fence statement can be fresh. |
| Same SDK, `security.rs` | Absolute transaction deadlines, ordered tenant metadata guards and writable RC preparation/narrowing exist for17. A global UI-input fence, purpose-scoped read-only RC preparation and the proposed20 read-only RR narrowing mode do NOT exist. None may be silently assumed. |
| Core `c441dba88fb20e4ff77ba0790123c716844c346d`, `core-authz/src/runtime.rs`, `with_input` | Checks locally usable complete bundle, but takes no authoritative SQL head. It alone cannot establish SQL revision equality for a new view read. `current`/`decision` bind served collection metadata, not a view access projection. |
| Same Core, `core-authz/src/loader.rs`, `head`/`load` | Authoritative revision/status reads and full compiler loads exist. These helpers acquire their OWN transaction; calling them beneath a view transaction would require a second pool checkout and defeat pool1/same-snapshot proof. New projection must use its caller's connection. |
| Same Core, `core-authz/src/caller.rs`, `principal.rs` | Existing signed_in does a separate labelled PlatformTx grant read then TenantTx principal read. `principal::read` includes email/name and profile grant maps. Neither is the minimal same-connection view admission read proposed below. |
| Same Core, `core-identity-data/src/me.rs`, `Principal::has` | MANAGE_TENANTS comes ONLY from the current effective platform-admin grant. A profile row cannot confer it; platform_admin is not a blanket API_ACCESS/other-permission bypass. Preserve this rule. |
| Same Core, `metadata/system/collections/components.json` | `components` is tenant CONFIG backed by `component`, package-written/read-only, natural key `key`. There is no global mutable component catalog table to invent. |
| Same Core, `core-settings/src/service.rs` | Tenant settings use TenantTx pipeline; platform/tier rows use labelled PlatformTx. Reading raw `setting_platform_value` or platform-admin rows inside an ordinary TenantTx would violate this boundary. |
| Core97 review commit `1a420c3`, `core-authz/src/identity_security.rs`, `core-identity-data/src/security.rs`, migration0020 | Proposed17 current-target/coordination projection and metadata fences offer useful writer/lock machinery. Target projection is intentionally wider (email/name) and is not view admission. The reviewed commit is NOT asserted merged/qualified by this annex; its tenant/user/profile/grant writer coverage must be re-audited at implementation head. |
| Protocol `d64878b11d1e3f6d1871a0dd074e2a2a3ad9740e`, `schemas/realtime/*`, `asyncapi/realtime.v1.yaml` | Authenticated socket/subprotocol and record-only subscribe/unsubscribe/change/resync exist; no view/permission-watch message family or current-view lease exists. An ordinary member cannot be granted author CONFIG read access just to subscribe to ui-views. |
| Core `c441dba`, `core-realtime/src/{check,hub,registry}.rs`, `kn-core/src/realtime.rs` | Record scopes, scope epochs, routing and recomputation exist. They do not prove per-view admission or view revocation. |
| Shell `3538e73a99d30d215536867a2ce61ab64088f534`, `src/realtime/client.ts`, `provider.tsx` | Client reconnects/refetches collections and swaps tokens make-before-break. Provider's collectionDropped does nothing because record pages handle their own read errors. View runtime must explicitly clear its tree; keeping those record semantics unchanged is NOT a view revocation mechanism. |

The source identities above are evidence references, not a proposed qualified distribution.
Every new interface below is a REQUIRED PROPOSAL, not an existing API.

## 2. One fenced current read, minimum disclosure before definition

### Core-owned request interface

Proposed private Core entry points (semantic signatures, not implementation):

- `ViewReader.read(VerifiedRequestIdentity, ExactTenantScope, ViewName, AbsoluteDeadline)
  -> RenderBuffer | StableDenied | Unavailable`.
- `ViewReader.watch_admit(the SAME verified socket identity, ViewName, AbsoluteDeadline)
  -> PrivateWatchAdmission`; no client tenant/principal/permission bag accepted.
- `ViewReader.filter_manifest_targets(identity, bounded targets, deadline)` uses the SAME
  admission routine; a denied static view target must not leak its ref/title via the member
  manifest. Generic `/app/views/:view` remains possible without a list of private view names.

The module alone can construct `CurrentViewSubject`, `ViewAccessProjection`,
`ViewReadStamp` and `PrivateViewAdmission`; no Serialize/public constructor/cloneable
unbounded capability. It never exposes raw Tx, PlatformTx or arbitrary SQL to shell/MFE code.
Ordinary request routing verifies issuer/assertion tenant/method/path and current credential
rules first, preserving all existing credential restrictions/intersections (including PAT
restrictions where applicable); this is not a new bypass based only on a profile bit. A forged client stamp, route permission bag or cached principal cannot substitute.

The minimum tenant projection is ONE fresh SQL statement AFTER all fences are held:

- exact tenant status and authoritative `authz_revision` R;
- exact current subject exists/status/type, current profile identity/existence and17 semantic
  epochs/incarnation when available (valid profile absence is not a fabricated profile);
- current API_ACCESS and permission-catalog facts needed for this request;
- view `{id,name,active,published,area,requiredPermission,immutableConfigVersion W}` only, and,
  for a view of area `setup` (any `area` but exactly `app`), the setup-access bit of p2/41: the
  caller's type, and whether an enabled `ui-routes` row of area `setup` lists a setup-grade
  permission the caller holds. It is computed in this same statement from this tenant's rows, with
  the setup-grade names passed in as a parameter from the embedded catalog, because SQL cannot read
  it. `MANAGE_TENANTS` counts only through the guarded platform-grant read below. W is correlation
  only: a row changed by SQL does not move it (p2/41);
- authoritative tenant catalog generation C, tenant-limit generation L, global UI-input
  generation G and schema/format version, from the selected purpose-scoped observation plus fresh tenant projection below.

Do NOT fetch definition JSON, label/title/description, source names, action inputs, full
profile grants, email/name or descriptors before admission. The SQL access predicate may
compute only the exact needed permission bits; it cannot project broad global privilege rows.
Required permission must resolve to an existing compatible permission definition. For
MANAGE_TENANTS, use a CURRENT effective platform-admin fact, never a profile grant or boolean
copied from initial boot. For every other permission and API_ACCESS, no invented platform
bypass. Anonymous/invalid/inactive subject follows existing authentication401; API_ACCESS
refusal remains the ordinary global403 before view lookup/disclosure. Per-view absence,
inactive/draft/optional-permission refusal all use indistinguishable404 VIEW_NOT_FOUND. Current authoritative tenant lifecycle refusal follows the existing tenant-routing contract;
a local registry miss is not proof of absent/inactive tenant. Broken proof/missing counters/
follower loss/dependency failure is503, never a fabricated absence.

### Transaction and publication sequence

1. Start the original finite deadline BEFORE pool acquisition. Capture the verified exact
   tenant+subject/credential/session identity; no fallback tenant. Acquire only ONE connection.
2. Begin READ COMMITTED. Acquire the new global UI-input SHARED fence, then the17 tenant
   metadata SHARED fence. No row/user/last-admin lock precedes those fences. Apply the same
   absolute deadline to checkout, lock waits, every SQL statement, memory work and commit;
   shorter internal admission leases narrow it, never reset it.
3. Read the minimum projection on THIS connection. RC is deliberate: SDK setup statements
   may precede fences, but the admission statement's snapshot is fresh after a waited writer
   commits. Do NOT use default RR begin followed by a fence, nor try to switch isolation after
   setup SELECT. New RR support would have to acquire fences BEFORE its first snapshot and
   prove PostgreSQL/SDK sequencing; it is not assumed in this proposal.
4. Proposed `TenantAuthorization.inspect_view_read(SqlAdmissionHead, CurrentViewSubject,
   ViewAccessProjection, ViewInputStamp, closure)` runs only while the exact complete runtime
   bundle is usable. Require **R equals installed generation**, not merely installed>=minimum;
   SQL subject/profile matches the current compiled profile; current served metadata/input
   fingerprint, catalog/limit tuple(C,L,G), schema epoch and compatible deployment stamp all
   match. Missing profile/API_ACCESS never inherits a cached profile permission bag. Capture
   the current local invalidation ticket and follower epoch. `with_input` alone cannot do this.
5. Only after allow: load ONE definition by exact tenant+view UUID on the SAME TenantTx, from the
   live row (p2/41: a SQL edit moves no version);
   bounded bytes/nodes/refs, no record-data preload. Its access fields must still
   match the projection. Read only the current compatible compiled catalog/limits; no request-side load,
   recompile, refresh, stale policy, last-good bundle or whole-bundle input-hash memo fallback.
6. Before producing the fully buffered reply, recheck the captured runtime ticket/epoch and
   complete stamp in a synchronous current-bundle guard. No await/DB call inside a registry
   mutex closure. Commit the read transaction within its original deadline; on failure discard
   the buffer. This is a read's linearization point, not permission to stream an old tree after
   a later observed invalidation. Every await must be followed by current-ticket checking.
7. Return an authorized opaque view UUID plus W, `contentHash` and the exact source stamp as response meta;
   natural-key reuse after delete cannot make an older UUID/version match a new view. These
   fields are correlation/integrity data, never capabilities. Reply private no-store. If any conditional304 support is retained, it must run this entire
   admission protocol first; W/ETag/version strings are never bearer capabilities. Initial
   implementation may simply always return200/404/503 and forgo304.

R is the existing14 compiler head. C/L/G and W are additional authoritative admission inputs,
not permission to assume14 currently versions them. Definitions may be read uncached after
admission; C/L/G belong to a complete lifecycle-published view-input bundle. W is the exact
ordinary config version, not an in-memory counter. All relevant writer versions must advance
transactionally, with outbox. The main spec's head-advancement obligation applies to this
WHOLE tuple; a new input cannot remain unversioned because it was absent from14's compiler.

SQL/current-bundle equality prevents a slow consumer from reading a newly revoked subject
through an older still-locally-usable bundle while its NATS notification is delayed. Shared
fences prevent metadata writers crossing the multi-statement RC read; ticket/epoch rechecks
cover follower loss and lifecycle changes that can occur independently of those SQL locks.

## 3. Selected engineering direction B: distinct bounded read/write preparations

Root selected B on 2026-11-03 as an engineering direction, preserving approved Q1–Q3.
Independent SPEC review closed at the exact head recorded below; these are NEW required capabilities, not existing17
or20 methods. Two options were compared:

| Option | Source/type boundary | Assessment |
|---|---|---|
| A — tenant-shaped materialized inputs | Fixed allowlisted limits and current grant facts stored in RLS-protected tenant rows; ordinary RC TenantTx reads no global rows | Type boundary can be sound, but every global source update would need atomic all-tenant fanout, provisioning phantom exclusion, backfill/restore and grant-fact maintenance. No bounded fanout proof exists. NOT selected; do not silently substitute asynchronous eventual projections. |
| **B — private purpose-scoped preparations** | Same physical RC transaction, early global+tenant fences, fixed labelled privileged program, irreversible role reset to exact TenantTx before ordinary operations | **Selected direction**, avoiding atomic global fanout. Requires distinct read-only and writable capabilities, exact program/proofs below, and actual native security tests before build completion. |

Calling a SECURITY DEFINER function or arbitrary global SQL from TenantTx a "projection" does
not preserve rule4. Nor can the existing principal helper's second PlatformTx checkout be used
under B. This selection does not assume a generic privileged executor, an already available
read-only SDK mode, or approval of20's separate RR export semantics.

### Exact namespace and order

Reserve NEW two-int advisory class **0x6b6e7569** (ASCII knui; decimal1802401129), fixed global
key **1**, transaction-scoped shared/exclusive locks, pg_locks objsubid=2. The purpose API takes
NO caller key/class argument. Source audit finds it distinct from SDK metadata0x6b6e736d and
DDL0x6b6e6464. LAST_ADMIN is bigint0x6b6e5f61646d696e, objsubid=1, as are the existing migration/
loader/user bigint spaces; two-int versus bigint lock spaces must be verified in realPG.
Register the class centrally in SDK guard code and SQL lock assertions/golden tests before use.

Universal prefix for ANY operation that can touch UI inputs:

`UI-input SHARED/EXCLUSIVE → sorted tenant metadata footprint → LAST_ADMIN if needed →
existing lower-level user/row locks`.

The existing tenant-DDL class and reconcile path are additionally part of compound-plan
source/race auditing. NO DDL/user/row lock may precede a later UI acquisition. View-specific
narrowed handles stay no-DDL; legitimate atomic mixed DDL/config jobs need the explicit08/31
infrastructure coordination path below, not an illegal DDL upgrade of that handle.

An operation not touching UI inputs needs no UI lock, but can never discover UI work after
metadata/LAST_ADMIN/user/row/DDL locks and acquire UI late. Roll back and replan outside locks
within the SAME original budget, or refuse that attempt. This is not a permanent rejection of
the user job. A compound package/install/revert/apply/settings/provision plan declares UI work
before the first guard and fixes tenant IDs before the first tenant metadata guard. A global
all-tenant operation may enumerate IDs under UI EXCLUSIVE before metadata locks; every tenant
creator takes UI SHARED before publishing its tenant row. Nested hooks check an existing proof;
they never opportunistically acquire UI. DB lock-presence checks alone do not prove order.

### Two distinct capability types; one fixed privileged observation program

Proposed bootstrap-owned noncloneable `ViewReadAuthority` and `ViewWriteAuthority`, held ONLY
by Core's private coordinator, share the existing pool but cannot be manufactured from an
ordinary Db/TenantTx or supplied to arbitrary handlers/hooks. Semantic entry points:

- `read.begin(VerifiedExactActorAndTenant, AbsoluteDeadline)` starts **READ COMMITTED READ ONLY**,
  acquires UI SHARED then target metadata SHARED, and returns only a closed preparation handle.
- `write.begin(VerifiedExactActorAndTenant, DeclaredMutationFootprint, AbsoluteDeadline)` starts
  **READ COMMITTED READ WRITE**, acquires UI SHARED then sorted target metadata EXCLUSIVE, and
  returns a DIFFERENT closed preparation handle. View create/PATCH/delete/revert and tenant UI
  setting mutations use this route. Validate-only uses the read path with author permission.
- `observe_ui_inputs()` performs ONLY the fixed Core-owned program below; `narrow(completedProof)`
  consumes preparation and returns the corresponding private read/write session. No generic
  PlatformTx conversion, arbitrary executor callback, SQL string, setting key, tenant/profile
  rebinding, commit, savepoint, DDL, or RO→RW promotion is exposed to ordinary hooks.

Before role use validate the real app session's nonowner/NOINHERIT/non-superuser/NOBYPASSRLS
properties as17 does. Initial mode is a constant chosen by the capability type, never request
JSON. The closed privileged program, after BOTH fences, is:

1. Read the one authoritative global UI-input head G: `{incarnation:<nonnil UUID>, revision:<positive bigint>, schemaEpoch:<positive u16>}`. No row is503; no generation is manufactured on read.
2. Select ONLY key/schema/default/allowedScopes/exposure/writePermission/protected/owner for the
   fixed setting_definition key set below, plus matching platform-scope setting_platform_value
   values and their source identity/ETag/digest. No WHERE key supplied by a caller, wildcard
   prefix scan, SELECT*, arbitrary tier/profile/user values or unrelated definitions.
3. Read ONLY `EXISTS(platform_admin WHERE grantee_tenant_id=verifiedTenant AND
   grantee_user_id=verifiedSubject AND revoked_at IS NULL)`. No grant listing, other actor,
   contact data or inferred profile-admin flag. This becomes effective only in combination
   with the mandatory current-subject/API_ACCESS proof after narrowing and existing Core
   Principal::has semantics; it is not a blanket permission bypass.
4. Produce a private nonserializable observation bound to exact tenant+subject+physical TxId,
   guard ownership, G and original deadline. No definition JSON or full catalog in this phase.

Fixed keys: ui.views.max-bytes, max-nodes, max-depth, max-sources, max-actions,
max-source-concurrency, max-source-page-size, max-binding-segments, source-timeout-ms,
max-actions-per-event, plus **ui.views.catalog-max-components** and
**ui.views.catalog-max-bytes**. These last two are new required catalogue limits, not already
seeded settings. Proposed initial defaults2000 entries/4194304 bytes, positive finite integer
schemas bounded by protocol resource ceilings; E03 native boundary/performance evidence must
validate these defaults before implementation is called complete. All keys use allowedScopes
platform+tenant only, exposure admin, writePermission CUSTOMIZE_APPLICATION and no userEditable
value; protected=false permits an otherwise authorized tenant author to LOWER its own bound.
Platform-scope source mutation still requires the current platform-admin authority of the
ordinary settings contract. New tenant requests above the current platform ceiling are refused;
a later platform lowering clamps existing tenant requests without rewriting them or requiring
all-tenant fanout. No implicit tier/profile/user fallback. Global definitions/exposure are
validated against the approved fixed program, not merely accepted because a row has a ui prefix.

Narrowing irreversibly resets to the validated application role and exact tenant, restores
fixed search_path/row_security/tenant timeouts, and retains the physical transaction/TxId,
mode, UI+metadata locks and earliest deadline. Incomplete/failed/canceled reset poisons and
rolls back; no usable ordinary session is returned. A read-only handle cannot become a writer;
a writable handle cannot regain platform privilege or DDL. No caller receives the preparation
executor. Existing17 SELECT-only RW preparation is NOT renamed RO or entered before the UI
lock; its metadata-first acquisition cannot be wrapped by taking UI later.

**Mandatory post-narrow proof:** on the SAME TenantTx, one fresh RC statement reads minimal
current tenant/subject/profile/API_ACCESS/optional permission, R/C/L, view header W (where
applicable), and tenant setting values for the same fixed keys. Check exact target/actor and
TxId/guard continuity; combine the pre-stage grant predicate with fresh current subject under
these held fences; require exact R and C/L/G/current complete bundle/ticket/epoch matches.
Missing or changed proof fails closed. Only after this may a read fetch definition or a writer
validate/apply the ordinary pipeline. A platform observation alone never grants admission.
Effective limits are min(valid current platform/default ceiling, valid tenant request), with
no coercion, missing-key widening or different-snapshot cache default. Admitted render meta
may carry these typed effective bounds and source stamps for runtime enforcement, not raw
platform rows, schemas, grants or source secret values.

### Actual authoring, settings and compound infrastructure writers

`ViewAuthor` owns the entire writable session through validation, ordinary metadata pipeline,
config version/history/provenance and outbox commit. Existing hooks receive only the narrowed
exact TenantTx plus completed fixed-input/guard proof; they cannot obtain global SQL or check
out another connection. Author permission/API_ACCESS/optional current platform-only definition
restrictions are checked from the fresh subject/head, not a cached boot permission bag. Validate
returns diagnostics only and never writes; save revalidates exactly the same catalog/limits.
A write compares G/C/L under its fences, applies mutation and correct head/version advancement
and outbox atomically. A mixed atomic plan validates its prospective FINAL catalog/schema/limits
and all requested operations before writes; it must not split the job, publish an intermediate
cache, or treat its own planned version advancement as an external race. Unexpected late footprint rolls back/replans; no silent split commit.

Source-specific fixes required:

- CoreSettings::put at service.rs381 currently calls value_ok before put_platform starts its
  transaction at553. That preliminary cached check is NOT authority for these UI keys. Under
  UI EXCLUSIVE in the actual labelled PlatformTx, reread/revalidate fixed definition/schema,
  exposure, current source G and typed requested ceiling; write source+G+outbox together. The current actor's subject/API_ACCESS/platform-admin proof
  is read under its declared metadata fence in THIS transaction; an Actor::PlatformAdmin enum
  created earlier is not itself current authority. Bootstrap Actor::Platform is a private
  infrastructure source, never a request-selected actor.
- Tenant put/delete, generic setting-values CRUD/revert and package records must enter the
  writable coordinator early and revalidate current fixed inputs inside its SAME transaction.
  Refactor internal in-tx pipeline entry points rather than invoking a service that opens a
  second checkout beneath fences. No current code is asserted already to do this.
- Loader::install already takes a labelled PlatformTx and writes via Tx::PlatformFor. Its
  platform definition/content stages and tenant-record stages need explicit UI plan/fence
  integration BEFORE metadata/DDL. Existing platform infrastructure may run the same fixed
  observation/validation in its owning transaction; it does not receive an unrestricted
  request-level elevation or use a narrowed no-DDL handle for schema work.
- Legitimate atomic mixed package/apply/revert plans are preserved by explicit **08 metadata
  pipeline/31 plan-apply owner integration**: the closed infrastructure coordinator owns the
  full declared global/tenant/last-admin/DDL footprint and one physical transaction, checks
  fixed UI inputs, then executes the existing typed lower stages. Do not route a mixed plan
  into view-only no-DDL preparation then silently split/reject the job. Actual22/33 menu/route
  owners join this path only where their planned metadata touches view inputs/targets;22 is
  not the compound apply engine. Full lower-lock ordering/races are G09/G19 obligations.

These writer capabilities/proofs are required before authoring implementation. Compiled cache
without current G or a second PlatformTx under tenant fences is not an alternative.

## 4. Coherent sources and mandatory writer coverage

| Admission input | Current/proposed source | Every writer to audit/change | Required transaction/fence/version evidence |
|---|---|---|---|
| Current tenant/subject/profile/API_ACCESS and optional permission | New minimal Core-owned tenant projection, existing14 authz_revision +17 semantic epochs | Core identity user hooks; profile/system-permission CRUD; profile delete/cleanup; permission catalog; tenant lifecycle/provision; trusted/bulk/package/apply/revert paths | Same tenant fence; current R and subject tuple; no cached PrincipalSource permission bag. Missing counters/overflow/restore fail closed. |
| MANAGE_TENANTS | Effective current grant, never profile row | core-authz grant/revoke; target lifecycle, cleanup/restore |17 footprint/LAST_ADMIN rules; B reads exact current fact on the same guarded privileged connection and binds it to post-narrow current subject/epochs. No new blanket bypass. |
| View access header + definition W | NEW ui-views metadata, ordinary committed config version/history | create/edit/delete/revert, publication/active/permission changes; package defaults/overrides/install/upgrade; future apply engine | UI SHARED→tenant EXCLUSIVE; W+outbox atomically; access dependency invalidation before reuse. Definition and header same physical read; no arbitrary owner-side writes bypass versioning. |
| Setup access (p2/41) | Enabled `ui-routes` rows of area `setup` with their setup-grade permissions, read in the admission statement | create/edit/delete/revert/reset of `ui-routes`; package install/upgrade; future apply engine | UI SHARED→tenant EXCLUSIVE; outbox atomically; a `ui-routes` event invalidates setup watches. A direct SQL write takes no fence and binds at the next admission |
| Tenant component descriptors C | Existing tenant component rows; NEW monotone catalog generation and compiled view-safe catalog | Loader/install/upgrade/uninstall/revert, descriptor/placement/schema/version changes, package overrides where allowed | Same tenant fence; C+outbox atomically; view-input lifecycle compiles complete bounded compatible catalog, not a request fill. Removing referenced majors obeys graph restrict. |
| Global ceilings/default/schema G | Existing labelled platform settings/definition sources, NEW UI-global generation | SettingsService platform writes; definition package loaders/upgrades; migrations/bootstrap; bulk/plan/apply/revert; tier path IF explicitly admitted by these definitions | UI EXCLUSIVE before all other guards; same source+G+outbox transaction. B proves the fixed labelled read and in-transaction source revalidation; no asynchronous tenant copy. No UI limits cached from a different G. |
| Tenant requested limits L | Existing tenant setting-values pipeline, NEW effective-view-limits projection/compiled bundle | tenant setting create/edit/delete/revert, package defaults; tenant edition/lifecycle/provision if precedence can change | UI SHARED→tenant EXCLUSIVE; L, effective values/source digests and outbox atomically. Effective bound is min(valid tenant request, valid current platform ceiling), no unsupported profile/user/tier fallback. |
| Runtime catalog/limit/code stamps | NEW lifecycle-published view-input bundle + immutable build artifact compatibility stamp | startup, config handlers, reconnect/loss/full reload, mixed rolling deployment | Read C/L/G and bounded source rows coherently under matching fences, publish only unchanged ticket/follower epoch; compare exact authoritative tuple on every admission. Incomplete/incompatible publication remains unavailable. |

Proposed private storage heads: one global `ui_input_head` row holding G, and tenant-RLS
`ui_input_tenant_head` rows holding C/L scoped by17's nonreusable tenant incarnation. View W is
the existing committed config version plus exact view UUID. Counters are positive bigint,
advance transactionally (once per committed logical mutation), and overflow aborts. Quiescent
restore must rotate the global/tenant incarnations and invalidate all capabilities/caches
before readiness; resetting a counter and accepting the same string is not recovery.

The reader's global/tenant fences cover all stored sources in selected B. Effective
limits are complete typed integers/durations, never arbitrary JSON coercion. Required keys,
scope/exposure/schema, source ETags/digests and ceilings are validated together. A missing key
cannot turn off a bound. Selected B global update is one atomic platform source+G+outbox write,
not an asynchronous tenant copy or an unbounded all-tenant fanout.

Lifecycle loads and package validation also need bounded catalog entries/bytes, not only a
500-node per-view limit. The fixed program includes the following proposed typed definitions.
All are nonnullable positive integers, owner core, scope platform+tenant, exposure admin,
writePermission CUSTOMIZE_APPLICATION; tenant writes cannot exceed the current platform
ceiling. Definitions additionally specify finite schema maxima shown below. A platform value
is the current ceiling; absent platform value uses the global definition default. Tenant value
is a request, absent uses that ceiling; effective=min(request,ceiling). These are technical
resource bounds proposed for independent review, not a claim they already exist in SQL.

| Suffix under ui.views | Default | Protocol/schema maximum |
|---|---:|---:|
| max-bytes | 262144 | 16777216 |
| max-nodes | 500 | 10000 |
| max-depth | 32 | 128 |
| max-sources | 12 | 64 |
| max-actions | 64 | 1024 |
| max-source-concurrency | 4 | 16 |
| max-source-page-size | 200 | 1000 (smaller existing query maximum still wins) |
| max-binding-segments | 16 | 64 |
| source-timeout-ms | 5000 | 5000 (cannot raise the existing bound) |
| max-actions-per-event | 8 | 64 |
| catalog-max-components | 2000 | 10000 |
| catalog-max-bytes | 4194304 | 16777216 |

Core and SDK validate these bounds from the same source schema. Definition/default/schema
changes advance G; tenant request writes/deletes advance L; descriptor/placement changes
advance C. Catalog counts/bytes and effective limits must be included in lifecycle publication
and native boundary/performance tests; a too-large current catalog/definition is unavailable,
never silently truncated or replaced with last-good content. Global lowering needs no tenant
fanout under B, but existing views must pass the NEW effective limits before payload release.

Wire meta is proposed as `view-renders.meta.viewStamp` containing exact viewId/W, tenant and
current subject binding, tenant/global incarnations, R/C/L/G and schema epoch, plus a separate
complete typed `effectiveLimits` object. New revisions/sequence use canonical decimal strings
`^[1-9][0-9]{0,18}$`, then range-check≤9223372036854775807; UUIDs are nonnil canonical lower-case.
R uses14's existing nonnegative range (including zero) and tighter bound; the positive-only rule applies to new counters. W follows the existing strong config-version
contract, not a new authorization counter. No source schemas, raw rows, global grant list,
setting values outside the fixed keys or diagnostic raw payloads appear. The client compares
stamps only for generation consistency; the server always reruns admission.


## 5. Authenticated view invalidation: NEW protocol on the existing socket

The existing URL, OIDC-only token transport and kn.realtime.v1 authentication remain.
Current socket credential expiry/revocation and authenticated actor/session binding remain
mandatory for every watch lease; a live DB subject does not revive a revoked socket credential. No token
in URL/frame, no browser NATS client, no raw profile/grant data. Add a typed **view-watch family**
to protocol JSON Schemas/AsyncAPI/generated clients and Core hub; existing record messages retain
their behavior. Old servers answering UNKNOWN_TYPE or never acknowledging this family cannot
safely serve live views: the view stays unavailable, not silently downgraded to collection
watching, polling, or an unwatched tree. A tree already drawn is kept only under Browser
generation and clearing rules, for at most 10 seconds.

Proposed closed frames (field encoding/bounds must land protocol-first):

- client `view.subscribe {subscriptionId:<fresh UUID>, view:<natural key>}` and
  `view.unsubscribe {subscriptionId}`;
- server `view.subscribed {subscriptionId, watchGeneration, sequence}`;
- server `view.invalidated {subscriptionId, watchGeneration, sequence, reason:refresh|access|resync}`;
- server `view.denied {subscriptionId, watchGeneration, sequence, code:VIEW_NOT_FOUND}`;
- server `view.unavailable {subscriptionId, watchGeneration, sequence}`.

watchGeneration is a server-owned opaque lease identity unique within the authenticated socket;
sequence is monotone per watch, never a permission or bearer capability. Recommended wire
encoding: nonnil UUID watchGeneration; canonical positive decimal strings for sequence and
new C/L/G counters, bounded to signed-i64, with overflow closing/restarting the watch rather
than wrapping. R retains14's authoritative bounded revision semantics; no lossy JS-number
comparison is permitted. E03 must confirm schema/golden encodings before implementation. Limit subscriptions
and bytes using reviewed settings; count record and view holds together against socket resource
ceilings. No view title, definition, source/record data, requiredPermission, raw error text or
protected-target fact travels in these frames. Denied and unknown use the same denial shape.

### Registration and event admission

1. Verify the socket's actual current actor/tenant/session, then provisionally register a
   CLOSED watch in Core's hub BEFORE the fresh ViewReader admission. Capture hub scope epoch
   and follower epoch. Do not open an admin ui-views record subscription as a member shortcut.
2. Use the SAME fenced current read as HTTP, without fetching definition. Under the hub's
   serialized admission/recompute guard, install/ack only if the captured scope/ticket/epoch
   and admission head are unchanged. The watch must be in routing indexes before ack; writes
   blocked by its SQL fences cannot slip through the register/ack gap.
3. The server serializes per-watch ack/invalidation sequence and checks scope validity again
   when dequeuing a frame. A later control frame may close an older ack; the browser ignores
   older sequence/generation frames, so late ack cannot reopen a closed gate.
4. Wire ALL relevant source outbox/config events and17 principal/profile/grant invalidations,
   including platform-grant/tenant status/global limit/catalog changes, into view watches.
   Invalidate/close the matching watch BEFORE asynchronous authorization recomputation. Broad
   affected-tenant closure is safe; pretending a record-only ui-views event covers permissions
   is not. A changed user row closes that user's own watches (every watch when the event names
   no user): another user's row decides nothing about this admission. NATS subjects, event ownership and pending/follower-loss handlers must be declared
   explicitly in service wiring. No current source is asserted to supply this new path.
5. After close, recompute by fresh ViewReader admission. Deny ends the watch; unavailability
   keeps it closed. Reopening needs a NEW current admission/ack, never a larger client version
   string. Duplicate/out-of-order events may overinvalidate but cannot restore old authority.

### Views of area `setup` (p2/41)

A view of area `setup`, and every safe-mode view, departs from this section in exactly the ways
p2/41 → Setup views and the watch lists: it may paint on a fresh HTTP admission with no ack, re-admitting
by render at each recheck tick (ceiling 300 seconds), and any tick that does not answer 200 closes the
gate (a `503`, timeout or network failure within the 10 seconds below), so the revocation bound while
unwatched is one interval, plus the tick read's own retries and timeouts (p1/11), plus 10 seconds; its watch closes only on its own inputs; reason `refresh`
means this view's content changed and re-reads in place; reason `resync`, `view.unavailable` and a render
read answering `503`, a timeout or a network failure keep the painted tree while it is re-admitted, until a
fresh admission answers 200 and for at most 10 seconds after the first of them (p2/41 D10); a `404`, a
deny or any other failure unmounts at once; a close keeps the host's drafts for the same tenant,
principal, sign-in session, route, params, view and node. `access` and `denied` still unmount at once.
App views keep every rule below, which gives a drawn app view the same 10 seconds; what stays
narrower for setup is painting with no ack and the tick.

### Browser generation and clearing rules

Before requesting any definition, establish the acknowledged view watch. Every render GET,
control/consumer source and action completion captures
`(workspaceGeneration, principalSessionGeneration, socketGeneration, subscriptionId,
watchGeneration, localViewGeneration, requestedView)`.

Two kinds of event end a watch (amended 2026-12-28, p2/46 R40):

- **Closing events** say this caller's access changed or ended: `view.invalidated` with reason
  `access`, `view.denied`, the socket's `resync` frame (a gap), a change of principal, and a route
  or tenant switch. Synchronously increment local generation and close the view gate; unmount the
  old tree, clear source values/state/dialogs and abort pending reads BEFORE starting re-admission.
- **Uncertain events** say only that the proof of currency is gone: `view.invalidated` with reason
  `refresh` or `resync`, `view.unavailable`, a lost socket and a renewed token of the same
  principal. A view with no tree drawn treats them as closing. A drawn view retires its watch,
  abandons a render read already out, asks for a fresh watch and reads the render behind its ack,
  with the drawn tree in place meanwhile. Only that render's `200` ends the uncertainty: an equal
  `contentHash` changes nothing, a moved one mounts the new definition under a new generation. A
  `404` or `view.denied` unmounts at once, any other failure but a `503`, a timeout or a network
  failure closes at once, and with no `200` 10 seconds after the FIRST uncertain event the tree is
  unmounted as a closing event unmounts it. A later uncertain event never restarts the 10 seconds.

The trade: a caller whose access ended while the socket was down, or whose replica lost its
stream, may see the page they had already loaded for up to 10 seconds more. The page's reads and
actions are authorized by the server each time, so it shows and does nothing new for them. Outside
those 10 seconds there is no keepPreviousData/last-good tree while authorization is uncertain
(except views of area `setup`, above: p2/41 D8, D10). Existing
provider.collectionDropped no-op and stale-query invalidation are insufficient. A purely
local loading/error shell may remain; it contains no prior definition or data. What the user typed
into a closed view is kept as p2/46 R40a says, never what the server sent.

Every close permanently retires its old subscriptionId/watchGeneration within this workspace
session. Fresh re-admission sends a NEW random subscriptionId; only its outstanding subscribe
may accept a new ack. No unsolicited ack for a retired ID, even with a larger sequence/new
version string, can reopen the gate. A sequence gap or malformed view-family frame closes the
view gate and resubscribes under the same bounded recovery window; unknown non-view record
extensions retain their existing ignore semantics.

Only a new ack plus a newly authorized HTTP response for the SAME captured generation may
paint. The HTTP server independently reauthorizes regardless of client stamps. An old200,
source success, mutation response, duplicate ack or previous-socket frame arriving later is
ignored and cannot replay a toast/dialog/state action. A failed/unknown mutation is not
retried automatically. Committed server effects retain ordinary ambiguous-response semantics.

Record sockets may still use make-before-break. The view branch retires its watch at the token
change (an uncertain event, above) and waits for a current new-socket watch; it cannot accept an old-socket ack/response
because the actor UUID happens to be the same. Reconnect and broker gaps are fresh generation
boundaries; no replay cursor/version string reauthorizes a view. A healthy revoke/change must
close/re-admit within the existing14 five-second bound; do not raise that deadline, ignore
metadata events or let controls query while closed.

This cannot erase bytes a person already read. The security claim is no new unauthorized
admission, no old tree after an observed close or more than 10 seconds after an uncertain event, and bounded healthy invalidation; not browser
memory secrecy against an already authorized reader.

## 6. G01–G20 mandatory proof map (ALL runtime evidence pending)

These are future proof obligations with concrete interleavings, not existing passing tests.
Use actual PostgreSQL/RLS/PgBouncer pool1, real signed HTTP/socket paths and both topologies;
private deterministic pause seams may be cfg(test), never public fault/debug endpoints.

| ID | Interleaving / attack | Required observable result and proof owner |
|---|---|---|
| G01 | Writer holds tenant fence; reader begins RR/setup SELECT before waiting; writer revokes then commits | Regression demonstrates old-snapshot hazard; selected RC/post-fence projection sees revoke and denies. SDK/Core, actual two connections. |
| G02 | SQL R advances, NATS notification delayed, local with_input still usable at old R | Exact head mismatch503, no definition query/bytes; no request compile/fill. Core instrumentation counts minimal vs definition queries. |
| G03 | Cached principal old profile/API_ACCESS; current SQL profile removed/changed/inactive | Current subject/profile wins; no old grant fallback; no definition fetched. Core real API. |
| G04 | Profile fabricates MANAGE_TENANTS; grant revoked/added while reader waits | Only current effective grant fact under matching fence/epoch decides; no platform blanket API_ACCESS bypass. Core plus chosen cross-scope projection. |
| G05 | Unauthorized/foreign/draft/inactive/missing view; malicious route title/ref | Uniform per-view404 and no body/title/source leak; manifest static target filtered through same admission. Global API/auth errors remain their contract codes. |
| G06 | Read minimum header W, pause before body; concurrent publish/permission edit/revert/delete | Writer blocks or reader aborts/replans outside locks; never new access header with old body. Exact buffered version and full record unchanged on failed read. |
| G07 | Lose follower / invalidate ticket after allow but before body/commit/response queue | Discard buffer/unavailable; no last-good replay. Core ticket/epoch race test. |
| G08 | Checkout/lock/SQL/commit crosses original or shorter admission deadline; cancel at each await | Rollback/no response; next pool1 borrower clean, no leaked role/binding/guard. SDK/Core real PgBouncer. |
| G09 | Global ceiling changes concurrently with tenant limit/catalog install; compound package also edits grants | One coherent C/L/G, no mixed ceiling/default/tenant value; universal UI→metadata→LAST_ADMIN order, no inversion or late lock. Real two-connection Core tests. |
| G10 | Selected B: cancel at each RO/RW prepare/narrow await, try RO→RW, cached privileged statement reuse, writer attempts no-DDL escape | Poison/rollback, same TxId/mode/locks/deadline, next pool1 borrower clean with app-role RLS; readonly never writes, writable cannot regain privilege or DDL. SDK/Core realPG/PgBouncer. |
| G11 | Missing/overflowed counter, unsupported schema, absent limit key, oversized catalog or invalid source digest | Closed readiness/read503; no default widening, partial catalog or cache repair on request. Core migration/lifecycle tests. |
| G12 | Conditional GET matching W after grant/profile/API_ACCESS revoke | Full fresh admission rejects; never304 based on string equality alone. Core HTTP. |
| G13 | Commit view revoke between provisional subscription and ack | Watch routed before ack; ticket/sequence check prevents lost revoke or late ack reopening. Real Core hub/socket race. |
| G14 | Every refresh/access/resync invalidation and view.unavailable while old tree visible; non-ui-views permission/global-ceiling/catalog changes | `access`: immediate close/increment/clear before recompute. `refresh`, `resync` and view.unavailable: the tree stays while a fresh watch and render decide, and is cleared at 10 s, at a 404 or at a denial (p2/46 R40, p2/41 D10; core fixtures only); healthy observed close within5s, late200/control/source response cannot paint. Actual authenticated browser/socket, both topologies. |
| G15 | Broker gap/disconnect, unknown view-watch family, reconnect and token make-before-break | Gate clears; unsupported server stays unavailable; only new-socket current ack+fresh HTTP can repaint. No cached tree during resubscription. |
| G16 | Delayed ack/200/control completion after refresh or unavailable, duplicate/reordered deny and socket-generation mix | Retired subscription IDs cannot reopen; new outstanding subscribe/current ack+HTTP required; sequence gap closes; a version is never authority. Protocol golden + socket/browser tests. |
| G17 | Source/control request pending or dialog/mutation completion races observed revoke/principal switch | Tree/state/data/dialogs clear; no further source start or stale success toast; no mutation autoretry. SDK/browser generations. |
| G18 | Catalog/limits/authz bundle publication races mixed deployment or full resync | Exact complete C/L/G/R and current epoch required; unknown client component gets authorized node placeholder, never permission fallback. Core/SDK/Shell tests. |
| G19 | Every writer entry point: API, loader/package upgrade, tenant provision, settings delete/revert, compound plan/apply | Negative guard/version-presence tests fail closed when each required proof is omitted; positive committed mutation advances correct tuple+outbox once. Audit source coverage matrix, not only a helper unit test. |
| G20 | Message/frame/definition/diagnostic malformed/oversized, forged tenant/subject/watch stamp | Bounded reject; no second checkout/RPC, raw global rows, credential, variable value or template/record payload in public/error evidence. Protocol/server/browser negative tests. |

## 7. Selected direction and remaining review obligations

- **E01 selected B** by Root on 2026-11-03: distinct purpose-scoped RO-RC read and RW-RC
  authoring preparations with the fixed program and mandatory post-narrow proof above.
  Independent SPEC review closed; no SDK mode is asserted implemented or approved for20.
- **E02 pinned proposed allocation** knui class0x6b6e7569/key1/two-int; central registration,
  SQL assertions, universal writer plans and real collision/order tests still required.
- **E03 source-derived view name:** `ui-views.name` uses exactly the existing
  `ui-routes.name` schema: `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`, maxLength100;
  at least two dotted segments, package first. Sources: Core
  `metadata/system/collections/ui-routes.json` and Protocol
  `schemas/ui/ui-route.v1.schema.json`. Natural keys in general do not imply this grammar.
- **E03 proposed encodings/defaults:** nonnil UUID watchGeneration, canonical positive decimal
  signed-i64 strings for new counters/sequence; fixed source keys and complete typed schemas,
  including proposed catalogue bounds above. Validate the pinned proposed protocol/resource ceilings with performance
  evidence; do not infer missing values or promote string equality into authorization.
- **E04 protocol wiring:** implement all-reason gate closure, fresh subscription identities,
  current-read acknowledgements and complete config/principal/grant/follower invalidation
  coverage, preserving existing record behavior and the measured five-second healthy bound.

Independent reviewer `authz_security_review` completed the SPEC review on 2026-11-03 against
`7e86ef83890fb82eecc1bc40029ec24fef8d8bb9`: both reported P1 design gaps are closed and no
further design-level security blocker was found. This records exact-head design review only;
actual G01–G20 native/PG/PgBouncer/deployed evidence remains pending before runtime completion. This annex
preserves approved Q1–Q3 and typed state/control scheduling. No frozen milestone list/identity,
case scope, consumer pin, runtime code, release/tag or deployment is changed by this document.
