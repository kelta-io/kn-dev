# P2/29 — Proposed technical security contract and proof map

> **Status:** Technical proposal; independent security review **OPEN**. Craig approved product
> Q1/Q2/Q3 on 2026-11-03; those choices are settled. This annex is not implementation approval,
> a Built marker, a completed security review, or runtime/deployed evidence.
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
rules first. A forged client stamp, route permission bag or cached principal cannot substitute.

The minimum tenant projection is ONE fresh SQL statement AFTER all fences are held:

- exact tenant status and authoritative `authz_revision` R;
- exact current subject exists/status/type, current profile identity/existence and17 semantic
  epochs/incarnation when available (valid profile absence is not a fabricated profile);
- current API_ACCESS and permission-catalog facts needed for this request;
- view `{id,name,active,published,requiredPermission,immutableConfigVersion W}` only;
- authoritative tenant catalog generation C, tenant-limit generation L, global UI-input
  generation G and schema/format version, from approved tenant-shaped projection or the
  purpose-scoped alternative below.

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
5. Only after allow: load ONE definition by exact tenant+view UUID+W on the SAME TenantTx;
   bounded bytes/nodes/refs, no record-data preload. Its access/version projection must still
   match. Read only the current compatible compiled catalog/limits; no request-side load,
   recompile, refresh, stale policy, last-good bundle or whole-bundle input-hash memo fallback.
6. Before producing the fully buffered reply, recheck the captured runtime ticket/epoch and
   complete stamp in a synchronous current-bundle guard. No await/DB call inside a registry
   mutex closure. Commit the read transaction within its original deadline; on failure discard
   the buffer. This is a read's linearization point, not permission to stream an old tree after
   a later observed invalidation. Every await must be followed by current-ticket checking.
7. Return an authorized opaque view UUID plus W and the exact source stamp as response meta;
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

## 3. Cross-scope inputs: compare two sound designs, do not assume a role escape

Both designs below preserve the preceding sequence. Selection is engineering choice E01,
OPEN for independent review; neither changes approved Q1–Q3.

| Option | Exact mechanism | Benefit | Cost / proof obligation |
|---|---|---|---|
| A — Core-private tenant-shaped materialized inputs (preferred if atomic fanout is bounded) | New RLS-protected per-tenant effective-view-limits row containing only a fixed allowlist of ui.views keys, G/L, source digests and validated effective values. New tenant-shaped current platform-admin fact in the subject-security projection, maintained with its grant epoch. Reader uses ordinary RC TenantTx and fixed Core-owned SELECTs only. | Preserves existing type boundary; no privileged request reader, no new read-only role-narrow mode. Pool1 simple. | Global UI settings/definition writers must update EVERY affected tenant projection in the SAME platform-infrastructure transaction as global source+G, and provisioning must initialize new tenants under the global fence. No asynchronous stale projection. Global-write fanout, backfill, grant-fact maintenance and recovery must be bounded/proven. |
| B — New purpose-scoped read-only RC preparation | New bootstrap-owned noncloneable ViewReadAuthority, explicitly BEGIN READ COMMITTED READ ONLY, same global+tenant fences, only Core-private labelled allowlisted ceiling/current-grant projection, then irreversible same-connection role reset/narrowing into exact TenantTx before tenant admission/definition. | Avoids global projection fanout; authoritative global facts and tenant rows remain stable under universal fences. | NEW SDK/Core capability and private coordinator review: role/reset/RLS/prepared-statement/cancel/pool1 proof, fixed read program, no generic PlatformTx conversion/arbitrary global key/SQL. Existing17 writable RC and unapproved20 read-only RR modes are NOT this capability. |

A is not a SECURITY DEFINER function that quietly queries arbitrary global rows on behalf of a
TenantTx. That would still require a separately reviewed privileged capability; calling it a
"projection" does not preserve rule4. A materialized row is ordinary tenant data, written only
by labelled Core platform infrastructure or that tenant's settings pipeline. Its table is not
a writable public config collection. Readers never accept requested arbitrary setting keys.
The fixed allowlist is precisely the main spec's view limits plus any reviewed catalog-size
bound; no credentials, unrelated setting values or platform-admin listing enters it.

For A, grant writes already have a labelled PlatformTx and17 per-subject metadata fence; add
same-transaction update of the CURRENT tenant-shaped effective-grant fact+epoch. Missing fact
is503, not false/true by default. Existing grant read helper's second checkout is not reused.
Global source changes cannot commit with projections at old G; count/coverage proof and a
schema invariant reject partial fanout. New-tenant creation takes the global fence BEFORE
publishing its tenant row, preventing phantoms during fanout. Restored/missing projections keep
view readiness closed until operator migration repairs them; no request fills them.

For B, the preparation handle never escapes Core's private view reader, cannot commit/write,
and offers no generic authenticated-request elevation. A malformed/canceled/failed reset
poisons and rolls back the physical transaction; all locks/TxId/deadline survive successful
narrowing. It must prove application-role visibility and no DDL, including reuse of a statement
first prepared privileged. These are NEW tests, not evidence inherited just because17 passed.

### Global UI-input lock namespace and universal writer order

The global UI-input fence is a NEW SDK-managed reserved advisory namespace, **not**17's
LAST_ADMIN guard, tenant metadata class, tenant DDL class, or the user bigint lock. Exact class
allocation must be registered/tested against all reserved classes before implementation.

Universal order for any operation that can touch UI inputs:

`global UI-input (shared/exclusive as declared) → sorted tenant metadata footprint →
17 LAST_ADMIN guard if needed → existing sorted user locks → row locks`.

An operation that never touches UI input need not acquire a UI lock, but it can NEVER discover
UI work after a metadata/last-admin/user lock and take a late UI lock. Roll back, rebuild the
complete plan/footprint outside locks, retry within the SAME original budget, or fail closed.
A compound package install/revert/apply/settings/provisioning plan declares whether it touches
the allowlisted UI inputs BEFORE the first guard, and fixes every concrete tenant ID BEFORE
the first tenant metadata guard. A global all-tenant operation may enumerate tenants only
after taking UI EXCLUSIVE (before metadata/user/row locks), since every tenant creator must
take UI SHARED before creation; this prevents phantoms. Other discovered-late footprints
roll back/replan rather than acquiring locks out of order. Nested pipeline
hooks check an existing proof; they never acquire the global fence opportunistically.

Global ceilings/schema defaults: UI EXCLUSIVE before any tenant locks; optionA fanout locks
all affected tenant metadata in UUID order. Tenant catalog/view/limit writes: UI SHARED then
the tenant metadata EXCLUSIVE. Readers: UI SHARED then tenant metadata SHARED. Platform-admin
writers that do not touch global UI inputs keep17's existing metadata→LAST_ADMIN order, and
never request a UI lock later. OptionA's grant-fact update is a tenant-security projection, not
a new UI-global dependency; it must not insert a late UI lock into17 grant code.

Required source audit covers every entry point in the following matrix. DB triggers can check
lock presence/version advancement, but pg_locks presence alone does NOT prove temporal order.
A typed plan/proof and real two-connection inversion tests must prove the order as well.

## 4. Coherent sources and mandatory writer coverage

| Admission input | Current/proposed source | Every writer to audit/change | Required transaction/fence/version evidence |
|---|---|---|---|
| Current tenant/subject/profile/API_ACCESS and optional permission | New minimal Core-owned tenant projection, existing14 authz_revision +17 semantic epochs | Core identity user hooks; profile/system-permission CRUD; profile delete/cleanup; permission catalog; tenant lifecycle/provision; trusted/bulk/package/apply/revert paths | Same tenant fence; current R and subject tuple; no cached PrincipalSource permission bag. Missing counters/overflow/restore fail closed. |
| MANAGE_TENANTS | Effective current grant, never profile row | core-authz grant/revoke; target lifecycle, cleanup/restore |17 footprint/LAST_ADMIN rules; A updates tenant-shaped fact+grant epoch atomically, or B reads exact current fact on same guarded privileged connection. No new blanket bypass. |
| View access header + definition W | NEW ui-views metadata, ordinary committed config version/history | create/edit/delete/revert, publication/active/permission changes; package defaults/overrides/install/upgrade; future apply engine | UI SHARED→tenant EXCLUSIVE; W+outbox atomically; access dependency invalidation before reuse. Definition and header same physical read; no arbitrary owner-side writes bypass versioning. |
| Tenant component descriptors C | Existing tenant component rows; NEW monotone catalog generation and compiled view-safe catalog | Loader/install/upgrade/uninstall/revert, descriptor/placement/schema/version changes, package overrides where allowed | Same tenant fence; C+outbox atomically; view-input lifecycle compiles complete bounded compatible catalog, not a request fill. Removing referenced majors obeys graph restrict. |
| Global ceilings/default/schema G | Existing labelled platform settings/definition sources, NEW UI-global generation | SettingsService platform writes; definition package loaders/upgrades; migrations/bootstrap; bulk/plan/apply/revert; tier path IF explicitly admitted by these definitions | UI EXCLUSIVE before all other guards; same source+G+outbox transaction. A additionally proves all affected projection rows at G; B proves fixed labelled read. No UI limits cached from a different G. |
| Tenant requested limits L | Existing tenant setting-values pipeline, NEW effective-view-limits projection/compiled bundle | tenant setting create/edit/delete/revert, package defaults; tenant edition/lifecycle/provision if precedence can change | UI SHARED→tenant EXCLUSIVE; L, effective values/source digests and outbox atomically. Effective bound is min(valid tenant request, valid current platform ceiling), no unsupported profile/user/tier fallback. |
| Runtime catalog/limit/code stamps | NEW lifecycle-published view-input bundle + immutable build artifact compatibility stamp | startup, config handlers, reconnect/loss/full reload, mixed rolling deployment | Read C/L/G and bounded source rows coherently under matching fences, publish only unchanged ticket/follower epoch; compare exact authoritative tuple on every admission. Incomplete/incompatible publication remains unavailable. |

The reader's global/tenant fences cover all stored sources in the selected design. Effective
limits are complete typed integers/durations, never arbitrary JSON coercion. Required keys,
scope/exposure/schema, source ETags/digests and ceilings are validated together. A missing key
cannot turn off a bound. Initial optionA global update is one atomic infrastructure write;
if it cannot fit an enforced finite operational transaction budget at supported tenant counts,
A is not viable and E01 must choose B or a separately reviewed coherent generation protocol.
Never replace that proof with asynchronous eventual projection refresh and call it coherent.

Lifecycle loads and package validation also need bounded catalog entries/bytes, not only a
500-node per-view limit. Exact default/ceiling values and source schema are engineering E03;
they must be catalogued, tested at boundary and included in C/L/G. This annex does not invent
an already approved or already seeded setting.

## 5. Authenticated view invalidation: NEW protocol on the existing socket

The existing URL, OIDC-only token transport and kn.realtime.v1 authentication remain. No token
in URL/frame, no browser NATS client, no raw profile/grant data. Add a typed **view-watch family**
to protocol JSON Schemas/AsyncAPI/generated clients and Core hub; existing record messages retain
their behavior. Old servers answering UNKNOWN_TYPE or never acknowledging this family cannot
safely serve live views: the view stays unavailable, not silently downgraded to collection
watching, polling, or a last-good tree.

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
   is not. NATS subjects, event ownership and pending/follower-loss handlers must be declared
   explicitly in service wiring. No current source is asserted to supply this new path.
5. After close, recompute by fresh ViewReader admission. Deny ends the watch; unavailability
   keeps it closed. Reopening needs a NEW current admission/ack, never a larger client version
   string. Duplicate/out-of-order events may overinvalidate but cannot restore old authority.

### Browser generation and clearing rules

Before requesting any definition, establish the acknowledged view watch. Every render GET,
control/consumer source and action completion captures
`(workspaceGeneration, principalSessionGeneration, socketGeneration, subscriptionId,
watchGeneration, localViewGeneration, requestedView)`.

On access invalidation, deny, resync/gap, follower loss/disconnect, relevant token/principal
change, or route/tenant switch: synchronously increment local generation and close the view gate;
unmount the old tree, clear source values/state/dialogs and abort pending reads BEFORE starting
re-admission. No keepPreviousData/last-good tree while authorization is uncertain. Existing
provider.collectionDropped no-op and stale-query invalidation are insufficient. A purely
local loading/error shell may remain; it contains no prior definition or data.

Only a new ack plus a newly authorized HTTP response for the SAME captured generation may
paint. The HTTP server independently reauthorizes regardless of client stamps. An old200,
source success, mutation response, duplicate ack or previous-socket frame arriving later is
ignored and cannot replay a toast/dialog/state action. A failed/unknown mutation is not
retried automatically. Committed server effects retain ordinary ambiguous-response semantics.

Record sockets may still use make-before-break. The view branch closes its gate at the token
change and waits for a current new-socket watch; it cannot accept an old-socket ack/response
because the actor UUID happens to be the same. Reconnect and broker gaps are fresh generation
boundaries; no replay cursor/version string reauthorizes a view. A healthy revoke/change must
close/re-admit within the existing14 five-second bound; do not raise that deadline, ignore
metadata events or let controls query while closed.

This cannot erase bytes a person already read. The security claim is no new unauthorized
admission, no old tree after an observed close, and bounded healthy invalidation; not browser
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
| G10 | A: global fanout partial failure/new-tenant phantom/restore; B: cancel privileged reset or prepared statement reuse | A rolls back entire source+G/projection set, missing projection503; B preserves exact TxId/locks/deadline and tenant RLS/no-DDL. Only selected E01 branch counts. |
| G11 | Missing/overflowed counter, unsupported schema, absent limit key, oversized catalog or invalid source digest | Closed readiness/read503; no default widening, partial catalog or cache repair on request. Core migration/lifecycle tests. |
| G12 | Conditional GET matching W after grant/profile/API_ACCESS revoke | Full fresh admission rejects; never304 based on string equality alone. Core HTTP. |
| G13 | Commit view revoke between provisional subscription and ack | Watch routed before ack; ticket/sequence check prevents lost revoke or late ack reopening. Real Core hub/socket race. |
| G14 | Metadata/permission/platform-admin change while old tree visible, including non-ui-views event | Immediate close before recompute; healthy observed close within5s, late200/source response cannot paint. Actual authenticated browser/socket, both topologies. |
| G15 | Broker gap/disconnect, unknown view-watch family, reconnect and token make-before-break | Gate clears; unsupported server stays unavailable; only new-socket current ack+fresh HTTP can repaint. No cached tree during resubscription. |
| G16 | Duplicate/reordered invalidation/deny/ack and socket-generation mix | Monotone lease/sequence+local generation refuses stale completion; a version is never authority. Protocol golden + socket/browser tests. |
| G17 | Source/control request pending or dialog/mutation completion races observed revoke/principal switch | Tree/state/data/dialogs clear; no further source start or stale success toast; no mutation autoretry. SDK/browser generations. |
| G18 | Catalog/limits/authz bundle publication races mixed deployment or full resync | Exact complete C/L/G/R and current epoch required; unknown client component gets authorized node placeholder, never permission fallback. Core/SDK/Shell tests. |
| G19 | Every writer entry point: API, loader/package upgrade, tenant provision, settings delete/revert, compound plan/apply | Negative guard/version-presence tests fail closed when each required proof is omitted; positive committed mutation advances correct tuple+outbox once. Audit source coverage matrix, not only a helper unit test. |
| G20 | Message/frame/definition/diagnostic malformed/oversized, forged tenant/subject/watch stamp | Bounded reject; no second checkout/RPC, raw global rows, credential, variable value or template/record payload in public/error evidence. Protocol/server/browser negative tests. |

## 7. Remaining engineering choices and review boundary

- **E01:** Select tenant-shaped materialization A versus new read-only RC preparation B using
  real bounded-fanout and type-boundary proof. A is preferred for a simple request boundary
  only if global-write/provision/restore costs and atomic coverage are proven; otherwise B
  requires its own explicit capability/security review. Neither is already approved/implemented.
- **E02:** Allocate the NEW global UI advisory namespace and implement complete writer-plan
  coverage/order. Do not reuse LAST_ADMIN or retrofit late global locks into existing17 helpers.
- **E03:** Pin protocol encodings for C/L/G/watchGeneration/sequence, global/tenant source rows,
  bounded catalog counts/bytes and static SQL projection schemas. Strings/ETags never confer
  permission; exact canonical ranges and overflow refusal need golden vectors.
- **E04:** Bind new watch events into actual config/principal/grant/follower handlers and define
  the measured five-second lifecycle/recovery budget. Existing record message families remain
  intact; there is no implied future adapter engine or new auth model.

Root's independent review remains OPEN until these source audits and proof plans are accepted;
actual G01–G20 native/deployed evidence is still required before runtime completion. This annex
preserves approved Q1–Q3 and typed state/control scheduling. No frozen milestone list/identity,
case scope, consumer pin, runtime code, release/tag or deployment is changed by this document.
