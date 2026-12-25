# P6.15 — Published data projections and public media attachments (security)

> **Status:** Recommended design approved by Craig on 2026-12-25; two independently testable work items, implementation and gate evidence pending.
> **Repos:** kn-dev, kn-files, kn-protocol, kn-core (only if a narrow parent authorization capability is needed); tenant modules own the exact domain projection. **Reference:** p2/03 C16, p2/25 C9/C15/C25, p3/07, p4/06, p6/04, p4/16 C9. Legacy Kelta aggregate bypass and guest upload routes are evidence of user jobs, not acceptable security primitives.

## 1. Scope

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
