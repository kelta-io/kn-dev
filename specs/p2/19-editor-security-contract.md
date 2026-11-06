# P2/19 — Proposed editor protocol, current projection and proof contract

> SPEC approved2026-11-04: history option A (§5). Independent technical/security SPEC review
> closed by Root at `263bef075b06e8e3ad1f7cab1d9e84ef24b87d78`. Not Built; no Rust19/runtime/deployed proof.
> This completes the technical packet alongside [the main spec](19-generated-admin-editors.md).

## 1. Actual Next seams and prerequisites

Audited Core4970ac4, SDK0cbcce1, Protocol e89322d and existing SDK-web/Shell source inventory in
the prior independent projection/history reviews, rechecked against the paths below. Current `config_api::snapshot` uses RC and live settings
DefinitionRows; TypesCell is compiled OnceLock. It is not caller-current field authorization.
`config::item_form` substitutes top-level physical references, omits top-level null, and falls
back to UUID on missing keys; `config::build` may omit unkeyed rows/overwrite duplicate keys.
A writable projection must use a NEW strict bounded codec, not blindly export that diagnostic
snapshot.08's natural-key resource identity and read API remain unchanged.

Core `Pipeline::update_if` / `delete_if` receive the locked Record in a synchronous precondition;
that cannot asynchronously fetch schema sources, acquire late locks or transform the request.
Existing query engine If-Match is optional and uses the row updatedAt tag.19 requires its own
closed admitted transform-after-lock seam while preserving Gate, pipeline validators, effects,
version/provenance and outbox. It is not a second business validator/store UPDATE path.

Current14 stamps collection policy; `read_scope::cedar_access` is not proof that24 field or25
owner restrictions are implemented. `access::load` reports FIELD_GRANTS separately. A shared
Core current-field/history projector is an explicit prerequisite; use approved current field
semantics only. A registered restriction without an implemented authoritative evaluator closes
the affected capability, rather than assuming all fields/rows or adding an export/editor-only
FLS policy. No browser schema is an authorization token.

SDK17's writable RC preparation exists, but its current lock prefix cannot simply acquire new
catalog locks after metadata. Core17 completed write-owner integration, proposed20 RO-RR and29
RO/RW-RC modes are not asserted available.19 needs purpose-scoped read RO-RC and write RW-RC
preparations over ONE pool/physical transaction/TxId, with fixed private platform observation,
irreversible exact-tenant narrowing and sticky noDDL. They can share internal mechanics with
those proposals; none is renamed/reused as an isolation-mode substitute.

## 2. Concrete protocol surface and identity

All NEW operations below require Protocol OpenAPI/JSON Schemas before implementation:

| Operation | Closed contract |
|---|---|
| GET `/api/admin/config/editor-types` | `config-editor-types`, id configType; current authorized type metadata/schemaHash/schema, capabilities and generated route names. No modification of08 config-types/config-items. |
| POST `/api/admin/config/types/{type}/form-context` | Read-only `config-form-contexts` query with bounded editable draft content and optional recordUUID; returns effective resolved schema/hash/domain. No writes or arbitrary source URL/resource executor. |
| POST `/api/admin/config/types/{type}/reference-options` | Read-only `config-reference-queries` query: authoritative source pointer + bounded draft/sibling inputs/search/page; server derives target/within/schemaFrom, enforces current source and target access, returns bounded minimal key/label options. Never accepts a target table/scope/permission from client metadata. |
| GET `/api/admin/config/types/{type}/records` | Paginated `config-records`, stable id `<type>/<canonicalUUID>`, read-only recordId/configType/key/provenance/modified; content contains only currently readable EDITABLE top-level fields; readOnlyContent separately contains EVERY currently readable field outside the caller's editable domain, including all readable fields when current UPDATE/type write capability is denied; content is then empty and the editor remains fully readable. Neither includes hidden/server-only fields. The field domains are server-owned. |
| POST same records collection | data.type config-records, no client id, attributes.content; required If-KN-Schema-Match.201+Location+ETag. |
| GET/PATCH/DELETE `.../records/{recordUUID}` | Path UUID is separate from type; never encode compound resource id as one URL segment. PATCH data.id must equal `<type>/<pathUUID>`; body tenant/type overrides refused. PATCH attributes.content is complete editable-domain replacement.200; DELETE204. |
| GET `.../records/{UUID}/history[/{version}]` | Current-authorized `config-history` projection, bound versions; version is canonical positive signed-i64 decimal, not lossy JS number. |
| GET `.../records/{UUID}/diff?from=V&to=V-or-current` | `config-diffs`, explicit presence pairs below, current authority. to=current needs a live readable row. |
| POST `.../records/{UUID}/revert` | data.type config-reverts, attributes.version; required current If-Match and If-KN-Schema-Match, current write plan/pipeline;200 new current projection/version. No deleted-record resurrection. |
| GET `/api/admin/config/audit` | `config-audit-entries` from the SAME record_version facts, no new audit writer/table; bounded authorized SQL pagination. |

History id is `<type>/<recordUUID>/<version>`; diff id is `<type>/<recordUUID>/<from>/<to>`
with validated components. No uniform JSON:API resource ever uses a bare UUID where the
underlying collection participates in identity.

GET/list/schema/options/history/diff/audit use private,no-store and current Gate. No304 shortcut
or shared cache. POST/PATCH accept only declared writable members, not read-only decorations.
Foreign/missing stable item is404; global auth401/API_ACCESS403 retain current contracts.
Unknown type/record does not become a PlatformActor lookup. Explicit forbidden content fails
without comparing/echoing its stored value. Body type/id conflicts retain TYPE_CONFLICT/
ID_CONFLICT; client-generated IDs retain CLIENT_ID_UNSUPPORTED.

The projection ETag is a quoted deterministic hash of a versioned domain and length-framed
current tenant/type/UUID, underlying row version, canonical visible projection, codec version,
effective schema hash and opaque current authority/lifecycle stamp. Hidden bytes never enter
it; a changed row version invalidates it even if visible bytes are equal. It is a write
precondition, not a bearer/read capability. Exactly one strong tag is accepted. Missing/blank/
wildcard If-Match for PATCH/DELETE/revert is proposed428 PRECONDITION_REQUIRED; malformed/list/
weak tag is400 INVALID_PAYLOAD; a valid stale tag is existing409 STALE_WRITE/Conflict. Current
admission precedes precondition comparisons; stale tag precedes business-body validation as
existing locked writes do. Schema-hash preconditions are compared after current admission/existence and before the row
ETag, so a changed schema produces the specific review/reload condition even if both are stale.
New errors require Protocol publication, not guessed runtime support.

`If-KN-Schema-Match` is a proposed exact lower-case64-hex hash header for create/update/delete/
revert. Missing428, malformed400, current mismatch proposed409 STALE_SCHEMA/Conflict; no writes.
Expose/allow the header in SDK/CORS contracts. GET attributes.schemaHash includes the effective
resolved schema-source closure, not merely static08 type hash. The server rederives it; client
hash/capabilities are never used to choose a permissive schema or privilege.

## 3. One current schema/authority/write boundary

Proposed private `ConfigProjectionReadOwner` / `ConfigProjectionWriteOwner` do not expose a
PlatformTx, arbitrary executor/callback, generic platform-key list, role converter or second
pool checkout. Immutable verified tenant+actor+original monotonic deadline covers all stages.

1. Preplan the complete scope/lock footprint from authoritative compiled registration and
   bounded request shape. For global schema-from definitions use the reviewed NEW20 catalog
   relation guard; tenant config/schema/authority facts use its target guard. Acquire strongest
   required modes at the original prefix:20 catalog → sorted20 tenant guards →29 UI when
   affected → sorted17 metadata → LAST_ADMIN when required → lower row/user/DDL locks.
   This is a NEW shared foundation prerequisite, not an implemented20/29 capability. Read
   takes SHARE guard/metadata; write takes catalog SHARE for schema observation and target
   ROW EXCLUSIVE + metadata EXCLUSIVE. A write changing catalog schema takes catalog ROW
   EXCLUSIVE instead; classify that mutation before guards, never upgrade a held SHARE later.
   Destructive guard/schema lifecycle takes ACCESS EXCLUSIVE upfront, never a late upgrade.
2. In RC, read fixed bounded platform facts AFTER fences: required setting_definition/schema/
   exposure/owner records, required package_state hashes and exact current target-tenant facts;
   only EXISTS platform_admin for this actor/tenant when exposure requires it. No arbitrary
   platform values, vault, other tenants or role escape. Freeze the owned source map.
3. Irreversibly narrow the SAME physical transaction to exact TenantTx/noDDL; verify target
   status/schema/incarnation/current subject/profile/API_ACCESS/nonportal VIEW_SETUP, SQL R
   exactly matching complete installed policy/current ticket/follower epoch, and current
   underlying operation authority. Compare package_install/package_state/binary schema-owner
   fingerprints (package hash includes kernel+files), not version strings or cached registry.
4. Resolve schema-from and reference sources through the strict storage-aware08 codec in that
   transaction. Physical by-id fields translate key↔UUID; genuine key refs stay keys; nested
   JSON follows its DECLARED representation. Never rewrite UUID-shaped strings by heuristic,
   split composite natural keys, use diagnostic UUID fallback, guess a platform/foreign
   target, silently drop an unkeyed eligible row or overwrite a duplicate(type,key).
5. Sources are protected by the complete prefix; pin resolved `(scope,type/key,pointer,
   contentHash,schemaHash)` closure and current projected field domain. A dynamic source not
   in the preplan aborts/rolls back and replans OUTSIDE the locked boundary within original
   budget; no refresh/RPC/extra checkout/late guard under row locks. Revalidate source closure,
   field domain and effective schemaHash before target DML; guards retain them through commit.
6. Lock target once through the admitted write owner. Compare current strong ETag/schemaHash,
   then compute delta against this locked authoritative row/current visible EDITABLE domain.
   A changed field domain/stamp invalidates the old ETag before body comparison. Omitted
   optional writable top-level field clears; omitted required fails. Hidden, read-only,
   derived, immutable, server-maintained fields outside the editable domain survive omission.
   Explicit attempts to submit them fail even if equal, avoiding an equality oracle. Immutable
   fields are displayed separately, never serialized back as writable content.
7. Normalize using existing field storage types; compare after normalization. Arrays and JSON
   attributes replace whole values; nested absence/null/container/array order remain distinct.
   Edit clears do not reapply create defaults. Top-level nullable08 content still elides null;
   no invented raw-null distinction in the editor. A normalized no-op returns current
   projection without a new version/outbox; unchanged immutable decoration never makes a write.
8. Existing pipeline validates the reconstructed prospective row under original caller, then
   effects/history/provenance/outbox commit atomically. NEW closed transform-after-lock seam
   carries the same Admitted/TxId/plan evidence; no direct store mutation/reentrant planning.
   Errors/deadline/lifecycle loss roll back. No automatic POST/PATCH/revert/DELETE retry after
   an ambiguous response; preserve draft, report uncertainty and explicitly re-read first.

Every source writer must join this prefix, including settings definition/exposure/defaults,
loader/package install/revert, direct principal/grant writes, schema reconciliation and31
mixed plan/apply. Preserve legitimate atomic jobs with completed owning plans, not silent
transaction splitting. A missing writer integration or shared field projector blocks the
capability/readiness. Same-pool capacity-one/transaction-PgBouncer/cancel-reset proofs are required.
Unlike20's RR initialization, RC freshness here is from fenced current statements; it does not
establish or claim a cross-transaction snapshot. Unknown policy/schema proof is503, not last-good.

## 4. Current historical projection and presence

Core history::snapshot stores an object including actual present/null fields after server-only
filtering; existing history::diff collapses absent to null.19 must project from those stored
maps with a new presence-preserving response, rather than pretend the old diff has that data:
`config-history` attributes are `{version,operation,changedAt,actorId?,content}` (version string,
current-projected logical content, opaque actor ID only). The proposed diff is
`changes:[{pointer,before:{present:false}|{present:true,value:JSON},after:<same union>}]`.
The unions are closed; present=false forbids value. Only currently readable fields survive.
Nested JSON changes preserve exact logical values; no fabricated top-level distinction after
08 null-elision. Raw snapshot presence can be shown in historical diffs when actually stored;
if unavailable/legacy-uncertain, mark that version's presence fidelity unsupported, never guess.

One Core historical admission/projector serves ALL CONFIG history/version/diff routes, the new
projection, audit, counts/filter options and reference labels. Existing generic `/api/{type}/
{id}/_history`, version and _diff must route through it; otherwise they bypass the new policy.
Data-record history30 remains outside this change. Reproject using current schema/server-only/
exposure/approved field boundaries; historical snapshots/old profile grants never supply
current authority. Actor display is current authorized minimal identity or opaque ID, never
an implicit user email/name join. Denied/deleted reference labels show only generic unavailable,
never raw hidden target identity, old secret labels or a foreign/platform fallback.

For live rows also require current row-read policy. Deleted nonpersonal CONFIG uses §5's
selected setup-history entitlement and current collection/exposure/field projection, not an
owner check against an empty row. No snapshot owner field grants deleted-history access.
Any type declaring personalField or an unsupported row-specific historical policy closes
history/diff/audit capabilities for the entire type, including platform admins, until a
Core-owned trusted historical classification/policy exists. No installed personal CONFIG job
was found requiring expansion now. New modules inherit fail-closed defaults. Unsupported
history is proposed503 HISTORY_POLICY_UNAVAILABLE for an otherwise authorized type requester;
ordinary denied/foreign lookup stays404, no existence or count leak. Never return fake empty.
Revert is allowed only for a currently existing readable+writable row; it strips fields no
longer writable, then applies a current reviewed prospective delta/pipeline. Old versions stay
immutable and a meaningful revert creates a NEW version; an effective no-op does not.

Audit identity is `<type>/<recordUUID>/<historyUUID>`; pagination uses createdAt DESC then
historyUUID DESC. Default/max time range, selected-version and byte bounds come from the
registered operator settings below. Page default/max reuse current `query.page-size.default`
and `query.page-size.max-http` (currently20/200 defaults, ceiling1000); no new100/1000 literals. Closed filters: `filter[configType][eq]`, `filter[recordUUID][eq]`, `filter[actorUUID][eq]`,
`filter[since]` / `filter[until]` UTC
RFC3339. Invalid/oversized filters400 INVALID_QUERY. Authorization is applied in SQL BEFORE
page/count/actor options; no fetch-all then client mask. Cursor is bounded versioned opaque
query position tied to tenant/current authority/filter hash, frozen query-time upper filter and
last returned `(created_at,historyUUID)` tuple, carried in closed `page[cursor]`. Continue with strict tuple `<` in the same DESC
order, not OFFSET. It is NOT authority: decode/validate scope and reauthorize every page;
changed authority/schema stamp refuses with reload condition. The upper filter is a timestamp
predicate ONLY, never a commit watermark or cross-request snapshot. `record_version.created_at`
currently defaults to PostgreSQL transaction-start `now()` (0003_kernel_metadata.sql; the
history INSERT omits created_at), not commit time. UUIDv7, version and sequence order are
not commit order either.

This is LIVE pagination: a transaction begun before page1 can commit afterward with a timestamp
inside the frozen filter. If its tuple is below the current cursor it may appear on a later
page; if above the cursor it is not revisited and may be absent from that traversal. A row
already returned never repeats in one descending traversal because its tuple is immutable.
All normal writers must append history only; production SQL protections reject UPDATE of
created_at/id and deletion/reinsertion that could move an existing audit identity. Any future
retention operation must preserve cursor guarantees or explicitly invalidate affected cursors.
Current revocation may additionally remove rows or force a reload. Refresh explicitly starts
a new traversal/current query-time bound and can reveal late commits, subject to current
filters/authority; UI labels this as live audit, not a complete as-of export or an exact total.
Each page is one current authorized SQL observation; no retained SQL transaction/pool slot,
durable reader cut, writer wait/fence or hidden request replay is introduced. Empty terminal
page is traversal exhaustion, not proof that every commit before a time has been enumerated. No unbounded total count or
hidden payload in cursor/error. Selected-version, per-version and response bounds use the
settings below; existing stricter service deadline and registry/walker bounds still win.
Refusal is503, never truncation. A byte refusal must identify only the safe limit key and
operator remediation, not expose values or turn an oversized item into an empty history.

## 5. Approved history delegation —2026-11-04

Craig selected **A**: current nonportal VIEW_SETUP AND current Cedar READ of each nonpersonal
CONFIG type, with all current tenant/exposure/field restrictions above. A read-only setup
reviewer can inspect that config's changes; ordinary record READ without VIEW_SETUP cannot.
No new VIEW_SETUP_HISTORY permission or automatic grant/bypass is introduced. This does not
authorize personal tombstones, new FLS semantics or deleted-record restores. Root independently
closed technical/security SPEC review at exact `263bef075b06e8e3ad1f7cab1d9e84ef24b87d78`; runtime S01–S12,
protocol/SDK/projector/OS/bundle and deployed evidence remain pending.

## 6. Settings, quotas and generated route capabilities

Keep p1/04/06 authoritative settings APIs: `/api/admin/settings` effective resources and
`/api/admin/setting-values` stored overrides. Precedence user→profile→tenant→tier→platform→
default is narrowed by allowedScopes; current public admin CRUD exposes tenant/tier/platform,
not invented profile/user override routes. Render those absent capabilities closed. Platform/
tier and protected tenant values require current platform-admin authority; other tenant writes
require definition.writePermission. Platform exposure is404 for others; nonportal VIEW_SETUP
is additional read condition. Other-tenant settings use only the existing platform-admin
`/api/admin/tenants/{tenantId}/settings` /setting-values routes, target tenant-scope only.
Do not smuggle scope/tier/key edits or tenant UUIDs through config-record replacement.

Show effective value/source/chain and the actual stored override separately; delete its
stored value resource to inherit, never POST the current inherited value. Dirty scope switch
requires discard confirmation. Definitions are server-owned; local schema edits cannot widen
allowedScopes/exposure/protection. Existing quota meta.usage is used only when returned valid;
finite/zero/unlimited/exceeded are derived with approved06's semantics. Missing/unavailable/
malformed usage shows Unknown/unavailable, not0 or percentage. Zero with usage>0 is exceeded;
unlimited has no percentage; error retains the previous form draft but not stale authority.

Generate package-owned route metadata from registration: list name `core.config.<type>`,
detail `core.config.<type>.record`, paths `/config/<type>` and `/config/<type>/:id`, common
target `{kind:"view",ref:"core.config-editor",params:{configType:<type>}}`, a seeded view of
area `setup` holding the block `kn.config-editor` (spec p2/41 C3);
category `core.configuration`. Type's existing lowercase max63 domain fits route name100.
No new per-type JSX/switch and no per-type view. The server half and the block do not wait for
29; the seeded routes land with it. These routes are ordinary rows under33 and41. Shared
JsonSchemaForm/control model is NEW SDK work; existing RecordForm transport/draft/errors and
UI controls are reusable, current JSON textarea is not nested/schema-from support.

Existing route permissions are any-of system permissions; VIEW_SETUP alone cannot filter
per-type READ. NEW Core-private `SetupTargetAdmission::ConfigTypeRead(type)` filters these
registered targets in manifest using the same ConfigProjectionRead owner before exposing
labels/routes. It is a closed generated target capability, not arbitrary descriptor code or
browser authority. Direct deep links still reauthorize API reads/writes; unsupported/current
unusable targets close. Static route buttons never imply allowed mutation. Preserve22/33
menu/route ownership and09a setup bundle isolation/budgets.

Tenant UI consumes existing platform-admin tenant APIs/status enum and grant checks. Confirm
only already-supported disruptive transitions; cancel sends no mutation. Never add tenant
DELETE, elevate a tenant manager, duplicate17 invitation/bootstrap bearer handling or turn a
command receipt into a credential URL. Failures show safe current server status, not success.

## 7. Mandatory internal fault proofs (all runtime evidence pending)

| ID | Actual boundary / assertions |
|---|---|
| S01 | Same UUID in two CONFIG tables + key rename retain type-qualified stable identity;08 item identity remains natural-key. |
| S02 | Actual strict storage codec: physical refs vs nested by-id/by-key, UUID-shaped/composite keys, current hidden targets, duplicate/unkeyed rows and schema-from source closure. No UUID fallback. |
| S03 | Locked delta: optional omission clears, required omission refuses; hidden/newly revoked/immutable/derived survive omission; explicit forbidden equal values refuse without oracle; nested null/arrays/default/no-op. |
| S04 | Pause before lock/transform: row/schema/schema-from/current permissions change independently; exact conflict/denial and no history/outbox/partial effect. |
| S05 | Every schema/authority writer and mixed loader/31/revert/settings/Identity path uses original prefix; destructive lifecycle strongest guard mode upfront; no lock upgrade cycle. |
| S06 | Pool1 + PgBouncer + each cancellation/timeout/reset stage proves same TxId/deadline/noDDL/exact target/no privileged state leakage. |
| S07 | One current history projector across ALL routes, existing CONFIG endpoints included; deleted/personal/field/server-only/exposure denial filters payload/counts/options/labels/cursor. |
| S08 | Stored missing→null/null→missing/arrays and legacy presence uncertainty, current schema removed fields; no invented historic data or direct-store revert. |
| S09 | Same-timestamp cross-type descending keyset pagination; actual two-connection writer begins before page1, pauses BEFORE metadata guard while page1 holds SHARED; writer waits EXCLUSIVE, page1 finishes, then actual pipeline history insert/commit: late tuple below cursor appears later, above cursor is absent until Refresh; neither duplicates nor claimed commit cut. Create baseline tuples before/after the paused writer BEGIN to test both cursor sides without bypassing guards; immutable sort-key mutation must fail. Current-stamp change instead forces reload. Rollback/no audit row, cursor tampering/current revoke/time/size overflow and bounded SQL before materialization. |
| S10 | Current settings scope/protected/platform/tier/other-tenant checks remain authoritative; no generic editor bypass; usage failure is not0. |
| S11 | Actual registered config fixture type+schema-from descriptor auto-generates editor/routes; current manifest capability denies hidden type, forged descriptor/body cannot grant. |
| S12 | Keyboard labels/focus/field-error association, two-tab conflict+retained draft, unsaved navigation/scope switch, source invalidation and no mutation retry. Entry/build budget proves setup excluded from shell entry. |

Executable black-box locations and R1–R14 coverage are tracked in the main spec. Internal
fixtures must run the actual production codec/admission/pipeline/SQL and browser components;
no fake authorization/export/form implementation counts as those proofs. Independent SPEC review/product approval are recorded above. Protocol publication and a
distinct implementation session with S01–S12 proof remain required. Runtime completion is
not inferred from approvals/typechecks/discovery.


### Browser contract markers and positive fixture admission

Proposed page metadata also registers `core.config-dictionary`→`/config-dictionary`,
`core.settings`→`/settings`, `core.quotas`→`/quotas` and `core.tenants`→`/tenants` with their
actual backend capabilities. These are proposed generated/admin descriptors, not29 views or
permission bypasses. Stable test markers describe layout/state, never schemas or authority:
config-form, setting-row/setting-effective-source, quota-row, config-dictionary/dependencies/
dependants and tenant-row. Mutations use explicit dialogs; unsaved navigation is a labelled
alertdialog with Stay/Cancel, not silent draft replacement. Tenant status dialog Cancel is
observable no-effect, even if current status list is unavailable.

Positive fixture setup may poll only an authenticated owned detail GET after confirmed201/200,
matching trusted expected type/UUID/name/content, within the existing5s budget. Transient14
fail-closed403/404/503 during metadata rebuild are allowed ONLY in that scoped barrier. Do not
retry mutations, immediate-visibility assertions, ordinary denial or general API calls. A
successful write response is the admitted mutation result, not proof that an asynchronously
rebuilt authorization bundle is already usable; current read still fails closed until ready.


### Client generation, draft and failure boundary

Query keys include authenticated workspace/tenant, principal/session generation, configType,
recordUUID and scope where applicable; metadata/capability/source invalidation increments the
local generation. Account/tenant change, observed permission denial/revoke, schema/source
invalidation or unusable admission clears old server content/history/reference data and
aborts in-flight work before new reads; late response/error/action completion from an old
generation cannot repaint it. Ordinary field-validation failure with unchanged authority
retains the visible draft.409 or503 retains an owner-bound draft only in quarantined memory,
not a last-good protected tree; restore only after fresh current schema/admission and explicit
review, intersecting the NEW editable domain. Forbidden/removed fields are discarded without
printing names/values in generic errors. No local-storage/session-storage draft persistence,
automatic coercion, mutation retry, cross-principal draft reuse or29 view-watch assumption.
Existing realtime/permission invalidations must be wired into this new shared editor owner;
current collection subscription alone does not prove schema/permission freshness. S04/S12
must cover observed revoke, delayed read/save response and tenant/principal switch.


### Bounded shared form context

Use08's registered schema/resources and server validator; resolve only local/registered refs
and declared schema-from sources, never remote network schema URLs. Shared SDK form logic
supports required/enum/closed objects/arrays and declared schema branches with logical draft
values; unsupported widgets show an explicit bounded JSON editor/error, never silently omit
fields or treat unsupported validation as success. Browser validation is feedback only.
Server-provided currently readable fields outside the editable domain remain in readOnlyContent,
including ordinary readable fields when UPDATE or the type mutation capability is denied.
GET/schema/list/history retain current READ checks and do not require UPDATE; no blank editor
or hidden readable fields merely because the caller cannot write. The same field appears in
exactly one of content/readOnlyContent; server-only/hidden fields appear in neither.

Canonical proposed runtime operator settings (NEW typed Protocol registration, all integer,
platform-only/protected/exposure=platform; no per-user/client override). Values are deployment
controls, not Rust/UI constants; listed finite schema maxima are protocol ceilings, not
assertions of current capacity. Existing stricter request/query/schema/deadline limits apply
at their own boundary; a GET read must not inherit an unrelated mutation-body limit.

| Setting (prefix `config.editor.`) | Default | Finite range |
|---|---:|---:|
| `max-schema-nodes` |10000|1–100000|
| `max-schema-depth` |32|8–128|
| `max-source-dependencies` |128|1–1024|
| `max-form-bytes` |16777216|1024–1073741824|
| `max-response-bytes` |67108864|1024–8589934592|
| `history.default-range-seconds` |86400|1–2678400|
| `history.max-range-seconds` |2678400|1–31622400|
| `history.max-selected-versions` |100|1–10000|
| `history.max-version-bytes` |16777216|1024–1073741824|

Reject inconsistent effective controls: default range exceeds max; response budget cannot
represent one permitted form/history version plus its schema/presentation/JSON envelope.
Reference options and history/audit pages reuse existing query page settings; tighter internal
walker/response budgets may refuse the entire request, never silently shrink its schema or
omit fields. Count rows, nodes, bytes and transitive edges while reading/walking, not after
fetch_all; bound final escaped response too. Fixed privileged preparation reads only these
allowlisted keys plus the declared source/program facts; no arbitrary setting executor.

Legal-large-item compatibility is required, not assumed from a1MiB draft default. Current
`edge.request.max-body-bytes` allows1024–1073741824, default10485760 (p1/10; actual packaged
setting), so an otherwise legal message-template/config item above1MiB must remain viewable
and its authorized history retrievable after operator configuration; the old1MiB/16MiB hard
ceilings are removed. API writers, package/import writers, generated values and response JSON
expansion must be audited to establish the largest currently legal/readable item and history
snapshot. Production S09 must create/read/history a >1MiB fixture through the real API and test
raising controls to admit it, while lower controls fail explicitly without data loss. It must
also prove configured upper bounds cover the actual supported legal domain, including diff
of two maximal versions and schema/context overhead. If a legal current job exceeds these
proposed finite ceilings, raise the typed ceiling through that proof/review before accepting19;
never silently declare that job unsupported. A list may require page size1 for a large item;
no permanently oversized single item may be made unreachable by pagination.

No limits or headers are asserted already
published. S02/S06/S09 include oversized/cyclic/context-tampering/cancel cases using production
code, and source/body values never appear in request URLs, diagnostics or public proof logs.

### Projection metadata and authoring transport are data, not per-type UI switches

editor-types capabilities contain current booleans read/create/update/delete/history and a
closed authoring transport identifier. Ordinary registered CONFIG uses config-records; the
settings owner registers its setting-values transport as settings through the existing typed
settings APIs. Its generic config-record mutation capability is CLOSED, preventing a scope/
protected-write bypass. Registration supplies the adapter descriptor, not browser code checking
`type === setting-values`, a raw transport URL or arbitrary code. A future unsupported adapter
closes its capability visibly. Tenants are not a CONFIG type; their separate lifecycle page
uses its existing owner. Read-only/protected types still get an authorized read-only editor.

Published form schema is the CURRENT caller-readable field projection, not the raw full
system schema with hidden names/defaults left in required/conditional/reference metadata.
Only visible read-only decorations and editable fields appear. Preserve hidden stored values
in the locked prospective row; apply full authoritative server validation there. If schema
branch/context/reference options require an unreadable dependency and cannot be safely
projected, close that form/context capability with explicit unavailable response instead of
leaking a branch/value or silently weakening constraints. The future24 shared projector owns
new FLS semantics;19 does not infer them. S02/S03/S07 must cover schema metadata and field
errors as well as stored values. No raw server-only value enters content, schema, ETag input,
options, history, diff, error or log; opaque row/source versions detect hidden changes without
hashing hidden business bytes into a public equality oracle.


### Actual audit Refresh contract

Register the generated current-history capability as `core.setup-audit` at `/setup-audit`,
using the same backend admission/filter policy; navigation is not authority. Closed optional
UI query filters `configType`/`recordUUID` map to the corresponding authorized API filters.
The `config-audit` region has labelled Page size, Next page and Refresh controls and real
`config-audit-entry` rows with their returned `data-entry-id`. Refresh discards ALL old cursor,
upper query bound, pages and displayed rows, increments the client generation and issues one
fresh first-page GET preserving explicit filters/page size. Late old-generation responses
cannot append/repaint; no mutation or automatic retry is sent. Current denied/unavailable
response clears protected rows rather than retaining an old tree. Existing cross-page labels
state live results; no complete as-of/commit-cut label or exact-total promise.

Required production S09 tests `audit_late_commit_above_cursor_requires_refresh` and
`audit_late_commit_below_cursor_joins_live_page` use two real pooled connections and real
pipeline/history routes: BEGIN writer (transaction time anchored), pause before metadata
exclusive; create committed baseline rows before/after that BEGIN as needed; page1 holds the
real metadata shared fence and captures tuple; resume writer to wait exclusive; release/return
page1, then let writer acquire/write/commit. Continue with unchanged authority or explicitly
assert required reload if the chosen writer changes the bound stamp. Above-cursor history is
absent from the continuation and present after fresh Refresh; below-cursor history may join
continuation without duplicates. Include rollback (no row), equal-timestamp UUID tie,
immutable-sort-key refusal and current revocation. Do not insert before page1 behind a fake
unfenced read or expose a public timing/fault endpoint. These are mandatory unimplemented
production tests, not evidence supplied by the static browser traversal.
