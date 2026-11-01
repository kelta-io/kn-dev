# P1.08 — JSON:API record CRUD, list query, optimistic locking, error envelope, system-collection cache

> **Status:** ⚪ Draft
> **Repos:** kn-core; kn-protocol (record API and error envelope); kn-acceptance (the `@contract` record tests, Q1) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`,
`JA/` = `kelta-platform/runtime/runtime-jsonapi/src/main/java/io/kelta/jsonapi/`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`,
`GOLDEN/` = `kelta-platform/runtime/runtime-core/src/test/resources/router-golden/`,
`GT/` = `kelta-platform/runtime/runtime-core/src/test/java/io/kelta/runtime/router/` (the golden
test and its siblings), `ERR/` = `kelta-marketing/src/content/docs/api/errors.md`,
`DOC/` = `docs/authoring/jsonapi.md`. `KA/` = the kn-acceptance repo at its `main` (not part of
the reference). "Spec 02" … "spec 07" are [`02-kn-db.md`](02-kn-db.md),
[`03-kernel-metadata.md`](03-kernel-metadata.md), [`04-settings.md`](04-settings.md),
[`05-outbox-events.md`](05-outbox-events.md), [`06-tenants-users-me.md`](06-tenants-users-me.md)
and [`07-collections-fields.md`](07-collections-fields.md); their terms (`TenantTx`,
`PlatformTx`, `tenant_predicate`, `user_table`, the write pipeline and its stages,
`ConfigChanged`, `ConfigRegistry`, `local_echo`, the outbox, user collection, user table,
definition version, trusted write, principal) are used here as defined there.

## 1. Scope

Inventory rows: `core.query.record-crud`, `core.query.list-query`,
`core.query.optimistic-locking`, `core.query.error-envelope`,
`core.query.system-collection-cache`.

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
  `RecordWrites::trusted` for a platform writer (spec 06 Q2; Q8 here).
- **Access hooks**: a per-collection check, bound in `main()`, that runs before the body is
  parsed (Q9).
- **The system-collection cache**: an in-process cache of `config`-kind system-collection reads,
  evicted only by `ConfigChanged` deliveries (Q13).
- **Two golden suites**: kn's own router goldens (`insta`, in kn-core) and a black-box replay
  of today's CRUD goldens on Kelta Next (kn-acceptance `kn/api/`, Q16).

And in kn-protocol the record API and the error envelope (§7); in kn-acceptance the re-cut
`@contract` record tests (Q1).

### Terms

| Term | Meaning |
|---|---|
| record route | `GET`/`POST /api/{collection}` and `GET`/`PUT`/`PATCH`/`DELETE /api/{collection}/{id}`. |
| served collection | A collection the tenant has: a system collection of the core package or of an installed package (spec 03), or an active user collection of the tenant (spec 07). |
| resource | One record rendered as a JSON:API resource object: `type`, `id`, `attributes`, `relationships`. |
| served field | An active, not server-only field of the collection (spec 03 R5, spec 07 R22). The four audit fields are served fields. |
| reference field | A field whose storage type is `reference` (`LOOKUP`, `MASTER_DETAIL`, and the system collections' reference fields). |
| list grammar | `page[number]`, `page[size]`, `sort`, `filter[…]`, `fields`, `fields[…]` (R8–R18). `include` is Phase 2. |
| request id | The id of one HTTP request: `meta.requestId` in every error, `X-Request-Id` on every response, `correlationId` of the events it causes (C4). |
| ETag | `"` + base64url, without padding, of the record's `updatedAt` as served + `"` (R29). |
| access hook | A check bound to one collection in `main()`: given the principal (or none) and the operation, it allows, refuses with `403 FORBIDDEN`, or narrows (a fixed predicate and field set). |
| API write / trusted write | A write by an HTTP caller through `RecordWrites::api`, which runs every stage; a write by a platform writer through `RecordWrites::trusted`, which skips the read-only and system-maintained stages (spec 06 Terms, Q2). |
| definition version | `collection.current_version` (spec 07 Storage contract, item 10). |

### Request contract (order of checks)

Every record request runs these steps in this order. The first that fails answers.

1. **Request id.** Middleware takes `X-Request-Id` from the edge when it is 1–64 characters of
   `[A-Za-z0-9._-]`, else makes a UUIDv7. It is set before routing, so even a `404` for an
   unknown path carries it (C4).
2. **Route.** The path shape picks the handler (Routing contract). An unmatched path answers
   `404 NOT_FOUND` `No handler for <METHOD> <path>`; a matched path with another method answers
   `405 METHOD_NOT_ALLOWED` (R3, C3).
3. **Transaction and caller.** Begin the request's `TenantTx` for the tenant the edge resolved;
   read the principal in it (spec 06 Q4). An anonymous request has no principal.
4. **Collection.** Resolve `{collection}` to a served collection (Routing contract). Unknown or
   inactive answers `404 NOT_FOUND` `Collection '<name>' not found` (R2, C1).
5. **Access.** Run the collection's access hooks (Q9). Refused answers `403 FORBIDDEN`.
6. **Read-only.** A write to a `readOnly` collection answers `403 READ_ONLY_COLLECTION`
   (spec 03 R4). Nothing about the body is looked at first (spec 06 X5).
7. **Content type.** A `POST`, `PUT` or `PATCH` must send `application/json` or any
   `application/*+json` (parameters ignored), else `415 UNSUPPORTED_MEDIA_TYPE` (R33).
8. **Parse.** A write body that is not JSON answers `400 INVALID_PAYLOAD` (R33); a list query
   outside the grammar answers `400 INVALID_QUERY` (R12–R18).
9. **Engine.** Read: one statement for the page (and one count), or the row. Write: spec 03
   stages 2–9, with the stored row locked `FOR UPDATE` for an update or delete (If-Match, R30,
   C5), then store, the definition version check (C21), history, events, commit, local echo.
10. **Response.** Rendered from the stored row (`RETURNING`), never from the request.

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
  record handler, and a collection can never shadow a static route: spec 07 C14 reserves the
  first segment of every static `/api/<segment>` route as a collection name, read from this
  router's table.
- A test asserts that every path under a static prefix that the record routes should serve
  (for example `/api/collections/{id}/_history`) resolves to the record handler. Where the
  router cannot do that by itself, the static prefix registers those record sub-routes too,
  generated from the same function, never typed by hand.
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
- **Titles.** The HTTP reason phrase (`Bad Request`, `Forbidden`, `Not Found`, `Method Not
  Allowed`, `Conflict`, `Unsupported Media Type`, `Internal Server Error`, `Service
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
| 400 | `INVALID_PAYLOAD` | `Bad Request` | `Request body is missing or could not be parsed as JSON` | R33 |
| 400 | `INVALID_QUERY` | `Bad Request` | per case, R12–R18 | R12–R18, C12 |
| 403 | `FORBIDDEN` | `Forbidden` | the access hook's | Q9 |
| 403 | `READ_ONLY_COLLECTION` | `Forbidden` | `Collection '<name>' is read-only` | spec 03 R4 |
| 404 | `NOT_FOUND` | `Not Found` | `Collection '<name>' not found`; `Record '<id>' not found in collection '<name>'`; `No handler for <METHOD> <path>` | R2, R3, R5 |
| 405 | `METHOD_NOT_ALLOWED` | `Method Not Allowed` | `Method <METHOD> is not supported for this endpoint` | R3 |
| 409 | `STALE_WRITE` | `Conflict` | `This record was modified since you opened it. Reload the latest version and try again.` | R30 |
| 409 | `UNIQUE_VIOLATION` | `Conflict` | `Unique constraint violation: field '<f>' in collection '<c>' already has value '<v>'` | R26 |
| 409 | `REFERENCED_RECORD` | `Conflict` | `Record '<id>' in collection '<c>' is still referenced by other records and cannot be deleted` | R27 |
| 415 | `UNSUPPORTED_MEDIA_TYPE` | `Unsupported Media Type` | `Content-Type '<as sent>' is not supported` | R33 |
| 500 | `INTERNAL_ERROR` | `Internal Server Error` | `An unexpected error occurred` | R34 |
| 503 | `QUERY_TIMEOUT` (new) | `Service Unavailable` | `The request took longer than the allowed time` | C23, Q4 |
| 503 | `DATABASE_BUSY` (new) | `Service Unavailable` | `The database is busy; retry shortly` (with `Retry-After: 1`) | C23, Q4 |

### What other slices get from this one

- **Slice 03:** generic CRUD of every system collection, the write pipeline's two entries, and
  the mount of `_history`, `_diff`, `_revert`.
- **Slice 04:** the error envelope (spec 04 "envelope as slice 08 defines it") and the access
  hook that spec 04 binds to `setting-values` (`VIEW_SETUP` on any write, before the body is
  parsed); the page-size settings' consumer (`query.page-size.*`).
- **Slice 06:** `RecordWrites::trusted` for a `TenantTx` and for a `PlatformTx` with an explicit
  tenant (spec 06 Q2); the read-only stage before parsing (spec 06 X5); access hooks for
  `users` (`MANAGE_USERS` or `MODIFY_ALL_DATA` on writes, the read permissions of spec 06 C19)
  and `tenants` (self-scope, and the anonymous `name`/`slug` view of spec 06 R8 as a narrowing);
  a delete refusal for `users` (a spec 03 / 07 delete hook); the list clamp function that
  `/api/admin/tenants` reuses.
- **Slice 07:** record CRUD on user collections, through which its black-box drafts run (spec
  07 Q14); the stale-definition check of spec 07 Q10, extended to reads (C21); the decision of
  spec 07 Q12 (C22).
- **Slice 10 (edge):**
  - Every `/api/*` path that is not a module route (`/api/modules/{id}/…`) or another prefix
    the registry names goes to kn-core. The edge never needs to know collection names, and an
    unknown collection is kn-core's `404` (C1).
  - The edge sets `X-Request-Id` (and keeps it as the trace's request id); kn-core echoes it on
    every response and in `meta.requestId` (C4). The edge must overwrite a client-sent value.
  - The edge resolves the tenant from the slug and passes tenant and user to kn-core the way
    slice 10 defines; kn-core reads the principal itself (spec 06 Q4). Caller-sent `X-User-Id`
    is never trusted (R23).
  - The edge's route check (`API_ACCESS`, spec 06 R26) runs before kn-core; kn-core's access
    hooks run again in core, so a route that skips the edge (all-in-one, internal calls) is
    still checked.
  - `meta.path` is the path without the tenant prefix, as today; `links` are relative to the
    tenant's API base (`/api/…`), as today (R8).
- **Slice 11 (shell):** the list `meta` (`totalCount`, `totalPages`, `pageSizeClamped`) and
  `links`; the `ETag` on every single-record response, writes included (C7), to send as
  `If-Match`; `409 STALE_WRITE` for the conflict dialog; `403 READ_ONLY_COLLECTION`; error
  `source.pointer` for form fields; the effective page-size settings from `/api/me/settings`
  (`query.page-size.default` and `max-http` are `client` exposure, spec 04); the long-form
  filter aliases the reference UI's filter builder writes (R13).
- **Phase 2:** `include` (`core.query.includes`), sub-resources (`core.query.sub-resources`),
  aggregate, object and field permissions as one generic access hook bound to every collection
  (`core.authz.profiles`), and the four `include` `@contract` tests (Q1).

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
| R9 | `page[number]` defaults to 1 and is at least 1. `page[size]` defaults to 20 and is clamped to 1–200 for an HTTP caller. An unparsable value is the default. | `RC/query/Pagination.java:38`, `:62`, `:88-101`, `:157-165`; `GOLDEN/list_page_size_clamped.json` |
| R10 | A clamped page size adds `meta.requestedPageSize` (the number asked for) and `meta.pageSizeClamped: true`. | `RC/router/jsonapi/JsonApiRecordSerializer.java:187-194`; `DOC/:44-58` |
| R11 | Without `sort`, records come in `createdAt` order, then `id`. | `RC/storage/PhysicalTableStorageAdapter.java:211-221`; `GOLDEN/list_default.json` |
| R12 | `sort=a,-b`: comma-separated fields, `-` for descending. A field the collection does not serve answers `400` `INVALID_QUERY` `Sort field does not exist in collection '<c>'`, pointer `/data/attributes/<f>`. | `RC/query/SortField.java:66-86`; `RC/query/DefaultQueryEngine.java:533-566`; `KA/api/tests/errors/query-parameters.spec.ts:34-41`; `GOLDEN/list_sort_desc.json` |
| R13 | Filters: `filter[<f>][<op>]=<v>`, and `filter[<f>]=<v>` for `eq`; several filters are ANDed. Operators `eq`, `neq`, `gt`, `gte`, `lt`, `lte`, `isnull`, `contains`, `starts`, `ends`, `icontains`, `istarts`, `iends`, `ieq`, `in`, with the case-insensitive aliases `equals`, `not_equals`, `greater_than`, `greater_than_or_equal`, `less_than`, `less_than_or_equal`, `starts_with`, `ends_with`, `any` (= `in`). The reference UI writes the long forms. | `RC/query/FilterOperator.java:15-127`; `RC/query/FilterCondition.java:81`, `:86`, `:232-281`; `DOC/:29-42`; `UI/components/FilterBuilder/FilterBuilder.tsx:24-57`; `GOLDEN/list_filter_eq.json` |
| R14 | Operator meaning: `eq`/`neq` compare (`neq` never matches a null value); `gt`/`gte`/`lt`/`lte` order; `isnull=true` matches null, `false` non-null; `contains`/`starts`/`ends` are case-sensitive substring, prefix, suffix; `icontains`/`istarts`/`iends`/`ieq` are their case-insensitive forms and case-insensitive equality; `in` matches any listed value. On a `JSON` field the text operators match the JSON text. | `RC/storage/SqlQueryBuilder.java:172-174`, `:176-269` (`:183`, `:205`, `:210`, `:247`, `:251`) |
| R15 | `in` takes comma-separated values and repeated parameters, trimmed, blanks dropped, duplicates removed; at least one non-blank value, at most 200, else `400` `INVALID_QUERY` (`'in' filter requires at least one value`, `'in' filter requires at least one non-blank value`, `'in' filter accepts at most 200 values, got <n>`). `eq` takes commas literally. For any other operator a repeated parameter keeps its last value. | `RC/query/FilterCondition.java:52-56`, `:101`, `:232-281`, `:307-333` |
| R16 | A filter on a field the collection does not serve answers `400` `INVALID_QUERY` `Filter field does not exist in collection '<c>'`, pointer `/data/attributes/<f>`. A missing or unknown operator answers `400` `INVALID_QUERY` `filter operator is required; accepted: …` / `unknown filter operator '<op>'; accepted: eq, neq, gt, lt, gte, lte, isnull, contains, starts, ends, icontains, istarts, iends, ieq, in`. A malformed key answers `400` `INVALID_QUERY` `malformed filter parameter; expected filter[field][op]=value \| filter[field]=value`. | `RC/query/DefaultQueryEngine.java:533-566`; `RC/query/FilterOperator.java:143-155`; `RC/query/FilterCondition.java:277`; `GOLDEN/list_filter_unknown_field.json`; `KA/api/tests/errors/query-parameters.spec.ts:12-33` |
| R17 | `id` and the audit fields filter and sort like other fields. A filter value is read as the field's type: a date as `YYYY-MM-DD`, a date-time as an ISO-8601 instant; a value of the wrong form answers `400` `INVALID_QUERY`. | `RC/model/CollectionDefinition.java:260-285`; `RC/storage/SqlQueryBuilder.java:127-158`, `:288-312` |
| R18 | Sparse fieldsets: `fields[<collection>]=a,b` (and the plain `fields=a,b`) keep the named attributes and relationships, plus `id`, `type` and the audit attributes. The `ETag` does not change. On a list, a name the collection does not serve answers `400` `INVALID_QUERY` `Requested field does not exist in collection '<c>'`. | `RC/query/QueryRequest.java:132-163`; `RC/storage/SqlQueryBuilder.java:46-83`; `RC/query/DefaultQueryEngine.java:196-203`; `GOLDEN/list_sparse_fields.json`; `GT/DynamicCollectionRouterSparseFieldsetTest.java:233-239`; `KA/api/tests/harness/system-collection-response-cache.spec.ts:45` |
| R19 | `POST /api/{collection}` answers `201` `{"data": <stored resource>}`. A client `data.id` is replaced by a new id (UUIDv7 on Kelta Next, spec 03 C25); `data.type` is not checked against the collection. | `RC/router/RecordWritePipeline.java:94-129`; `RC/query/DefaultQueryEngine.java:262-337` (`:281`); `GOLDEN/create_valid.json` |
| R20 | A write body is a JSON:API document: `data.attributes`, and `data.relationships.<f>.data.id` to set reference field `f` (`data: null` clears it; an entry without `data` is ignored; a relationship wins over the same key in `attributes`). A body without `data` is taken as the attributes themselves. | `RC/router/jsonapi/JsonApiRequestBody.java:24-36`, `:47-83`, `:92-111`; `GOLDEN/create_plain_body.json`, `create_null_relationship.json` |
| R21 | `PATCH` (and `PUT`) change only the attributes sent; the answer is `200` with the whole stored record. An id with no record answers `404` as R5. On create and update, `id` and the four audit fields in the body are ignored: the platform stamps them (R23, Q20). | `RC/query/DefaultQueryEngine.java:339-472` (`:366-368`); `RC/router/RecordWritePipeline.java:131-171`; `GOLDEN/patch_partial.json`, `patch_not_found.json` |
| R22 | `DELETE` answers `204` with no body; an id with no record answers `404` as R5. | `RC/router/RecordWritePipeline.java:173-195`; `GOLDEN/delete_found.json`, `delete_not_found.json` |
| R23 | `createdBy` and `updatedBy` are the caller's user id from its credential; a caller-sent `X-User-Id` is never what is stamped. A create sets `createdAt` = `updatedAt`; an update sets `updatedAt` and `updatedBy`. | `RC/router/RecordWritePipeline.java:26-45`; `RC/router/UserIdResolver.java:9-19`; `GOLDEN/create_uuid_user_id.json`; `KA/api/tests/router-golden/create.spec.ts` (`create_uuid_user_id`) |
| R24 | Every write runs spec 03's stages; their errors render as spec 03 R10 and R11 (several errors, one per problem). | `RC/router/GlobalExceptionHandler.java:68-102`; `GOLDEN/create_validation_error.json`, `patch_validation_error.json` |
| R25 | A write to a read-only collection answers `403` `READ_ONLY_COLLECTION` before anything else (spec 03 R4). | `RC/router/GlobalExceptionHandler.java:614-618`; `GOLDEN/create_read_only.json`, `put_read_only.json`, `delete_read_only.json` |
| R26 | A unique violation the database finds answers `409` `UNIQUE_VIOLATION`, one error per field of the constraint, pointer `/data/attributes/<f>`, detail as the table in §1 (`in combination with '<other>'` and `meta.fields` for a composite key). The validator's `400 unique` answers first when it sees the duplicate (spec 03 R15). | `RC/router/GlobalExceptionHandler.java:196-230`; `GOLDEN/create_duplicate.json`; `KA/api/tests/errors/conflict.spec.ts:77-97` |
| R27 | Deleting a record that a restricting reference still points at answers `409` `REFERENCED_RECORD` with the detail in §1. | `RC/router/GlobalExceptionHandler.java:256-269`; `GOLDEN/delete_referenced.json`; `KA/api/tests/errors/conflict.spec.ts:151-163` |
| R28 | Each committed write publishes its record-change event (spec 05 R1–R8); a refused or rolled-back write publishes none. | `RC/query/DefaultQueryEngine.java:330-334`, `:462-468`, `:517-524`; spec 05 R1, R2 |
| R29 | The `ETag` is `"` + base64url without padding of the record's `updatedAt` as served + `"`, on every `GET` by id. | `RC/router/RecordETag.java:24-46`; `RC/router/DynamicCollectionRouter.java:276-284`, `:321`; `KA/api/support/router-golden-fixture.ts:302-308` |
| R30 | `If-Match` on `PUT`, `PATCH`, `DELETE`: absent, blank or `*` means no check; a missing record answers `404`, not `409`; any other value must equal the record's current `ETag`, else `409` `STALE_WRITE` with the detail in §1, and nothing is written. | `RC/router/RecordWritePipeline.java:154`, `:184`, `:225-238`; `RC/router/GlobalExceptionHandler.java:236-249`; `GOLDEN/patch_if_match_match.json`, `patch_if_match_mismatch.json`, `patch_if_match_wildcard.json`, `patch_if_match_missing_record.json`, `delete_if_match_match.json`, `delete_if_match_mismatch.json`; `UI/components/record/form/useRecordFormState.ts:23`, `:66`, `:88` |
| R31 | Every error answer is the envelope of §1: `status` as a string, `code`, `title`, a non-empty `detail`, `source` when a body member or parameter is at fault, `meta.requestId`, and `meta.path` when there is no `source`. | `RC/router/GlobalExceptionHandler.java:627-657`; `ERR/:8-33` |
| R32 | The codes, titles and texts of the table in §1 (today's), and `500` `INTERNAL_ERROR` for anything unexpected. | `RC/router/GlobalExceptionHandler.java:68-102`, `:135-159`, `:196-269`, `:410-423`, `:494-550`, `:581-618`; `ERR/:36-99` |
| R33 | A body that is not JSON answers `400` `INVALID_PAYLOAD`. A write whose `Content-Type` is not `application/json` or `application/*+json` answers `415` `UNSUPPORTED_MEDIA_TYPE` `Content-Type '<ct>' is not supported`. | `RC/router/GlobalExceptionHandler.java:410-423`, `:534-550`; `GOLDEN/create_malformed_json.json`, `create_unsupported_media_type.json` |
| R34 | An unexpected failure answers `500` `INTERNAL_ERROR` `An unexpected error occurred`; no stack trace, SQL or internal name reaches the body. | `RC/router/GlobalExceptionHandler.java:581-594` |
| R35 | The answer is `application/json`, or `application/vnd.api+json` when the request's `Accept` asks for it. | Spring's Jackson converter (`application/*+json`); `KA/api/support/router-golden-fixture.ts:262-266` |
| R36 | Tenant isolation: every read and write sees only the bound tenant's rows; another tenant's id answers `404`; a `tenantId` naming another tenant in a system-collection body is refused (spec 03 C22). | `RC/router/RecordTenantScope.java:61-128`; `RC/router/RecordWritePipeline.java:118-119`; `GOLDEN/get_system_other_tenant.json` |
| R37 | A cached system-collection read answers exactly what an uncached read would. A write is visible to the next read on the writing process at once, and on every other process after its broadcast (spec 03 R26, R27). | `RC/router/DynamicCollectionRouter.java:206-214`, `:236-239`, `:276-284`, `:317-319`; `W/listener/SystemCollectionCacheInvalidationListener.java:46-71`; `GOLDEN/list_system_first_miss.json`, `list_system_second_hit.json`, `get_system_first_miss.json`, `get_system_second_hit.json` |
| R38 | A request with `include` is never answered from the cache, and neither is a collection whose reads depend on the caller. | `RC/router/DynamicCollectionRouter.java:206`, `:875-882`; `GOLDEN/get_system_include_skips_cache.json` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **No gateway route per collection.** kn-core resolves the collection per request (Routing contract) and answers an unknown collection itself: `404` `NOT_FOUND`, title `Not Found`, detail `Collection '<name>' not found`, `meta` `{requestId, path}`. Today the gateway answers before the worker: detail `No route found for path: /<slug>/api/<name>`, title `NOT_FOUND`, `meta` with `correlationId` and `timestamp` (`KA/api/support/router-golden-fixture.ts:225-238`). | yes: the detail, title and `meta` keys; status and code are unchanged | Rule 7: routes come from the registry and one router; the edge never learns collection names. |
| C2 | **Sub-resource paths answer `404` until Phase 2.** `/api/{parent}/{id}/{child}[/{childId}]` answers `404` `No handler for …` instead of serving the child. | yes | `core.query.sub-resources` is Phase 2 (inventory). |
| C3 | **`405` by path shape.** `POST /api/<anything>/<id>` answers `405` even when `<anything>` is no collection (today the gateway's `404`). | yes, edge case | The router decides methods before resolving the collection. |
| C4 | **One request id.** `meta.requestId` is the request's id (the edge's `X-Request-Id`, or a UUIDv7), also sent as the `X-Request-Id` response header on every response, logged, put on the trace, and used as `correlationId` of the request's events (spec 05 C8). Today it is a fresh random 8-character string per error, tied to nothing (`RC/router/GlobalExceptionHandler.java:637-639`). | yes: format and the new header | A support request can be traced to its logs and events. |
| C5 | **Atomic `If-Match`.** An update or delete locks the stored row (`SELECT … FOR UPDATE`) in its `TenantTx` and checks `If-Match` against that row. Today the check is a separate read before the write (`RC/router/RecordWritePipeline.java:225-238`), so two writers with the same `ETag` can both pass. | only under concurrency | Correctness: optimistic locking that holds under a race. |
| C6 | **`updatedAt` always moves.** An update stores `updatedAt` = the later of now and the stored value plus 1 µs, so two updates never share an `ETag`. | only under concurrency | Without it, two updates in one microsecond keep the `ETag` and a stale write passes. |
| C7 | **`ETag` on write answers.** `201` and `200` single-record answers (`POST`, `PUT`, `PATCH`, `_revert`) carry the new `ETag`. | yes (additive) | The reference UI fetches a fresh `ETag` before each inline edit and kanban move (`UI/components/record/list/useRecordListModel.ts:413`, `:485`); the shell can use the write's answer instead. |
| C8 | **`ETag` on cached reads.** A `GET` by id answered from the system-collection cache carries its `ETag`. Today the gateway's response cache drops it (`KA/api/tests/router-golden/etag.spec.ts:45-60`). | yes (additive) | One rule for every `GET` by id. |
| C9 | **Stable sort.** An explicit `sort` gets `id` ascending as the last key. | yes: order of ties only | Without a tiebreaker, rows with equal sort values can repeat or vanish between pages (`RC/storage/PhysicalTableStorageAdapter.java:211-221` adds `id` only to the default order). |
| C10 | **Literal text filters.** `%`, `_` and `\` in a `contains`, `starts`, `ends` (and `i…`) value match themselves. Today they are LIKE wildcards (`RC/storage/SqlQueryBuilder.java:210-246`). | yes, for values with those characters | Reference bug: `contains=50%` matched every value containing `50`. |
| C11 | **Case folding in the database.** The case-insensitive operators lower both sides in PostgreSQL (`LOWER(col) LIKE LOWER($1)`, `LOWER(col) = LOWER($1)`). Today the value is lowered in Java and the column in PostgreSQL. | rarely (non-ASCII text) | One case-folding rule for both sides. |
| C12 | **Filter values checked before SQL.** A value that does not parse as its field's type (number, boolean, date, date-time, UUID for `id` and reference fields) answers `400` `INVALID_QUERY` naming the field and the expected form. No `meta.sqlState`, no PostgreSQL text. Today a value the database cannot compare answers `400` with the raw PostgreSQL message and `meta.sqlState` (`RC/router/GlobalExceptionHandler.java:168-190`; `KA/api/tests/errors/query-parameters.spec.ts:43-53`). | yes: detail and `meta` | No database internals in answers; the same check for every type. |
| C13 | **Strict `isnull`.** `isnull` takes `true` or `false` (any case); anything else answers `400` `INVALID_QUERY`. Today any other value means "is not null" (`RC/query/FilterCondition.java:342-347`). | yes, for other values | `isnull=1` meant the opposite of what it says. |
| C14 | **`source.parameter`.** A query-parameter error also names the parameter as sent (`filter[nope][eq]`, `sort`, `fields[accounts]`, `page[size]`), next to today's `source.pointer`. | yes (additive) | JSON:API's member for parameter errors; today's own catalog promises it (`ERR/:31`). |
| C15 | **Server-only fields are unknown to queries.** A filter, sort or sparse fieldset naming a server-only field answers exactly as for a field that does not exist. Today the detail differs (`Field cannot be used in a filter on collection '<c>'`, `RC/query/DefaultQueryEngine.java:573-578`), which confirms the field exists. Spec 03 R5 leaves the code to this slice. | yes: detail | No existence oracle for server-only fields. |
| C16 | **One sparse-fieldset rule.** List and `GET` by id keep the named fields plus `id`, `type` and the audit attributes, and both refuse an unknown name. `fields[<type>]` applies only when `<type>` is the collection; a bracket for another type is ignored in Phase 1 (it will apply to included resources). Today the list keeps the audit attributes but `GET` by id does not, `GET` ignores unknown names (`RC/router/DynamicCollectionRouter.java:346-366`), and the first `fields[…]` of any type applies (`RC/query/QueryRequest.java:139-144`; `DOC/:62-67` says otherwise). | yes, on `GET` by id and for a wrong bracket type | One rule, JSON:API's meaning of the bracket. |
| C17 | **Links keep repeated parameters.** `links` keep every value of a repeated parameter. Today they keep only the first (`JA/PaginationLinks.java:39-54`, fed `toSingleValueMap()`), so `next` of an `in` list built from repeated parameters loses values. | yes | Reference bug. |
| C18 | **Limits are settings.** The page sizes are spec 04's `query.page-size.default` (clamped to `max-http` by this slice), `query.page-size.max-http` and `query.page-size.max-internal`; the `in` cap is `query.filter.in-max-values` (new, default 200). Today they are constants (`RC/query/Pagination.java:38-62`, `RC/query/FilterCondition.java:101`). | no, at the defaults | Rule 1. |
| C19 | **Read path from the definition.** Columns come from `field.column_name` (spec 07 Storage contract, item 4); inactive and server-only fields are never selected. Today `SELECT *` and the serializer drops orphans (`RC/router/jsonapi/JsonApiRecordSerializer.java:109-117`). | no | Never read what will not be served. |
| C20 | **System-collection cache.** An in-process cache of `config`-kind system-collection reads (rows and counts, not rendered answers), keyed by tenant, collection and the normalized query (or id), evicted only by `ConfigChanged` deliveries and their local echo (rule 3), size from `cache.system-collections.max-entries` (new, default 10000), expiry from `cache.backstop-ttl-seconds` (spec 04). No Redis tier, no gateway response cache. | no (C8 aside) | Inventory `core.query.system-collection-cache` (change). Q13. |
| C21 | **Fresh definitions on every pod.** A request on a user collection reads the definition version in its transaction after its main statement; when it differs from the registry, the request rolls back and retries once with a definition built from the database for that request (spec 07 Q10, which this slice extends from writes to reads). A name the registry does not know is looked up in the database before answering `404`. | yes: a new collection or field works at once on every pod | Today a definition reaches other pods asynchronously and tests wait for it (`acceptance-drafts/p1-07/README.md` → Fixtures). Q11. |
| C22 | **Cascades publish events.** Deleting a record publishes `record.deleted` for every record a `MASTER_DETAIL` cascade deletes with it, and clears `LOOKUP` references to it through the engine: each such record gets `updatedAt`, `updatedBy` and a `record.updated` event. Today the database cascades silently. | yes: events, and `updatedAt` of the records whose reference was cleared | Spec 07 Q12; spec 05 R1 (one event per changed row). Q12. |
| C23 | **Database errors mapped by kind** (spec 02 Q12): `57014` statement timeout: `503` `QUERY_TIMEOUT`; pool-acquire timeout, `40P01` deadlock, `40001` serialization failure: `503` `DATABASE_BUSY` with `Retry-After: 1`; `23505`: `409` `UNIQUE_VIOLATION` (R26); `23503` on delete: `409` `REFERENCED_RECORD` (R27), on insert or update: `400` `reference` at the field; `42501` (RLS refusal): `500` `INTERNAL_ERROR`, logged as a defect; `42703`: the stale-definition retry (C21), then `500`. Today every database error that is not a client SQL state is `500` `STORAGE_ERROR`. | yes: two new codes | Clients can tell "retry" from "broken". Q4, Q14. |
| C24 | **No echo of unbound relationships.** A write answer serves the stored record only. Today it also echoes every `relationships` entry the request sent that names no field (`RC/router/jsonapi/JsonApiRecordSerializer.java:242-265`; `GOLDEN/create_valid.json` `owner`, `create_null_relationship.json` `ignored`). Pending Q2. | yes | The echo claims a relationship that was not stored. |
| C25 | **No `recordTypeId`, `createdGeo`, `updatedGeo` attributes in Phase 1.** Their columns do not exist (spec 07 Storage contract, item 3; record types and geo are later). Today every user record carries `recordTypeId: null`, and a `captureGeo` collection the two geo attributes. Pending Q1. | yes | Spec 07; their slices add them back. |
| C26 | **Error wording is data.** One table keyed by code, today's text, the seed of the Phase 2 `error-messages` catalog (ROADMAP → Catalogs). | no | Rule 1. |
| C27 | **Access hooks before parsing.** A collection's access check answers `403` before content type, body or query errors (Request contract, step 5). Today identity and settings guards run as before-save hooks after parsing, or at the gateway. | yes: the order of errors | Spec 04 R2, spec 06 X5; nothing about a refused caller's body is looked at. |
| C28 | **Named pipeline entries.** `RecordWrites::api` (HTTP) and `RecordWrites::trusted` (platform writers: migrate, package install, provisioning, the platform tenant API). | no | Spec 06 Q2. |
| C29 | **No `meta.sqlState`, no `STORAGE_ERROR`.** Replaced by C12 and C23. | yes | No database internals in answers. |
| C30 | **One transaction per request.** Reads run in a `TenantTx` too, so the page and its count come from one transaction, and the stale-definition check (C21) and the access hooks read in it. | no | Spec 02: every tenant read takes a `TenantTx`. |
| C31 | **Media types by `Accept` only.** `application/vnd.api+json` when `Accept` names it, else `application/json`; never `406`. | rarely | Today some writes answered `vnd.api+json` and others not for the same `Accept` (`KA/api/support/router-golden-fixture.ts:262-266`). |
| C32 | **Time format.** `createdAt`, `updatedAt` and `DATETIME` values are RFC 3339 UTC with `Z` and the stored microseconds; the number of fraction digits may differ from today's (Java prints groups of three). | rarely | Clients parse RFC 3339; the `ETag` is computed from the served string, so it stays consistent. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `include` on list and get | Phase 2 (`core.query.includes`). `?include=` answers as if absent until then. | inventory `core.query.includes`; `RC/router/DynamicCollectionRouter.java:222-233` |
| Sub-resource routes and their child-scope stage | Phase 2 (`core.query.sub-resources`, 4,922 requests in 30 days). | inventory; `RC/router/DynamicCollectionRouter.java:508-718`; `RC/router/RecordWritePipeline.java:26-45` |
| `aggregate`, `/latest`, `_changes`, `POST /api/operations`, OpenAPI at `/api/docs` | Later or Phase 2 rows (`core.query.aggregate`, `core.query.changes-feed`, `core.query.atomic-operations`, `core.query.openapi`). | inventory |
| `VALIDATION_RULE_FAILED` (422) | Validation rules are Phase 2. | `RC/router/GlobalExceptionHandler.java:109-129` |
| `HookConflictException` codes, `ModuleUnavailable` / `ModuleTimeout` on writes | Module hooks are Phase 4. | `RC/router/GlobalExceptionHandler.java:278-321` |
| `meta.sqlState`, `STORAGE_ERROR`, the client-SQL-state mapping | Replaced by C12 and C23. | `RC/storage/StorageConstraintErrors.java:167`; `RC/router/GlobalExceptionHandler.java:168-190`, `:327-341` |
| Trust in a caller-visible `X-User-Id` header | The principal is read in the `TenantTx` (spec 06 Q4). | `RC/router/UserIdResolver.java:9-19` |
| Geo stamping, `recordTypeId`, `CURRENCY` / `GEOLOCATION` companion columns, `MULTI_PICKLIST` array operators, `AUTO_NUMBER` and `ENCRYPTED` stages | Their features are later or Phase 2 (`edge.geo`, `core.metadata.record-types`, `core.metadata.extended-field-types`). C25. | `RC/router/GeoStamping.java`; `RC/storage/SqlQueryBuilder.java:160-166`; `RC/query/DefaultQueryEngine.java:286-292` |
| The gateway's system-collection response cache and the Redis cache tier | Replaced by C20. The gateway cache had to vary by caller to stay correct (`KA/api/tests/harness/system-collection-response-cache.spec.ts:1-6`). | inventory `core.query.system-collection-cache` |
| The cache's `readOnly` and `scheduled-jobs` exclusions | Every row of a `config` collection is written through the pipeline, which emits `ConfigChanged`; a collection written around it would be a bug, not an exclusion. | `RC/router/DynamicCollectionRouter.java:851`, `:875-882` |
| Shared platform rows in tenant lists (`list_shared_system_rows…`, `get_shared_system_…`, `get_platform_…`) | Each tenant owns its definition rows (spec 03 C26). | spec 03 R19, C26 |
| `JSONAPI_PARSE_ERROR` | The gateway no longer parses answers. | `ERR/:93` |
| A list request without a tenant returning every tenant's rows | No request reaches the engine without a `TenantTx`. Not pinned by any test (security). | `GOLDEN/list_system_no_tenant_header.json` |

C1–C32 also change behavior; the parity report lists them.

## 5. Open questions

The extractor's recommendation follows each question. **Product decisions for Craig** come
first; the rest are design calls this spec recommends. Cross-spec items (X) name the other
spec's section and are not edits to it.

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
  fields a client reads, and must pass on today's Kelta twice before they land. The `include`
  items get client-read `@contract` tests with Phase 2's includes slice. Kelta Next serves no
  `recordTypeId` or geo attributes until their slices (C25).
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
  `QUERY_TIMEOUT`.
- **Q5. Grammar fixes that change results (C10, C13).** Escaping LIKE wildcards changes the rows
  a `contains` value with `%` or `_` matches; strict `isnull` turns today's silent inversion
  into a `400`. *Recommendation:* make both changes; neither old behavior can be what a caller
  meant.

### Design calls (recommended)

- **Q6. Edge routing of `/api/*` (for slice 10).** *Recommendation:* the edge sends every
  `/api/*` path to kn-core except module routes and the prefixes the registry names for other
  services. kn-core owns `404` for unknown collections and paths (C1). The edge keeps no
  collection list, so a new collection needs no edge change.
- **Q7. Generic routes without a catch-all.** *Recommendation:* the Routing contract: two
  parameter routes plus spec 03's history routes, static routes registered by their slices,
  static-over-parameter matching, and a resolution test for every static prefix. A collection
  name equal to a static first segment is refused at create (spec 07 C14), so no collection is
  ever unreachable.
- **Q8. One `TenantTx` per write, and the two entries.** *Recommendation:* the HTTP handler opens
  the `TenantTx`, reads the principal, runs access and read-only, parses, then calls
  `RecordWrites::api(&mut TenantTx, &Principal, collection, op)`. That runs spec 03 stages 2–9,
  stores with sea-query over `user_table` and `tenant_predicate`, checks the definition version,
  writes history, enqueues `ConfigChanged` (config kind) and `emit_record_changed` (spec 05) on
  the same transaction, and returns the stored row and the outbox receipt. The handler commits,
  calls `local_echo(receipt)`, then renders. `RecordWrites::trusted` takes a `TenantTx`, or a
  `PlatformTx` with an explicit tenant (spec 06 Q2), and skips stages 1 and 4; it stamps the
  platform admin's user id when there is one, else `NULL` (spec 03 C27). Flows and imports
  (later) call `api` with their principal. There is no third entry.
- **Q9. Access hooks.** Spec 04 needs `VIEW_SETUP` on `setting-values` writes before the body is
  read (spec 04 R2); spec 06 needs a permission stage on `users` and the anonymous view of
  `tenants`. *Recommendation:* an `AccessHook` trait, bound per collection in `main()` like
  validator hooks (spec 03 C21). It gets the principal (or none) and the operation, and answers
  allow, `403 FORBIDDEN` (detail from the hook, for example spec 06 R15's `Insufficient
  permissions to modify users`), or a narrowing (an extra predicate and a fixed field set),
  which becomes part of the query and of the cache key (Q13). Phase 1 binds hooks only to system
  collections. User collections have none until Phase 2's object permissions arrive as one
  generic hook bound to every collection; until then any caller who passes the edge's route
  check reads and writes the tenant's user collections. No tenant moves before Phase 2
  (ROADMAP → Phases).
- **Q10. Optimistic locking.** *Recommendation:* C5 and C6. The update and delete paths read
  the stored row `FOR UPDATE` (spec 03 stage 5 needs it anyway), compare `If-Match` with the
  row's `ETag`, and store with `RETURNING *`. The `ETag` is computed from the stored `updatedAt`
  as serialized in the answer, so a `GET` and the write's answer agree.
- **Q11. Stale definitions (spec 07 Q10, extended).** *Recommendation:* C21. Reads check too:
  one indexed read of `current_version` per request is cheap next to a field that is missing on
  one pod. A registry miss checks the database before `404`, so a collection created on another
  pod is served at once. The registry itself changes only through deliveries (rule 3): the
  request-local definition is never stored.
- **Q12. Cascades (spec 07 Q12, left to this slice).** *Recommendation:* C22. In the delete's
  transaction: lock the record (`FOR UPDATE`); read, from the `field` table in the same
  transaction (not the registry, which may be stale), the reference fields that target its
  collection; lock and collect the `MASTER_DETAIL` children, recursively, without visiting a
  record twice; clear `LOOKUP` references with
  `UPDATE … SET <col> = NULL, updated_at = …, updated_by = … RETURNING *`; delete the record
  (the database cascade deletes the collected children; the foreign keys stay as the
  backstop); enqueue `record.deleted` for the record and each collected child
  (`previousData` = its row) and `record.updated` for each cleared record. The tenant's
  statement timeout bounds a huge cascade (`503 QUERY_TIMEOUT`, nothing deleted). The `LOOKUP`
  clear skips the validator: a required `LOOKUP` whose target is deleted becomes `null`, as
  today. Alternative: keep today's silent cascade; consumers (realtime lists, the Phase 2 search
  index, record-triggered flows) then miss those changes.
- **Q13. The system-collection cache (rule 3).** *Recommendation:* C20, with spec 04's cache
  pattern: a moka read-through loader that only fills an absent entry; eviction of every entry of
  (tenant, collection) inside the `ConfigChanged` handler and on the local echo; a per-(tenant,
  collection) epoch so a read that started before an eviction never fills the cache; a
  `reloaded` delivery (spec 05 C17) clears it all. Only `config`-kind system collections are
  cached: their every write emits `ConfigChanged` in the write's transaction. The key includes
  every predicate an access hook added, so callers with different views never share an entry,
  and the value is rows, so the `ETag` and the serializer run per request. Self-scoped
  `tenants` is not cached (its reads depend on the caller).
- **Q14. Database error mapping (spec 02 Q12, left to this slice).** *Recommendation:* C23. The
  constraint names are deterministic (spec 07 Storage contract, item 9), so `uq_<t>_<c>` and
  `fk_<t>_<c>` map back to the field for the pointer. `42501` can only mean a predicate bug,
  because the tenant-column stage refuses a foreign tenant first (R36).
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
  - kn-acceptance `kn/api/router-golden.spec.ts` (draft here): the 40 user-collection CRUD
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
  this slice cannot rule out that one sends them.
- **Q19. Server-only fields in queries (C15, spec 03 R5).** *Recommendation:* answer as for an
  unknown field, code `INVALID_QUERY`.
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
- **X2. Spec 05 R23 and its test `core_events::it::system_collection_record_event_evicts_cache_on_second_process`.**
  The rule holds, but the trigger is the `ConfigChanged` delivery that every cached
  (`config`-kind) collection's write emits with its record event, not the record event
  (rule 3). *Recommendation:* the test becomes
  `core_query::it::config_changed_evicts_system_collection_cache_on_second_process` (§6 here).
- **X3. Spec 05 §6, C8 row: "a successful response exposes no request id".** With C4 every
  response carries `X-Request-Id`, so `record-events.spec.ts › correlationId is set` can check
  that the event's `correlationId` equals the header. *Recommendation:* tighten that case when
  this slice lands.
- **X4. Spec 04 §1 (Value contract) and R2: "the route check (slices 08 and 10) first requires
  `VIEW_SETUP`".** This slice provides the mechanism (access hooks, Q9) and its order (C27);
  spec 04 binds the hook. Spec 04's error table uses `source.parameter`, as C14 does.
- **X5. Spec 02 Q12 (error mapping).** Settled by C23 and Q14.
- **X6. Spec 06 Q2 (trusted entry) and X5 (read-only before parsing).** Named in C28 and Q8;
  the order is the Request contract. Spec 06's `/api/admin/tenants` clamps pages with this
  slice's function and the same settings.
- **X7. Spec 07 Q10 and Q12.** Q10 is extended to reads and to registry misses (C21, Q11). Q12
  is decided (C22, Q12): the database cascade stays as the backstop, and spec 07 R16 and R17
  still hold. A `LOOKUP` clear now also moves the referencing record's `updatedAt`.
- **X8. kn-acceptance `api/README.md` → The @contract tests.** Changes with Q1 (35 tags move,
  new files land).
- **X9. Spec 03 §1 (write pipeline), stages 4 and 5, with spec 07 C16.** Stage 5 drops `id`,
  `createdAt` and `createdBy` on update only, after stage 4 has refused system-maintained
  values; with the audit fields `systemMaintained` (spec 07 C16), a body audit value would be
  refused instead of ignored. *Recommendation:* Q20: stage 5's drop covers the four audit
  fields on create and update and runs before stage 4, when spec 03 is next revised.

## 6. Test map

Black-box drafts are in [`../../acceptance-drafts/p1-08/`](../../acceptance-drafts/p1-08/README.md).
None has run yet. `api/` files are `@contract` (today's Kelta first, then Kelta Next); `kn/`
files are Kelta Next suites. Internal tests are kn-core unit (`#[test]`) or integration
(`sqlx::test` databases from spec 02's harness, plus NATS where named) tests.

| Rule | Test | Where |
|---|---|---|
| R1 | `record-crud.spec.ts › create, read, update and delete a record` | `kn-acceptance` `api/` `@contract` |
| R1 | `core_api::routes::tests::route_table_snapshot` (spec 01's snapshot, with the record routes) | kn-core unit |
| R2 | `record-crud.spec.ts › an unknown collection is 404 on every record route` | `kn-acceptance` `api/` `@contract` |
| R2 | `records.spec.ts › an inactive collection is 404` | `kn-acceptance` `kn/api/` |
| R3 | `records.spec.ts › an unserved path is 404 and a wrong method 405` | `kn-acceptance` `kn/api/` |
| R3 | `router-golden.spec.ts › routing_five_segments`, `› routing_post_on_record_path` | `kn-acceptance` `kn/api/` |
| R4 | `record-crud.spec.ts › PUT is a partial update` | `kn-acceptance` `api/` `@contract` |
| R5 | `record-crud.spec.ts › get by id answers the record with an ETag`, `› a missing id is 404` | `kn-acceptance` `api/` `@contract` |
| R5 | `records.spec.ts › another tenant's record is 404` (needs tenant B) | `kn-acceptance` `kn/api/` |
| R6 | `records.spec.ts › get by display field`; `router-golden.spec.ts › get_by_display_field`, `› get_not_found_display_lookup` | `kn-acceptance` `kn/api/` |
| R6 | `core_query::get::tests::display_field_only_when_unique_and_required` | kn-core unit |
| R7 | `record-crud.spec.ts › a record serves every field, references twice` | `kn-acceptance` `api/` `@contract` |
| R7 | `core_api::jsonapi::tests::resource_shape` (`insta`) | kn-core unit |
| R8 | `list-query.spec.ts › paging meta and links` | `kn-acceptance` `api/` `@contract` |
| R8 | `core_api::jsonapi::tests::links_keep_params_and_page` | kn-core unit |
| R9, R10 | `list-query.spec.ts › page size is clamped and says so`, `› page parameters out of range fall back` | `kn-acceptance` `api/` `@contract` |
| R11 | `list-query.spec.ts › default order is creation order` | `kn-acceptance` `api/` `@contract` |
| R12 | `list-query.spec.ts › sort ascending, descending and on two fields`, `› sort on an unknown field is 400` | `kn-acceptance` `api/` `@contract` |
| R13 | `list-query.spec.ts › comparison operators`, `› text operators`, `› case-insensitive operators`, `› long-form aliases`, `› shorthand eq and ANDed filters` | `kn-acceptance` `api/` `@contract` |
| R14 | the R13 cases, plus `list-query.spec.ts › neq never matches null`, `› isnull true and false` | `kn-acceptance` `api/` `@contract` |
| R14 | `core_query::sql::tests::operator_sql` (`insta` of the sea-query output per operator and storage type) | kn-core unit |
| R15 | `list-query.spec.ts › in takes commas and repeats`, `› in over the cap is 400` | `kn-acceptance` `api/` `@contract` |
| R15 | `core_query::grammar::tests::in_values_trimmed_deduplicated`, `::eq_keeps_commas`, `::last_value_wins` | kn-core unit |
| R16 | `list-query.spec.ts › filter on an unknown field is 400`, `› unknown operator is 400` | `kn-acceptance` `api/` `@contract` |
| R16 | `core_query::grammar::tests::messages_match_reference` (`insta`) | kn-core unit |
| R17 | `list-query.spec.ts › filter by id and audit fields`, `› date filters` | `kn-acceptance` `api/` `@contract` |
| R18 | `list-query.spec.ts › sparse fieldsets` | `kn-acceptance` `api/` `@contract` |
| R19 | `record-crud.spec.ts › create answers 201 with the stored record` | `kn-acceptance` `api/` `@contract` |
| R20 | `record-crud.spec.ts › relationships set and clear a reference` | `kn-acceptance` `api/` `@contract` |
| R20 | `records.spec.ts › a flat body is the attributes` | `kn-acceptance` `kn/api/` |
| R20 | `core_api::body::tests::forms_and_precedence` | kn-core unit |
| R21 | `record-crud.spec.ts › PATCH changes only what it sends`, `› PATCH of a missing id is 404` | `kn-acceptance` `api/` `@contract` |
| R21, Q20 | `records.spec.ts › audit fields come from the credential` (body audit values are ignored) | `kn-acceptance` `kn/api/` |
| R22 | `record-crud.spec.ts › DELETE is 204 and the record is gone`, `› DELETE of a missing id is 404` | `kn-acceptance` `api/` `@contract` |
| R23 | `records.spec.ts › audit fields come from the credential` | `kn-acceptance` `kn/api/` |
| R24 | `record-crud.spec.ts › a validation error points at the field` | `kn-acceptance` `api/` `@contract` |
| R24 | spec 03's `validation.spec.ts` (R8–R17 there) | `kn-acceptance` `api/` `@contract` |
| R25 | spec 03's `system-collections.spec.ts › read-only collections refuse every write` | `kn-acceptance` `kn/api/` |
| R26 | `record-crud.spec.ts › a duplicate unique value is refused` (400 `unique`) | `kn-acceptance` `api/` `@contract` |
| R26 | `core_query::it::unique_race_answers_409_with_pointer` (two transactions, the validator passed in both) | kn-core integration |
| R27 | `core_query::it::restricting_reference_answers_referenced_record` | kn-core integration |
| R28 | spec 05's `record-events.spec.ts` (R1–R8 there); `core_query::it::every_write_path_emits_once` (spec 05 C5) | `kn-acceptance` `kn/platform/`; kn-core integration |
| R29 | `record-crud.spec.ts › get by id answers the record with an ETag` | `kn-acceptance` `api/` `@contract` |
| R29 | `core_api::etag::tests::is_base64url_of_served_updated_at` | kn-core unit |
| R30 | `record-crud.spec.ts › If-Match: current passes, stale is 409, star and blank skip`, `› If-Match on a missing record is 404`, `› DELETE with a stale If-Match keeps the record` | `kn-acceptance` `api/` `@contract` |
| R31 | `record-crud.spec.ts › every error has the envelope` | `kn-acceptance` `api/` `@contract` |
| R31, R32 | `core_api::error::tests::envelope_per_code` (`insta` of every row of §1's table) | kn-core unit |
| R33 | `record-crud.spec.ts › malformed JSON is 400`, `› a non-JSON content type is 415` | `kn-acceptance` `api/` `@contract` |
| R34 | `core_api::error::tests::internal_error_hides_cause` | kn-core unit |
| R35 | `records.spec.ts › the answer's media type follows Accept` | `kn-acceptance` `kn/api/` |
| R36 | `records.spec.ts › another tenant's record is 404` (needs tenant B); spec 03's `system-collections.spec.ts › another tenant's system record is 404` | `kn-acceptance` `kn/api/` |
| R36 | `core_query::it::every_statement_has_the_tenant_predicate` (`predicate_only_tx`, spec 02 R9) | kn-core integration |
| R37 | spec 03's `config-broadcast.sh › a system record changed on pod A is fresh on pod B`, `› read-after-write on the writing pod` | `kn-acceptance` `kn/platform/` (two replicas) |
| R37 | `core_query::cache::tests::hit_equals_miss` | kn-core unit |
| R38 | `core_query::cache::tests::caller_dependent_reads_not_shared`, `::self_scoped_not_cached` | kn-core unit |
| C1 | `record-crud.spec.ts › an unknown collection is 404 on every record route` (status and code); `records.spec.ts › an unknown collection is kn-core's 404` (detail, title, meta) | `kn-acceptance` `api/` `@contract`; `kn/api/` |
| C2 | `records.spec.ts › a sub-resource path is 404 in Phase 1` | `kn-acceptance` `kn/api/` |
| C3 | `records.spec.ts › an unserved path is 404 and a wrong method 405` | `kn-acceptance` `kn/api/` |
| C4 | `records.spec.ts › the request id is in the header and the error` | `kn-acceptance` `kn/api/` |
| C4 | `core_api::request_id::tests::accepts_valid_header_else_uuid_v7`; `core_outbox::tests::correlation_id_is_request_id` (spec 05) | kn-core unit |
| C5 | `core_query::it::if_match_is_atomic` (two transactions with the same `ETag`: one commits, the other answers `409`) | kn-core integration |
| C6 | `core_query::it::updated_at_strictly_increases` (frozen clock) | kn-core integration |
| C7 | `records.spec.ts › write answers carry the new ETag` | `kn-acceptance` `kn/api/` |
| C8 | `core_query::cache::tests::cached_get_has_etag` | kn-core unit |
| C9 | `list-query.spec.ts › ties keep a stable order across pages` | `kn-acceptance` `kn/api/` |
| C10 | `list-query.spec.ts › text operators match % and _ literally` | `kn-acceptance` `kn/api/` |
| C11 | `core_query::sql::tests::case_folding_in_database` | kn-core unit |
| C12 | `list-query.spec.ts › a filter value of the wrong type is 400 without database detail` | `kn-acceptance` `kn/api/` |
| C13 | `list-query.spec.ts › isnull takes only true or false` | `kn-acceptance` `kn/api/` |
| C14 | `list-query.spec.ts › parameter errors name the parameter` | `kn-acceptance` `kn/api/` |
| C15 | `core_query::grammar::tests::server_only_is_unknown` (no Phase 1 user field is server-only) | kn-core unit |
| C16 | `list-query.spec.ts › get by id applies sparse fieldsets like the list`, `› a bracket for another type is ignored` | `kn-acceptance` `kn/api/` |
| C17 | `list-query.spec.ts › links keep repeated parameters` | `kn-acceptance` `kn/api/` |
| C18 | `core_query::pagination::tests::clamps_from_settings` (default above `max-http` is clamped; `max-internal` for internal callers) | kn-core unit |
| C19 | `core_query::sql::tests::selects_only_served_columns` | kn-core unit |
| C20 | `core_query::cache::tests::evicts_only_on_delivery` (trybuild: no eviction API outside the handler), `::stale_fill_guard`, `::reloaded_clears_all` | kn-core unit and compile-fail |
| C20 | `core_query::it::config_changed_evicts_system_collection_cache_on_second_process` (two engines, one NATS; X2) | kn-core integration |
| C21 | `records.spec.ts › a new collection and field are served at once` (shows the rule only with two or more replicas) | `kn-acceptance` `kn/api/` |
| C21 | `core_query::it::stale_definition_retries_once` (write and read), `::registry_miss_reads_database` | kn-core integration |
| C22 | `cascade-events.spec.ts › a parent delete publishes one event per cascaded child`, `› a cleared lookup publishes record.updated` | `kn-acceptance` `kn/platform/` (NATS) |
| C22 | `core_query::it::cascade_collects_recursively_once`, `::lookup_clear_stamps_audit` | kn-core integration |
| C23 | `core_query::it::db_error_mapping` (statement timeout, pool timeout, deadlock, `23503` on insert and on delete, `23505`) | kn-core integration |
| C24 | `router-golden.spec.ts › create_valid`, `› create_null_relationship`, `› patch_relationships` (no echo; pending Q2) | `kn-acceptance` `kn/api/` |
| C25 | `router-golden.spec.ts` (every user-collection golden, without those attributes) | `kn-acceptance` `kn/api/` |
| C26 | `core_api::error::tests::every_code_has_wording` | kn-core unit |
| C27 | spec 04's `settings` drafts (403 before validation); `core_api::records::tests::access_before_parse` | `kn-acceptance` `kn/api/`; kn-core unit |
| C28 | `core_query::pipeline::tests::trusted_skips_read_only_and_system_maintained` | kn-core unit |
| C29 | `list-query.spec.ts › a filter value of the wrong type is 400 without database detail` | `kn-acceptance` `kn/api/` |
| C30 | `core_query::it::page_and_count_in_one_transaction` | kn-core integration |
| C31 | `records.spec.ts › the answer's media type follows Accept` | `kn-acceptance` `kn/api/` |
| C32 | `core_api::jsonapi::tests::time_format_rfc3339_utc` | kn-core unit |
| Q16 | kn-core `tests/router_golden.rs` (`insta`); `kn-acceptance` `kn/api/router-golden.spec.ts` (40 goldens) | kn-core integration; `kn-acceptance` `kn/api/` |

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
  `Retry-After`); `INVALID_QUERY` loses `meta.sqlState` and gains `source.parameter`;
  `STORAGE_ERROR` and `JSONAPI_PARSE_ERROR` are not served by Kelta Next; `meta.requestId` is
  the request id.
- No new event schema: cascade events use spec 05's `record-changed` payload.

kn-core core package: two setting definitions, in spec 04's table form, in
`metadata/system/platform/setting-definitions.json`:

| Key | Schema | Default | Scopes | Exposure | Read by | Origin |
|---|---|---|---|---|---|---|
| `query.filter.in-max-values` | integer 1–10000 | 200 | P | platform | this slice (`in` cap, R15) | `RC/query/FilterCondition.java:101` |
| `cache.system-collections.max-entries` | integer 100–1000000 | 10000 | P | platform | this slice's cache (C20) | `W/cache/WorkerCacheManager.java:53-54` |

kn-acceptance (Q1): `api/tests/records/record-crud.spec.ts` and `list-query.spec.ts` with the
`@contract` tag; the tag removed from the 35 router-golden replays; `kn/api/` gains this
slice's Kelta Next files.

## 8. Docs to update

- kn-core `CLAUDE.md`: the `core-api` and `core-query` crates, the Request contract, how to add
  a static route (and that collections need none), how to bind an access hook, and the golden
  suites (`cargo insta review`).
- kn-core `docs/query.md` (new): the list grammar, operators and their SQL, clamps and their
  settings, the cascade order, the cache and its eviction.
- kn-core `docs/errors.md` (new): the envelope and the code table, with how to add a code.
- `inventory/features.yaml`: the five rows list this spec's tests (§6); `core.query.record-crud`
  drops `router-golden:child_*` and the `include` goldens (Phase 2 rows own them);
  `core.query.error-envelope` notes the two new codes and `source.parameter`;
  `core.query.system-collection-cache` notes "config kind only, evicted by `ConfigChanged`".
  The rows turn green when this slice is built.
- `specs/p1/README.md`: row 08 links this spec (this PR).
- kn-acceptance `api/README.md` → The @contract tests: the new table after Q1.
- This status line.
