# P6.15 — Published data projections and public media attachments (security)

> **Status:** ✅ Built and formally gate-tested (2027-01-02; [Public Media gate evidence](../../reports/p6-public-media-gate.json) and [Files evidence](../../reports/p6-files-gate.json)). Craig approved the recommended design on 2026-12-25, the public representation on 2026-12-26, and the generic native intake, publication, moderation defaults and limits, and private-by-default imported media on 2026-12-30. Tenant-specific public projections and converter import/rehearsal remain Phase 7 work. Section [6](#6-implementation-order) records the approved delivery order.
> **Repos:** kn-dev, kn-files, kn-protocol, kn-core (only if a narrow parent authorization capability is needed); tenant modules own the exact domain projection. **Reference:** p2/03 C16, p2/25 C9/C15/C25, p3/07, p4/06, p6/04, p4/16 C9. Legacy Kelta aggregate bypass and guest upload routes are evidence of user jobs, not acceptable security primitives.

## 1. Scope

Inventory rows: `files.public-media` (new); the ordinary `files.attachments` contract remains in p6/04.

A tenant collects reports containing private per-person notes and numbers, and publishes an
approved summary by public catalog item (count, average of an approved numeric field by approved
category, latest approved status/time). It also allows readers to view published image submissions
from members or anonymous visitors, with constrained public intake. Neither job grants access to
private source reports or arbitrary attachments. The generic aggregate/owner scope contract stays
unchanged. Domain field names and catalog conventions belong in tenant configuration or a tenant
module, not platform code.

## 2. Work item A — Fixed public projections

| # | Rule | Design and references |
|---|---|---|
| R1 | Private source rows keep current owner scope, object and field grants; absent/denied credentials cannot bypass via `_aggregate`, sort, filter, list, include, sparse fields, count or guessed ids. | p2/03 C16; p2/25. No new caller flag or special aggregate privilege. |
| R2 | Tenant admin publishes only an independently reviewed named projection. It binds exactly one approved data collection, one approved public grouping/key, fixed allowlisted grouping categories and measures, permitted latest-value fields and time field; no client-controlled SQL, source collection, column, arbitrary grouping, `include`, or filter. Public caller supplies only known catalog key; absent/ineligible key and private source inaccessible both yield safe empty/404. | Prefer a tenant-owned module or a materialized data collection maintained by existing flows/job and record API. The platform is generic already. No implicit publication merely because Guest has a source collection read grant. |
| R3 | Projection emits only schema-declared public fields: group key, count, average (numeric or null), bounded totals, approved status values and timestamp, latest selection by recorded time then deterministic row id. Null/empty values handled explicitly; never emit private raw notes, source id, owner/contact, other measures, arbitrary source strings or row arrays. A field that may carry arbitrary personal text cannot enter a public projection merely through config. | Module package `public` route or Guest read on separate read-only projection collection. Module calls ordinary API as its least-privileged installation principal, with only approved source field reads; not as platform admin. |
| R4 | Report create/update/delete or eligibility/approval change changes projection; use recompute per key via record-change subscription (p3/07/p4 modules) or bounded incremental recompute plus scheduled reconciliation. Re-read current scoped source rows, group/aggregate with existing `_aggregate`; latest uses fixed page[size]=1 and allowed sort. Deduplicate concurrent runs and update output with ETag/conditional writes, support zero-row deletion, imports/rebuild, monitor last success/freshness. | If a fixed live module read is small enough, use it instead of materialization. Privacy withdrawal must be reflected immediately after source write or within explicit recommended 60s publication lag; stale materialized output becomes unavailable rather than serving revoked data beyond approved interval. On privilege revoke/uninstall, stop publication at once. |
| R5 | Public totals must not permit arbitrarily pinpointed one-person data. Select inherently publishable categorical/numeric fields with explicit data use notice and approved minimal grouping, use suppression threshold where risk requires (minimum 3 by default for aggregate groups unless reviewed per projection; never include a small group in overall totals that permits subtraction), and latest-status publication only for explicitly opted-in public field observations. Avoid time filters or user-specific key ranges; no counts of private values. | Legacy no-minimum behavior is a deliberate privacy review decision, not automatically inherited. A tenant that must display individual status designs its input as consented public status distinct from private report. |
| R6 | Guest rate limits and public route response caps apply. Config/consent and projection output changes audited. No unrestricted service-token exposure, public writer, cache past approved age, arbitrary egress or raw source data in artifacts. | p2/18 admission, p4/06 public route caps and no-store. |

### A design recommendation

Use a tenant-owned package with a typed `public-summary` data collection or a narrow public
module resource `GET /{slug}/modules/<publisher>/summaries/<catalogKey>`. No new generic endpoint
that reads outside the caller's `_aggregate` scope. If the module owns live projection, its
manifest names the exact source collection and fields and only read permissions needed; if owner
scope requires wide row visibility for its service principal, the install consent explicitly grants
that source collection privilege, and output code cannot generalize it to any collection/query.
Prefer an independent projection collection when existing flow/record tools can compute and update
it with the approved service principal. Source consent and projection rules checked before install.
Response schema is closed and uses `application/vnd.api+json` resource with aggregate items and
latest approved fields, no raw ids. Both approaches preserve p2/25 guest source rules.

## 3. Work item B — Deliberately published media

Current kn-files attachments require signed actor + parent read/update (p6/04) and `/content`
streams only authenticated attachment bytes. A public `<img>` cannot add a bearer. A tenant's
public media collection requires a new **narrow** publication and guest intake contract if it is to
replace special legacy endpoints. Prefer existing kn-files storage, MIME sniff, quota, ownership,
completion and audit. No bypass of required parent attachment routes or anonymous read to all files.

| # | Rule | Design |
|---|---|---|
| R7 | Admin explicitly enables one public-media data collection/slot with allowed passive image MIME types, per-object maximum bytes within existing limits, guest intake separately default off, guest read separately default off, safe publication state and tenant budgets. Config changes require setup-grade grant, audit and destructive/widening consent. Only explicitly published records whose parent is guest-readable can expose media. | Reuse data collection Guest read/create decisions; if no current capability asks the core for a specific guest parent read/create decision, add only a scoped kn-files capability for this collection+operation, checked through normal p2/25 field/row rules, tied to verified tenant, install and operation. Never a raw arbitrary record reader. |
| R8 | Signed member creates allowed public-media entry/attachment via existing parent-scoped flow with normal owner checks; anonymous intake (only when explicitly enabled) creates a bounded pending upload resource tied to a particular eligible public media collection and allowed catalog parent/key, no member/tenant id supplied. Pre-allocate pending row/attachment and scoped random single-use completion secret (store hash, TTL), no caller-supplied bucket/key. Guest cannot edit arbitrary rows, finalize someone else's upload, change parent or owner. | Public module route receives signed tenant and anonymous client from platform, no caller token (p4/06); do not infer user from cookie/header. Need explicit narrow public-media intake route and parent/create-grant admission, per-attempt guest quota and rate bound; public route does not impersonate a member. Strong random capability for only completing pending bytes, not authorizing record update/delete. Reuse file store reservation and quotas. |
| R9 | PUT presign exact pending object with signed size/type/headers, short TTL; complete verifies same upload capability+collection+tenant, object exists, actual size/MIME sniff and digest, no executable/SVG, no arbitrary key or redirects. Invalid/missing bytes remain unpublished; expiry cleans reservation/object; caps on pending count and guest daily bytes. On finalize publish only if policy permits auto-publication or explicit moderator approval; normal metadata visibility is gated until finalized. Same completion retry safe. | p6/04 create/complete and sweeper, validation scan; store private, no bucket policy for public. Signed user operation keeps ownership. Guest callback only consumes scoped proof; it is not permission to edit metadata. |
| R10 | Public content read `GET .../public-media/{publicId}/content` returns only a STORED, published object tied to current guest-readable parent and configured collection/policy, by tenant + typed public identifier, never raw key. Missing, other tenant, pending/private/revoked/parent denied all `404`. Stream passive bytes with `nosniff`, exact safe media type and validated length; allow cross-origin embedding for this explicit public-media route only (existing module defaults same-origin require a narrowly specified header profile), no cookies, no broad CORS credentials, no mutable attachment URLs. | Reuse kn-files `content` stream limits; if public stream not supported by existing p4/06 response mode, add explicit module route capability restricted to `GET` passive public media with schema/headers and setup consent. Alternative safe signed URL returned in public metadata for approved immutable derivative with short TTL and bounded revocation, if client renders resolved URL; no arbitrary storage key query or redirect, no browser caching beyond policy. |
| R11 | Member edits/deletes only according to existing parent update and attachment rights; guest cannot delete; moderator approval/unpublish/revoke affects public content on next read; delete/erasure cleans bytes and public metadata. No read after withdrawal through own cache/store URL beyond approved bounded short TTL. Private and public media share no broad bucket grants. | p6/04 delete and p2/25 guests no edit/delete. |
| R12 | Migrated photo records and bytes are mapped to correct authorized parent/publication state, with source identity, object hash, dimensions/type and disposition; orphan/invalid/unverified or missing bytes are blockers or remain unpublished with reviewed disposition. No production object values in reports. Imported guest author follows target `createdBy=null`, retaining reviewed provenance without mapping nil UUID to real user. | Migration converter, storage fixture. |

### B suggested contracts

Section 3.1 fixes these initial contract shapes for implementation.

- `public-media-policies` or equivalent typed per-install protected config, keyed by data
  collection, approved public slot/publication flag and admission limits. No generic metadata
  fields exposed as arbitrary policy expressions. Public writes execute only if guest create on
  configured public data collection would pass the existing guest gates. Regular signed upload
  still uses p6/04. Keep separate public routes because module `auth: public` strips credentials.
- Public intake: `POST /{slug}/modules/kn-files/public-media-uploads`, JSON:API attributes
  `{collection,catalogKey,name,contentType,size,caption?}` exact bounded typed collection policy;
  answer pending id, `meta.upload`, ephemeral completion secret once, never logs. Completion
  `POST /public-media-uploads/{id}/completions` with completion secret in body (not URL), returns
  safe public metadata only after finalize. No arbitrary extra attributes, caller id or object key.
- Public read: use one verified `GET /public-media/{publicId}/content` route; signed/private
  downloads remain current p6/04. Choose bounded streaming passive image only rather than open
  redirect (p4/06 currently rejects module 3xx). Reuse current store and native module resource
  model, audit and deletion. Existing public media bytes may be moved to exact new tenant file
  namespace only with approved object migration and checksum reconciliation.

## 3.1 Implementation contract for work item B

This is the bounded first distribution implementation of the already approved R7–R12 design.
No media route is admitted by a generic Guest collection grant alone. Work item A may be built
and gated independently. Until this work item passes security review and both topology gates,
do not select its acceptance cases in an accepted gate.

### B1. Current boundaries and implementation owners

- The current native `kn-files` route handlers in `kn-files/crates/kn-files/src/api.rs` call
  `caller()`, which requires a signed user UUID. `ops.rs` checks parent read/update through
  `core.rs` and `POST /internal/modules/record-access` before opening storage or writing rows.
  Core's `internal/record_access.rs` admits a signed member, a port's service principal or an
  existence-only job. It deliberately has no anonymous principal. Preserve all these contracts.
- A public derived route in `kn-core/src/module_routes.rs` deliberately signs **no caller**.
  `kn_jose::call::RouteClaim` signs the route key, URL, client address on a public route and
  deadline. `CallClaims` binds the tenant, audience, method, URI and body hash. Reuse this
  verified context and native module assertion, never a request's authorization, cookies, user,
  tenant or client-address header. The SDK consumes the call's replay identifier.
- `kn-files/src/store/s3.rs` already implements private object keys, signed octet-stream PUT
  with Content-Length, checksum and If-None-Match, HEAD, range sniff with If-Match, and bounded
  upload/deletion expiry. `ops.rs::complete` checks the actual size, returned SHA-256 and type
  before STORED. The existing `content` returns a forced download as octet-stream. Its store
  get_stream currently checks length but does not condition on the verified ETag. The public
  path needs a distinct conditional stream, not a change to the private download.
- `kn-routes::module` already supports `responseMode: stream` on an HTTP route whose methods
  are exactly GET (p4/16). `core-modules/src/route_answer.rs` validates media and lengths.
  PNG/JPEG/GIF/WebP are in today's platform-owned `modules.routes.response-media-types` default.
  The derived route currently always uses the `module` response profile, whose CORP is
  same-origin. Only the public content route below receives the new fixed media response
  profile. Keep the generic route schema closed.
- p2/25's `core-authz/src/runtime.rs::guest_preflight`, `guest_converged`, the normal record
  pipeline's Guest actor, and edge's `guest.rs`/`pipeline.rs::admit_guest` are the authorization,
  revision fence and strict budget mechanisms. Reuse them. A public route today takes module
  caps (p4/06 C17) but is not a Guest API route and does not debit those daily budgets.

### B2. Operator configuration

Add one tenant-only, guarded, protected setting `files.public-media-policies` in the native
kn-files package setting definitions, default `[]`, exposure admin, writePermission
`CUSTOMIZE_APPLICATION`, no inheritance from platform/tier/profile/user and no secret values.
It is written through the existing tenant setting-values API by a signed setup administrator
with the p1/04 platform-admin grant for protected values. The existing Guest daily budgets
also need platform-admin writes. Guard setting rules forbid a PAT, connected-app or delegated
write. The setting write and profile grant changes are audited by their existing pipelines.

Each entry is a closed object, one entry per stable **media collection id**, at most 32 per
tenant. The operator previews the exact policy, parent link, Guest permissions, public routes
and bounds before enabling either flag. First store the disabled entry, then explicitly write
the desired enable flags. A widening of an enabled policy (collection/field binding, allowed
types, limits, automatic vs moderated, caption, guest intake/read) requires closing the affected
flag first and explicitly enabling again with the new configuration. A narrowing or disabling
is immediate. The validator must enforce the transition, not only the UI. Package/public route
consent is reviewed at distribution release. No prior install or Guest grant implies this
tenant's policy consent.

| Key | Exact value and validation |
|---|---|
| `collectionId` | Stable id of an active tenant-owned data collection (the media record), not a system collection. One selected attachment/public image slot per record. Existing signed private attachments may still use their ordinary limits. Resolve the current collection name through core's registry. A renamed collection must still resolve to the same id. |
| `catalogCollectionId`, `catalogReferenceFieldId` | Stable ids of an active tenant-owned data collection and an immutable-in-intake single LOOKUP field on the media collection targeting exactly that catalog. No user/group/owner field, formula, arbitrary join or client-chosen relationship. Input `catalogKey` below is the catalog's canonical record wire id (p10/09), not an arbitrary query or a guessed raw database UUID. An app with an external natural key resolves it through its already approved public catalog. |
| `guestReadEnabled`, `guestIntakeEnabled` | Explicit booleans, both false initially. Intake may be enabled while read is closed, for moderation/incomplete rollout. An enabled automatic guest-intake policy requires read enabled. Disabling intake revokes uncommitted guest intents but does not implicitly revoke the already published images whose read policy is still enabled. |
| `publicationMode` | `moderated` or `automatic`. Recommend moderated initially. Every automatic publication still requires explicit upload/publication intent, verified passive bytes and current guest-read checks. Never publish preexisting attachments just because a flag changed. |
| `allowCaption` | Boolean, default false. If enabled, an explicit notice says the caption is public on publication. At intake it is plain text of at most 280 Unicode characters, controls/markup prohibited, stored in the private intent and shown only after publication. Do not project filenames, original owner, embedded image metadata or arbitrary record fields into public metadata. The public derivative strips embedded image metadata (B8). |
| `allowedTypes` | Nonempty unique subset of exactly `image/png`, `image/jpeg`, `image/gif`, `image/webp`. Intersection with currently effective `files.allowed-types` and `modules.routes.response-media-types` must admit each. No wildcard, SVG, HTML, PDF, HEIC fallback, redirects or active type. These four are already the passive image defaults of the route proxy. |
| `maxObjectBytes` | Required integer 1–26,214,400 (the existing default files upload ceiling for a tenant). Actual limit is the minimum of this policy, `files.max-upload-bytes`/platform ceiling and `modules.routes.max-stream-bytes`. Tighten at runtime even after an upload began. |
| `maxPending` | Required integer 1–100 concurrent private intents for this policy including pending upload, verification and moderation. Enforce with an atomic tenant reservation under existing files lock/accounting. |
| `maxDailyAttempts`, `maxDailyBytes` | Required positive integers no greater than the effective finite `quota.guest-records-per-day` and `files.max-tenant-bytes`, respectively. Both count guest reservations for the policy in UTC day, including failed/rejected attempts and reserved declared bytes (no refund on failure). Admission refuses if either finite guest budget is absent/unknown, or if these limits exceed the tenant's effective limits. |
| `moderationTtlSeconds` | Required bounded 300–86,400 seconds from verified waiting-for-review state. Upload/guest completion expiry is min(current `files.upload-url-ttl-seconds`, 300 seconds) from reservation, never extended. Expired pending/review intents stop being publishable and are swept. |

Core's setting validator resolves all references in the selected tenant, checks the known
data-collection and field shapes and required Guest-safe scope, refuses duplicates, system
collections, inaccessible/bad catalog relationships and unknown fields. For guest intake the
media collection must allow normal Guest create, the catalog must allow Guest read of the
referenced record and the binding field must be Guest-writable/readable. No caller may supply
the owner, other fields, a collection query, a custom rule or an arbitrary lookup. The only
generated media record input is the authorized LOOKUP plus ordinary declared safe defaults.
If a required field cannot be satisfied by that fixed input and the existing validated defaults,
the policy/intake fails closed. Guest read of the media record and the catalog record is required
on publication and every content/list read. The policy validator checks effective Guest field permissions. The first bounded media collection can expose only its catalog LOOKUP and core record id and dates, including the reserved platform-maintained `erasedAt` date (p10/08 R36). All other custom fields are hidden to Guest. Core already hides creator/updater user references. Keep raw captions, filenames, attachment/publication ids and private source observations out of Guest-readable data fields. Pending guest records
are never inserted into the Guest-visible media collection.

Derive the policy's immutable structural binding and durable monotonic generation from the
authoritative resolved tenant setting, collection/field ids and effective authorization/schema head.
A configuration hash alone does not establish its epoch. Bind every intent and publication receipt
to the original authorized policy generation, tenant and route. An intake disable→enable, structural
binding change or A→B→A update cannot revive invalidated intents or structural public bindings;
require fresh approval where the binding changed. Terminal cancellation and revocation never reopen.
All checks read the durable current head and use the normal Guest bundle convergence fence. No
positive authorization cache may outlive a policy/grant revoke. A stale/unknown generation fails closed.

### B3. Exact native routes and configuration of public admission

Route paths below use the existing `/{slug}/modules/kn-files` prefix. The public routes have
`auth: public`, `kind: http`, no permission, no delegation, no principal token, no actsFor,
no cookie and no tree-wide/public non-root binding. Retain root-only routing for the first
release. Sign the tenant, native module id, exact route key, method/path, public client address
and deadline through the existing call machinery. An external module's package may not acquire
this privileged capability by naming the same route key or response profile.

| Route key | Method/path | Admission |
|---|---|---|
| `public-media-uploads` | POST `/public-media-uploads` | Guest intake. Public caps, guest call and record-attempt debit. JSON:API body cap 16 KiB. |
| `public-media-completions` | POST `/public-media-uploads/*/completions` | Guest capability. Public caps and guest call debit only, no second record debit. Body cap 2 KiB. |
| `public-media-list` | GET `/public-media` | Guest public list limited to declared collection and one catalog id. Public caps and guest call debit, no record debit. |
| `public-media-content` | GET `/public-media/*/content` | Guest public read. Public caps and guest call debit, no record debit. ResponseMode stream. |
| `public-media-publications` | POST `/public-media-publications` | Signed `KN_FILES__USE` member's explicit publication intent for an existing STORED attachment. Normal parent update/ownership check. |
| `public-media-review-list` | GET `/public-media-uploads` (query `collection=<canonical-name>`) | Signed `CUSTOMIZE_APPLICATION` plus `KN_FILES__USE`, exact eligible policy and current moderator access. Bounded private pending-for-review list (50/page), no capability values. |
| `public-media-review-content` | GET `/public-media-uploads/*/content` | Same signed moderator checks. Verified pending-review object only, ordinary private download headers and conditional stream, no public profile. |
| `public-media-approvals` | POST `/public-media-uploads/*/approvals` | Signed setup-grade `CUSTOMIZE_APPLICATION`, additionally `KN_FILES__USE`, current catalog/parent access checks. Moderator only. Reject or approve private verified intent. |
| `public-media-revocation` | DELETE `/public-media-publications/*` | Signed `KN_FILES__USE` with ordinary parent update/ownership. Same setup-grade moderator may revoke any authorized media record. No Guest mutation. |

All routes use the distribution version's existing native route authentication and normal
15-second bounded call deadline (p6/04). Streamed bodies keep p4/16's stream bounds. The public
route IDs, auth/method/path and native origin must match exactly in the distribution/derived
route validator. No user-registered route, header or install may opt into the new behavior.

For just these four exact public routes, the edge reuses p2/25's Guest admission/slot and durable
`GuestLedger` debit **without** authenticating a supplied credential. Reuse the compiled
Guest API_ACCESS decision and add only the exact native route permit. Refactor the ledger's
`create` flag to mean intake on this route (ordinary Guest POST semantics stay unchanged).
Both daily settings are strict. Absent/closed Guest admission is a safe 404 for these public
media routes, exhaustion 429 and unknown/unavailable 503. The subsequent kn-files
tenant/policy admission, file quota and per-policy byte/attempt/pending accounting are
additional. The existing public module and per-client edge preauth limits still apply. Do
not store raw user IPs in records or capabilities. The separately signed member routes keep
ordinary auth and budgets, and are never interpreted as guest calls.

For mixed-release safety, add a closed signed `guestMediaAdmission` claim to the edge assertion
and the native `RouteClaim`. Its only values are `intake`, `completion`, `list` and
`content`, derived from the exact matched native route and emitted by edge only after
the strict guest ledger returned Debited. Core verifies it against the current native route,
signed htm/htu, tenant, root-only scope and absent subject before copying that value into
the verified native route call. Missing, mismatched, stale or unknown proof refuses the media
call. No request header or module can set it, and no other route accepts it. The SDK and Core
forwarded-capability verifier require this claim for each exact public operation. This
fences a new module against an old edge (which did not debit) and prevents reusing an ordinary
anonymous native route assertion as a Guest creation capability. On intake Core additionally
uniques the reservation by tenant + signed native-call jti, so replaying the forwarded
assertion with altered reservation ids cannot reserve twice.

### B4. Narrow core capability and pending state

Declare a native distribution-only manifest capability for this contract, scoped to kn-files
(`publicMedia: true`). Do not add Guest to C6's generic `recordAccess` assertion verifier,
nor let an ordinary module invoke the new path. New native internal capability endpoint
`POST /internal/modules/kn-files/public-media` is behind the existing internal token **and**
verified forwarded native module-call assertion. A closed union of operations binds the
specific signed route key, original signed `route.url`, htm/htu (including method and query),
tenant/slug, current routability, distribution version and capability. The internal token is not a
principal. Require exact native audience `kn-native://kn-files` and subject `kn-files`; reject
installed-native or other audience/subject,
expired/bad assertion, ports, jobs other than the exact signed native `kn-files.sweep`
operations below, other routes, unauthenticated calls and supplied user or tenant fields. Public operations require no signed caller and a signed public client. Moderator
operations require the signed actual member + node/assignment (normal core user checks), never
accept a claimed moderator id. For intake bind the exact original public JSON body to its
signed body hash and validate the closed input again in core. For finalize use the exact signed upload-id path and immutable reservation receipt. For
moderation, verify the bounded original decision body against the native signed body digest
before strict parsing; require the same upload path and decision. A rejection never authorizes
commit or approval. The completion secret is consumed
only by files, never forwarded to core or stored in a record. Core needs no arbitrary private
record read and returns bounded decisions/typed ids, not record bodies.

The operations are:
- `reserve` on intake: validate live policy and Guest decisions for media create and
  catalog read (including field/reference scope and root binding). Reserve one prospective
  media record UUID/wire id and stable receipt for a files-generated upload id. No record
  write, trigger or external side effect during preflight. Store the resolved collection,
  field/catalog id, approved fixed record input, policy binding/revision and expiry.
- `commit` on verified completion (automatic) or signed moderator approval (moderated):
  use the reserved id once, with current policy and the original fixed input. Recheck
  tenant/Guest create, catalog read, field scope and current compatible revision in the
  real transaction. Run the **normal Guest create pipeline**, all ordinary validators, row
  rules and quotas, with the authorized fixed id. The internal Guest identity must bind that
  exact collection, reserved record id and current authorization version before the record
  entry admits its identified create. Actor is Guest, `createdBy=null`. A
  validator or write refusal ends unpublished. No platform/service actor bypass or direct
  SQL insertion. A committed receipt returns the same media row on identical retries. A different target id/input or revoked policy refuses. For approval, independently
  check the signed moderator's setup permission and current catalog/create admission before
  running the Guest-created intent. The moderator audit is a separate signed actor. The
  moderator cannot edit reserved input or change the original uploader/owner.
- `registerPublication` on the signed member publication or moderator approval path:
  verify actual parent update/caller permission, both Guest readable records and catalog
  LOOKUP, then record the immutable publicId-to-media/catalog binding. A signed member intent holds its binding awaiting approval, then only that same receipt can
  be approved. A guest commit creates its equivalent private binding with the reserved publicId. This receipt establishes
  Core's exact scope for later anonymous checks. It holds identifiers and policy binding,
  never the object bytes, and does not itself publish a file.
- `readPublishedParent` for list/content: resolve publicId only through the private
  registered binding and check the precise current Guest read of its media row and catalog
  LOOKUP target under ordinary readable row/field scope. Resolve the actual current
  reference and compare to the receipt. A content call may ask only the id in the signed
  path. A list call can ask a bounded batch of public ids only within the signed
  collection/catalog query. It cannot ask about an arbitrary record or choose a new
  binding. Return allow/deny only, no record attributes or owner exemption.
- `cancel`/reconcile only for the matching failed, expired or revoked reservation, with
  narrow typed state transitions. The exact native `kn-files.sweep` job may cancel or reconcile a
  receipt, never create or publish a record. A failed cross-service response is resolved by a fresh
  receipt read and the same transition.
- `compensatePristine` only for that signed sweep job and its exact committed receipt. Independently
  establish terminal, nonpublic Files state and the original reserved Core-created media row and
  revision. Under its receipt lock verify the row is pristine, still at the committed revision and
  never published; remove that exact row through the reviewed receipt-scoped compensation path,
  with immutable audit and receipt completion. Absent rows replay safely. Any changed row, unknown
  state, different parent/receipt or unavailable authoritative proof requires operator disposition.
  The body carries no row id, arbitrary delete target or member publication authority.

The internal endpoint accepts a closed discriminated body with `assertion` and
`operation` plus exactly the operation's members below (64 KiB cap including the existing
8 KiB maximum assertion). Validate each member against the signed route path/method and
stored receipt. JSON responses are no-store. Distinguish malformed/foreign assertions
(401/403), an absent/ineligible exact receipt (404) and unavailable authoritative state
(503); public routes expose only their sanitized errors.

| Operation | Remaining members and exact response |
|---|---|
| `prepareIntake` | `{body}` under the exact signed intake route, with the same bounded canonical base64url body check as `reserve`. Resolve the stable policy and catalog key and return only the policy ids, effective limits, revision and expiry bounds to Files so its policy attempt and byte accounting can precede the durable Core reservation. This read creates no receipt or row and `reserve` repeats all authoritative policy and Guest catalog access checks. |
| `preparePublication` | `{body}` for the exact signed member publication request. Resolve the actual catalog relation through the current read/update decision, return only the stable policy binding, effective limits and catalog wire key to native Files for reservation. Register repeats the same checks. |
| `prepareCompletion` | `{uploadId,receiptId}` under the exact signed completion path. Check the existing current receipt, intake epoch, Guest catalog access and effective limits before privately validating bytes even when moderation defers row creation. Return the same bounded policy values to Files. Never forward the completion secret. |
| `reserve` | `{uploadId,attachmentId,publicId,body}`, where body is base64url of the exact signed intake bytes (maximum 16 KiB decoded). All ids are native-generated. Recheck the body digest and fixed create admission. Return the immutable `{uploadId,receiptId,mediaRecordId,collectionId,catalogRecordId,policyRevision,expiresAt}` for the selected tenant only. |
| `commit` | `{uploadId,receiptId,verified:{attachmentId,size,sha256,contentType,etag}}` on automatic completion; on a moderated commit add `body`, the base64url exact signed moderator approval JSON (maximum 16 KiB decoded). Verify its signed digest, closed decision (`approve`) and exact upload path before any Guest create. Resolve all collection, catalog, public and record ids from the reservation, and compare verified original size/digest/type to the immutable intent. Return the stored `{mediaRecordId,publicId}`. Only the exact completion or approval route may commit its own upload id. |
| `registerPublication` | `{uploadId,publicId,attachmentId,collection,record,catalogKey,body}` from the signed member publication POST. Validate the original base64url signed input body and resolve the actual catalog relationship. Persist its exact private binding and awaiting/authorized state based on policy mode. Return `{receiptId,publicId,policyRevision,state}`. It never creates a media row or returns arbitrary record contents. |
| `reviewIntent` | `{uploadIds:[…]}`, exactly one matching the signed moderator review-content path or at most 50 already reserved for the signed review-list collection. Resolve only known private media intents and require the signed member's setup and files permissions and current catalog/parent scope. Return allow/deny per upload id; only files may retrieve the matching private review bytes. |
| `approvePublication` | `{uploadId,receiptId,body}` for a signed moderator approval/rejection of the pre-existing member intent. Decode the bounded original signed decision bytes (maximum 16 KiB), verify the digest and exact signed upload path, then strictly parse the closed `approve` or `reject` decision. Recheck moderator and current Guest readability, then return the same binding's authorized/rejected state without changing the ids. A guest intent instead uses its `commit`/cancel operation. |
| `readPublishedParent` | `{publicIds:[…]}`, exactly one matching the signed content path or at most 50 within the signed list query's collection/catalog key. Resolve the stored bindings internally. Return `{records:[{publicId,allowed,maxObjectBytes}]}` to native Files; the effective byte ceiling is present only for an allowed item, and a missing entry is denied. An empty batch on the signed list route resolves its current allowed catalog binding (including when the gallery has no images). No client-supplied parent or owner reference. |
| `cancel` | `{uploadId,receiptId}` for the matching failed/expired/rejected intent, exact signed completion, cleanup route or native `kn-files.sweep` job. A moderator rejection additionally carries the bounded original signed decision body, verified as `reject` against the signed digest and path. No completion secret is forwarded. Return a safe terminal state. No record creation, public lookup or arbitrary delete operation from a job. |
| `compensatePristine` | `{uploadId,receiptId}` only under the exact signed native `kn-files.sweep` job. Verify the matching committed receipt, terminal nonpublic Files state and unchanged, never-published original row/revision as above. Audit and mark the receipt atomically. Return its verified terminal state; an uncertain or changed row refuses automated compensation. |
| `revokePublication` | `{publicId}` for the exact signed required DELETE, or the scoped sweeper handling a proven parent deletion/expiry. Mark its binding terminal; return safe terminal state. Files closes the public link immediately even if this idempotent receipt reconciliation must retry. |

Place any durably reserved core identity in a private tenant-scoped receipt table and use
normal core pipeline idempotent fixed-id creation. All writes use purpose-labelled tenant
transactions. Files keeps a separate private intent and publication table plus the existing
attachment row. Schema keys include tenant id and policy collection id, constrained foreign
keys/unique keys for attachment/upload/publication ids. Public ids are CSPRNG UUIDv4 values distinct from the attachment and parent ids, scoped by tenant. RLS and sweeper checks follow
p6/04. Extend attachment creator provenance to a discriminated guest value with nullable
creator id (`guest` iff no id). No invented nil UUID, service user or system actor. Ordinary
user/module provenance unchanged. Use `kn_audit::Actor::anonymous()` for guest intake,
completion and public access, setup/member actor for signed decisions, system for sweeps.
Audit typed policy/publication/intent ids and decisions, never captions, body secrets,
presigned links or object keys. Append audit/outbox in the same state transaction.

### B5. Intake, validation, publication and recovery

1. `POST /public-media-uploads` accepts exactly one JSON:API resource of type
   `public-media-uploads` with attributes
   `{collection,catalogKey,name,contentType,size,sha256,caption?}`. `collection` is the
   configured canonical name. `catalogKey` canonical wire id, `name` uses existing cleaned
   attachment-name limits, `size` positive integer, `sha256` 64 lowercase hex,
   `contentType` exact permitted MIME, caption only when explicitly permitted by policy.
   Reject id/owner/tenant/record/extra attributes, relationships, query or object URL/key.
   Authoritative closed/foreign/ineligible collection/key is 404. Invalid shape is 400
   with safe field pointer, not an echo of submitted data. Admission consumes the record
   attempt even on failed creation. A known policy's attempt is charged before later quota
   and storage decisions. If a valid declared byte reservation is made it is charged to
   the UTC day without refund; an intake refused before byte reservation spends only its
   attempt.
2. Generate private upload id, separate attachment id and separate prospective public id.
   Reserve the files pending slot and tenant/policy byte budget under the existing lock in
   a private RESERVING intent (without holding a transaction open over a Core call). That
   pending-byte reservation counts in the tenant totals until converted atomically to its
   PENDING attachment row, with no double charge. Invoke Core reserve with the signed
   intake and exact ids. Core bounds its own outstanding reservation count by the same
   policy, and reuses its exact receipt on replay. On refusal cancel the intent and release
   the pending slot while retaining any charged daily amount. A crash leaves a bounded
   RESERVING intent for the expiry sweep. Persist the exact Core receipt and files PENDING
   attachment using the reserved media wire id before returning the link. No media record is visible until bytes have passed validation
   and publication is authorized. Issue a CSPRNG 32-byte base64url completion secret once,
   store only its SHA-256 and expiry, compare in constant time. Return 201 resource with
   upload id, state `PENDING`, expiresAt and resource meta
   `{upload:{url,method:"PUT",headers,expiresAt},completionSecret}` as p6/04. Register
   both values as sensitive, do not return prospective public/attachment/record ids, owner
   or key. No intake idempotency that returns a completion secret from an uncontrolled
   request key: each new intake is a charged attempt.
3. Reuse the S3-signing contract: generated tenant/attachment key, short expiry, signed
   `Content-Type: application/octet-stream`, exact length, checksum header and
   `If-None-Match: *`. Declared passive type is bound in the private pending row, not
   trusted from the store's content-type. Keys are private. No GET presign for a guest,
   arbitrary put, overwrite, redirect or user-supplied bucket. No relaxation of store CORS
   beyond p6/04 upload requirements.
4. Completion is POST `/public-media-uploads/{uploadId}/completions`, no query, resource
   type `public-media-completions`, exact attributes `{completionSecret}`. Wrong tenant,
   guessed id, wrong secret, expired/cancelled or unauthorized/current-policy mismatch all
   safe 404. Correct proof, no bytes: 409 `ATTACHMENT_NOT_UPLOADED`. Exact same intent may retry
   before expiry. Validate HEAD size and S3 checksum, ETag-conditioned sniff and permitted
   passive MIME **equal to declaration** for this public policy. Invalid or truncated images,
   active/non-image bytes and checksum/size/type/ETag mismatches never publish. The existing
   sniffer is a bounded type check. Inline publication also requires validation of the complete
   image under reviewed decoder resource limits. Use hard bounds of 8192 pixels in either
   dimension, 32 million total decoded pixels across frames, and at most 128 frames, bounded by
   the call deadline and object limit. Preserve original upload bytes privately. The metadata-stripped public derivative must have its
   own verified size, MIME, digest and ETag. An invalid image is marked
   for deletion or a safe nonpublic retry according to p6/04, and its reservation charge is
   retained. The guest upload id/secret authorizes at most one pending-file transition and
   gives no record PATCH or attachment download permission.
5. Before committing the core media row, files marks verified bytes privately STORED with
   their validated ETag, size, digest and passive type. The intent awaits review or becomes
   ready to publish. The completion digest remains until its expiry for identical safe
   retries. If moderated, return 200 safe state `AWAITING_APPROVAL`, no publicId, and keep
   the intent bounded by review TTL and pending/tenant quota. Moderator can inspect the verified private object only through the signed review-list/review-content routes above with current catalog/record access, never by public content. Approval/rejection is a typed decision (`approve` or `reject`, no
   replacement metadata). Automatic mode invokes the narrow core guest create once after verification. Moderated mode
   invokes it on approval. Existing signed-member images use
   ordinary p6/04 create/complete and a separate publication intent naming attachment id
   and explicit policy/parent, with the same current Guest read and moderator policy. A signed
   publication still performs the public image and source-representation validation on the
   existing attachment before selecting it, even when ordinary p6/04 stored an allowed
   type different from its declaration.
6. Record creation/receipt is idempotent and committed in core after verification. Then files atomically commits publication link/state and audit. Only this last committed
   publication link is discoverable. Cross-service failure after bytes verified but before
   core receipt/publication yields no public image. Reconcile the receipt and resume
   identically. A crash after core row create may leave only safe catalog metadata
   (no public id/caption/attachment URL). The public route still refuses until the file's
   publication receipt commits. Compensation marks an unused reservation canceled,
   removes orphan bytes with the p6/04 expiry/sweep rules, and uses a narrow exact receipt
   action to remove a never-published orphan media row, never a generic guest delete or
   deleting a user-edited row. Reconcile a race with an already committed core record by
   exact receipt and publication state, and require an operator disposition if changed.
7. Final successful completion/publication 200 resource returns state `PUBLISHED` and safe
   `publicId` plus the public content URL (relative to current tenant module prefix).
   No raw attachment id/key/hash, uploader, original filename, private record id or token.
   A repeated same successful completion inside expiry returns the same safe result and
   never creates a second row/public id or consumes another record budget. Revoked state
   gives 404. A stale retry cannot re-publish. A new upload after expiry is a new charged
   attempt. Expiry/sweep cleans both reservation and object after upload URL expiry. No
   budget refunds. Policy disable and deletion/erasure win races against in-flight
   finalization: mark revoked/canceled before releasing locks, deny new public reads at once.

### B6. Exact public discovery and content, revocation and partial rollout

The minimal public discovery route is GET `/public-media?collection=<canonical-name>&catalogKey=<wire-id>`.
It is a closed published-record listing for that single policy/catalog key (needed for guest
image discovery without revealing attachment ids), at most 50 entries per page, fixed newest
publication time then public id, optional opaque policy/key/tenant-bound cursor. No other filter,
sort, sparse fieldset, include, owner or arbitrary collection query. For each emitted item
re-evaluate the published attachment state and the precise current guest-readable parent
binding. Supply a next cursor only when an additional eligible item has been verified in the
bounded scan, with no hidden-row counts or inaccessible-row cursor oracle. A stale cursor is
refused after policy/key/tenant changes. Return JSON:API `public-media` resources keyed by publicId, with attributes `contentUrl`,
`contentType`, `size` and opt-in `caption`, only when published.
An unavailable policy/key returns safe 404. No hidden counts. Pending, rejected, unpublished,
expired or revoked items never appear, and direct generic attachment API remains signed-only.

GET `/public-media/{publicId}/content` takes no query/body and no other method. Range is not
implemented (the full bounded representation only), no redirect, conditional 304, reusable
store link or caching. Resolve under signed tenant/publicId only, require current LIVE
publication + matching structural policy + STORED attachment + current effective size/type
bounds + guest-readable media record and catalog parent. A policy changed to a different
collection/field binding invalidates the old publication until reapproved. Before any stream,
open the exact published object selected by its private receipt on a signed
**If-Match of its verified ETag**, and check response ETag, exact length and the immutable
checksum contract. Never use the raw upload key in a guest request. Never return the old verified MIME
for a replaced object's bytes. On mismatch/revoked/current policy unavailable fail closed.
All missing, guessed, different tenant, pending/private/revoked/parent-denied cases answer
the same 404 and no image bytes. Core/storage availability failures remain existing bounded
502/503 proxy errors, never data. Cap stream through the existing responseMode byte, length,
deadline and idle checks. No active formats or content encoding.

Only the exact native distribution GET passive-content route derives the fixed
`module-public-media` edge response profile (an amendment to p4/06 C3/C11 and p4/16 C9):
`Cache-Control: no-store`, `X-Content-Type-Options: nosniff`,
`Cross-Origin-Resource-Policy: cross-origin`, existing sandbox/default-none CSP,
referrer/privacy/security headers and no Set-Cookie or credentialed/wildcard CORS. Serve exact
validated passive `Content-Type`, `Content-Length` and no forced attachment disposition.
A cross-origin `<img>` may embed the resource without credentialed fetch. Do not expose that
profile as a module route option, reuse it on metadata/intake/private attachments or accept a
module-supplied response headers override. Core's route validator and edge's exact derived
route identity enforce it. Existing `module` CORP/sandbox/download behavior unchanged.

On moderation revoke, delete/erase, parent change/deletion, guest grant or setting withdrawal,
unpublish the exact link before cleanup. Files' ordinary attachment delete transition revokes
its associated link in the same tenant transaction. A deleted parent already fails current
Core parent checks even if its record-delete event has not reached the sweep. Every future list/content read uses current durable
policy/authz revision and precise parent decision, including after process/edge restart. No
stale list or cached signed URL authorizes bytes after withdrawal. A request already past
admission and streaming is bounded by the existing deadline/stream caps. New requests after
the effective revocation must refuse. Do not claim to retract bytes previously delivered to
a browser. If the row is deleted, p6/04 consumer/sweep removes its attachments, and the private
publication/intent metadata is removed or retired with safe audit receipt. Member delete and
edit continue to use normal parent checks. Guest never gets PATCH/DELETE or private attachment
content.

Roll out native routes, setting definitions, capability verification, admission and fixed
header profile compatibly across core/edge/files. A mixed release without the exact capability,
policy/revision head, safe stream support or derived header profile refuses publication and
content, never falls back to arbitrary core read/legacy download or public store URL. Seed
policies remain empty. Grant and budget setup alone opens no media route. A supported tenant
can enable signed-member read/publication first with guest intake false. Then explicitly
enable guest intake only after its dedicated acceptance cases pass. Work item A stays
independent and no tenant migration or Phase 6 completion follows from one subfeature.

### B7. Implementation and test boundaries

Update `kn-protocol` module routes/manifest/schema and openapi/modules/kn-files.yaml plus a
closed internal capability contract. Update distribution package/version/digests and exact
route-policy derivation vectors. Add core capability and narrow Guest pipeline/receipt operations
beside (not inside the generic acceptance of) `internal/record_access.rs`, and classify their
real field/tenant access in existing security scans. Add exact edge route/guest budget and
response-header vectors for the distribution media route, including old/foreign routes. Add
kn-files private state migration, RLS, policy validator, creator provenance, bounded state
transactions, audit, conditional store read and sweep/recovery tests. Include these paths in
security ownership, review consent and inventory/dependency/gate mapping only after implementation.
A direct ordinary Guest record API create, where the tenant separately granted it, may make a
safe media row but can never create a public image link or bypass file admission. Clearing a
Guest record budget, policy or catalog grant must close the applicable path even when a route
was previously admitted. Check that the exact create-attempt debit is consumed once at intake
and not again at completion/approval, including an intake rejected after edge admission.

| Acceptance area | Synthetic black-box and protocol cases required before implementation can be gated |
|---|---|
| Default/consent and partial rollout | Draft default-closed and independent flags cases. Unauthenticated write to protected policy, ordinary PAT/delegated or unauthorized member denied, policy change and re-enable receipt, malformed type/limits/cross-tenant field/owner reference and required hidden field refused, ordinary Guest create cannot mint public link. Old files/core/edge version and missing profile/capability/guard fail closed under dedicated mixed-version gate fixture. New release with empty policy changes no existing private route. |
| Native signed boundary and tenant scope | Draft wrong-secret/wrong-tenant/forged field/cross-key/ordinary private access cases. Unit assertion vectors for missing or invalid internal token, wrong native audience/sub, non-native install, other route/method/path, replay, caller/tenant/client spoof, stale signature/head and non-root route. Exact header profile cannot be chosen by another module or a metadata route. |
| Intake and limits | Draft concurrent pending/attempt and Guest-budget tests. Dedicated fresh-tenant ledger proves intake consumes one record attempt, completion/approval only call budget, prior failure charged, daily UTC reset, byte and tenant quota ceiling, in-flight cap and lost/delayed ledger response deny. Stale or unavailable policy generation, A→B→A, disable→enable, terminal canceled/revoked receipts, invalid current binding and Guest field/row revocation stop completion. Structural binding changes require fresh approval. |
| Storage/finalize | Draft real valid PNG, wrong/missing bytes, immutable PUT and type mismatch cases. Fake-store tests for no checksum/header, malformed image, ETag/conditional GET mismatch with same size, late PUT after cancellation, lost HEAD and interruption/restart. Expired completion and moderation intents stay unpublished. Sweep removes reservation/object only after PUT expiry. Core receipt replay after a lost commit, files failure after core commit, concurrent finalize/approve/revoke and receipt-scoped pristine orphan compensation all reconcile. Reject altered signed decision bodies, reject→approve substitutions, unrelated sweep receipts, and compensation of a changed or ever-published record. Metadata-bearing fixtures cover every enabled PNG/JPEG/GIF/WebP type, animation and decompression/encoded-output limits, conditional source/derivative replacement and exact original download digest. |
| Read/moderation/revocation | Draft browser image, moderated review/revoke, grant revoke, signed existing publication/delete and private signed download cases. Metadata list excludes pending/private/revoked items on every page, wrong/foreign publicId gives same 404, no store redirect/link, no CORS credentials, no private fields/log values. Policy read disabled or type/size/cross-collection binding changed refuses immediately. A later identical config cannot reauthorize a canceled, revoked or structurally invalidated binding. No cached page/next link or previous content URL bypasses current check. Streaming truncation/length limits never report a short success. Signed private download continues same-origin/attachment. |
| Migration and rollout | R12 fixture byte/hash/type/dimension and provenance reconciliation, missing/unsafe object and source consent dispositions, isolated no-public rehearsal. Re-run p2/25 guest/field/owner tests, p6/04 attachments, existing p4/06/p4/16 module proxy/header vectors and the exact new native capability under all-in-one and split. Accepted gate reports no applicable skip. |

The former implementation draft now lives at `acceptance/platform-modules/tests/public-media.spec.ts`
with `@p6-15` tags. The checked list selects 14 cases with the isolated platform-modules fixture,
including the three moderator browser cases in B9. The `public-media` group requires `files` and
its exit binds the final paired results to the matching Phase 5 platform proof.

### B8. Public representation (approved 2026-12-26)

Craig approved the metadata-stripped public derivative, with the exact verified upload retained
privately. Require intentional, scoped publication consent; a past anonymous upload does not
establish consent. Decode the complete source under an original ETag-conditioned read, verifying
its exact size and SHA-256. Derive public output solely from decoded pixels and explicitly safe
framing fields, including bounded animation timing where supported. Discard original ancillary
chunks, EXIF, XMP, ICC, comments, application data and trailing data. Keep encoded/decoded
allocations, frame and pixel totals, worker concurrency and output bytes inside the reviewed
limits, with a deadline that stops or safely bounds the underlying work. Refuse unsupported or
unsafe variants. Store the immutable derivative under a separate private storage key with its own
verified digest, type, size, ETag, receipt and cleanup; reserve and account for the original and
derivative bytes atomically within current tenant and publication limits. Conditional verification
binds both source and derivative versions. A signed, authorized private download continues to
serve the exact verified original bytes. Apply the public route, policy,
authorization, intent, expiry, isolation and revocation contract above to the derivative.
Independent security-spec review required the exact signed-decision, receipt-scoped compensation and bounded derivative rules above. These are implemented in the native capability; release review and paired gate evidence are required before certification.

### B9. Reviewing media, and media from another system (approved 2026-12-30)

B1–B8 give a moderator routes but no page, and a review time of at most one day. They also say
nothing about media that was public in another system. Q2 and Q3 of
[P7.04](../p7/04-push-and-media-at-the-move.md) are the choices behind these rules. Craig approved both recommended defaults and the review limits on 2026-12-30. Where these rules differ
from B1–B8, these win.

| # | Rule | Design |
|---|---|---|
| R13 | **A review page.** kn-files ships the view `kn-files.media-review`, in the setup area, for a caller with `CUSTOMIZE_APPLICATION` and `KN_FILES__USE`. It lists the media that waits in one collection, oldest first, 50 to a page. Each entry shows the image, the label of the catalog record, the caption, the time it was sent, and its origin (`guest`, `member` or `import`). It never shows an IP address, a file name or a storage key. A second tab lists published media, each with **Take down**. | A new catalog block `kn.media-review` over the routes of B3 (`@kn/blocks`; p4/16 lets a module ship views, not code). The setup route lists `CUSTOMIZE_APPLICATION` under p2/41; the block requires `API_ACCESS`, `CUSTOMIZE_APPLICATION` and `KN_FILES__USE` together before loading review data, and the Core review operations independently require the same three grants. The block reads each image with the caller's token and shows it as a `data:` image, which the shell's `img-src` already allows. The review list route answers `origin`, `caption`, `catalogRecord` and `createdAt` as well. |
| R14 | **Deciding.** Approve and Reject work on one entry or on the ticked ones. Several are one request each to the approvals route, four at a time, and the page shows which failed and why. A decision somebody else already made shows as such and changes nothing. | No bulk route: every decision keeps its own signed body, checks and audit line (B4). |
| R15 | **More time and room to review.** `moderationTtlSeconds` is 300–2,592,000 (30 days) instead of 300–86,400, and `maxPending` is 1–1,000 instead of 1–100. The policy editor suggests 14 days and 200. The page shows when an entry expires. | One day deletes a weekend's uploads before anybody looks. The byte and attempt limits per day still bound what a guest can make the tenant store. |
| R16 | **Imported media.** The converter hands kn-files a file for an existing media record. kn-files stores it as a private `STORED` attachment with the source's time, its author (the mapped user, or `guest` with no id) and origin `import`, and adds a publication intent that waits for approval. The intent has no expiry, no completion secret and no upload link. It counts against the tenant's bytes, never against `maxPending` or a guest budget. While any imported intent waits, a change to the policy's collection, catalog or link field is refused, because B2 would close those intents. | `kn_files::import`, a library entry with the converter as its only caller (scan test), open only while the tenant is `SUSPENDED` and under the converter's claim (P7.03 R2). It is no route. The intent binds the policy, collection and catalog record as a member's own does (`registerPublication`). |
| R17 | **Nothing about an import publishes on its own.** Until approval a guest may read the media record, which B2 limits to its catalog link, id and dates. No public route lists or serves its image or caption. Approval runs the full decode and makes the stripped copy (B8), as for every image. An image that fails it stays private, and the page says why: not an allowed type, too large, or damaged. Rejecting deletes the file here and leaves the media record without an image. | The same approval route, checks and audit. If Q2 is changed to B, the import records a named approval for the run, and each image still passes the decode before its link exists. |
| R18 | **Without a policy there is no import.** The target tenant has a policy for the collection before the import, with reading off or on. Without one, the plan is refused. Turning guest reading on later does not approve anything. | P7.03 R27. |

An app that takes photos from phones should shrink them before the upload: B5's limits (8192 pixels a
side, 32 million pixels) refuse the largest camera sizes, and HEIC is not an allowed type.

| Rules | Test | Where |
|---|---|---|
| R13 | `public-media.spec.ts › (browser) an administrator sees waiting photos with caption, item and origin`; `› a member cannot open the page or its list` | `acceptance/platform-modules` |
| R14 | `public-media.spec.ts › (browser) approving two of three publishes exactly those`; `› a second decision on one entry changes nothing` | same |
| R15 | `policy::tests::review_time_and_pending_bounds`; `sweep::tests::a_review_expires_at_the_policys_time` | kn-files |
| R16, R17 | `import::tests::{an_imported_file_waits_without_expiry, a_policy_with_waiting_imports_keeps_its_binding, a_guests_file_has_no_author_id, only_the_converter_imports}`; `public-media.spec.ts › an image that fails the decode stays private and says why` | kn-files; `acceptance/platform-modules` |
| R18 | `data: a photo collection without a policy is refused` | `acceptance/migration` |

## 4. Review decisions

Craig approved the recommended designs on 2026-12-25: fixed opt-in public projections with a minimum group of three, explicitly enabled scoped guest image intake, immediate publication revocation and the narrow module alternative if required. Review the projection freshness and existing-consent evidence during implementation.

- Q1: approve fixed, least-privilege tenant module/collection projection, not a general core
  cross-owner aggregate bypass. Decide whether public group minimum 3 is appropriate, and
  explicit disclosure/opt-in for latest statuses. If public source report semantics lacked
  consent previously, do not assume sensitive private data may now be published; review field
  scope and imported public data decisions. Approve 60-second max projection publication lag or
  choose live route for immediate withdrawal.
- Q2: approve generic, explicit per-collection public passive image publication with guest
  intake separately enabled, scoped completion capability, rate/byte quotas and moderator policy.
  Alternative signed-only upload requires a product change because existing guest intake is a job.
  Recommend preserve guest intake with reviewed scoped authorization. Recommend immediate
  public read revocation and no reusable public store URL.
- Q3: if existing kn-files parent authorization / module public content cannot fit without
  widening general guest auth or relaxing cross-origin headers, implement a tenant-owned media
  module with same narrow contract and existing store/approval controls first. No general guest
  module route or blanket CORS relaxation. Security reviewer must approve exact chosen capability.

## 5. Test map

| Rules | Proposed test cases |
|---|---|
| R1–R3/R5 | `acceptance/authz/tests/public-projection.spec.ts`: member source owner rows only, guest denied raw owner data and aggregate, projection returns only declared count/average/latest fields, grouping/null/latest deterministic, suppressed small groups and totals no differencing, no arbitrary collection/filter/group/raw records/private fields, second tenant and inaccessible key denied. Tenant module unit fixtures verify fixed query and closed serializer. |
| R4/R6 | Same suite: source write/change/delete/revoke, recompute/dedupe, zero-row removal, stale timeout/failed job fail closed, uninstall/permission revoke removes route or guest grant, limits and no protected fields in log/report. Test direct live vs materialized path actually chosen. |
| R7/R8 | `acceptance/platform-modules/tests/public-media.spec.ts`: default closed, admin configure + consent, guest allowed only exact collection and parent, guest disabled, wrong tenant/key/collection, guest spoof member, other pending id/secret denied, no private attachment changes, cap concurrency/bytes, signed owner path unchanged. |
| R9/R10/R11 | Same suite with existing file-store stand-in: staged PUT/finalize, invalid content/size/digest/expired token and incomplete denied, guessed key and wrong tenant, publish approved only, public `<img>` cross-origin works for passive image and private attachment still denied, revocation immediate, delete/erase/expiry cleanup, replay safe. `kn_files` unit/integration checks scoped parent authorization and public header profile, no open object/URL path. |
| R12 | Phase 7 rehearsal fixture: same source photo/record counts, byte checksums, correct parent/tenant/owner/public state, orphan/invalid object refusal, safe report. Browser test renders actual migrated public media and denies private, no public exposure in staging during rehearsal. |

Gate: rerun Phase 2 authz/aggregate, Phase 6 files group and chosen module/public-projection and media suites on exact current platform and both topologies. Keep fixture source records synthetic, no actual user reports/photos or credentials in artifacts. Update security paths, docs/inventory and checked gate list only as implemented.


## 6. Implementation order

Craig approved the generic public-image capability on 2026-12-30 after confirming that the platform's existing signed attachments do not provide anonymous photo intake and revocable browser-readable public images. The SpotOpened client permits both visitor upload and display today; the fixed public summaries use existing metadata, aggregate and module primitives (work item A).

The public media row `files.public-media` joins Phase 6. The already built signed attachment row `files.attachments` keeps its existing group and contract. Only implemented and reviewed surfaces enter the checked `public-media` group; that group will need `files` and run the platform-module acceptance cases under `@p6-15`.

| Work | Deliverable and verification |
|---|---|
| 1. Contracts and policy | Closed native capability, signed admission claim, API and internal-call schemas, policy settings, generation and authorization contract. Check exact route, manifest and mixed-release refusal vectors. Until the complete native implementation and distribution registration exist, public media is disabled. |
| 2. Edge and core | Exact distribution route admission and durable Guest debit; closed signed native internal capability, Guest row/field authorization, private receipt ids, replay and compensation. Verify wrong tenant, origin, caller, method, signature and policy-generation refusals, as well as the unchanged ordinary Guest and module routes. |
| 3. Files state and content | Tenant-bound policy and persistence, idempotent private intent, quota and expiry, image validation and metadata-stripped derivative, signed member publication, Guest listing and bounded conditional content stream, approval/rejection, revocation and cleanup. Check failed bytes, replays, concurrent reservation, lost responses and private file access. |
| 4. Moderation | Declarative setup page and review block, access grants, per-item signed decisions, list/thumbnail/published/revocation, approved bounded queue and retention. Test single and multiple decisions, denied member, and concurrent decision outcomes. |
| 5. Acceptance and release | Move the draft to the checked suite only when its contract is implemented. Add native synthetic cases, exact group count, security ownership, inventory mapping and release provenance. Run the `public-media` group and its `files` dependency serially on the dedicated host, on a release with a matching Phase 5 pass. Keep the public settings disabled by default. |
| 6. Migration | Implement the converter-only import operation and acceptance after the native feature exposes private imported intents, preserving approved author/provenance and byte checks. Imported images are private until an administrator approves them under B9. The actual tenant rehearsal and cutover belong to Phase 7. |

Ordered changes use the existing security review workflow. Contracts and unit tests precede runtime exposure; direct API fixtures and the real paired gate prove the resulting implementation. No production photos or users are required for the feature/gate tests.
