# Record queries

The record API's list grammar, how it becomes SQL, its limits and the delete cascade
(spec p1/08 R8–R18, C9–C22). Code: `crates/core-query` (grammar, SQL, engine, cascade) and
`crates/core-api` (the routes, the documents). Errors are in [`errors.md`](errors.md).

## Routes

One route shape serves every collection, system or user (no per-collection routes):

| Method | Path | Does |
|---|---|---|
| `GET` | `/{slug}/api/{collection}` | list (the grammar below) |
| `POST` | `/{slug}/api/{collection}` | create (`201`, `ETag`) |
| `GET` | `/{slug}/api/{collection}/{id}` | get by id, or by the display field when it is unique and required (R6) |
| `PUT`, `PATCH` | `/{slug}/api/{collection}/{id}` | the same partial update (R4, R21) |
| `DELETE` | `/{slug}/api/{collection}/{id}` | delete (`204`), with the cascade below |
| `GET` | `/{slug}/api/{collection}/{id}/_history` | the record's metadata versions, newest first (a read) |
| `GET` | `/{slug}/api/{collection}/{id}/_history/{version}` | one version (a read) |
| `GET` | `/{slug}/api/{collection}/{id}/_diff?from={n}&to={n\|current}` | the tracked attributes that differ (a read) |
| `POST` | `/{slug}/api/{collection}/{id}/_revert` | writes a version's snapshot as an update (an update) |

A static route wins over the parameter at the same segment, so `/api/me/…` never reaches a
record handler, and a collection whose name is also a static route's first segment
(`collections`, with `/api/collections/_define`) needs no extra route: the router falls back to
`{collection}` when the static branch has no match. A name that a static `/api/` segment, a
kn-protocol `public-api/api-prefixes.yaml` segment or a module prefix reserves cannot be a
collection: `_define` refuses it, and `migrate`'s `check-reserved-collection-names` step fails
on an existing one. A path no route serves is `404 NOT_FOUND` (`No handler for <METHOD>
<path>`); a method its path does not serve is `405 METHOD_NOT_ALLOWED`.

`GET /{slug}/api/tenants` and `GET /{slug}/api/tenants/{id}` are not record routes: core-authz
serves a static view of the URL's tenant (`name`, `slug`) to any caller the edge vouches for,
signed in or not (a `tid`-only assertion is enough; no assertion is `401`), so a login page can
show it. Another id is `404`; query parameters are ignored. `tenants` is read-only through
this API (spec p1/06 C2, X5): `POST /{slug}/api/tenants` and `PUT`, `PATCH` or `DELETE
/{slug}/api/tenants/{id}` answer `403 READ_ONLY_COLLECTION` to every signed-in caller, platform
admins included, before the body is read. Tenants change through `/{slug}/api/admin/tenants`.

## Who may call

`serve` mounts the routes with `core_authz::RecordGate`. A caller without `sub` is `401` on
every record collection. A signed-in caller whose user is missing or not `ACTIVE` is `401`. The
gate reads the caller's platform-admin grant in its own `PlatformTx` before the request's
transaction opens, so a record request holds one pooled connection at a time: with the grant
read inside it, as many concurrent requests as the pool has connections each waited for a
second one until the acquire timeout (`503 DATABASE_BUSY`). A
collection's `readPermission` (list, get) or `writePermission` (create, update, delete), when
set, needs one of the listed system permissions of the caller's profile, else `403 FORBIDDEN`.
Every write path checks `writePermission` again in the pipeline (the stage 1a hook
`collection-permission`), so nested writes and `_define` keep the rule.

## Request order

Every record request runs these steps in order; the first that fails answers:

1. route (`404` / `405`);
2. the assertion and the URL's tenant (`401`, `404 TENANT_NOT_FOUND`), by the gate;
3. the tenant's settings view;
4. the transaction: `TenantTx` for a write, `REPEATABLE READ READ ONLY` for a read; the caller
   is read in it;
5. the collection: a system collection, else an active user collection from the registry, or
   the database when the registry has not caught up (`404` otherwise);
6. read-only (`READ_ONLY_COLLECTION`, writes only);
7. the access stage of the gate (`403 FORBIDDEN`), before anything in the request is parsed;
8. the content type of a write (`415`);
9. the body or the query parameters (`400`);
10. the operation (for an update or delete: the record, then `If-Match`, then validation);
11. the definition version check, the commit with the outbox, and the local echo.

The whole request runs under `api.request-timeout-seconds`: past it, the answer is `503
QUERY_TIMEOUT` and nothing commits.

### Definitions that change under a request (C21)

A user collection carries the definition version it was resolved with. After the operation the
engine reads the stored version in the same transaction; a different version (or a `42703` /
`42P01` from the table) makes the attempt stale, and the handler retries once, reading the
definition from the database (with `FOR UPDATE` for a write). A `400` of a user collection is
checked the same way before it is answered, so a field added a moment ago on another pod is
not refused. A second stale attempt is `503 DATABASE_BUSY`. The metrics
`kn.records.attempts` and `kn.records.retries` count both.

## The list grammar

| Parameter | Form | Notes |
|---|---|---|
| `filter[<field>][<op>]` | `filter[name][eq]=Acme` | ANDed; the last value of a repeated key wins |
| `filter[<field>]` | `filter[name]=Acme` | shorthand for `eq` |
| `sort` | `sort=-name,createdAt` | `-` is descending; default order `createdAt`, then `id` |
| `fields[<collection>]` | `fields[accounts]=name,slug` | sparse fieldset; a bracket for another type is ignored |
| `page[number]`, `page[size]` | `page[number]=2&page[size]=50` | unparsable is the default; see clamps |
| `include` | any | `400 INVALID_QUERY` in Phase 1 (C33) |

Filterable and sortable fields are the collection's served fields plus `id`; a server-only
field is unknown (C15). Every list sorts by `id` last, so pages are stable (C9).

### Operators

| Operator | Aliases | Applies to (storage type) | SQL |
|---|---|---|---|
| `eq`, `neq` | `equals`, `not_equals` | every type but vector and bytes | `=`, `<>` (`neq` never matches null) |
| `in` | `any` | as `eq` | `IN (…)`; values split on commas and repeats, trimmed, deduplicated, at most `query.filter.in-max-values` |
| `isnull` | | every type | `IS NULL` / `IS NOT NULL`; takes `true`, `false`, `1`, `0` in any case |
| `gt`, `gte`, `lt`, `lte` | `greater_than`, `greater_than_or_equal`, `less_than`, `less_than_or_equal` | integer, float, decimal, date, date-time, string, text | `>`, `>=`, `<`, `<=` |
| `contains`, `starts`, `ends` | `starts_with`, `ends_with` | string, text, JSON (as text) | `LIKE` with `%` and `_` escaped (C10) |
| `icontains`, `istarts`, `iends`, `ieq` | | as `contains` | `LOWER(col) LIKE LOWER($n)` (C11) |

An operator that does not fit the field's type is `400` (R14a); `id` is a UUID. A many-valued
column takes only `isnull`. A value is coerced to the field's type before the query (`400` with
the expected form otherwise, C12); a non-UUID value for `id` or a reference matches nothing
(C17). Every value is a bound parameter: no request byte reaches the SQL string (C19a; the
`clippy.toml` `disallowed-methods` entry for `Expr::cust*` keeps it so).

### Clamps (settings)

| Setting | Default | Does |
|---|---|---|
| `query.page-size.default` | 20 | the page size when none is named (clamped to the maximum) |
| `query.page-size.max-http` | 200 | the largest page over HTTP; above it the size is clamped and `meta.requestedPageSize` / `meta.pageSizeClamped` say so |
| `query.page-size.max-internal` | 1000 | the largest page for an internal caller |
| `query.filter.in-max-values` | 200 | the most values one `in` filter may name |
| `query.cascade.max-records` | 10000 | the largest delete cascade |
| `api.request-timeout-seconds` | 25 | the request deadline |
| `api.retry-after-seconds` | 1 | `Retry-After` on every `503` |

A page past the last answers an empty `data` without running the page query (R9).

### Reading in one snapshot (C30)

A list runs its count and its page in one `REPEATABLE READ READ ONLY` transaction, so the total
and the page agree.

### Collation (X10)

Every database runs collation and ctype `C` (`kn_db::migrate` refuses another): text sorts and
compares by byte, upper case before lower case, accented letters after ASCII.

## Documents

A record is a JSON:API resource (`core_metadata::resource`, spec p2/40): every served field but
a reference is an attribute; a reference is a relationship only (`{"data": {"type", "id"}}` or
`null`, D6), `createdBy` / `updatedBy` included (to `users`); `links.self` is
`/{slug}/api/<collection>/<id>`. Times are RFC 3339 UTC with microseconds (C32). A list adds
`meta.page` (`number`, `size`, `total`, `totalPages`; `requestedSize` and `clamped` when the
size was over the maximum, D5) and `links` (`self`, `first`, `last`, `prev`, `next`) that keep
the request's parameters, percent-encoded (rule 10, D8). Links are path-absolute with the tenant
slug (`/{slug}/api/…`, kn-jsonapi `LinkBuilder`). Every answer is `application/vnd.api+json`
with `jsonapi: {"version": "1.1"}`; kn-jsonapi's negotiation answers `406` and `415` and refuses
a query parameter the route does not admit (`400`) before the handler runs.

A write takes a JSON:API document only (`core_api::body`): `data.type` must be the collection
(`409 TYPE_CONFLICT`), a create sends no `data.id` (`403 CLIENT_ID_UNSUPPORTED`), a `PATCH`
sends the URL's id (`409 ID_CONFLICT`, `400` without one); a reference is written only as
`data.relationships.<f>.data` (an attribute is `400` at `/data/attributes/<f>`). A create
answers `201` with `Location` equal to `links.self`; a delete `204`. Audit fields come from the
caller.

## Optimistic locking (R29, R30, C5–C7)

The `ETag` of a record is `"` + base64url (no padding) of its served `updatedAt` + `"`. Every
`GET` of one record and every write answer carry it. `If-Match` on `PATCH` and `DELETE`:
a missing record is `404` first, then a tag other than the current one is `409 STALE_WRITE`
(before the body is validated), then the body is validated; `*` and a blank value skip the
check. The record is locked (`FOR UPDATE`) before the tag is compared, so two writes with the
same tag cannot both commit. `updatedAt` strictly increases on every write (microseconds).

## History (spec p1/03 → History contract)

Only `config` collections keep versions (spec p1/03 C11); every other record's `_history` is
`404`. The history routes run the same request order: `_history`, `_history/{version}` and
`_diff` as a read of the collection, `_revert` as an update. Versions stay readable after the
record is deleted. A version that does not exist (or a version segment that is not a number from
1) is `404` `Version '<n>' of record '<id>' not found in collection '<name>'`. `_diff` needs
`from` (a version) and `to` (a version or `current`); a missing or malformed one is
`400 INVALID_QUERY` naming the parameter. Its resource is `metadata-diffs` with id
`<recordId>:<from>:<to>`. `_revert` takes `{"data": {"type": "metadata-reverts", "attributes":
{"version": n}}}`, writes the snapshot through the pipeline as the caller (leaving out audit,
server-only, system-maintained and immutable fields, and fields the collection no longer has),
and answers the record with its new `ETag`; a revert to the current state writes nothing; a
deleted record is `404`. A platform-set attribute (`collections.path`, `currentVersion`) is
system-maintained, so a revert never resends it.

## Relationship pointers (spec p1/07 C22)

An error about an attribute the body sent under `data.relationships` points at
`/data/relationships/<f>`; the same attribute sent under `data.attributes` or flat points at
`/data/attributes/<f>`.

## The delete cascade (C22)

Deleting a record first collects, breadth first over every active user collection that
references the deleted collection: `MASTER_DETAIL` children are deleted (recursively, each
once), and `LOOKUP`s that point at a deleted record are cleared. Past
`query.cascade.max-records` the delete is `409 CASCADE_TOO_LARGE` with `meta.counts` and
nothing is deleted. Then it locks every collected record in `(collection, id)` order, clears the
lookups (each a `record.updated` stamped with the caller), deletes the children deepest first
(each a `record.deleted`), and deletes the record, all in the request's transaction. System
tables that reference a user record keep their own delete guards; a foreign key that still
refuses is `409 REFERENCED_RECORD`.
