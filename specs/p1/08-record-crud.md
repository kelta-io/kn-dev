# P1.08 — JSON:API record CRUD, list query, optimistic locking, error envelope

> **Current contract:** For current ID-bearing filters, [P10/09 R23](../p10/09-wire-ids.md) supersedes the original non-UUID no-match behavior in R17 and C12: a malformed, bare or wrong-prefix wire ID is `400 INVALID_QUERY` with field, parameter and reason metadata. A correctly typed missing ID still participates in the original filter semantics; plain UUID fields take bare UUIDs.

> **Status:** ✅ Built (2026-11-01). Merged: kelta-io/kn-sdk-rust#13 `v0.10.0` (X10),
> kelta-io/kn-protocol#12 and #14, kelta-io/kn-core#17 (`v0.13.0`, tagged on #18), #19 and #21
> (security path, reviewed by Craig: the record gate, the permission stage, `users`' permissions
> as data, the `/api/tenants` view; released in kn-core `v0.14.1`), kelta-io/kn-acceptance#15 (the
> `@contract` cases passed on today's Kelta), and kn-dev #55 and #61. `kn` moves to kn-core
> `v0.14.1` with kn-identity's next release, which must link the same kn-core and kn-sdk-rust
> (§9). §9 "As built" lists what differs from the text, marked "(build 2026-11-01)".
> Spec reviewed 2026-11-01 by an independent reviewer and the main Claude session under Craig's delegation: Q1–Q20 and all 30 review findings accepted as amended. The access-hook paths (finding 9) are kn-core authz: those PRs need Craig's review and never auto-merge.
> Q1 and X8 depend on kn-acceptance PR #3 (`feature/api-suite`, the `api/` suite) merging: the `KA/` citations and the `@contract` tags they move live there.
> **Repos:** kn-core; kn-protocol (record API, error envelope, the package schema's `readPermission` and `writePermission`, the API prefix list); kn-sdk-rust (`kn-db` amendments, X10); kn-acceptance (the `@contract` record tests, Q1) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** subagent of the kn-dev orchestrator session, 2026-11-01
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`,
`JA/` = `kelta-platform/runtime/runtime-jsonapi/src/main/java/io/kelta/jsonapi/`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`,
`GW/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`GOLDEN/` = `kelta-platform/runtime/runtime-core/src/test/resources/router-golden/`,
`GT/` = `kelta-platform/runtime/runtime-core/src/test/java/io/kelta/runtime/router/` (the golden
test and its siblings), `ERR/` = `kelta-marketing/src/content/docs/api/errors.md`,
`DOC/` = `docs/authoring/jsonapi.md`. (review 2026-11-01, finding 26) `KA/` = the kn-acceptance
repo at `4527c6dfb3d49c000c237945353fc908f24c1250`, the head of PR #3 (`feature/api-suite`, not
yet merged; not part of the reference). "Spec 02" … "spec 07" are [`02-kn-db.md`](02-kn-db.md),
[`03-kernel-metadata.md`](03-kernel-metadata.md), [`04-settings.md`](04-settings.md),
[`05-outbox-events.md`](05-outbox-events.md), [`06-tenants-users-me.md`](06-tenants-users-me.md)
and [`07-collections-fields.md`](07-collections-fields.md); their terms (`TenantTx`,
`PlatformTx`, `tenant_predicate`, `user_table`, the write pipeline and its stages,
`ConfigChanged`, `ConfigRegistry`, `local_echo`, the outbox, user collection, user table,
definition version, trusted write, principal, assertion, routable, spec 03's `Actor`) are used
here as defined there. "Finding N" is item N of the 2026-11-01 review named in the status line.

## 1. Scope

Inventory rows: `core.query.record-crud`, `core.query.list-query`,
`core.query.optimistic-locking`, `core.query.error-envelope`. (review 2026-11-01, finding 28)
`core.query.system-collection-cache` is `later`: Phase 1 has no system-collection cache (Q13).

This slice serves records. Every collection a tenant has, system or user, gets JSON:API record
CRUD at `/api/<name>` and `/api/<name>/<id>`, with today's list grammar (filters, sort, sparse
fieldsets, pagination and its clamp), `ETag` / `If-Match` optimistic locking and today's error
envelope. Writes run spec 03's write pipeline and spec 05's outbox in one `TenantTx`. It is the
heart of the external contract (ROADMAP → Guiding rule 1; agent guide rule 2): about 990k
requests in 30 days, more than every other row together. With slice 07 it moves the gate
suites record-crud and record-list, and it delivers the Phase 1 gate's "router goldens for
CRUD" (§6, Q16).

It delivers, in kn-core:

- **The record router** (`core-api`): one explicit axum router with the generic record routes,
  request-id middleware, content negotiation, the JSON:API serializer and request-body parser,
  and the error envelope every core route renders (`ApiError`).
- **The query engine** (`core-query`): the list grammar parser, sea-query SQL over
  `TenantTx::user_table` and `TenantTx::tenant_predicate`, the pagination clamps, get by id or
  display field, and the write paths (create, update, delete with its cascades) that call spec
  03's pipeline.
- **The pipeline's two entries**: `RecordWrites::api` for an HTTP caller and
  `RecordWrites::trusted` for a platform writer (spec 06 Q2; Q8 here). Both take spec 03's
  `Actor` (review 2026-11-01, finding 25).
- **The access stage** (review 2026-11-01, finding 9): the anonymous rule, the permission hook
  that enforces each collection's `readPermission` and `writePermission` (data in the package
  definition), and the access hooks bound per collection in `main()`. It runs before the body is
  parsed (Q9). **It is a kn-core authz path** (agent guide rule 10): every PR that touches it
  needs Craig's review and never auto-merges (§8).
- (review 2026-11-01, finding 28) **No system-collection cache.** Every read is answered from the
  database in the request's transaction (Q13).
- **Two golden suites**: kn's own router goldens (`insta`, in kn-core) and a black-box replay
  of today's CRUD goldens on Kelta Next (`acceptance/api/`, Q16).

And in kn-protocol the record API, the error envelope, the package schema's two permission
attributes and the API prefix list (§7); in kn-sdk-rust the `kn-db` amendments of X10; in
kn-acceptance the re-cut `@contract` record tests (Q1).

### Terms

| Term | Meaning |
|---|---|
| record route | `GET`/`POST /api/{collection}` and `GET`/`PUT`/`PATCH`/`DELETE /api/{collection}/{id}`. |
| served collection | A collection the tenant has: a system collection of the core package or of an installed package (spec 03), or an active user collection of the tenant (spec 07). |
| resource | One record rendered as a JSON:API resource object: `type`, `id`, `attributes`, `relationships`. |
| served field | An active, not server-only field of the collection (spec 03 R5, spec 07 R22). The four audit fields are served fields. |
| reference field | A field whose storage type is `reference` (`LOOKUP`, `MASTER_DETAIL`, and the system collections' reference fields). |
| list grammar | `page[number]`, `page[size]`, `sort`, `filter[…]`, `fields`, `fields[…]` (R8–R18), and the opt-in cursor page `page[after]` (kn-dev spec ops/db-query-load C1–C4: no `sort` or a sort of `createdAt` and `id` only, never with `page[number]`; `links.next` while a row may follow, no total, `last` or `prev`). `include` is Phase 2; in Phase 1 it answers `400` (C33). |
| request id | The id of one HTTP request: `meta.requestId` in every error, `X-Request-Id` on every response, `correlationId` of the events it causes (C4). |
| ETag | `"` + base64url, without padding, of the record's `updatedAt` as served + `"` (R29). |
| permission hook | (review 2026-11-01, finding 9) The one generic access hook bound to every collection. It reads the collection's `readPermission` or `writePermission` from its definition (data) and refuses a caller who holds none of the listed system permissions (Q9). |
| access hook | A check bound to one collection in `main()`: given the `Actor` (or none: an anonymous caller) and the operation, it allows, refuses with `403 FORBIDDEN`, admits an anonymous caller, or narrows (a fixed predicate and field set). It never sees the body. |
| access stage | (review 2026-11-01, findings 9 and 25) Spec 03 stage 1a, right after the read-only stage: the anonymous rule, the permission hook, then the collection's access hooks (Request contract, step 7). It binds `Actor::User` and anonymous callers only. |
| API write / trusted write | A write by an HTTP caller through `RecordWrites::api` with `Actor::User`, which runs every stage; a write by a platform writer through `RecordWrites::trusted` with `Actor::PlatformAdmin` or `Actor::Platform`, which skips the read-only, access and system-maintained stages (spec 06 Terms, Q2; Q8 here). |
| definition version | `collection.current_version` (spec 07 Storage contract, item 10). |
| served columns | (review 2026-11-01, finding 12) The columns of the served fields, built from the definition (C19). Answers, event payloads and history snapshots are built from them only. |
| read snapshot | (review 2026-11-01, finding 17) A `TenantTx` begun `REPEATABLE READ READ ONLY` (X10): every statement of a read sees one snapshot. |

### Request contract (order of checks)

Every record request runs these steps in this order. The first that fails answers.
(review 2026-11-01, findings 15, 21 and 25) The steps were renumbered: identity is step 2, and
read-only (step 6) now runs before access (step 7), in spec 06's stage order.

1. **Request id.** Middleware takes `X-Request-Id` from the edge when it is 1–64 characters of
   `[A-Za-z0-9._-]`, else makes a UUIDv7. It is set before routing, so even a `404` for an
   unknown path carries it (C4).
2. **Identity and tenant** (review 2026-11-01, finding 15; spec 06 Caller identity contract,
   C22, C24). The edge forwards `/<slug>/api/…`. Middleware verifies `Kn-Assertion`: missing,
   bad or expired answers `401 UNAUTHORIZED`. It resolves the slug through the tenant registry:
   unknown or not routable answers `404 TENANT_NOT_FOUND`. It requires the assertion's `tid` to
   equal that tenant (`401`). It then strips `/<slug>`, so core's router and `meta.path` see
   `/api/…`. The actuator health routes have no slug and need no assertion; `/internal/**` is
   never an edge route (spec 06).
3. **Route.** The path shape picks the handler (Routing contract). An unmatched path answers
   `404 NOT_FOUND` `No handler for <METHOD> <path>`; a matched path with another method answers
   `405 METHOD_NOT_ALLOWED` (R3, C3).
4. **Transaction and caller.** Begin the request's transaction for that tenant: a read snapshot
   for a read (C30, finding 17), a `TenantTx` for a write. When the assertion has a `sub`, read
   the principal in it (spec 06 Q4); a user who is missing or not `ACTIVE` answers `401` (spec
   06 C24), else the caller is `Actor::User`. Without a `sub` the caller is anonymous. The whole
   request runs under `api.request-timeout-seconds` (finding 20): past it the transaction rolls
   back and the answer is `503 QUERY_TIMEOUT`.
5. **Collection.** Resolve `{collection}` to a served collection (Routing contract). Unknown or
   inactive answers `404 NOT_FOUND` `Collection '<name>' not found` (R2, C1).
6. **Read-only** (spec 03 stage 1). A write to a `readOnly` collection answers
   `403 READ_ONLY_COLLECTION` (spec 03 R4). Nothing about the body is looked at first (spec 06
   X5).
7. **Access** (spec 03 stage 1a, Q9; review 2026-11-01, findings 9 and 25). For `Actor::User` and
   anonymous callers only. In order:
   1. an anonymous caller answers `401 UNAUTHORIZED` unless one of the collection's access hooks
      admits anonymous callers for this operation (spec 06 R8: the `tenants` view);
   2. the permission hook: the collection's `readPermission` (list, get, `_history`, `_diff`) or
      `writePermission` (create, update, delete, `_revert`), when set, needs one of its listed
      system permissions, else `403 FORBIDDEN`;
   3. the collection's access hooks, in registration order: allow, `403 FORBIDDEN`, or a
      narrowing that becomes part of the query.
8. **Content type.** A `POST`, `PUT` or `PATCH` must send `application/json` or any
   `application/*+json` (parameters ignored), else `415 UNSUPPORTED_MEDIA_TYPE` (R33).
9. **Parse.** A write body that is not a JSON object answers `400 INVALID_PAYLOAD` (R20, R33); a
   list query outside the grammar answers `400 INVALID_QUERY` (R12–R18, C33).
10. **Engine.** Read: the count, then the page unless the offset is at or past the count (R9),
    or the row. Write (review 2026-11-01, finding 21): for an update or delete, lock the stored
    row `FOR UPDATE` (missing answers `404`), then check `If-Match` (`409 STALE_WRITE`, R30,
    C5); then the collection's body permission stages (spec 03 stage 1b: spec 06's grant-holder
    stage on `users`, `403`); then spec 03 stage 2 onward: store, the definition version check
    (C21), history, events. The handler commits; the commit returns the outbox receipt (spec 05
    C26), and the handler calls `local_echo` with it.
11. **Response.** Rendered from the stored row (`RETURNING` the served columns, C19), never from
    the request.

### Routing contract (rule 7)

- `core-api` builds one axum router in `main()`. Every static route of core (`/api/me…`,
  `/api/collections/_define`, `/api/collections/{name}/schema`, `/api/admin/…`, `/internal/…`,
  health) is registered by its slice. The record routes are registered once, generically:
  `/api/{collection}` (`GET`, `POST`), `/api/{collection}/{id}` (`GET`, `PUT`, `PATCH`,
  `DELETE`), and spec 03's `/api/{collection}/{id}/_history`, `/_history/{version}`, `/_diff`
  (`GET`) and `/_revert` (`POST`).
- There is no catch-all route and no hand-kept list of collections. The router matches the path
  shape; the collection is resolved per request from the system-collection registry (kernel and
  installed packages) and the tenant's user-collection `ConfigRegistry` (spec 07 Q17). A
  static segment wins over a parameter at the same position, so `/api/me` never reaches the
  record handler.
- (review 2026-11-01, finding 22) **Reserved collection names.** A collection can never shadow
  a route, and no route can shadow a collection. The reserved first segments under `/api/` are
  the union of three sets, none of them a hand-kept list:
  1. the first segment of every static `/api/<segment>` route of kn-core, read from this
     router's table (spec 07 C14);
  2. the contract prefix list that kn-protocol publishes (`public-api/api-prefixes.yaml`, new,
     §7): the `/api/` prefixes owned by the external contract or by another service, such as
     `modules`, `webhooks`, the files and identity prefixes;
  3. the module prefixes in the edge's route registry (Phase 6).

  Collection create refuses each of them with spec 07 C14's `400`. `migrate` and `serve`
  check every tenant's collections against the union: `migrate` reports each collision
  (tenant id, collection) and exits non-zero, and `serve` refuses to become ready while one
  exists, so a release that reserves a new prefix cannot ship over a tenant's collection of that
  name. A module install whose prefix collides is refused (Phase 6). These are names under
  `/api/`. They are not spec 06 C6's reserved slugs (the first URL segment: the edge's own
  top-level segments plus `tenancy.reserved-slugs`), and not spec 03 C24's rule that a user
  collection may not take a system collection's name. Three namespaces, three checks.
- A test asserts that every path under a static prefix that the record routes should serve
  (for example `/api/collections/{id}/_history`) resolves to the record handler
  (`core_api::routes::tests::static_prefixes_serve_record_subroutes`, finding 23). Where the
  router cannot do that by itself, the static prefix registers those record sub-routes too,
  generated from the same function, never typed by hand.
- (review 2026-11-01, finding 9) A static route that reads or writes a collection's records runs
  steps 5–7 for that collection before its own work: `POST /api/collections/_define` as a
  create on `collections`, `_history` and `_diff` as a read, `_revert` as an update. A `GET` on a
  static write-only path answers `405` (C3, finding 24).
- The route-table snapshot test (spec 01) lists every route with its method set. Adding a route
  changes the snapshot.
- Sub-resource paths (`/api/{parent}/{parentId}/{child}…`) are Phase 2
  (`core.query.sub-resources`). Until then any other path of three or more segments answers
  `404 NOT_FOUND` `No handler for <METHOD> <path>` (C2).

### Resource and document contract

- **Resource.** `{"type": "<collection name>", "id": "<id>", "attributes": {…},
  "relationships": {…}}`. `attributes` holds every served field, in field order, with `null`
  for an unset value; `createdAt`, `createdBy`, `updatedAt`, `updatedBy` are among them (they
  are fields, spec 07 C16). A reference field appears twice: its id in `attributes.<field>`,
  and `relationships.<field>.data` = `{"type": "<target collection>", "id": "<id>"}` or `null`.
  `relationships` is left out when the collection has no reference field. Nothing else is
  served: no `tenantId` on a user record (it is a column, not a field), no `recordTypeId`, no
  geo, no orphan column (C25, Q1).
- **Values.** `STRING`, `TEXT`: string. `INTEGER`, `LONG`, `DOUBLE`: JSON number. `BOOLEAN`:
  boolean. `DATE`: `YYYY-MM-DD`. `DATETIME` and the audit times: RFC 3339 in UTC with `Z`, with
  the stored microseconds; how many fraction digits is not part of the contract (C32). `JSON`:
  the stored JSON. Reference and audit user fields: the id string.
- **Single document.** `{"data": <resource>}`.
- **List document.** `{"data": [...], "meta": M, "metadata": M, "links": L}`. `M` =
  `{"totalCount", "currentPage", "pageSize", "totalPages"}`, plus `"requestedPageSize"` and
  `"pageSizeClamped": true` when the page size was clamped (R10). `metadata` is the same object
  (Q3). `L` = `{"self", "prev", "next"}` (R8).
- **Media type.** The response is `application/vnd.api+json` when the request's `Accept` names
  that type, else `application/json` (R35).

### Error envelope contract

- **Shape.** `{"errors": [E, …]}` with `E` = `{"status": "<HTTP status as a string>",
  "code", "title", "detail", "source"?, "meta"}`. `detail` is never empty.
- **`source`.** `pointer` names a body member (`/data/attributes/<field>`; spec 03 R10, R11).
  A query-parameter error has both today's `pointer` (`/data/attributes/<field>`, when it names
  a field) and `parameter`, the parameter as sent (`filter[name][eq]`, `sort`, `page[size]`,
  `fields[accounts]`; C14).
- **`meta`.** Always `requestId`. An error without `source` also has `path`, the request path
  as core received it (`/api/…`, without the tenant prefix or query string). Codes may add their
  own keys (spec 03 R16 `reference`, `UNIQUE_VIOLATION` `fields`).
- **Titles.** The HTTP reason phrase (`Bad Request`, `Unauthorized`, `Forbidden`, `Not Found`,
  `Method Not Allowed`, `Conflict`, `Unsupported Media Type`, `Internal Server Error`, `Service
  Unavailable`), except a field error, whose title is `Validation Error` (spec 03 R10).
- **Wording.** Every `detail` comes from one table keyed by code in `core-api`, with today's
  text (R32); it seeds the Phase 2 `error-messages` catalog, as spec 03 does for validator
  messages (C26).
- **One renderer.** Every core route renders errors through `ApiError`, so spec 04's and spec
  06's endpoints use this envelope ("envelope as slice 08 defines it", spec 04 Read and write
  API contract).

The codes this slice answers on record routes:

| Status | `code` | `title` | `detail` (today's text) | When |
|---|---|---|---|---|
| 400 | the constraint (`nullable`, `type`, `pattern`, `unique`, …), `VALIDATION_FAILED` | `Validation Error` | the validator's message | spec 03 R8–R16 |
| 400 | `reference` | `Validation Error` | the validator's message | spec 03 R16; also a `23503` on insert or update (C23) |
| 400 | `INVALID_PAYLOAD` | `Bad Request` | `Request body is missing or could not be parsed as JSON`; (finding 29) `Request body must be a JSON object` | R20, R33 |
| 400 | `INVALID_QUERY` | `Bad Request` | per case, R12–R18; (finding 2) `operator '<op>' does not apply to field '<f>' of type <T>`; (finding 3) `include is not supported yet` | R12–R18, R14a, C12, C33 |
| 401 | `UNAUTHORIZED` | `Unauthorized` | (finding 15) `Authentication required` | Request contract steps 2, 4 and 7; spec 06 C22, C24 |
| 403 | `FORBIDDEN` | `Forbidden` | (finding 9) the permission hook's `Insufficient permissions for <action> on <collection>` (today's gateway text; `<action>` is `read`, `create`, `edit` or `delete`); else the access hook's or stage's own | Q9; spec 06 |
| 403 | `READ_ONLY_COLLECTION` | `Forbidden` | `Collection '<name>' is read-only` | spec 03 R4 |
| 404 | `NOT_FOUND` | `Not Found` | `Collection '<name>' not found`; `Record '<id>' not found in collection '<name>'`; `No handler for <METHOD> <path>` | R2, R3, R5 |
| 404 | `TENANT_NOT_FOUND` | `Not Found` | (finding 15) `Tenant not found: <slug>` (today's gateway text) | Request contract step 2; spec 06 C3, C24 |
| 405 | `METHOD_NOT_ALLOWED` | `Method Not Allowed` | `Method <METHOD> is not supported for this endpoint` | R3, C3 |
| 409 | `STALE_WRITE` | `Conflict` | `This record was modified since you opened it. Reload the latest version and try again.` | R30 |
| 409 | `UNIQUE_VIOLATION` | `Conflict` | `Unique constraint violation: field '<f>' in collection '<c>' already has value '<v>'` | R26 |
| 409 | `REFERENCED_RECORD` | `Conflict` | `Record '<id>' in collection '<c>' is still referenced by other records and cannot be deleted` | R27 |
| 409 | `CASCADE_TOO_LARGE` (new; finding 10) | `Conflict` | `Deleting record '<id>' would delete more than <n> records`, with `meta.counts` `{<collection>: <records collected>}` | C22, Q12 |
| 415 | `UNSUPPORTED_MEDIA_TYPE` | `Unsupported Media Type` | `Content-Type '<as sent>' is not supported`; (finding 29) `Content-Type is required` when the header is missing | R33 |
| 500 | `INTERNAL_ERROR` | `Internal Server Error` | `An unexpected error occurred` | R34 |
| 503 | `QUERY_TIMEOUT` (new) | `Service Unavailable` | `The request took longer than the allowed time` | C23, Q4; the request deadline (finding 20) |
| 503 | `DATABASE_BUSY` (new) | `Service Unavailable` | `The database is busy; retry shortly`, with `Retry-After` from `api.retry-after-seconds` (finding 16) | C21, C23, Q4 |

### What other slices get from this one

- **Slice 03:** generic CRUD of every system collection, the write pipeline's two entries with
  spec 03's `Actor`, and the mount of `_history`, `_diff`, `_revert`. (review 2026-11-01) Also:
  - two pipeline stages after stage 1: 1a, the access stage, and 1b, a collection's body
    permission stages (findings 9 and 25; X11);
  - `readPermission` and `writePermission` on every kernel `CollectionSpec` and in the package
    format, with a package check that each name is a known system permission (finding 9; Q9
    lists the seeds);
  - history snapshots and event payloads built from the served columns, never a server-only
    one (finding 12);
  - `_revert` answers with the new `ETag` (C7);
  - `apply_package` into an existing tenant needs that tenant's `TenantTx` if it writes through
    `RecordWrites::trusted` (finding 13; X11).
- **Slice 04:** the error envelope (spec 04 "envelope as slice 08 defines it") and the page-size
  settings' consumer (`query.page-size.*`). (review 2026-11-01, finding 9) Spec 04's `VIEW_SETUP`
  gate on `setting-values` becomes data: `readPermission` and `writePermission` `[VIEW_SETUP]` in
  its package file, enforced by the permission hook before the body is parsed. Its
  platform-exposure narrowing stays an access hook that spec 04 binds (X4).
- **Slice 06:** `RecordWrites::trusted` for a `TenantTx`, and (review 2026-11-01, finding 13) for
  the `PlatformTx` create scope in provisioning only; the read-only stage before parsing (spec 06
  X5), then the access stage (finding 25: spec 06's order). (finding 9) The `users` permission
  stage becomes the `users` rows of the permission hook: read `[VIEW_ALL_DATA, MODIFY_ALL_DATA,
  MANAGE_USERS]` (spec 06 C19), write `[MANAGE_USERS, MODIFY_ALL_DATA]` (spec 06 R15), at the same
  position. The grant-holder rule (C23 there) is a stage 1b body permission stage bound to
  `users`, not an access hook. `tenants` gets an access hook: self-scope, and the anonymous
  `name`/`slug` view of spec 06 R8 as an admitted, narrowed anonymous read. Also a delete refusal
  for `users` (a spec 03 / 07 delete hook) and the list clamp function that `/api/admin/tenants`
  reuses (X6).
- **Slice 07:** record CRUD on user collections, through which its black-box drafts run (spec
  07 Q14); the stale-definition check of spec 07 Q10, extended to reads and to `42P01` (C21);
  the decision of spec 07 Q12 (C22). (review 2026-11-01) Also:
  - reserved collection names: the union of the Routing contract, with the `migrate` and `serve`
    collision check (finding 22);
  - constraint names computed from the definition by spec 07 item 9's function, never parsed
    (finding 16);
  - `POST /api/collections/_define` runs the `collections` write gate (`CUSTOMIZE_APPLICATION` or
    `MODIFY_ALL_DATA`) before its body (finding 9);
  - the catalog test that every database FK with `ON DELETE CASCADE` or `SET NULL` on a tenant
    table is declared by a `MASTER_DETAIL` or `LOOKUP` field row (finding 10);
  - the pinned collation `C` (finding 4, X10).
- **Slice 10 (edge):**
  - Every `/api/*` path that is not a module route (`/api/modules/{id}/…`) or another prefix
    the registry names goes to kn-core. The edge never needs to know collection names, and an
    unknown collection is kn-core's `404` (C1). (review 2026-11-01, finding 22) The edge's
    `/api/` prefixes come from kn-protocol's `public-api/api-prefixes.yaml` and its route
    registry, the same sets kn-core reserves as collection names.
  - The edge sets `X-Request-Id` (and keeps it as the trace's request id); kn-core echoes it on
    every response and in `meta.requestId` (C4). The edge must overwrite a client-sent value.
  - (review 2026-11-01, finding 15) The edge forwards `/<slug>/api/…` with the signed
    `Kn-Assertion` (spec 06 Caller identity contract). kn-core verifies it, resolves the slug
    and reads the principal itself (Request contract steps 2 and 4). Caller-sent `X-User-Id` is
    never trusted (R23). The anonymous `GET /api/tenants` view is a public route in the registry
    (an assertion with `tid` only).
  - The edge's route check (`API_ACCESS`, spec 06 R26) runs before kn-core. kn-core's access
    stage runs again in core: the anonymous rule, the permission hook and the access hooks
    (finding 9). So a route that skips the edge (all-in-one, internal calls) is still checked.
  - `meta.path` is the path without the tenant prefix, as today; `links` are relative to the
    tenant's API base (`/api/…`), as today (R8).
- **Slice 11 (shell):** the list `meta` (`totalCount`, `totalPages`, `pageSizeClamped`) and
  `links`; the `ETag` on every single-record response, writes and `_revert` included (C7), to
  send as `If-Match`; `409 STALE_WRITE` for the conflict dialog; `403 READ_ONLY_COLLECTION`; error
  `source.pointer` for form fields; the effective page-size settings from `/api/me/settings`
  (`query.page-size.default` and `max-http` are `client` exposure, spec 04); the long-form
  filter aliases the reference UI's filter builder writes (R13). (review 2026-11-01) Also:
  - never send `include` in Phase 1: it answers `400` (C33, finding 3);
  - the filter builder offers only the operators a field's type accepts (R14a, finding 2);
  - `isnull` takes `true`, `false`, `1` or `0` (C13, finding 6);
  - a delete can answer `409 CASCADE_TOO_LARGE` with `meta.counts` (finding 10);
  - a `403 FORBIDDEN` on setup collections for callers without the permission (finding 9);
  - `503` answers carry `Retry-After` (finding 16);
  - text sorts in the pinned collation `C`: upper case before lower case, accented letters
    after ASCII (finding 4).
- **Phase 2:** `include` (`core.query.includes`), sub-resources (`core.query.sub-resources`),
  aggregate, object and field permissions as one more generic access hook bound to every
  collection (`core.authz.profiles`). (review 2026-11-01, finding 3) The client-read `include`
  `@contract` tests exist from this slice on (`api/include.spec.ts`); Kelta Next runs them from
  `KN_PHASE` 2 (Q1).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Every served collection has record routes: `GET`/`POST /api/{collection}`, `GET`/`PUT`/`PATCH`/`DELETE /api/{collection}/{id}`. | `RC/router/DynamicCollectionRouter.java:93`, `:183-243`, `:252-323`, `:375-394`, `:404`, `:422`, `:475`; kn-protocol `public-api/endpoints.yaml` (the `contract: record-crud` rows) |
| R2 | A collection the tenant does not have, or an inactive one, answers `404` `NOT_FOUND` on every record route. | `RC/router/GlobalExceptionHandler.java:600-603`; `GOLDEN/list_unknown_collection.json`, `get_unknown_collection.json`, `create_unknown_collection.json`, `patch_unknown_collection.json`, `delete_unknown_collection.json`; spec 07 R22 |
| R3 | A path no route serves answers `404` `NOT_FOUND` `No handler for <METHOD> <path>`; a method the path does not support answers `405` `METHOD_NOT_ALLOWED` `Method <METHOD> is not supported for this endpoint`. | `RC/router/GlobalExceptionHandler.java:494-528`; `GOLDEN/routing_five_segments.json`, `routing_post_on_record_path.json` |
| R4 | `PUT` is the same partial update as `PATCH`: attributes not sent keep their value. | `RC/router/DynamicCollectionRouter.java:404-430`; `GOLDEN/put_valid.json` |
| R5 | `GET /api/{collection}/{id}` answers `200` `{"data": <resource>}` with an `ETag`. An id with no record (a malformed id included), or another tenant's record, answers `404` `NOT_FOUND` `Record '<id>' not found in collection '<name>'`. | `RC/router/DynamicCollectionRouter.java:252-323`, `:298-300`; `RC/router/GlobalExceptionHandler.java:609-612`; `GOLDEN/get_found.json`, `get_not_found_uuid.json`, `get_system_other_tenant.json` |
| R6 | When the id is not a UUID, `GET` by id looks the record up by the collection's display field, if that field is unique and required; no match, or no such display field, answers `404` as R5. Only `GET` does this. | `RC/router/DynamicCollectionRouter.java:288-291`, `:770-816` (`:787-792`); `GOLDEN/get_by_display_field.json`, `get_not_found_display_lookup.json`; inventory `core.query.record-crud` notes |
| R7 | The resource contract (§1): `type`, `id`, every served field in `attributes` with `null` when unset, the audit fields included; a reference field's id in `attributes` and as `relationships.<f>.data` (`{type, id}` or `null`); `relationships` left out when there is no reference field; no server-only or deleted field. | `RC/router/jsonapi/JsonApiRecordSerializer.java:38-40`, `:67-126`; `DOC/:8-27`; `GOLDEN/get_found.json`, `list_default.json` |
| R8 | A list answers `{"data", "meta", "metadata", "links"}`. `meta` (and `metadata`, the same object) holds `totalCount`, `currentPage`, `pageSize`, `totalPages` = ceil(`totalCount` / `pageSize`), `0` when empty. `links.self` is the request path with the other parameters (form-encoded) and `page[number]=N&page[size]=S`; `prev` is `null` on page 1, `next` is `null` on the last page. | `RC/router/jsonapi/JsonApiRecordSerializer.java:171-212`; `JA/PaginationLinks.java:39-80`; `RC/query/QueryResult.java:73`; `GOLDEN/list_default.json`, `list_paging.json` |
| R9 | `page[number]` defaults to 1 and is at least 1. `page[size]` defaults to 20 and is clamped to 1–200 for an HTTP caller. An unparsable value is the default. (review 2026-11-01, finding 19) The offset is computed with saturation, so a huge `page[number]` cannot overflow. When the offset is at or past `totalCount`, the page query is skipped and `data` is `[]`. | `RC/query/Pagination.java:38`, `:62`, `:88-101`, `:157-165`; `GOLDEN/list_page_size_clamped.json` |
| R10 | A clamped page size adds `meta.requestedPageSize` (the number asked for) and `meta.pageSizeClamped: true`. (review 2026-11-01, finding 19) Only a size above the maximum adds them. Clamping up (`page[size]=0` to 1) and a default clamped to `max-http` (C18) do not, as today. | `RC/router/jsonapi/JsonApiRecordSerializer.java:187-194`; `DOC/:44-58` |
| R11 | Without `sort`, records come in `createdAt` order, then `id`. | `RC/storage/PhysicalTableStorageAdapter.java:211-221`; `GOLDEN/list_default.json` |
| R12 | `sort=a,-b`: comma-separated fields, `-` for descending. A field the collection does not serve answers `400` `INVALID_QUERY` `Sort field does not exist in collection '<c>'`, pointer `/data/attributes/<f>`. (review 2026-11-01, finding 4) Text sorts and text comparisons (`gt`, `gte`, `lt`, `lte`) follow the database's collation, which spec 02's database contract pins to `C` (X10): byte order, so upper case sorts before lower case and accented letters after ASCII. | `RC/query/SortField.java:66-86`; `RC/query/DefaultQueryEngine.java:533-566`; `KA/api/tests/errors/query-parameters.spec.ts:34-41`; `GOLDEN/list_sort_desc.json`; the production cluster's default collation (X10) |
| R13 | Filters: `filter[<f>][<op>]=<v>`, and `filter[<f>]=<v>` for `eq`; several filters are ANDed. Operators `eq`, `neq`, `gt`, `gte`, `lt`, `lte`, `isnull`, `contains`, `starts`, `ends`, `icontains`, `istarts`, `iends`, `ieq`, `in`, with the case-insensitive aliases `equals`, `not_equals`, `greater_than`, `greater_than_or_equal`, `less_than`, `less_than_or_equal`, `starts_with`, `ends_with`, `any` (= `in`). The reference UI writes the long forms. | `RC/query/FilterOperator.java:15-127`; `RC/query/FilterCondition.java:81`, `:86`, `:232-281`; `DOC/:29-42`; `UI/components/FilterBuilder/FilterBuilder.tsx:24-57`; `GOLDEN/list_filter_eq.json` |
| R14 | Operator meaning: `eq`/`neq` compare (`neq` never matches a null value); `gt`/`gte`/`lt`/`lte` order; `isnull=true` matches null, `false` non-null; `contains`/`starts`/`ends` are case-sensitive substring, prefix, suffix; `icontains`/`istarts`/`iends`/`ieq` are their case-insensitive forms and case-insensitive equality; `in` matches any listed value. On a `JSON` field the text operators match the JSON text. | `RC/storage/SqlQueryBuilder.java:172-174`, `:176-269` (`:183`, `:205`, `:210`, `:247`, `:251`) |
| R14a | (review 2026-11-01, finding 2) Which operators apply to which storage type: `eq`, `neq`, `in` and `isnull` apply to every type (on `JSON` they compare the JSON text). The text operators (`contains`, `starts`, `ends` and their `i` forms, `ieq`) apply to text, picklist and `JSON` fields. The ordering operators (`gt`, `gte`, `lt`, `lte`) apply to numbers, `DATE`, `DATETIME` and text. Every other pair (a text operator on a number, boolean, date or reference; an ordering operator on a boolean, `JSON`, `id` or a reference) answers `400` `INVALID_QUERY` `operator '<op>' does not apply to field '<f>' of type <T>`, with `source.pointer` and `source.parameter`. The matrix is per storage type, a closed set in kn-core; a field type gets its row through its storage type (spec 03 field-type catalog). | Today these pairs reach PostgreSQL and answer `400` with `meta.sqlState` (`RC/router/GlobalExceptionHandler.java:168-190`) |
| R15 | `in` takes comma-separated values and repeated parameters, trimmed, blanks dropped, duplicates removed; at least one non-blank value, at most 200, else `400` `INVALID_QUERY` (`'in' filter requires at least one value`, `'in' filter requires at least one non-blank value`, `'in' filter accepts at most 200 values, got <n>`). `eq` takes commas literally. For any other operator a repeated parameter keeps its last value. | `RC/query/FilterCondition.java:52-56`, `:101`, `:232-281`, `:307-333` |
| R16 | A filter on a field the collection does not serve answers `400` `INVALID_QUERY` `Filter field does not exist in collection '<c>'`, pointer `/data/attributes/<f>`. A missing or unknown operator answers `400` `INVALID_QUERY` `filter operator is required; accepted: …` / `unknown filter operator '<op>'; accepted: eq, neq, gt, lt, gte, lte, isnull, contains, starts, ends, icontains, istarts, iends, ieq, in`. A malformed key answers `400` `INVALID_QUERY` `malformed filter parameter; expected filter[field][op]=value \| filter[field]=value`. | `RC/query/DefaultQueryEngine.java:533-566`; `RC/query/FilterOperator.java:143-155`; `RC/query/FilterCondition.java:277`; `GOLDEN/list_filter_unknown_field.json`; `KA/api/tests/errors/query-parameters.spec.ts:12-33` |
| R17 | `id` and the audit fields filter and sort like other fields. (review 2026-11-01, finding 1) A filter value is read as the field's type with today's coercion (spec 03 R12), after trimming: a `DATETIME` accepts an RFC 3339 instant, a local date-time with or without seconds (taken as UTC), or a date (the start of that day, UTC); a `DATE` accepts `YYYY-MM-DD` or an instant (its UTC date); a number accepts an integral decimal (`10.0`). Any other form answers `400` `INVALID_QUERY`. (finding 5) A value that is not a UUID in an `eq` or `in` filter on `id` or a reference field matches no row, as today: in an `in` list such values are dropped, and a list left empty matches nothing; `neq` with such a value matches every row that has a value. | `RC/model/CollectionDefinition.java:260-285`; `RC/storage/SqlQueryBuilder.java:127-158`, `:288-312`; `RC/validation/TypeCoercionService.java:221-246`, `:269`; `RC/storage/PhysicalTableStorageAdapter.java:840-860`; today's `id` and reference columns are `varchar(36)` |
| R18 | Sparse fieldsets: `fields[<collection>]=a,b` (and the plain `fields=a,b`) keep the named attributes and relationships, plus `id`, `type` and the audit attributes. The `ETag` does not change. On a list, a name the collection does not serve answers `400` `INVALID_QUERY` `Requested field does not exist in collection '<c>'`. | `RC/query/QueryRequest.java:132-163`; `RC/storage/SqlQueryBuilder.java:46-83`; `RC/query/DefaultQueryEngine.java:196-203`; `GOLDEN/list_sparse_fields.json`; `GT/DynamicCollectionRouterSparseFieldsetTest.java:233-239`; `KA/api/tests/harness/system-collection-response-cache.spec.ts:45` |
| R19 | `POST /api/{collection}` answers `201` `{"data": <stored resource>}`. A client `data.id` is replaced by a new id (UUIDv7 on Kelta Next, spec 03 C25); `data.type` is not checked against the collection. | `RC/router/RecordWritePipeline.java:94-129`; `RC/query/DefaultQueryEngine.java:262-337` (`:281`); `GOLDEN/create_valid.json` |
| R20 | A write body is a JSON:API document: `data.attributes`, and `data.relationships.<f>.data.id` to set reference field `f` (`data: null` clears it; an entry without `data` is ignored; a relationship wins over the same key in `attributes`). A body without `data` is taken as the attributes themselves. (review 2026-11-01, finding 29) A body, or a `data`, that is not a JSON object (`[]`, `"x"`) answers `400` `INVALID_PAYLOAD` `Request body must be a JSON object`. A body with a top-level `data` object is a document, so a collection field named `data` is reachable only through the document form. | `RC/router/jsonapi/JsonApiRequestBody.java:24-36`, `:47-83`, `:92-111`; `GOLDEN/create_plain_body.json`, `create_null_relationship.json`; today a non-object body answers `500` or `400` |
| R21 | `PATCH` (and `PUT`) change only the attributes sent; the answer is `200` with the whole stored record. An id with no record answers `404` as R5. On create and update, `id` and the four audit fields in the body are ignored: the platform stamps them (R23, Q20). | `RC/query/DefaultQueryEngine.java:339-472` (`:366-368`); `RC/router/RecordWritePipeline.java:131-171`; `GOLDEN/patch_partial.json`, `patch_not_found.json` |
| R22 | `DELETE` answers `204` with no body; an id with no record answers `404` as R5. | `RC/router/RecordWritePipeline.java:173-195`; `GOLDEN/delete_found.json`, `delete_not_found.json` |
| R23 | `createdBy` and `updatedBy` are the caller's user id from its credential; a caller-sent `X-User-Id` is never what is stamped. A create sets `createdAt` = `updatedAt`; an update sets `updatedAt` and `updatedBy`. | `RC/router/RecordWritePipeline.java:26-45`; `RC/router/UserIdResolver.java:9-19`; `GOLDEN/create_uuid_user_id.json`; `KA/api/tests/router-golden/create.spec.ts` (`create_uuid_user_id`) |
| R24 | Every write runs spec 03's stages; their errors render as spec 03 R10 and R11 (several errors, one per problem). | `RC/router/GlobalExceptionHandler.java:68-102`; `GOLDEN/create_validation_error.json`, `patch_validation_error.json` |
| R25 | A write to a read-only collection answers `403` `READ_ONLY_COLLECTION` before anything else (spec 03 R4). | `RC/router/GlobalExceptionHandler.java:614-618`; `GOLDEN/create_read_only.json`, `put_read_only.json`, `delete_read_only.json` |
| R26 | A unique violation the database finds answers `409` `UNIQUE_VIOLATION`, one error per field of the constraint, pointer `/data/attributes/<f>`, detail as the table in §1 (`in combination with '<other>'` and `meta.fields` for a composite key). The validator's `400 unique` answers first when it sees the duplicate (spec 03 R15). | `RC/router/GlobalExceptionHandler.java:196-230`; `GOLDEN/create_duplicate.json`; `KA/api/tests/errors/conflict.spec.ts:77-97` |
| R27 | Deleting a record that a restricting reference still points at answers `409` `REFERENCED_RECORD` with the detail in §1. | `RC/router/GlobalExceptionHandler.java:256-269`; `GOLDEN/delete_referenced.json`; `KA/api/tests/errors/conflict.spec.ts:151-163` |
| R28 | Each committed write publishes its record-change event (spec 05 R1–R8); a refused or rolled-back write publishes none. | `RC/query/DefaultQueryEngine.java:330-334`, `:462-468`, `:517-524`; spec 05 R1, R2 |
| R29 | The `ETag` is `"` + base64url without padding of the record's `updatedAt` as served + `"`, on every `GET` by id. | `RC/router/RecordETag.java:24-46`; `RC/router/DynamicCollectionRouter.java:276-284`, `:321`; `KA/api/support/router-golden-fixture.ts:302-308` |
| R30 | `If-Match` on `PUT`, `PATCH`, `DELETE`: absent, blank or `*` means no check; a missing record answers `404`, not `409`; any other value must equal the record's current `ETag`, else `409` `STALE_WRITE` with the detail in §1, and nothing is written. (review 2026-11-01, finding 21) The order is `404`, then `409`, then validation: a stale write with an invalid body answers `409`, so the client reloads before it fixes fields. | `RC/router/RecordWritePipeline.java:154`, `:184`, `:225-238`; `RC/router/GlobalExceptionHandler.java:236-249`; `GOLDEN/patch_if_match_match.json`, `patch_if_match_mismatch.json`, `patch_if_match_wildcard.json`, `patch_if_match_missing_record.json`, `delete_if_match_match.json`, `delete_if_match_mismatch.json`; `UI/components/record/form/useRecordFormState.ts:23`, `:66`, `:88` |
| R31 | Every error answer is the envelope of §1: `status` as a string, `code`, `title`, a non-empty `detail`, `source` when a body member or parameter is at fault, `meta.requestId`, and `meta.path` when there is no `source`. | `RC/router/GlobalExceptionHandler.java:627-657`; `ERR/:8-33` |
| R32 | The codes, titles and texts of the table in §1 (today's), and `500` `INTERNAL_ERROR` for anything unexpected. | `RC/router/GlobalExceptionHandler.java:68-102`, `:135-159`, `:196-269`, `:410-423`, `:494-550`, `:581-618`; `ERR/:36-99` |
| R33 | A body that is not JSON answers `400` `INVALID_PAYLOAD`. A write whose `Content-Type` is not `application/json` or `application/*+json` answers `415` `UNSUPPORTED_MEDIA_TYPE` `Content-Type '<ct>' is not supported`. (review 2026-11-01, finding 29) A write with no `Content-Type` answers `415` with the detail `Content-Type is required`. | `RC/router/GlobalExceptionHandler.java:410-423`, `:534-550`; `GOLDEN/create_malformed_json.json`, `create_unsupported_media_type.json` |
| R34 | An unexpected failure answers `500` `INTERNAL_ERROR` `An unexpected error occurred`; no stack trace, SQL or internal name reaches the body. | `RC/router/GlobalExceptionHandler.java:581-594` |
| R35 | The answer is `application/json`, or `application/vnd.api+json` when the request's `Accept` asks for it. | Spring's Jackson converter (`application/*+json`); `KA/api/support/router-golden-fixture.ts:262-266` |
| R36 | Tenant isolation: every read and write sees only the bound tenant's rows; another tenant's id answers `404`; a `tenantId` naming another tenant in a system-collection body is refused (spec 03 C22). | `RC/router/RecordTenantScope.java:61-128`; `RC/router/RecordWritePipeline.java:118-119`; `GOLDEN/get_system_other_tenant.json` |
| R37 | A system-collection read answers the committed state: a write is visible to the next read on every process. (review 2026-11-01, finding 28) Phase 1 has no cache: every read is answered from the database in the request's transaction, so this holds at once on every process, not only after a broadcast (spec 03 R26, R27). | `RC/router/DynamicCollectionRouter.java:206-214`, `:236-239`, `:276-284`, `:317-319`; `W/listener/SystemCollectionCacheInvalidationListener.java:46-71`; `GOLDEN/list_system_first_miss.json`, `list_system_second_hit.json`, `get_system_first_miss.json`, `get_system_second_hit.json` |
| R38 | A request with `include` is never answered from the cache, and neither is a collection whose reads depend on the caller. (review 2026-11-01, finding 28) Holds trivially in Phase 1: there is no cache. | `RC/router/DynamicCollectionRouter.java:206`, `:875-882`; `GOLDEN/get_system_include_skips_cache.json` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **No gateway route per collection.** kn-core resolves the collection per request (Routing contract) and answers an unknown collection itself: `404` `NOT_FOUND`, title `Not Found`, detail `Collection '<name>' not found`, `meta` `{requestId, path}`. Today the gateway answers before the worker: detail `No route found for path: /<slug>/api/<name>`, title `NOT_FOUND`, `meta` with `correlationId` and `timestamp` (`KA/api/support/router-golden-fixture.ts:225-238`). | yes: the detail, title and `meta` keys; status and code are unchanged | Rule 7: routes come from the registry and one router; the edge never learns collection names. |
| C2 | **Sub-resource paths answer `404` until Phase 2.** `/api/{parent}/{id}/{child}[/{childId}]` answers `404` `No handler for …` instead of serving the child. | yes | `core.query.sub-resources` is Phase 2 (inventory). |
| C3 | **`405` by path shape.** `POST /api/<anything>/<id>` answers `405` even when `<anything>` is no collection (today the gateway's `404`). (review 2026-11-01, finding 24) A `GET` on a static write-only path (`/api/collections/_define`) answers `405`, where today it was a display-field lookup (R6) that answered `404`. | yes, edge case | The router decides methods before resolving the collection. |
| C4 | **One request id.** `meta.requestId` is the request's id (the edge's `X-Request-Id`, or a UUIDv7), also sent as the `X-Request-Id` response header on every response, logged, put on the trace, and used as `correlationId` of the request's events (spec 05 C8). Today it is a fresh random 8-character string per error, tied to nothing (`RC/router/GlobalExceptionHandler.java:637-639`). | yes: format and the new header | A support request can be traced to its logs and events. |
| C5 | **Atomic `If-Match`.** An update or delete locks the stored row (`SELECT … FOR UPDATE`) in its `TenantTx` and checks `If-Match` against that row. Today the check is a separate read before the write (`RC/router/RecordWritePipeline.java:225-238`), so two writers with the same `ETag` can both pass. | only under concurrency | Correctness: optimistic locking that holds under a race. |
| C6 | **`updatedAt` always moves.** An update stores `updatedAt` = the later of now and the stored value plus 1 µs, so two updates never share an `ETag`. | only under concurrency | Without it, two updates in one microsecond keep the `ETag` and a stale write passes. |
| C7 | **`ETag` on write answers.** `201` and `200` single-record answers (`POST`, `PUT`, `PATCH`, `_revert`) carry the new `ETag`. | yes (additive) | The reference UI fetches a fresh `ETag` before each inline edit and kanban move (`UI/components/record/list/useRecordListModel.ts:413`, `:485`); the shell can use the write's answer instead. |
| C8 | **`ETag` on every `GET` by id.** (review 2026-11-01, finding 28) A system-collection `GET` by id carries its `ETag` like any other. Today the gateway's response cache drops it on a cached read (`KA/api/tests/router-golden/etag.spec.ts:45-60`); Kelta Next has no response cache. | yes (additive) | One rule for every `GET` by id. |
| C9 | **Stable sort.** An explicit `sort` gets `id` ascending as the last key. | yes: order of ties only | Without a tiebreaker, rows with equal sort values can repeat or vanish between pages (`RC/storage/PhysicalTableStorageAdapter.java:211-221` adds `id` only to the default order). |
| C10 | **Literal text filters.** `%`, `_` and `\` in a `contains`, `starts`, `ends` (and `i…`) value match themselves. Today they are LIKE wildcards (`RC/storage/SqlQueryBuilder.java:210-246`). | yes, for values with those characters | Reference bug: `contains=50%` matched every value containing `50`. |
| C11 | **Case folding in the database.** The case-insensitive operators lower both sides in PostgreSQL (`LOWER(col) LIKE LOWER($1)`, `LOWER(col) = LOWER($1)`). Today the value is lowered in Java and the column in PostgreSQL. (review 2026-11-01, finding 4) Under the pinned `C` ctype (X10), `LOWER` folds ASCII letters only, on both sides, as today's column side does. | rarely (non-ASCII text) | One case-folding rule for both sides. |
| C12 | **Filter values checked before SQL.** A value that does not parse as its field's type (number, boolean, date, date-time; R17's forms) answers `400` `INVALID_QUERY` naming the field and the expected form. No `meta.sqlState`, no PostgreSQL text. Today a value the database cannot compare answers `400` with the raw PostgreSQL message and `meta.sqlState` (`RC/router/GlobalExceptionHandler.java:168-190`; `KA/api/tests/errors/query-parameters.spec.ts:43-53`). (review 2026-11-01, finding 5) `id` and reference fields keep today's result: a non-UUID value in `eq` or `in` matches no row (R17). (finding 2) An operator that does not fit the field's type answers `400` too (R14a); for an ordering or text operator on `id` or a reference this is a change from today's `200`. | yes: detail and `meta`; ordering and text operators on `id` and references | No database internals in answers; the same check for every type. |
| C13 | **Strict `isnull`.** (review 2026-11-01, finding 6) `isnull` takes `true`, `false`, `1` or `0`, in any case and trimmed; anything else answers `400` `INVALID_QUERY`. Today `true` (any case) means "is null" and every other value "is not null" (`RC/query/FilterCondition.java:342-347`), so `isnull=0` keeps its meaning, while `isnull=1` and a padded ` true` change from "is not null" to "is null". | yes, for `1`, padded values and other values | `isnull=1` and `isnull=yes` meant the opposite of what they say. |
| C14 | **`source.parameter`.** A query-parameter error also names the parameter as sent (`filter[nope][eq]`, `sort`, `fields[accounts]`, `page[size]`), next to today's `source.pointer`. | yes (additive) | JSON:API's member for parameter errors; today's own catalog promises it (`ERR/:31`). |
| C15 | **Server-only fields are unknown to queries.** A filter, sort or sparse fieldset naming a server-only field answers exactly as for a field that does not exist. Today the detail differs (`Field cannot be used in a filter on collection '<c>'`, `RC/query/DefaultQueryEngine.java:573-578`), which confirms the field exists. Spec 03 R5 leaves the code to this slice. (review 2026-11-01, finding 7) Today a sparse fieldset naming a server-only field answers `200` without it (`DefaultQueryEngine.validateRequestedFields` accepts it); Kelta Next answers `400`, as for an unknown field. | yes: detail; `200` to `400` for a sparse fieldset naming a server-only field | No existence oracle for server-only fields; one rule on every path. |
| C16 | **One sparse-fieldset rule.** List and `GET` by id keep the named fields plus `id`, `type` and the audit attributes, and both refuse an unknown name. `fields[<type>]` applies only when `<type>` is the collection; a bracket for another type is ignored in Phase 1 (it will apply to included resources). Today the list keeps the audit attributes but `GET` by id does not, `GET` ignores unknown names (`RC/router/DynamicCollectionRouter.java:346-366`), and the first `fields[…]` of any type applies (`RC/query/QueryRequest.java:139-144`; `DOC/:62-67` says otherwise). | yes, on `GET` by id and for a wrong bracket type | One rule, JSON:API's meaning of the bracket. |
| C17 | **Links keep repeated parameters.** `links` keep every value of a repeated parameter. Today they keep only the first (`JA/PaginationLinks.java:39-54`, fed `toSingleValueMap()`), so `next` of an `in` list built from repeated parameters loses values. | yes | Reference bug. |
| C18 | **Limits are settings.** The page sizes are spec 04's `query.page-size.default` (clamped to `max-http` by this slice), `query.page-size.max-http` and `query.page-size.max-internal`; the `in` cap is `query.filter.in-max-values` (new, default 200). Today they are constants (`RC/query/Pagination.java:38-62`, `RC/query/FilterCondition.java:101`). | no, at the defaults | Rule 1. |
| C19 | **Read path from the definition.** Columns come from `field.column_name` (spec 07 Storage contract, item 4); inactive and server-only fields are never selected. Today `SELECT *` and the serializer drops orphans (`RC/router/jsonapi/JsonApiRecordSerializer.java:109-117`). (review 2026-11-01, finding 12) Writes `RETURNING` the served columns plus the columns the stages need (`id`, `updated_at`), never `*`. Event payloads (spec 05 R5–R7) and history snapshots (spec 03) are built from the same served-column set: a server-only column never enters them. | no | Never read what will not be served; a secret column never reaches NATS or `_history` (rule 5). |
| C19a | (review 2026-11-01, finding 18) **SQL built only from the definition.** Table and column identifiers come only from the definition, looked up by the request's field name and never copied from it. Every request value, LIKE patterns escaped by C10 included, is a bound parameter. `Expr::cust*` takes only constant text: a clippy `disallowed-methods` entry forbids it in `core-query`, with one reviewed `allow` per constant. | no | One formatted string would reopen SQL injection. |
| C20 | **No system-collection cache in Phase 1.** (review 2026-11-01, finding 28) Every read goes to the database in the request's transaction. Build a cache only when a measured p95 needs it: a hit still pays for the transaction, the principal read, the access stage and serialization, and saves one indexed query on a small table, while it adds epochs and eviction paths (rule 3), a class of stale-config bug. Today's cache spared a gateway-to-worker hop that Kelta Next does not have. Inventory `core.query.system-collection-cache` is `later`. | no (C8 aside) | Same jobs, best design: no unmeasured complexity. Q13. |
| C21 | **Fresh definitions on every pod.** A request on a user collection reads the definition version in its transaction after its main statement; when it differs from the registry, the request rolls back and retries once with a definition built from the database for that request (spec 07 Q10, which this slice extends from writes to reads). A name the registry does not know is looked up in the database before answering `404`. (review 2026-11-01, finding 14) The retry starts again at step 4 in a new transaction with the same request id, so access, read-only and validation run on the fresh definition. A write retry reads the definition `FOR SHARE` on the `collection` row, so no DDL can commit a third version under it; a read retry reads it in its read snapshot. `42P01` (undefined table) and `42703` (undefined column) take the retry path too; on the retry, a collection that no longer exists answers `404`. A second mismatch answers `503 DATABASE_BUSY`. Metrics count attempts and retries separately. | yes: a new collection or field works at once on every pod | Today a definition reaches other pods asynchronously and tests wait for it (`acceptance-drafts/p1-07/README.md` → Fixtures). Q11. |
| C22 | **Cascades publish events.** Deleting a record publishes `record.deleted` for every record a `MASTER_DETAIL` cascade deletes with it, and clears `LOOKUP` references to every record it deletes through the engine: each such record gets `updatedAt`, `updatedBy` and a `record.updated` event. Today the database cascades silently. (review 2026-11-01, findings 10 and 11) The cascade is bounded by `query.cascade.max-records`: past it the delete answers `409 CASCADE_TOO_LARGE` and deletes nothing. A `LOOKUP` that points at a cascaded child is cleared like one that points at the record. A record that is itself deleted gets only its `record.deleted`. A `config`-kind member gets its `ConfigChanged` and history row. Payloads follow spec 05 R6 and R7. Q12. | yes: events, `updatedAt` of the records whose reference was cleared, and the new `409` | Spec 07 Q12; spec 05 R1 (one event per changed row). Q12. |
| C23 | **Database errors mapped by kind** (spec 02 Q12): `57014` statement timeout: `503` `QUERY_TIMEOUT`; pool-acquire timeout, `40P01` deadlock, `40001` serialization failure: `503` `DATABASE_BUSY` with `Retry-After` from `api.retry-after-seconds` (review 2026-11-01, finding 16); `23505`: `409` `UNIQUE_VIOLATION` (R26); `23503` on delete: `409` `REFERENCED_RECORD` (R27), on insert or update: `400` `reference` at the field; `42501` (RLS refusal): `500` `INTERNAL_ERROR`, logged as a defect; `42703` and `42P01`: the stale-definition retry (C21). (finding 16) A constraint name maps to its field by computing every field's constraint name from the definition (spec 07 item 9) and looking it up, never by parsing the name; an unmapped constraint (`pk_`, the tenant key and FK, a composite system key without a field mapping) answers `500`, logged as a defect. (finding 2) `22P02`, `22007`, `22008` or `42883` on a list query is a defect in the grammar check (R14a) and answers `500`, logged as a defect. Today every database error that is not a client SQL state is `500` `STORAGE_ERROR`. | yes: two new codes | Clients can tell "retry" from "broken". Q4, Q14. |
| C24 | **No echo of unbound relationships.** A write answer serves the stored record only. Today it also echoes every `relationships` entry the request sent that names no field (`RC/router/jsonapi/JsonApiRecordSerializer.java:242-265`; `GOLDEN/create_valid.json` `owner`, `create_null_relationship.json` `ignored`). Pending Q2. | yes | The echo claims a relationship that was not stored. |
| C25 | **No `recordTypeId`, `createdGeo`, `updatedGeo` attributes in Phase 1.** Their columns do not exist (spec 07 Storage contract, item 3; record types and geo are later). Today every user record carries `recordTypeId: null`, and a `captureGeo` collection the two geo attributes. Pending Q1. | yes | Spec 07; their slices add them back. |
| C26 | **Error wording is data.** One table keyed by code, today's text, the seed of the Phase 2 `error-messages` catalog (ROADMAP → Catalogs). | no | Rule 1. |
| C27 | **Access before parsing.** A collection's access stage answers `401` or `403` before content type, body or query errors (Request contract, step 7). (review 2026-11-01, finding 25) Read-only (step 6) answers first, in spec 06's order. Today identity and settings guards run as before-save hooks after parsing, or at the gateway. | yes: the order of errors | Spec 04 R2, spec 06 X5; nothing about a refused caller's body is looked at. |
| C28 | **Named pipeline entries.** `RecordWrites::api` (HTTP, `Actor::User`) and `RecordWrites::trusted` (platform writers: migrate, package install, provisioning, the platform tenant API; `Actor::PlatformAdmin` or `Actor::Platform`). (review 2026-11-01, finding 13) `trusted` on a `PlatformTx` creates only (provisioning); update and delete take a `TenantTx`. | no | Spec 06 Q2; rule 4. |
| C29 | **No `meta.sqlState`, no `STORAGE_ERROR`.** Replaced by C12 and C23. | yes | No database internals in answers. |
| C30 | **One transaction per request.** Reads run in a `TenantTx` too, and the stale-definition check (C21) and the access stage read in it. (review 2026-11-01, finding 17) A read's transaction is a read snapshot (`REPEATABLE READ READ ONLY`, X10), so the page and its count come from one snapshot even under concurrent writes. Today they are two statements and may disagree. | rarely: the count matches the page under concurrent writes | Spec 02: every tenant read takes a `TenantTx`; a consistent page and count. |
| C31 | **Media types by `Accept` only.** `application/vnd.api+json` when `Accept` names it, else `application/json`; never `406`. | rarely | Today some writes answered `vnd.api+json` and others not for the same `Accept` (`KA/api/support/router-golden-fixture.ts:262-266`). |
| C32 | **Time format.** `createdAt`, `updatedAt` and `DATETIME` values are RFC 3339 UTC with `Z` and the stored microseconds; the number of fraction digits may differ from today's (Java prints groups of three). | rarely | Clients parse RFC 3339; the `ETag` is computed from the served string, so it stays consistent. |
| C33 | (review 2026-11-01, finding 3) **`include` answers `400` in Phase 1.** A list or get with `include` answers `400` `INVALID_QUERY`, `source.parameter` `include`, detail `include is not supported yet`, until Phase 2 builds it (`core.query.includes`). Today it fills `included`. | yes | A client that relies on `included` learns it got nothing, instead of a silent `200` without it. |
| C34 | (review 2026-11-01, finding 9) **The setup permission gate is data in core.** Each collection's `readPermission` and `writePermission` (package data, Q9) replace the gateway's hand-kept `COLLECTION_CHECKED_STATIC_ROUTES` (`GW/service/RouteConfigService.java:346-371`). The permission hook enforces them in core, on every path that reaches a record: HTTP, `_define`, `_revert`, and later atomic operations and imports. The detail is today's gateway text. A record route with no verified caller answers `401` unless an access hook admits anonymous callers. | no: the same callers get the same `403` | Rule 1 and rule 7: no hand-kept route table. Without it any `API_ACCESS` caller could define collections or drop tables in Phase 1. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `include` on list and get | Phase 2 (`core.query.includes`). (review 2026-11-01, finding 3) Until then `?include=` answers `400` `INVALID_QUERY` `include is not supported yet` (C33). Its client-read `@contract` tests exist now and run on Kelta Next from Phase 2 (Q1). | inventory `core.query.includes`; `RC/router/DynamicCollectionRouter.java:222-233` |
| Sub-resource routes and their child-scope stage | Phase 2 (`core.query.sub-resources`, 4,922 requests in 30 days). | inventory; `RC/router/DynamicCollectionRouter.java:508-718`; `RC/router/RecordWritePipeline.java:26-45` |
| `aggregate`, `/latest`, `_changes`, `POST /api/operations`, OpenAPI at `/api/docs` | Later or Phase 2 rows (`core.query.aggregate`, `core.query.changes-feed`, `core.query.atomic-operations`, `core.query.openapi`). | inventory |
| `VALIDATION_RULE_FAILED` (422) | Validation rules are Phase 2. | `RC/router/GlobalExceptionHandler.java:109-129` |
| `HookConflictException` codes, `ModuleUnavailable` / `ModuleTimeout` on writes | Module hooks are Phase 4. | `RC/router/GlobalExceptionHandler.java:278-321` |
| `meta.sqlState`, `STORAGE_ERROR`, the client-SQL-state mapping | Replaced by C12 and C23. | `RC/storage/StorageConstraintErrors.java:167`; `RC/router/GlobalExceptionHandler.java:168-190`, `:327-341` |
| Trust in a caller-visible `X-User-Id` header | The principal is read in the `TenantTx` (spec 06 Q4). | `RC/router/UserIdResolver.java:9-19` |
| Geo stamping, `recordTypeId`, `CURRENCY` / `GEOLOCATION` companion columns, `MULTI_PICKLIST` array operators, `AUTO_NUMBER` and `ENCRYPTED` stages | Their features are later or Phase 2 (`edge.geo`, `core.metadata.record-types`, `core.metadata.extended-field-types`). C25. | `RC/router/GeoStamping.java`; `RC/storage/SqlQueryBuilder.java:160-166`; `RC/query/DefaultQueryEngine.java:286-292` |
| The gateway's system-collection response cache, the worker's system-collection cache and the Redis cache tier | (review 2026-11-01, finding 28) Not built in Phase 1: build only when a measured p95 needs it (C20). The gateway cache had to vary by caller to stay correct (`KA/api/tests/harness/system-collection-response-cache.spec.ts:1-6`). Inventory `core.query.system-collection-cache` is `later`. | inventory `core.query.system-collection-cache` |
| The cache's `readOnly` and `scheduled-jobs` exclusions | (review 2026-11-01, finding 28) Moot: there is no cache. | `RC/router/DynamicCollectionRouter.java:851`, `:875-882` |
| Spec 05 R23 (a record change in a cached system collection evicts its cache entry on every process) and its test `core_events::it::system_collection_record_event_evicts_cache_on_second_process` | (review 2026-11-01, finding 28; was X2) With no cache, R23 has nothing to evict in Phase 1, and its test waits for the cache. If a cache is ever built, its eviction trigger is the `ConfigChanged` delivery that every `config`-kind write emits with its record event (rule 3), not the record event. | spec 05 R23; inventory `core.query.system-collection-cache` |
| Shared platform rows in tenant lists (`list_shared_system_rows…`, `get_shared_system_…`, `get_platform_…`) | Each tenant owns its definition rows (spec 03 C26). | spec 03 R19, C26 |
| `JSONAPI_PARSE_ERROR` | The gateway no longer parses answers. | `ERR/:93` |
| A list request without a tenant returning every tenant's rows | No request reaches the engine without a `TenantTx`. Not pinned by any test (security). | `GOLDEN/list_system_no_tenant_header.json` |

C1–C34 also change behavior; the parity report lists them.

## 5. Open questions

The extractor's recommendation follows each question. **Product decisions for Craig** come
first; the rest are design calls this spec recommends. Cross-spec items (X) name the other
spec's section and are not edits to it.

(review 2026-11-01) **Decided.** The main session decided under Craig's delegation: Q1–Q5 are
accepted as recommended, Q6–Q20 as recommended, and every one of the 30 review findings with
the reviewer's fix. Where a finding amends a question, the question says so and carries the
amended text.

### Product decisions for Craig

- **Q1. Re-cut the record `@contract` tests.** kn-acceptance tags 35 router-golden replays
  `@contract` (`KA/api/README.md` → The @contract tests). They compare whole bodies with
  `toEqual` (`KA/api/support/router-golden-fixture.ts:296-323`), so they pin things outside the
  contract: `recordTypeId: null` on every record, `createdGeo` / `updatedGeo` (the fixture is a
  `captureGeo` collection), the `CURRENCY` companion `amount_currency_code`, the gateway's
  unknown-collection body (C1), the absence of `ETag` on writes (C7) and of `Location`, and the
  echo of unbound relationships (C24). Kelta Next's Phase 1 has no record types, geo or
  `CURRENCY`, so these tests cannot pass at the Phase 1 gate. ROADMAP → Acceptance says a
  `@contract` test "asserts what a client reads (status, the fields it uses, error codes),
  never a whole-body shape". Four of the 35 test `include`, which is Phase 2.
  *Recommendation:* the 35 replays lose the tag and stay reference tests of today's Kelta; this
  slice's `api/record-crud.spec.ts` and `api/list-query.spec.ts` drafts take it. They cover the
  same items on a fixture of Phase 1 field types, assert statuses, codes, pointers and the
  fields a client reads, and must pass on today's Kelta twice before they land. Kelta Next
  serves no `recordTypeId` or geo attributes until their slices (C25).
  (review 2026-11-01, finding 3) The `include` items get client-read `@contract` tests now, in
  `api/include.spec.ts`: the `included` resources and their `type`/`id` linkage only, on list
  and get, has-many and by field name. They must pass on today's Kelta first. On Kelta Next they
  skip until `KN_PHASE` is 2 or more, so `core.query.includes` (`contract: true`) maps to a
  `@contract` test from now on; in Phase 1 Kelta Next answers `include` with `400` (C33).
  (findings 1, 4, 6, 8 and 21) The two drafts also gain:
  - `› answers are a JSON media type` and `› create with a null relationship stores null`,
    which the 35 replays covered (finding 8);
  - `› data.type is not checked` (R19) and `› stale If-Match with an invalid body is 409`
    (R30, finding 21);
  - `› date-only value on a date-time filter` (R17, finding 1);
  - `› a non-UUID id or reference value matches nothing` (R17, finding 5);
  - `› isnull takes 0 and booleans in any case` (finding 6). It leaves out `isnull=1`, which
    today means "is not null" and on Kelta Next "is null" (C13), so no `@contract` test can
    pin it;
  - `› text sorts and compares in the pinned collation` (R12, finding 4), with mixed-case and
    accented values. It pins the collation: if it fails on today's Kelta, X10's pin is wrong
    and changes to today's value;
  - `› page number past the end is empty` (R9, finding 19).

  (finding 26) This depends on kn-acceptance PR #3 merging: the 35 tags and `api/README.md`
  live on its branch (X8).
- **Q2. Echo of relationships that name no field (C24).** Today a write answer repeats every
  `relationships` entry of the request, stored or not. *Recommendation:* drop it; serve what was
  stored. No reference client is known to read an echoed relationship that has no field, and the
  echo misreports state.
- **Q3. The `metadata` alias.** Today every list answer carries `meta` and an identical,
  deprecated `metadata` (`RC/router/jsonapi/JsonApiRecordSerializer.java:198-203`). The
  reference UI still reads `metadata.totalPages` (`UI/context/CollectionStoreContext.tsx:222`).
  *Recommendation:* keep it in Phase 1 (free, and external scripts may read it); the shell reads
  `meta`; revisit when the last tenant has moved.
- **Q4. Two new `503` codes (C23).** `QUERY_TIMEOUT` and `DATABASE_BUSY` on record routes, where
  today answers `500` `STORAGE_ERROR`. New codes on contract paths are contract additions.
  *Recommendation:* add both; a client can retry `DATABASE_BUSY` and should narrow its query on
  `QUERY_TIMEOUT`. (review 2026-11-01) Two more additions come from accepted findings:
  `409 CASCADE_TOO_LARGE` (Q12, finding 10) and `400 INVALID_QUERY` for `include` in Phase 1
  (C33, finding 3).
- **Q5. Grammar fixes that change results (C10, C13).** Escaping LIKE wildcards changes the rows
  a `contains` value with `%` or `_` matches; strict `isnull` turns today's silent inversion
  into a `400`. *Recommendation:* make both changes; neither old behavior can be what a caller
  meant. (review 2026-11-01, finding 6) `isnull` accepts `true`, `false`, `1` and `0`, in any
  case and trimmed: `isnull=0` keeps today's meaning, and `1` now means what it says. Any other
  value answers `400`.

### Design calls (recommended)

- **Q6. Edge routing of `/api/*` (for slice 10).** *Recommendation:* the edge sends every
  `/api/*` path to kn-core except module routes and the prefixes the registry names for other
  services. kn-core owns `404` for unknown collections and paths (C1). The edge keeps no
  collection list, so a new collection needs no edge change. (review 2026-11-01, finding 22)
  Those prefixes are kn-protocol's contract prefix list plus the registry's module prefixes,
  and kn-core reserves the same sets as collection names (Routing contract).
- **Q7. Generic routes without a catch-all.** *Recommendation:* the Routing contract: two
  parameter routes plus spec 03's history routes, static routes registered by their slices,
  static-over-parameter matching, and a resolution test for every static prefix. A collection
  name equal to a static first segment is refused at create (spec 07 C14), so no collection is
  ever unreachable. (review 2026-11-01, finding 22) The reserved names are the union of the
  Routing contract (kn-core's static segments, kn-protocol's contract prefixes, the registry's
  module prefixes), with the `migrate` and `serve` collision check.
- **Q8. One `TenantTx` per write, and the two entries.** (review 2026-11-01, findings 13 and 25:
  rewritten.) *Recommendation:*
  - The HTTP handler opens the `TenantTx`, reads the principal and builds `Actor::User` (spec 06
    Caller identity contract), runs read-only and then access (steps 6 and 7, spec 06's order),
    parses, then calls `RecordWrites::api(&mut TenantTx, &Actor, collection, op)`.
  - That runs the row lock and `If-Match` (update, delete), stage 1b, spec 03 stages 2–10
    (store with sea-query over `user_table` and `tenant_predicate`, `RETURNING` the served
    columns), the definition version check, history (stage 11), and enqueues `ConfigChanged`
    (config kind) and `emit_record_changed` (spec 05) on the same transaction (stage 12). It
    returns the stored row.
  - The handler commits. Only the commit returns the outbox receipt (spec 05 C26), so no
    receipt exists before commit; the handler then calls `local_echo(receipt)` and renders.
  - `RecordWrites::trusted` takes `Actor::PlatformAdmin` or `Actor::Platform` and skips stages
    1, 1a and 4 (spec 06 Terms). Both actors stamp `NULL` with `change_source` `SYSTEM` (spec 06
    Q2 and C26, spec 03 C27). A platform admin's id never lands in another tenant's audit
    columns; the actor is in the `security` log line.
  - `trusted` takes a `TenantTx` for every operation. On a `PlatformTx` it takes only kn-db's
    create scope for an explicit `TenantId` (X10), which can insert and nothing else: tenant
    provisioning writes a tenant that no `TenantTx` can bind yet. Update and delete take a
    `TenantTx` only. A platform writer that changes an existing tenant's records opens that
    tenant's `TenantTx` (spec 06 does, for status and other tenant changes).
  - Body-dependent permission checks bind as stage 1b stages, which see the parsed body and the
    locked row: spec 06's grant-holder rule on `users` is one. They never run as access hooks,
    which see no body.
  - Flows and imports (later) call `api` with their `Actor`. There is no third entry.
- **Q9. Access hooks and the permission hook.** Spec 04 needs `VIEW_SETUP` on `setting-values`
  writes before the body is read (spec 04 R2); spec 06 needs a permission stage on `users` and
  the anonymous view of `tenants`. *Recommendation:* an `AccessHook` trait, bound per collection
  in `main()` like validator hooks (spec 03 C21). It gets the `Actor` (or none) and the
  operation, and answers allow, `403 FORBIDDEN`, admit-anonymous, or a narrowing (an extra
  predicate and a fixed field set), which becomes part of the query.
  (review 2026-11-01, finding 9: the blocker) Phase 1 also needs today's gateway gate on setup
  collections, or any `API_ACCESS` caller could define collections, add fields or force-delete a
  table. The gate is data:
  - **Attributes.** Every package collection definition, and every kernel `CollectionSpec`,
    may carry `readPermission` and `writePermission`: each a list of system-permission names,
    of which the caller needs one. Absent means no permission beyond the edge's `API_ACCESS`. A
    package check refuses a name that is not a known system permission (spec 06 X1's list, or
    one the package declares). The package schema gains both (kn-protocol, §7). From Phase 2 the known names are the `permissions` catalog's entries (spec p2/04, built 2026-11-02).
  - **One generic hook.** The permission hook is bound to every collection. It reads the two
    lists from the definition, checks the principal's system permissions, and answers
    `403 FORBIDDEN` `Insufficient permissions for <action> on <collection>`, today's gateway
    text (`GW/authz/RouteAuthorizationFilter.java:375-410`). It runs in the access stage, after
    the anonymous rule and before the collection's own hooks. Trusted actors skip it.
  - **Anonymous callers.** A record route with no verified caller answers `401 UNAUTHORIZED`,
    unless one of the collection's access hooks explicitly admits anonymous callers for that
    operation. In Phase 1 only the `tenants` hook does, for spec 06 R8's `name`/`slug` view.
  - **Seeds**, from today's `COLLECTION_CHECKED_STATIC_ROUTES` (`GW/service/RouteConfigService.java:346-371`).
    Today a write passes with the override permission or the caller's object grant on the
    collection, and the object grant is admitted by `MODIFY_ALL_DATA` (reads: `VIEW_ALL_DATA` or
    `MODIFY_ALL_DATA`). Phase 1 has no object grants, so each list names the override and
    `MODIFY_ALL_DATA`. Phase 2's object-permission hook may take `MODIFY_ALL_DATA` out of them.

    | Collection | `readPermission` | `writePermission` | Lands with |
    |---|---|---|---|
    | `collections`, `fields`, `field-types` | — (every page reads metadata) | `CUSTOMIZE_APPLICATION`, `MODIFY_ALL_DATA` | slice 03 (kernel) |
    | `users` | `VIEW_ALL_DATA`, `MODIFY_ALL_DATA`, `MANAGE_USERS` (spec 06 C19) | `MANAGE_USERS`, `MODIFY_ALL_DATA` (spec 06 R15) | slice 03 (kernel), slice 06 (rules) |
    | `profiles` | — | `MANAGE_USERS`, `MODIFY_ALL_DATA` (and `readOnly` in Phase 1) | slice 03 (kernel) |
    | `setting-values` | `VIEW_SETUP` (spec 04) | `VIEW_SETUP` (spec 04 R2) | slice 04 |
    | `tenants` | — (its access hook self-scopes and admits the anonymous view) | — (`readOnly`, spec 06 C2) | slice 03 (kernel), slice 06 (hook) |
    | `page-layouts`, `ui-menus`, `ui-pages`, `global-picklists` | — | `CUSTOMIZE_APPLICATION`, `MODIFY_ALL_DATA` | their Phase 2 slices |
    | `list-views` | — | `MANAGE_LISTVIEWS`, `MODIFY_ALL_DATA` | its slice |
    | `oidc-providers`, `scripts`, `connected-apps` | — | `MANAGE_CONNECTED_APPS`, `MODIFY_ALL_DATA` | their slices |
    | `email-templates` | — | `MANAGE_EMAIL_TEMPLATES`, `MODIFY_ALL_DATA` | its slice |
    | `scheduled-jobs`, `flows` | — | `MANAGE_WORKFLOWS`, `MODIFY_ALL_DATA` | their slices |
    | `approval-processes` | — | `MANAGE_APPROVALS`, `MODIFY_ALL_DATA` | its slice |
    | `reports`, `dashboards` | — | `MANAGE_REPORTS`, `MODIFY_ALL_DATA` | their slices |

    Today's exempt sub-paths (`/execute`, `/import`, `/duplicates`, `/merge`, dashboard data) are
    their own static routes; each slice that builds one decides its check.
  - **Bodies.** Spec 04's `VIEW_SETUP` check and spec 06's `users` permission stage become rows
    of this gate, not code, at the position both specs ask for (after read-only, before the
    body). A check that needs the body is a stage 1b stage (Q8), never an access hook.
  - **Security path.** The access stage, the permission hook and every access hook are kn-core
    authz paths (agent guide rule 10): CODEOWNERS covers them, and their PRs need Craig's review
    and never auto-merge (§8).

  User collections have no grants until Phase 2's object permissions arrive as one more generic
  hook bound to every collection; until then any caller who passes the edge's route check and
  the anonymous rule reads and writes the tenant's user collections. No tenant moves before
  Phase 2 (ROADMAP → Phases).
- **Q10. Optimistic locking.** *Recommendation:* C5 and C6. The update and delete paths read
  the stored row `FOR UPDATE` (spec 03 stage 5 needs it anyway), compare `If-Match` with the
  row's `ETag`, and store with `RETURNING` the served columns plus `id` and `updated_at`
  (review 2026-11-01, finding 12: never `RETURNING *`, C19). The `ETag` is computed from the
  stored `updatedAt` as serialized in the answer, so a `GET` and the write's answer agree.
- **Q11. Stale definitions (spec 07 Q10, extended).** *Recommendation:* C21. Reads check too:
  one indexed read of `current_version` per request is cheap next to a field that is missing on
  one pod. A registry miss checks the database before `404`, so a collection created on another
  pod is served at once. The registry itself changes only through deliveries (rule 3): the
  request-local definition is never stored. (review 2026-11-01, finding 14) C21 states where the
  retry restarts, its request id, its lock, `42P01`, and the second-mismatch answer.
- **Q12. Cascades (spec 07 Q12, left to this slice).** (review 2026-11-01, findings 10, 11 and
  12: rewritten.) *Recommendation:* C22. In the delete's transaction:
  1. **Collect.** Lock the record (`FOR UPDATE`). Read, from the `field` table in the same
     transaction (not the registry, which may be stale), the reference fields that target each
     collection reached. Collect the `MASTER_DETAIL` children breadth-first with a visited set,
     so a self-referencing tree ends and no record is visited twice, up to
     `query.cascade.max-records` (new, scopes P T N, seeded 10000, range 1–100000, owned by
     kn-core). Past the limit, answer `409 CASCADE_TOO_LARGE` with `meta.counts`
     `{<collection>: <records collected>}`, and delete nothing.
  2. **Lock.** Lock the collected set with `SELECT … FOR UPDATE`, ordered by (collection, id),
     so two cascades take their locks in one order. A deadlock with a concurrent child write
     still maps to `503 DATABASE_BUSY` (C23).
  3. **Clear.** For every `LOOKUP` that points at any record of the set (the deleted record and
     its cascaded children), except referrers that are themselves in the set:
     `UPDATE … SET <col> = NULL, updated_at = …, updated_by = … RETURNING` the served columns
     (C19). `updated_at` follows C6; `updated_by` is the actor's user id, `NULL` for a trusted
     actor. (Corrected by spec p2/25 C26.) The built clear goes through the pipeline: a required
     `LOOKUP` whose target is deleted refuses the delete with the field error, and a narrowed
     caller gets the root-only `403`.
  4. **Delete** the record. The database cascade deletes the collected children; the foreign
     keys stay as the backstop.
  5. **Events.** Enqueue `record.deleted` for the record and each collected child, payload per
     spec 05 R7 (`data` = the row's served columns, `previousData` `null`), and `record.updated`
     for each cleared referrer, payload per spec 05 R6. A member of a `config`-kind collection
     also gets its `ConfigChanged` and its history row (rule 3).

  The bound is the limit plus the request deadline (`api.request-timeout-seconds`, finding 20),
  not the statement timeout, which applies per statement. A catalog test asserts that every
  database FK with `ON DELETE CASCADE` or `SET NULL` on a tenant table is declared by a
  `MASTER_DETAIL` or `LOOKUP` field row, so the engine sees every cascade (spec 06's
  `profile_system_permission` FK included, X6). Alternative: keep today's silent cascade;
  consumers (realtime lists, the Phase 2 search index, record-triggered flows) then miss those
  changes.
- **Q13. The system-collection cache.** (review 2026-11-01, finding 28: rewritten.)
  *Recommendation:* no cache in Phase 1 (C20). Every system-collection read goes to the database
  in the request's transaction. Build one only when a measured p95 of a `config`-kind list
  exceeds its budget. If one is built later, it follows spec 04's cache pattern (eviction only in
  the `ConfigChanged` handler and the local echo, an epoch against stale fills, a `reloaded`
  delivery clears it), and its key includes every predicate and fixed field set an access hook
  added.
- **Q14. Database error mapping (spec 02 Q12, left to this slice).** *Recommendation:* C23.
  (review 2026-11-01, finding 16) The constraint names are deterministic (spec 07 Storage
  contract, item 9), but item 9 truncates long names and adds a hash suffix, so the engine never
  parses a name: it computes every field's constraint name from the definition with item 9's
  function and looks the reported name up. An unmapped constraint answers `500`, logged as a
  defect. `42501` can only mean a predicate bug, because the tenant-column stage refuses a
  foreign tenant first (R36). The `DbError` variants C23 needs are a spec 02 amendment (X10).
- **Q15. Request id (C4).** *Recommendation:* the edge sets `X-Request-Id`; kn-core accepts it
  when it matches `[A-Za-z0-9._-]{1,64}`, else makes a UUIDv7, so a malformed or injected value
  never reaches logs. kn-core sends it back on every response.
- **Q16. Router goldens for the Phase 1 gate.** The gate lists "router goldens for CRUD". Spec 03
  §6 lists goldens for "slice 08 golden replay", including `child_*`, the `include` goldens and
  the shared-row goldens. *Recommendation:* two suites:
  - kn-core `tests/router_golden.rs`: the requests of `GT/DynamicCollectionRouterGoldenTest.java`
    (`:287-689`, `:880`), replayed in process against a seeded tenant and recorded with
    `insta` (ids, timestamps, request ids normalized). This is kn's own golden set; a
    snapshot change needs review like any other.
  - `acceptance/api/router-golden.spec.ts` (draft here): the 40 user-collection CRUD
    goldens replayed black-box on Kelta Next, compared with today's golden bodies after the
    edits this spec makes (C4, C7, C14, C24, C25) and the live engine's messages where the
    golden ran on fakes (R16, R18, R26, spec 03's validator messages), each edit named in the
    file. The unknown-collection goldens need no edit: kn-core answers them as the golden's
    router did (C1).
  - The `child_*` and `include` goldens wait for Phase 2. The system-collection goldens'
    rules (spec 03 R3, R4, R18, R26) are covered by spec 03's Kelta Next suite, on the
    collections Phase 1 serves; their goldens name collections Phase 1 does not serve
    (`ui-menus`, `audit-logs`). See X1.
- **Q17. Display-field lookup (R6).** *Recommendation:* keep it, `GET` only, as today. It is
  cheap, the inventory keeps it, and a UUID-shaped id never takes this path.
- **Q18. Flat write bodies (R20).** *Recommendation:* keep them. They cost one branch in the
  parser, and every external client found is a tenant's own script (ROADMAP → Acceptance);
  this slice cannot rule out that one sends them. (review 2026-11-01, finding 29) A body with a
  top-level `data` object is a document; a body or `data` that is not an object answers `400`
  (R20).
- **Q19. Server-only fields in queries (C15, spec 03 R5).** *Recommendation:* answer as for an
  unknown field, code `INVALID_QUERY`. (review 2026-11-01, finding 7) On every path, sparse
  fieldsets included, where today answers `200` without the field; C15 lists the change.
- **Q20. Audit values in a record body (R21, X9).** Today a body's `createdAt`, `createdBy`,
  `updatedAt`, `updatedBy` are dropped or overwritten on every write
  (`RC/query/DefaultQueryEngine.java:282-285`, `:366-368`). Spec 07 C16 makes the audit fields
  `systemMaintained` field rows, so spec 03 stage 4 (R6) would answer `400` `systemMaintained`
  for a body value that differs from the stored one, before stage 5 drops them.
  *Recommendation:* the pipeline drops the four audit attributes of an API write before stage 4,
  as today: they are always stamped (stage 9), and a client that sends back a record it read
  with a changed time would otherwise fail. `systemMaintained` on them still blocks edits of
  the field rows (spec 07 C16).

### Cross-spec items

- **X1. Spec 03 §6 (Test map), rows R4, R10, R19 and others: "slice 08 golden replay".** This
  slice replays the user-collection CRUD goldens only (Q16). `child_create_read_only`,
  `child_put_read_only`, `child_delete_read_only`, `child_create_validation_error`,
  `child_get_shared_system_field`, `child_get_platform_non_system_field_not_found` and
  `list_shared_system_rows_include_fields` wait for Phase 2 (sub-resources, includes). The
  remaining system-collection goldens are covered by spec 03's `system-collections.spec.ts`
  rows for the same rules. *Recommendation:* spec 03's §6 says so when it is next revised.
- **X2. (review 2026-11-01, finding 28) Withdrawn.** Phase 1 has no system-collection cache, so
  there is no rename of spec 05 R23's test. §4 notes what R23 means without a cache.
- **X3. Spec 05 §6, C8 row: "a successful response exposes no request id".** With C4 every
  response carries `X-Request-Id`, so `record-events.spec.ts › correlationId is set` can check
  that the event's `correlationId` equals the header. *Recommendation:* tighten that case when
  this slice lands.
- **X4. Spec 04 §1 (Value contract) and R2: "the route check (slices 08 and 10) first requires
  `VIEW_SETUP`".** This slice provides the mechanism (the access stage, Q9) and its order (C27).
  (review 2026-11-01, finding 9) The `VIEW_SETUP` check is data: `setting-values` declares
  `readPermission` and `writePermission` `[VIEW_SETUP]` in its package file, and the permission
  hook enforces them before the body is read. Spec 04 binds only its narrowing (reads leave out
  `platform`-exposure values for anyone but a platform admin) as an access hook. Spec 04's error
  table uses `source.parameter`, as C14 does. *Recommendation:* spec 04's Value contract says
  so when it is next revised.
- **X5. Spec 02 Q12 (error mapping).** Settled by C23 and Q14.
- **X6. Spec 06 Q2 (trusted entry) and X5 (read-only before parsing).** Named in C28 and Q8;
  the order is the Request contract. Spec 06's `/api/admin/tenants` clamps pages with this
  slice's function and the same settings. (review 2026-11-01, findings 9, 10, 13 and 25) Also:
  - the `users` permission stage is the `users` rows of the permission hook (Q9), at spec 06's
    position (after read-only, before the body). Its `403` detail becomes the hook's
    `Insufficient permissions for <action> on users`, which is what today's gateway answers
    first; spec 06 R15's `Insufficient permissions to modify users` was the worker's last-line
    text. *Recommendation:* spec 06 R15 takes the hook's text when it is next revised;
  - the grant-holder rule (C23 there) is a stage 1b stage bound to `users` (Q8);
  - `RecordWrites::trusted` on a `PlatformTx` is provisioning's create scope only; every other
    platform write in spec 06 already runs in the target tenant's `TenantTx`;
  - `Actor::PlatformAdmin` stamps `NULL` with `change_source` `SYSTEM` (spec 06 Q2, C26);
  - Q12's catalog test needs `profile_system_permission`'s `ON DELETE CASCADE` FK to `profile`
    declared by a field row. *Recommendation:* `profile-system-permissions.profileId` is a
    `MASTER_DETAIL` field to `profiles`, so a profile delete (Phase 2) cascades through the
    engine with events.
- **X7. Spec 07 Q10 and Q12.** Q10 is extended to reads and to registry misses (C21, Q11). Q12
  is decided (C22, Q12): the database cascade stays as the backstop, and spec 07 R16 and R17
  still hold. A `LOOKUP` clear now also moves the referencing record's `updatedAt`.
  (review 2026-11-01, findings 9, 10, 16 and 22) Also:
  - spec 07 C14's reserved names gain kn-protocol's contract prefixes and the registry's module
    prefixes, with the `migrate` and `serve` collision check (Routing contract);
  - item 9's name function is shared, so C23 computes constraint names instead of parsing them;
  - `POST /api/collections/_define` runs the `collections` access stage before its body;
  - Q12's FK catalog test covers every user table.
  *Recommendation:* spec 07 C14 and Storage contract item 9 say so when spec 07 is next revised.
- **X8. kn-acceptance `api/README.md` → The @contract tests.** Changes with Q1 (35 tags move,
  new files land: `record-crud.spec.ts`, `list-query.spec.ts`, `include.spec.ts`).
  (review 2026-11-01, finding 26) It waits for kn-acceptance PR #3 (`feature/api-suite`) to
  merge: the `api/` suite and its README are on that branch.
- **X9. Spec 03 §1 (write pipeline), stages 4 and 5, with spec 07 C16.** Stage 5 drops `id`,
  `createdAt` and `createdBy` on update only, after stage 4 has refused system-maintained
  values; with the audit fields `systemMaintained` (spec 07 C16), a body audit value would be
  refused instead of ignored. *Recommendation:* Q20: stage 5's drop covers the four audit
  fields on create and update and runs before stage 4, when spec 03 is next revised.
- **X10. (review 2026-11-01, findings 4, 13, 16, 17 and 27) Spec 02 §9 (Amendments from later
  specs).** This slice needs four `kn-db` amendments. Each becomes a row of spec 02 §9, "Built
  by slice 08", when this slice is built; spec 02 is not edited by this spec.
  1. **`DbError` variants** (`kn-db` API contract; C23, finding 16). Beside today's statement
     timeout, pool-acquire timeout, RLS refusal and foreign-key refusal: unique violation
     (`23505`) and foreign-key refusal (`23503`), each with the constraint name; deadlock
     (`40P01`); serialization failure (`40001`); undefined column (`42703`); undefined table
     (`42P01`); and one variant for the data errors a list query must never cause (`22P02`,
     `22007`, `22008`, `42883`).
  2. **Read snapshot** (`kn-db` API contract; C30, finding 17).
     `db.begin_tenant_read(&TenantScope) -> Result<TenantTx<'_>>` begins
     `REPEATABLE READ READ ONLY` and sets the same `app.current_tenant_id` and timeouts as
     `begin_tenant`. A write in it fails in the database (`25006`), so a mistake cannot write.
  3. **Collation** (Database and role contract; R12, C11, finding 4). The database is created
     with `ENCODING 'UTF8' LC_COLLATE 'C' LC_CTYPE 'C' TEMPLATE template0`: the compose init
     script (`compose/postgres/10-kelta-next.sh`, changed in this PR), the CNPG database
     resource (`localeCollate` and `localeCType` `C`), and CI's `postgres: true` step and
     `scripts/test-db.sh` (initdb `--locale=C`, so `sqlx::test` databases match). `C`/`C` is the
     production cluster's default collation (read 2026-11-01). `migrate` and `serve` refuse a
     database whose `datcollate` or `datctype` is not `C`. The `@contract` sort test (Q1) checks
     the pin against today's Kelta.
  4. **`PlatformTx` create scope** (`kn-db` API contract; Q8, C28, finding 13).
     `PlatformTx::create_scope(&mut self, TenantId) -> CreateScope<'_>` binds `tenant_id` for
     `INSERT`s into tenant tables of that tenant. It has no `tenant_predicate` and no
     `user_table`, so an update, a delete or a user-table write cannot go through it. A trybuild
     test proves it.
- **X11. (review 2026-11-01, findings 9, 12, 13 and 25) Spec 03 §1 (write pipeline, package
  format, history).**
  - Two stages after stage 1: **1a access** (the anonymous rule, the permission hook, the access
    hooks; `Actor::User` and anonymous callers only) and **1b body permission stages** bound per
    collection (spec 06's grant-holder rule).
  - Every kernel `CollectionSpec` and package collection definition may carry
    `readPermission` and `writePermission` (Q9), with a package check on the names; Q9's table
    seeds the kernel's.
  - History snapshots hold the served columns only (C19).
  - `apply_package` (`&mut PlatformTx`) is spec 03's loader under `migrate`, platform
    infrastructure under rule 4, and is not this slice's entry. If it writes record files
    through `RecordWrites::trusted`, its updates and deactivations on an existing tenant need
    that tenant's `TenantTx` (finding 13); provisioning and the converter keep the `PlatformTx`
    create scope. *Recommendation:* `migrate` installs the package into an existing tenant in
    that tenant's `TenantTx` (rule 4: cross-tenant work loops tenants, one `TenantTx` each).

  *Recommendation:* spec 03 says so when it is next revised.

## 6. Test map

Black-box drafts are in [`../../acceptance-drafts/p1-08/`](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/acceptance-drafts/p1-08/README.md).
None has run yet. `api/` files are `@contract` (today's Kelta first, then Kelta Next); `kn/`
files are Kelta Next suites. Internal tests are kn-core unit (`#[test]`) or integration
(`sqlx::test` databases from spec 02's harness, plus NATS where named) tests. (review
2026-11-01, finding 30) A row or test marked with a finding is new or changed in the review.

| Rule | Test | Where |
|---|---|---|
| R1 | `record-crud.spec.ts › create, read, update and delete a record` | `kn-acceptance` `api/` `@contract` |
| R1 | `core_api::routes::tests::route_table_snapshot` (spec 01's snapshot, with the record routes) | kn-core unit |
| R2 | `record-crud.spec.ts › an unknown collection is 404 on every record route` | `kn-acceptance` `api/` `@contract` |
| R2 | `records.spec.ts › an inactive collection is 404` | `acceptance/api/` |
| R3 | `records.spec.ts › an unserved path is 404 and a wrong method 405` | `acceptance/api/` |
| R3 | `router-golden.spec.ts › routing_five_segments`, `› routing_post_on_record_path` | `acceptance/api/` |
| R4 | `record-crud.spec.ts › PUT is a partial update` | `kn-acceptance` `api/` `@contract` |
| R5 | `record-crud.spec.ts › get by id answers the record with an ETag`, `› a missing id is 404` | `kn-acceptance` `api/` `@contract` |
| R5 | `records.spec.ts › another tenant's record is 404` (needs tenant B) | `acceptance/api/` |
| R6 | `records.spec.ts › get by display field`; `router-golden.spec.ts › get_by_display_field`, `› get_not_found_display_lookup` | `acceptance/api/` |
| R6 | `core_query::get::tests::display_field_only_when_unique_and_required` | kn-core unit |
| R7 | `record-crud.spec.ts › a record serves every field, references twice` | `kn-acceptance` `api/` `@contract` |
| R7 | `core_api::jsonapi::tests::resource_shape` (`insta`) | kn-core unit |
| R8 | `list-query.spec.ts › paging meta and links` | `kn-acceptance` `api/` `@contract` |
| R8 | `core_api::jsonapi::tests::links_keep_params_and_page` | kn-core unit |
| R9, R10 | `list-query.spec.ts › page size is clamped and says so`, `› page parameters out of range fall back` | `kn-acceptance` `api/` `@contract` |
| R9 | (finding 19) `list-query.spec.ts › page number past the end is empty` | `kn-acceptance` `api/` `@contract` |
| R9 | (finding 19) `core_query::pagination::tests::offset_saturates` (`page[number]` at `u64::MAX`), `::past_the_end_skips_the_page_query` | kn-core unit |
| R10 | (finding 19) `core_query::pagination::tests::only_a_size_above_the_maximum_says_clamped` (clamping up and a clamped default add nothing) | kn-core unit |
| R11 | `list-query.spec.ts › default order is creation order` | `kn-acceptance` `api/` `@contract` |
| R12 | `list-query.spec.ts › sort ascending, descending and on two fields`, `› sort on an unknown field is 400` | `kn-acceptance` `api/` `@contract` |
| R12 | (finding 4) `list-query.spec.ts › text sorts and compares in the pinned collation` (mixed-case and accented values) | `kn-acceptance` `api/` `@contract` |
| R12 | (finding 4) `kn_db::migrate::it::refuses_a_database_with_another_collation` (X10) | kn-sdk-rust integration |
| R13 | `list-query.spec.ts › comparison operators`, `› text operators`, `› case-insensitive operators`, `› long-form aliases`, `› shorthand eq and ANDed filters` | `kn-acceptance` `api/` `@contract` |
| R14 | the R13 cases, plus `list-query.spec.ts › neq never matches null`, `› isnull true and false`; (finding 6) `› isnull takes 0 and booleans in any case` | `kn-acceptance` `api/` `@contract` |
| R14 | `core_query::sql::tests::operator_sql` (`insta` of the sea-query output per operator and storage type) | kn-core unit |
| R14a | (finding 2) `core_query::grammar::tests::operator_type_matrix` (every cell of the matrix) | kn-core unit |
| R14a | (finding 2) `list-query.spec.ts › an operator that does not fit the type is 400` (a text operator on a number, an ordering operator on a boolean and on `id`) | `acceptance/api/` |
| R15 | `list-query.spec.ts › in takes commas and repeats`, `› in over the cap is 400` | `kn-acceptance` `api/` `@contract` |
| R15 | `core_query::grammar::tests::in_values_trimmed_deduplicated`, `::eq_keeps_commas`, `::last_value_wins` | kn-core unit |
| R16 | `list-query.spec.ts › filter on an unknown field is 400`, `› unknown operator is 400` | `kn-acceptance` `api/` `@contract` |
| R16 | `core_query::grammar::tests::messages_match_reference` (`insta`) | kn-core unit |
| R17 | `list-query.spec.ts › filter by id and audit fields`, `› date filters`; (finding 1) `› date-only value on a date-time filter`; (finding 5) `› a non-UUID id or reference value matches nothing` | `kn-acceptance` `api/` `@contract` |
| R17 | (findings 1 and 5) `core_query::grammar::tests::filter_value_forms` (each form of R17, trimmed; `10.0`; a `DATE` from an instant), `::non_uuid_values_match_nothing` (`eq`, `in` with some and with only non-UUID values, `neq`) | kn-core unit |
| R18 | `list-query.spec.ts › sparse fieldsets` | `kn-acceptance` `api/` `@contract` |
| R19 | `record-crud.spec.ts › create answers 201 with the stored record`; (finding 30) `› data.type is not checked` | `kn-acceptance` `api/` `@contract` |
| R20 | `record-crud.spec.ts › relationships set and clear a reference`; (finding 8) `› create with a null relationship stores null` | `kn-acceptance` `api/` `@contract` |
| R20 | `records.spec.ts › a flat body is the attributes`; (finding 29) `› a body that is not an object is 400` | `acceptance/api/` |
| R20 | `core_api::body::tests::forms_and_precedence`; (finding 29) `::non_object_body_is_400`, `::top_level_data_object_is_a_document` | kn-core unit |
| R21 | `record-crud.spec.ts › PATCH changes only what it sends`, `› PATCH of a missing id is 404` | `kn-acceptance` `api/` `@contract` |
| R21, Q20 | `records.spec.ts › audit fields come from the credential` (body audit values are ignored) | `acceptance/api/` |
| R22 | `record-crud.spec.ts › DELETE is 204 and the record is gone`, `› DELETE of a missing id is 404` | `kn-acceptance` `api/` `@contract` |
| R23 | `records.spec.ts › audit fields come from the credential` | `acceptance/api/` |
| R24 | `record-crud.spec.ts › a validation error points at the field` | `kn-acceptance` `api/` `@contract` |
| R24 | spec 03's `validation.spec.ts` (R8–R17 there) | `kn-acceptance` `api/` `@contract` |
| R25 | spec 03's `system-collections.spec.ts › read-only collections refuse every write` | `acceptance/api/` |
| R26 | `record-crud.spec.ts › a duplicate unique value is refused` (400 `unique`) | `kn-acceptance` `api/` `@contract` |
| R26 | `core_query::it::unique_race_answers_409_with_pointer` (two transactions, the validator passed in both) | kn-core integration |
| R27 | `core_query::it::restricting_reference_answers_referenced_record` | kn-core integration |
| R28 | spec 05's `record-events.spec.ts` (R1–R8 there); `core_query::it::every_write_path_emits_once` (spec 05 C5) | `acceptance/platform/`; kn-core integration |
| R29 | `record-crud.spec.ts › get by id answers the record with an ETag` | `kn-acceptance` `api/` `@contract` |
| R29 | `core_api::etag::tests::is_base64url_of_served_updated_at` | kn-core unit |
| R30 | `record-crud.spec.ts › If-Match: current passes, stale is 409, star and blank skip`, `› If-Match on a missing record is 404`, `› DELETE with a stale If-Match keeps the record`; (finding 21) `› stale If-Match with an invalid body is 409` | `kn-acceptance` `api/` `@contract` |
| R31 | `record-crud.spec.ts › every error has the envelope` | `kn-acceptance` `api/` `@contract` |
| R31, R32 | `core_api::error::tests::envelope_per_code` (`insta` of every row of §1's table) | kn-core unit |
| R33 | `record-crud.spec.ts › malformed JSON is 400`, `› a non-JSON content type is 415` | `kn-acceptance` `api/` `@contract` |
| R33 | (finding 29) `records.spec.ts › a write without Content-Type is 415` | `acceptance/api/` |
| R34 | `core_api::error::tests::internal_error_hides_cause` | kn-core unit |
| R35 | (finding 8) `record-crud.spec.ts › answers are a JSON media type` (200, 201 and error answers) | `kn-acceptance` `api/` `@contract` |
| R35 | `records.spec.ts › the answer's media type follows Accept` | `acceptance/api/` |
| R36 | `records.spec.ts › another tenant's record is 404` (needs tenant B); spec 03's `system-collections.spec.ts › another tenant's system record is 404` | `acceptance/api/` |
| R36 | `core_query::it::every_statement_has_the_tenant_predicate` (`predicate_only_tx`, spec 02 R9) | kn-core integration |
| R37 | spec 03's `config-broadcast.sh › a system record changed on pod A is fresh on pod B`, `› read-after-write on the writing pod` | `acceptance/platform/` (two replicas) |
| R38 | (finding 28) none in Phase 1: there is no cache, so the rule holds by construction | — |
| Request contract, step 2 | (findings 15 and 30) `records.spec.ts › a bad credential is 401`, `› an unknown slug is TENANT_NOT_FOUND` | `acceptance/api/` |
| Request contract, step 2 | (findings 15 and 30) `core_api::identity::tests::expired_assertion_is_401_on_record_routes` (an expired assertion cannot be sent through the edge, which strips it, so this is kn-core's test), `::slug_is_stripped_before_routing`, `::meta_path_has_no_slug`; spec 06's `core_api::identity::tests::tid_other_than_the_url_tenant_is_401` | kn-core integration |
| Request contract, step 4 | (finding 15) `core_api::identity::tests::inactive_user_is_401_on_record_routes`; (finding 20) `core_api::it::request_deadline_is_503_query_timeout` (a slow hook past `api.request-timeout-seconds`; nothing committed) | kn-core integration |
| Request contract, steps 6–8 | (findings 25 and 30) `core_api::records::tests::read_only_before_access`, `::access_before_content_type`, `::read_only_before_content_type` | kn-core unit |
| Request contract, step 10 | (finding 21) `core_query::it::if_match_before_validation` (`404`, then `409`, then `400`) | kn-core integration |
| Routing contract | (finding 23) `core_api::routes::tests::static_prefixes_serve_record_subroutes` | kn-core unit |
| Routing contract | (finding 22) `core_api::routes::tests::reserved_names_are_the_union` (static segments, kn-protocol's prefixes, registry prefixes); `core_query::it::migrate_reports_a_colliding_collection`, `::serve_is_not_ready_with_a_colliding_collection` | kn-core unit; kn-core integration |
| C1 | `record-crud.spec.ts › an unknown collection is 404 on every record route` (status and code); `records.spec.ts › an unknown collection is kn-core's 404` (detail, title, meta) | `kn-acceptance` `api/` `@contract`; `acceptance/api/` |
| C2 | `records.spec.ts › a sub-resource path is 404 in Phase 1` | `acceptance/api/` |
| C3 | `records.spec.ts › an unserved path is 404 and a wrong method 405`; (finding 24) `› GET on a write-only static path is 405` | `acceptance/api/` |
| C4 | `records.spec.ts › the request id is in the header and the error` | `acceptance/api/` |
| C4 | `core_api::request_id::tests::accepts_valid_header_else_uuid_v7`; `core_outbox::tests::correlation_id_is_request_id` (spec 05) | kn-core unit |
| C5 | `core_query::it::if_match_is_atomic` (two transactions with the same `ETag`: one commits, the other answers `409`) | kn-core integration |
| C6 | `core_query::it::updated_at_strictly_increases` (frozen clock) | kn-core integration |
| C7 | `records.spec.ts › write answers carry the new ETag`; (finding 30) `› _revert answers the new ETag` | `acceptance/api/` |
| C8 | (finding 28) `records.spec.ts › _revert answers the new ETag` (a system record's `GET` carries its `ETag`) | `acceptance/api/` |
| C9 | `list-query.spec.ts › ties keep a stable order across pages` | `acceptance/api/` |
| C10 | `list-query.spec.ts › text operators match % and _ literally` | `acceptance/api/` |
| C11 | `core_query::sql::tests::case_folding_in_database` | kn-core unit |
| C12 | `list-query.spec.ts › a filter value of the wrong type is 400 without database detail` | `acceptance/api/` |
| C13 | (finding 6) `list-query.spec.ts › isnull takes true, false, 1 and 0 only` | `acceptance/api/` |
| C14 | `list-query.spec.ts › parameter errors name the parameter` | `acceptance/api/` |
| C15 | `core_query::grammar::tests::server_only_is_unknown` (no Phase 1 user field is server-only); (finding 7) `::server_only_in_sparse_fieldset_is_400` | kn-core unit |
| C16 | `list-query.spec.ts › get by id applies sparse fieldsets like the list`, `› a bracket for another type is ignored` | `acceptance/api/` |
| C17 | `list-query.spec.ts › links keep repeated parameters` | `acceptance/api/` |
| C18 | `core_query::pagination::tests::clamps_from_settings` (default above `max-http` is clamped; `max-internal` for internal callers) | kn-core unit |
| C19 | `core_query::sql::tests::selects_only_served_columns`; (finding 12) `::writes_return_served_columns_only` | kn-core unit |
| C19 | (finding 12) `core_query::it::server_only_never_in_event_or_history` (a test system collection with a server-only field: create, update, delete and a cascade) | kn-core integration |
| C19a | (finding 18) `core_query::sql::tests::request_text_never_in_sql_string` (property test: no rendered SQL string contains a request-supplied byte sequence); the clippy `disallowed-methods` entry for `Expr::cust*` | kn-core unit; CI lint |
| C20 | (finding 28) none in Phase 1: there is no cache | — |
| C21 | `records.spec.ts › a new collection and field are served at once` (shows the rule only with two or more replicas) | `acceptance/api/` |
| C21 | `core_query::it::stale_definition_retries_once` (write and read), `::registry_miss_reads_database`; (finding 14) `::stale_definition_second_mismatch_is_503`, `::dropped_table_is_404`, `::retry_reruns_access_with_the_same_request_id`, `::retry_metrics_count_attempts_and_retries` | kn-core integration |
| C22 | `cascade-events.spec.ts › a parent delete publishes one event per cascaded child`, `› a cleared lookup publishes record.updated`; (finding 10) `› a lookup to a cascaded child is cleared with an event` | `acceptance/platform/` (NATS) |
| C22 | `core_query::it::cascade_collects_recursively_once`, `::lookup_clear_stamps_audit`; (finding 10) `::cascade_limit_is_409` (nothing deleted, `meta.counts`), `::cascade_locks_in_order`, `::cascade_clears_lookups_to_children`, `::cascade_member_referrer_gets_only_deleted`, `::cascade_config_child_emits_config_changed`; (finding 11) `::cascade_deleted_payload_follows_spec_05_r7` | kn-core integration |
| C22 | (finding 10) `core_query::catalog::it::every_cascading_fk_has_a_field_row` (every tenant table: `ON DELETE CASCADE` or `SET NULL` only where a `MASTER_DETAIL` or `LOOKUP` field row declares it) | kn-core integration |
| C23 | `core_query::it::db_error_mapping` (statement timeout, pool timeout, deadlock, `23503` on insert and on delete, `23505`; (finding 30) `40001` and `42501`); (finding 16) `::constraint_names_are_computed_not_parsed` (a name past 63 bytes), `::unmapped_constraint_is_500`; (finding 2) `::grammar_defect_sqlstates_are_500` | kn-core integration |
| C23 | (finding 16) `core_api::error::tests::retry_after_from_setting` | kn-core unit |
| C24 | `router-golden.spec.ts › create_valid`, `› create_null_relationship`, `› patch_relationships` (no echo; pending Q2) | `acceptance/api/` |
| C25 | `router-golden.spec.ts` (every user-collection golden, without those attributes) | `acceptance/api/` |
| C26 | `core_api::error::tests::every_code_has_wording` | kn-core unit |
| C27 | spec 04's `settings` drafts (403 before validation); `core_api::records::tests::access_before_parse` | `acceptance/api/`; kn-core unit |
| C28 | `core_query::pipeline::tests::trusted_skips_read_only_and_system_maintained`; (finding 13) `::trusted_on_platform_tx_creates_only`; (finding 25) `::trusted_stamps_null_with_system_source` | kn-core unit |
| C28 | (finding 13) trybuild `kn_db::ui::create_scope_cannot_update_or_delete` (X10) | kn-sdk-rust compile-fail |
| C29 | `list-query.spec.ts › a filter value of the wrong type is 400 without database detail` | `acceptance/api/` |
| C30 | (finding 17) `core_query::it::page_and_count_in_one_snapshot` (a concurrent insert between the two statements does not change the count); `kn_db::it::read_snapshot_is_repeatable_and_read_only` (X10) | kn-core integration; kn-sdk-rust integration |
| C31 | `records.spec.ts › the answer's media type follows Accept` | `acceptance/api/` |
| C32 | `core_api::jsonapi::tests::time_format_rfc3339_utc` | kn-core unit |
| C33 | (finding 3) `list-query.spec.ts › include is 400 in Phase 1` | `acceptance/api/` |
| C33, Q1 | (finding 3) `include.spec.ts › list include by field name`, `› list include has-many`, `› get include by field name`, `› get include has-many` (on Kelta Next from `KN_PHASE` 2) | `kn-acceptance` `api/` `@contract` |
| C34, Q9 | (finding 9) `records.spec.ts › a member cannot write setup collections` (`403` on `POST /api/collections`, `POST /api/fields` and `POST /api/collections/_define`; needs `MEMBER_TOKEN`), `› an anonymous caller is 401 on a user collection` | `acceptance/api/` |
| C34, Q9 | (finding 9) `core_api::access::tests::anonymous_is_401_unless_a_hook_admits`, `::permission_hook_reads_the_definition`, `::any_listed_permission_admits`, `::trusted_actors_skip_the_access_stage`, `::detail_is_todays_gateway_text`; `core_metadata::package::tests::unknown_permission_name_is_refused`; `core_model::kernel::tests::seeds_match_q9` | kn-core unit |
| Q8 | (finding 25) `core_query::pipeline::tests::body_permission_stage_runs_after_if_match_and_before_stage_2`; spec 05's trybuild `kn_outbox::ui::receipt_needs_commit` | kn-core unit; kn-sdk-rust compile-fail |
| Q16 | kn-core `tests/router_golden.rs` (`insta`); `acceptance/api/router-golden.spec.ts` (40 goldens) | kn-core integration; `acceptance/api/` |
| X10 | (finding 27) `kn_db` tests of each `DbError` variant (one per SQLSTATE) | kn-sdk-rust integration |

## 7. Contracts touched

kn-protocol:

- `openapi/core/records.yaml` (new): the record routes on `{collection}` with the list grammar
  as parameters (`page[number]`, `page[size]`, `sort`, `filter[{field}][{op}]`, `fields`,
  `fields[{type}]`), the `ETag` and `X-Request-Id` response headers, `If-Match`, and the
  components `resource`, `single-document`, `list-document` (with `meta`, `metadata`, `links`)
  and `write-document`. External contract: a change needs Craig. `openapi/core/system-collections.yaml`
  (slice 03's generated file) reuses these components for each system collection.
- `schemas/jsonapi/error-document.schema.json` (new): the envelope of §1, with `source.pointer`,
  `source.parameter` and `meta.requestId` (required) and `meta.path`; every core OpenAPI file
  references it.
- `errors.yaml` (error catalog): new codes `QUERY_TIMEOUT` (503) and `DATABASE_BUSY` (503,
  `Retry-After`); (review 2026-11-01, finding 10) `CASCADE_TOO_LARGE` (409, `meta.counts`);
  `INVALID_QUERY` loses `meta.sqlState` and gains `source.parameter`; (finding 15)
  `UNAUTHORIZED` (401) and `TENANT_NOT_FOUND` (404) on core routes; `STORAGE_ERROR` and
  `JSONAPI_PARSE_ERROR` are not served by Kelta Next; `meta.requestId` is the request id.
- (review 2026-11-01, finding 9) `schemas/metadata/package.v1.schema.json`: a collection
  definition gains two optional attributes, `readPermission` and `writePermission`, each an
  array of system-permission names (`^[A-Z][A-Z0-9_]*$`, unique items, at least one). An
  additive change of the package format; spec 03's format-coverage test round-trips them.
- (review 2026-11-01, finding 22) `public-api/api-prefixes.yaml` (new): the `/api/` first
  segments that belong to the external contract or to a service other than kn-core
  (`modules`, `webhooks`, the files and identity prefixes, …), each with its owner. kn-core
  reserves them as collection names, and kn-edge routes them (slice 10). Adding one is a
  contract change: it needs Craig, and `migrate` reports any tenant collection it collides with.
- No new event schema: cascade events use spec 05's `record-changed` payload.

kn-core core package: setting definitions, in spec 04's table form, in
`metadata/system/platform/setting-definitions.json`. (review 2026-11-01) The review dropped
`cache.system-collections.max-entries` (finding 28: no cache) and added three. The two `api.`
keys take core's `api` namespace (spec 04); the review's `http.` prefix is not a namespace core
owns.

| Key | Schema | Default | Scopes | Exposure | Read by | Origin |
|---|---|---|---|---|---|---|
| `query.filter.in-max-values` | integer 1–10000 | 200 | P | platform | this slice (`in` cap, R15) | `RC/query/FilterCondition.java:101` |
| `query.cascade.max-records` | integer 1–100000 | 10000 | P T N | platform | this slice's cascade (Q12, finding 10) | new: today a cascade is unbounded |
| `api.request-timeout-seconds` | integer 1–29 | 25 | P | platform | every record request (Request contract step 4, finding 20) | new. Below the 30 s shutdown deadline (spec 01), so a draining pod finishes or times out its requests before it exits; the review's seed of 30 is not below it |
| `api.retry-after-seconds` | integer 1–60 | 1 | P | platform | `503` answers (C23, finding 16) | new: today's `Retry-After: 1` is a constant |

kn-acceptance (Q1): `api/tests/records/record-crud.spec.ts`, `list-query.spec.ts` and (review
2026-11-01, finding 3) `include.spec.ts` with the `@contract` tag; the tag removed from the 35
router-golden replays; `acceptance/api/` gains this slice's Kelta Next files. It waits for PR #3 to
merge (finding 26).

kn-dev (review 2026-11-01, finding 4): `compose/postgres/10-kelta-next.sh` creates the database
with collation `C` and ctype `C` (X10), in this PR.

## 8. Docs to update

- kn-core `CLAUDE.md`: the `core-api` and `core-query` crates, the Request contract, how to add
  a static route (and that collections need none), how to bind an access hook and how to give a
  collection its `readPermission` and `writePermission`, and the golden suites
  (`cargo insta review`).
- (review 2026-11-01, finding 9) **Security review.** The access stage, the permission hook and
  every access hook are kn-core authz paths (agent guide rule 10). kn-core's `CODEOWNERS` lists
  their modules. Every slice 08 PR that touches them needs Craig's review and never
  auto-merges; check the PR about ten minutes after creating it, since auto-merge has appeared
  on security PRs unasked before.
- kn-core `docs/query.md` (new): the list grammar, operators and their SQL, the operator and
  type matrix (R14a), clamps and their settings, the collation (X10), and the cascade order and
  its limit.
- kn-core `docs/errors.md` (new): the envelope and the code table, with how to add a code.
- `inventory/features.yaml`: the four rows list this spec's tests (§6); `core.query.record-crud`
  drops `router-golden:child_*` and the `include` goldens (Phase 2 rows own them);
  `core.query.error-envelope` notes the new codes and `source.parameter`. The rows turn green
  when this slice is built. (review 2026-11-01) In this PR: `core.query.system-collection-cache`
  is `later` (finding 28), and `core.query.includes` plans `api/include.spec.ts` (finding 3).
- `specs/p1/README.md`: row 08 links this spec (this PR).
- kn-acceptance `api/README.md` → The @contract tests: the new table after Q1.
- (review 2026-11-01) Spec 02 §9 gains X10's rows when this slice is built.
- This status line.

## 9. As built (build 2026-11-01)

What was built:

- kelta-io/kn-sdk-rust #13 (`v0.10.0`): X10's four `kn-db` amendments (the `DbError` variants,
  `begin_tenant_read`, the collation check in `migrate` and `serve`, `PlatformTx::create_scope`
  with its trybuild proof) and `kn-service`'s request id (`RequestId`, `X-Request-Id` on every
  answer) and router fallbacks (`Routes::method_not_allowed_fallback`).
- kelta-io/kn-protocol #12: `openapi/core/records.yaml` (the record and history routes),
  `schemas/jsonapi/error-document.schema.json`, `public-api/api-prefixes.yaml`, the record API's
  codes in `errors.yaml`. #14: the package schema with `readPermission` and `writePermission` and
  the four new settings.
- kn-dev #55: CI's `postgres: true` cluster and `scripts/test-db.sh` run initdb with collation and
  ctype `C`. The compose init script has created `kelta_next` with `C`/`C` since kn-dev #40.
- kelta-io/kn-core #17 (`v0.13.0`, tagged on #18): crates `core-query` (the grammar, the
  sea-query SQL, the engine, the cascade, the constraint mapping) and `core-api` (the routes, the
  request order, the documents, the error envelope); the settings `query.filter.in-max-values`,
  `query.cascade.max-records`, `api.request-timeout-seconds`, `api.retry-after-seconds`;
  `readPermission` and `writePermission` on `CollectionSpec` with Q9's seeds; the pipeline's
  `update_if` and `delete_if`; `migrate`'s `check-reserved-collection-names` step; the router
  goldens; `docs/query.md` and `docs/errors.md`.
- kelta-io/kn-core #19: spec 03's `_history`, `_history/{version}`, `_diff` and `_revert` on the
  record routes; the relationship pointer of spec 07 C22.
- kelta-io/kn-core #21 (security path, reviewed by Craig; released in `v0.14.1`): `core_authz::RecordGate` (the
  gate `serve` mounts the record routes with), the `collection-permission` stage, the `users`
  permissions as data, `_define` on the `collections` collection's `writePermission`, the
  `/api/tenants` view, `meta.requestId` on core-authz's errors.

Where the build differs from the text above:

1. **Reads and writes.** Reads are sea-query `SELECT`s of the served columns
   (`core_query::sql`); writes reuse spec 03's pipeline. `update_if` and `delete_if` compare
   `If-Match` after the row lock, so two writes with the same tag cannot both commit (C5).
2. **The C21 retry is the handler's.** `core_api::records::serve` retries the whole attempt once
   in a new transaction. A `400` on a user collection is checked against the stored definition
   before it is answered, so a field added a moment ago on another pod is not refused.
3. **Constraint names are computed**, never parsed: each field's constraint name comes from the
   definition (`kn_db::ddl::names` for user tables, Postgres' default names for system tables).
   An unmapped constraint is a `500` defect.
4. **The cascade (C22) collects user-table referrers only.** System tables that reference a user
   record keep their own delete guards; a foreign key that still refuses is `409
   REFERENCED_RECORD`.
5. **No extra static sub-routes.** matchit falls back from a static branch to the parameter
   routes, so `/api/collections/{id}`, `/api/collections/{id}/_history` and
   `/api/collections/{id}/_history/{n}` reach the record handlers with only
   `/api/collections/_define` and `/api/collections/{name}/schema` registered
   (`core_api::routes::tests::static_prefixes_serve_record_subroutes`).
6. **Every `503` carries `Retry-After`**, `QUERY_TIMEOUT` included (§2 says every `503`; C23's row
   named only `DATABASE_BUSY`).
7. **The permission rule runs twice.** The gate's access stage checks it before anything in the
   request is parsed (step 7). The same rule is the stage 1a hook `collection-permission`, bound
   to every collection with `HooksBuilder::access_every`, so every write path checks
   `writePermission`: `_define`, nested writes, the settings API, later imports and atomic
   operations. The hook reads the writer's permissions in the write's transaction; trusted actors
   skip it.
8. **`users` permissions are data.** Spec 06's `users-permission` stage and `users::may_read` are
   gone; `users`' `readPermission` and `writePermission` carry the same names. The `403` detail
   is the gateway text for every collection: `Insufficient permissions for <create|edit|delete>
   on users` replaces `Insufficient permissions to modify users`.
9. **The `/api/tenants` view is two static routes in core-authz**, not an admitted anonymous
   read through an access hook: `GET /{slug}/api/tenants` and `/{slug}/api/tenants/{id}` answer
   the URL's tenant (`name`, `slug`) to any caller the edge vouches for, signed in or not (a
   `tid`-only assertion is enough; no assertion is `401`); another id is `404`; query parameters
   are ignored. No record collection admits anonymous callers in Phase 1, so the gate
   answers an anonymous caller `401` on every record route.
10. **`Gate::actor` returns `Option<Actor>`**: an anonymous read needs no actor; a write without
    one is `401`.
11. **Two error types.** `core_api::ApiError` and `core_authz::ApiError` stay separate.
    core-authz's routes get `meta.requestId` and `meta.path` (C4, R31; slice 07's leftover) from
    one middleware on each `/{slug}/api` route (`core_authz::error::enveloped`).
12. **The settings API answers a pipeline refusal `403`** (`SettingsFailure::Forbidden`), not
    `503`: the `collection-permission` stage now runs under it.
13. **History answers** (spec 03 left them open): a missing version, or a version segment that is
    not a number from 1, is `404` `Version '<n>' of record '<id>' not found in collection
    '<name>'`; a missing or malformed `_diff` parameter is `400 INVALID_QUERY` with
    `source.parameter`; a bad revert body is `400 INVALID_PAYLOAD` `Request body must be a
    metadata-reverts document with a version number from 1` at `/data/attributes/version`. A
    record of a collection without history (every data collection) is `404` on `_history`.
14. **`collections.path` and `currentVersion` are kernel `systemMaintained`**: they were
    platform-set only by the collection hook, so a revert sent them back and was refused. API
    callers see the same code (`systemMaintained`) and message; `docs/system-collections.md`
    shows the flag.
15. **Relationship pointers (spec 07 C22).** An error about an attribute the body sent under
    `data.relationships` points at `/data/relationships/<f>`; the same attribute sent as an
    attribute or flat points at `/data/attributes/<f>`. The rule is generic: the pointer names
    the member the client wrote.
16. **Test locations.** The test gate is crate-private, so the integration tests the test map
    names `core_query::it::…` and `core_api::records::tests::…` live in kn-core
    `records_it` (`crates/kn-core/src/records_it.rs`), and the goldens in
    `src/records_it/golden.rs` (40 goldens, `insta`), not `tests/router_golden.rs`. The goldens
    seed real UUIDs, use an `owner` `LOOKUP` to `users` for the user-id cases, and reach
    validation through a type error. C6 is a unit test
    (`core_metadata::pipeline::tests::updated_at_strictly_increases`).
17. **Test fixtures write as real users.** The `collection-permission` stage reads the writer's
    profile, so kn-core's `settings::it` and `collections::it` fixtures write as an `ACTIVE`
    System Administrator of the tenant they write in.
18. (fix 2026-11-01) **A user collection without fields of its own** answered `500` "a
    collection needs at least one field" on every record route (kn-core `v0.14.1` to `v0.19.0`;
    found by the slice 10/11 acceptance run in most `kn/api` P1.07 cases). The engine resolves a
    user collection with `SystemCollectionRegistry::resolve_user`, which ran the package rule
    that a collection lists a field; a user collection's spec leaves its audit fields out.
    kelta-io/kn-core#30 (`v0.19.1`): the rule is a package-file check only (spec 03), and such a
    collection serves list, get, create, update and delete
    (`records_it::collection_without_fields_serves_crud`, with the negative paths).
19. (fix 2026-11-01) **Body limit and `413 PAYLOAD_TOO_LARGE`** (spec 10 X13; this spec stated
    no core limit, so axum's 2 MiB default applied with a plain-text `413`). Core bounds every
    body at `edge.request.max-body-bytes` (the tenant's effective value on a `/{slug}/api`
    path) and answers over it with the envelope: `413` `PAYLOAD_TOO_LARGE` `The request body is
    larger than <n> bytes`, `meta.requestId` and `meta.path`. A body is read before the request
    contract's steps, so the limit answers first, as the edge's step 9 does. Spec 10 §9 → Fixes
    after the build has the design (kelta-io/kn-sdk-rust#19, kelta-io/kn-core#31).
20. (fix 2026-11-01) **List links without the slug** (R8). Core built a list's `links` from the
    path it was routed on, `/{slug}/api/…`, while `meta.path` and these links are relative to
    the tenant's API base, `/api/…` (Request contract step 2). kelta-io/kn-core#34: the list
    handler builds them from the request context's path; six list goldens moved.
21. (fix 2026-11-01) **Audit references in `relationships`** (R7). `createdBy` and `updatedBy`
    are LOOKUPs to `users` (spec 07 C16), so each also has a `relationships` entry, `{"data":
    {"type": "users", "id": …}}` or `{"data": null}`. Core was right; the kn/api router goldens
    left them out (kelta-io/kn-acceptance#32).
22. (fix 2026-11-01) **One pooled connection per record request** (step 4). The record gate read
    the caller's platform-admin grant in its own `PlatformTx` after step 4 had opened the
    request's transaction, so a signed-in request held two connections at once. As many
    concurrent requests as the pool has connections each waited for a second one until the
    acquire timeout, and all answered `503 DATABASE_BUSY` (kn/platform `lost-event`: 20
    concurrent writes on a pool of 10). kelta-io/kn-core#35 (security path `core-authz`): the
    gate reads the grant in step 2, before the transaction opens, and a C21 retry reuses it
    (`authz_it::a_record_request_holds_one_connection`: four concurrent requests on a pool of
    one). Spec 06's `grant-holders` stage still reads grants inside the write's transaction, for
    an update of a grant holder's principal fields only.

Not built, and why:

- **`serve` readiness on a reserved-name collision** (finding 22): only `migrate`'s step is
  built. `serve` never starts on a schema `migrate` refused, so a collision stops the release at
  `migrate`.
- **Tests without a subject in Phase 1:** `server_only_never_in_event_or_history` and
  `writes_return_served_columns_only` (no Phase 1 collection has a server-only field; reads and
  writes select only served columns by construction), `restricting_reference_answers_referenced_record`
  (the cascade clears every user-table referrer; no Phase 1 system table restricts a user
  record), `cascade_config_child_emits_config_changed` (user collections are data).
- **Tests left for the next record slice:** `every_statement_has_the_tenant_predicate`,
  `every_write_path_emits_once`, `cascade_locks_in_order`,
  `retry_metrics_count_attempts_and_retries`, `every_cascading_fk_has_a_field_row`,
  `db_error_mapping` as an integration test (a unit test covers the mapping:
  `core_query::constraint::tests::kinds`), `page_and_count_in_one_snapshot` (kn-sdk-rust's
  `read_snapshot_is_repeatable_and_read_only` covers the snapshot).
- **The Kelta Next suites** (`acceptance/api/records.spec.ts`, `list-query.spec.ts`,
  `router-golden.spec.ts`, #15) run once slices 09a and 10 give the stack an edge and an
  identity provider. The `@contract` cases passed on today's Kelta in kn-acceptance #15.
- **The CNPG database resource with `C`/`C`** (X10.3): no Kelta Next database is deployed yet.
- **`kn` on kn-core `v0.14.1`:** kn-identity `v0.1.1` links kn-core `v0.11.0` and kn-sdk-rust
  `v0.8.1`, and `kn` must link one of each. `kn` moves when kn-identity's next release pins kn-core
  `v0.14.1` (kn-core #16: kn-sdk-rust `v0.11.3`).
- **Atomic operations** (`core.query.atomic-operations`) are a later row.

## 10. Amendments from later specs

This spec is built, and §3 stays as the phase parity reports quote it. Later specs change these
rules here:

| From | Amendment | Built by |
|---|---|---|
| ops/db-query-load B3 | C9: the added `id` takes the direction of the last explicit sort key, not always ascending. `sort=-createdAt` is `created_at DESC, id DESC` and reads `co_<t>` backwards. Without `sort`, R11 is unchanged. | kn-dev#1012 |
| ops/db-query-load C1–C4 | Paging: a list also takes the opt-in cursor page `page[after]` (above, the list grammar row). | kn-dev#1012 |
