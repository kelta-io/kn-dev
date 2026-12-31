# Record queries

The record API's list grammar, how it becomes SQL, its limits and the delete cascade
(spec p1/08 R8–R18, C9–C22); `include`, the read scope and `_aggregate` (spec p2/03); search
(spec p2/32, below). Code: `crates/core-query` (grammar, SQL, engine, cascade),
`crates/core-api` (the routes, the documents) and `crates/core-search` (search). Errors are in [`errors.md`](errors.md).

## Routes

One route shape serves every collection, system or user (no per-collection routes):

| Method | Path | Does |
|---|---|---|
| `GET` | `/{slug}/api/{collection}` | list (the grammar below) |
| `POST` | `/{slug}/api/{collection}` | create (`201`, `ETag`) |
| `GET` | `/{slug}/api/{collection}/_aggregate` | counts and measures per group (below) |
| `GET` | `/{slug}/api/{collection}/{id}` | get by id, or by the display field when it is unique and required (R6) |
| `PUT`, `PATCH` | `/{slug}/api/{collection}/{id}` | the same partial update (R4, R21) |
| `DELETE` | `/{slug}/api/{collection}/{id}` | delete (`204`), with the cascade below |
| `GET` | `/{slug}/api/{collection}/_history` | a user collection's versions across records, newest first (an all-row read, spec p2/30 C15) |
| `GET` | `/{slug}/api/{collection}/{id}/_history` | the record's versions, newest first and paged (a read) |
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
   then the name scan of spec p2/24: a hidden field in `filter`, `sort`, a group, a measure or
   `include` is `403`, one error per parameter, ahead of the grammar's `400` (`docs/authorization.md`);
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
| `fields[<collection>]` | `fields[accounts]=name,slug` | sparse fieldset; without `include` a bracket for another type is ignored |
| `page[number]`, `page[size]` | `page[number]=2&page[size]=50` | unparsable is the default; see clamps |
| `page[after]`, `page[size]` | `page[after]=&page[size]=200` | a cursor page (below); never with `page[number]` |
| `include` | `include=region,contacts.notes` | relationship paths (below); also on a get; `400` on every other route |

Filterable and sortable fields are the collection's served fields plus `id`; a server-only
field is unknown (C15). Every list sorts by `id` last, so pages are stable (C9), in the direction
of the last explicit key (kn-dev spec ops/db-query-load B3): `sort=-createdAt` is `created_at DESC,
id DESC`. The default order and `±createdAt` read every user table's `co_<t>` index
(`(tenant_id, created_at, id)`) with no sort step.

### Cursor pages (kn-dev spec ops/db-query-load C1–C4)

A list opts in with `page[after]`: `page[after]=` is the first page, and each page's `links.next`
carries the next cursor while a row may follow (the query fetches `page[size] + 1` rows). No
`meta.page.total`, `number` or `totalPages` and no `links.last` or `prev`: counting is the cost a
cursor avoids. `meta.page` is `{size}` with `requestedSize` and `clamped` as on number pages. The
order is the default one, or a `sort` of `createdAt` and `id` keys only (`id` ends it; each key
`±`). The cursor (`core_query::cursor`) is base64url JSON naming the collection, its definition
version, the order and the last row's `created_at` and `id`; the next page is a keyset condition
(a row comparison when every key has one direction). `400 INVALID_QUERY` at `page[after]` for any
other sort, with `page[number]`, with an `ancestorsOf` walk and no sort, for a malformed cursor,
or for a cursor of another collection, order or definition version, and off the HTTP routes.

### Operators

| Operator | Aliases | Applies to (storage type) | SQL |
|---|---|---|---|
| `eq`, `neq` | `equals`, `not_equals` | every type but vector and bytes | `=`, `<>` (`neq` never matches null) |
| `in` | `any` | as `eq` | `IN (…)`; values split on commas and repeats, trimmed, deduplicated, at most `query.filter.in-max-values` |
| `isnull` | | every type | `IS NULL` / `IS NOT NULL`; takes `true`, `false`, `1`, `0` in any case |
| `gt`, `gte`, `lt`, `lte` | `greater_than`, `greater_than_or_equal`, `less_than`, `less_than_or_equal` | integer, float, decimal, date, date-time, string, text | `>`, `>=`, `<`, `<=` |
| `contains`, `starts`, `ends` | `starts_with`, `ends_with` | string, text, JSON (as text) | `LIKE` with `%` and `_` escaped (C10) |
| `icontains`, `istarts`, `iends`, `ieq` | | as `contains` | `LOWER(col) LIKE LOWER($n)` (C11) |
| `ancestorsOf`, `descendantOf` | | a `hierarchical` self lookup only (kn-dev spec p2/42) | `id IN (WITH RECURSIVE …)`: see Trees below |

A field whose type names a codec (`RICH_TEXT`: a `rich-text.v1` document, kn-dev spec
ops/ui-portability Q2) takes `isnull` only; search matches its text instead.

An operator that does not fit the field's type is `400` (R14a); `id` is a UUID. Native many-string
columns use the p2/15 matrix below. A value is coerced to the field's type before the query (`400` with
the expected form otherwise, C12); a non-UUID value for `id` or a reference matches nothing
(C17). Every value is a bound parameter: no request byte reaches the SQL string (C19a; the
`clippy.toml` `disallowed-methods` entry for `Expr::cust*` keeps it so).

### Relative values (kn-dev spec p8/18)

The list grammar takes literals only. A stored filter (a `list-views` row's `filters`, a
`ui-hierarchies` level's `filter`, `kn.record-list`'s `fixedFilters`) may also hold a
`relative-value.v1` token: `{"$user": "id"}`, `{"$today": "<duration>"}` or
`{"$now": "<duration>"}`. The server checks where it stands (`core_views::relative`, shared by
core-authz `list_views` and core-metadata `hierarchies`): `$user` on a lookup to users with `eq` or
`neq`, `$today` on a date or date-time field and `$now` on a date-time field with `eq`, `neq`,
`gt`, `gte`, `lt` or `lte`; never as an `in` item; a duration of at most 100 years with no
fractions (no time units in `$today`). Anything else is `400 invalidToken` at the value. A list
view's token is checked with a stand-in literal through the list grammar, so its operator and
field are judged as any filter's.

The client binds a token when it reads (kn-ui-core `relative`, mirrored by `@kn/blocks`
`relative.ts`): `$today` on a date field is the reader's date in their zone (`YYYY-MM-DD`), on a
date-time field the instant that date starts, in UTC; `$now` the instant in whole seconds. So the
server never sees a token in `filter[…]`; a request that sends one is an ordinary invalid value.

### Clamps (settings)

| Setting | Default | Does |
|---|---|---|
| `query.page-size.default` | 20 | the page size when none is named (clamped to the maximum) |
| `query.page-size.max-http` | 200 | the largest page over HTTP; above it the size is clamped and `meta.requestedPageSize` / `meta.pageSizeClamped` say so |
| `query.page-size.max-internal` | 1000 | the largest page for an internal caller |
| `query.filter.in-max-values` | 200 | the most values one `in` filter may name |
| `query.cascade.max-records` | 10000 | the largest delete cascade |
| `query.include.max-depth` | 3 | the most segments of one include path (platform) |
| `query.include.max-paths` | 10 | the most include paths, prefixes counted (platform) |
| `query.include.max-resources` | 5000 | the most resources `included` may hold (`400 INCLUDE_TOO_LARGE` past it) |
| `query.aggregate.max-group-by` | 3 | the most `groupBy` fields (platform) |
| `query.aggregate.max-groups` | 1000 | the most groups (`400 AGGREGATE_TOO_LARGE` past it) |
| `query.aggregate.avg-scale` | 6 | the digits an average is rounded to (half-even) |
| `query.hierarchy.max-depth` | 32 | the most steps of an `ancestorsOf` or `descendantOf` walk (`meta.truncated` past it) |
| `api.request-timeout-seconds` | 25 | the request deadline |
| `api.retry-after-seconds` | 1 | `Retry-After` on every `503` |

A page past the last answers an empty `data` without running the page query (R9).

### Reading in one snapshot (C30)

A list runs its count and its page in one `REPEATABLE READ READ ONLY` transaction, so the total
and the page agree.

### Collation (X10)

Every database runs collation and ctype `C` (`kn_db::migrate` refuses another): text sorts and
compares by byte, upper case before lower case, accented letters after ASCII.

### Declared keys of a defined-values field (kn-dev spec p10/11 R34)

A `DEFINED_VALUES` field names up to 8 `filterKeys` in its config, each with a type. For each,
`filter[<f>.<key>][<op>]` and `sort=<f>.<key>` work with the operators of that type
(`core_query::grammar::defined_member`), compiled to `((<f>) #>> '{values,<key>}')` with the
type's cast: `bigint`, `numeric`, `double precision`, `boolean`, and for text, a date and an
instant plain text (a cast to `date` is not immutable, so an index cannot hold it; ISO dates order
as text). The same expression is the field's expression index (`kn_db::DdlOp::CreateExpressionIndex`,
made with the field by `core_storage::plan::field_objects`, found by reconcile). A key outside
`filterKeys` is `400 INVALID_QUERY`; a key the caller may not read is hidden like a hidden field
(`grammar::hidden_names`). Cursor pages order by `createdAt` and `id` only, so a sort on a key
takes number pages. An in-memory evaluation (realtime) reads the key from the image's `values`.

## Wire ids in the grammar (kn-dev spec p10/09 R23)

`filter[id]`, a reference field's filter and a hierarchy operator's start take the wire id of the field's own or target collection (`<prefix>_<22 characters>`). `core_query::grammar::IdRule` decodes it; a value of another prefix, a bare UUID or a malformed one is `400 INVALID_QUERY` with `meta.reason` and `meta.expectedPrefix`. A plain `UUID` field keeps bare UUIDs (R16).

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

## Protected fields (spec p2/21)

An `encrypted` field is served after it opens in the response projection, never earlier: no filter,
sort, group, aggregate or lookup reads it (`Field '<name>' is encrypted and cannot be queried`), and
its `x-kn-operators` is empty. A `secret` field is write-only: no read serves it, and to the query
grammar it is an unknown field. On a write, a supplied value leaves the body before any clone or
hook; omitted, the stored bytes stay; `null` clears it unless required. A value that does not open
is left out and named in the resource's `meta.unavailableFields`, on get, list, include and a write
response; one altered row does not fail a page. History snapshots hold no protected field, and a
revert leaves them as they are.

## The read scope (spec p2/03 → Access contract)

The access stage answers a read with a `core_query::ReadScope`: the rows (`AND`ed conditions;
none until slices 14 and 25) and the field set (every served field until slice 24) the caller
may read. Only `core_authz::read_scope` makes one (`ReadScope::from_access_stage`; a test reads
every crate's sources for another caller), and every read path builds its SQL from it: the
list, the get, each include level, the aggregate and the realtime socket. Denied is `401` for an
anonymous caller, else `403 FORBIDDEN`, on a primary read; on an include level it drops that
level (below). Test gates build scopes with the `testing` feature's constructors.

A scope may serve a `JSON` field **reduced** to some of its members (`ReadScope::with_reduced`,
kn-dev spec p3/12 C6: a run's `trigger` as `{"type"}`): the projection keeps only those members,
and naming the field in `filter`, `sort`, `groupBy` or a measure is the hidden-name `403`. A scope
that admits a polymorphic reference keeps its type field selected, so the linkage names its type,
and serves the type field as an attribute only when its field set admits it.

**The record scope** (kn-dev spec p3/12 C6): when the access stage refuses a list or an aggregate
and the gate names a record pair for the collection (`Gate::record_scope_of`: `flow-runs`'
`collection` and `record`), a request naming one record by exactly one `eq` value of each is read
through `Gate::record_scope` instead (`core_api::record_scope`): another operator, a repeat or a
list is `400 INVALID_QUERY` at the parameter; the record's read gate runs first; the two filters
leave the parsed parameters (the scope holds them) and stay in the page links and the aggregate's
`links.self`. See `docs/flows.md`.

## Including related resources (`include`)

`include` names relationship paths of the primary collection, comma-separated, each a
dot-separated chain of relationship names (JSON:API 1.1 → Inclusion of Related Resources):

- **To-one**: a reference field (`region`, `createdBy`) by its field name. A reference by key
  (a `STRING` field naming a platform resource) is not a relationship.
- **To-many**: a reference field's `inverseName` on its target (below): `contacts` on
  `accounts` when `contacts.account` has `"inverseName": "contacts"`.

`core_query::include` runs the contract's steps: parse (prefixes added, duplicates once, an
empty segment `400`), the limits (`query.include.max-paths`, `max-depth`), the plan (each
segment resolved on its collection; an unknown name, a collection name, a relationship outside
the read scope's field set: `400 INVALID_QUERY` on `include`), the fieldsets, then one
statement per level. Each level calls the access stage for its target collection; denied drops
the level and every level under it, runs no query, gives the to-many relationship no `data`,
and never fails the request. An admitted level's statement is `… WHERE <tenant> AND <column> =
ANY($ids) AND <the read scope's conditions>`, the ids one bound array (to-one ordered by `id`,
to-many by the child column, then `createdAt`, `id`), in the request's read snapshot.

- `included` is present whenever `include` was sent (`[]` when nothing is related); each
  `(type, id)` appears once across `data` and `included`.
- Each resource reached through a to-many relationship gets `relationships.<name>.data`, in the
  child list's order; every record also has `links.related` for each to-many relationship
  (`/{slug}/api/<child>?filter[<field>][eq]=<id>`), with no `data` unless included.
- `fields[<type>]` applies to resources in `data` and `included`; with `include`, a bracket for
  a type not in the document is `400`. An included resource is limited to its read scope's
  field set too.
- Past `query.include.max-resources` new resources the request is `400 INCLUDE_TOO_LARGE`; a
  to-many level fetches at most the room left plus the rows of its type already held, plus one,
  so it never reads an unbounded set. Nothing is truncated.
- A level's statement that fails fails the request (no answer without its included
  resources).

There are no sub-resource routes: `/{slug}/api/{parent}/{id}/{child}` is `404`; the related
link is a list query.

### Inverse names

`fields.inverseName` (column `inverse_name`; `reference.inverseName` in a package or `_define`)
names the to-many relationship a reference field gives its target. It is a relationship name
(the field-name rules, `links` reserved), only on a reference field, unique on the target
against its field names and the other inverse names, and not allowed on a tenant field whose
target is a system collection (a package field may). It can be set, changed or cleared at any
time (no DDL). The registries derive each collection's to-many list: system collections when
the package registry is built, user collections from the `UserCollections` snapshot at resolve
time, which only the `ConfigChanged` handler replaces (rule 3). Core's package seeds
`collections.fields` and the three `profiles` permission lists.

## Aggregates (`_aggregate`)

`GET /{slug}/api/{collection}/_aggregate` answers a `record-aggregates` resource
(`core_query::aggregate`, `core_api::jsonapi::aggregate`):

**At an org node** (kn-dev spec p9/05 R9): the list's access stage adds the binding's reach to the
scope, so the one `GROUP BY` statement, a hierarchy walk and time buckets count only the records
in reach. A `root` system collection is refused in the access stage (`403
ORG_NODE_NOT_ENFORCED`).

| Parameter | Form | Notes |
|---|---|---|
| `filter[…]` | as the list | the list's grammar and the read scope's conditions |
| `groupBy` | `groupBy=status,region` | optional (one group over every matching row without it); at most `query.aggregate.max-group-by` |
| `sumOf`, `avgOf` | `sumOf=amount` | number fields |
| `minOf`, `maxOf` | `minOf=name` | fields `gt` applies to |

One `SELECT … GROUP BY` per request, every value bound: each group is one `jsonb` object
(`count`, the keys, the measures). Groups order by count descending, then the keys ascending
(text by byte, `NULL` last); `NULL` is a group. More than `query.aggregate.max-groups` groups is
`400 AGGREGATE_TOO_LARGE`. An average is computed as `numeric` and rounded half-even to
`query.aggregate.avg-scale` digits. A reference key is the target's id. The resource's
`links.self` is the canonical request (parameters sorted by name, field lists as sent); its id
is the first 16 bytes of the SHA-256 of that link, in hex; `relationships.collection` names the
`collections` record. A repeated field in a list counts once.

**Money** (kn-dev spec p10/03 R25, R28): `sumOf`, `minOf` and `maxOf` of `<field>.amount` answer a money
object `{amount, currency}` per group, from the exact `bigint` sum; the currency is the group key's
`<field>.currency`, a fixed field's code, or the request's pin (`filter[<field>.currency][eq]`), and an
open one is `400 INVALID_QUERY` with `meta.code moneyCurrencyOpen`. `avgOf` is rounded once to the
currency's exponent by the setting `query.aggregate.money-rounding` (seeded `HALF_EVEN`). `groupBy=<field>`
and `groupBy=<field>.amount` are `400 INVALID_QUERY`. The `record.aggregate` flow tool takes the same rules.

### Ledgers (kn-dev spec p10/04 R20-R23)

A ledger's balances are `_aggregate`: `groupBy=account,<dimension>,amount.currency&sumOf=amount.amount`
with `filter[effectiveDate][lte]=<asOf>` (`core_query::aggregate`). A list of a ledger takes
`runningBalance=<currency>` (`core_query::running`, `running.rs`): each entry also carries
`meta.runningBalance`, the sum of the amounts of the entries the filter matches up to and including it
in the fixed order `(effectiveDate, postedAt, entryGroup, line)`; it is one sea-query window over the
filtered set, bounded by `ledger.running-balance.max-rows` (`400 ledgerRunningTooLarge`), and needs the
currency and the account pinned (`400 ledgerRunningScope`). It is a read of the caller's reach.

### Time buckets (kn-dev spec p2/43 R1–R8)

`timeBucket` (`minute`, `hour`, `day`, `week`, `month`, `quarter`, `year`, `auto`) buckets the
first `groupBy` field, a `DATE` or `DATETIME`; `timeZone` (IANA or `UTC`, default `UTC`; ignored
and echoed `null` on a `DATE`) is admitted only with it. Both bounds on that field are required
(`gte`/`gt` and `lt`/`lte`). `core_query::aggregate::buckets` computes the bucket starts in Rust
with jiff (`Calendar`: zone and `calendar.week-start`; a DST gap starts at the first instant after
it), checks their count and the filled group count against `query.aggregate.max-groups` before
any read (`400 AGGREGATE_TOO_LARGE`), and sends them as bound thresholds: the SQL groups by
`width_bucket(<field>, ARRAY[…])`, so the database does no calendar arithmetic. The answer is
filled (every bucket once per combination of the other keys that occurs, `count` 0, measures
`null`) and ordered by bucket, then the other keys. `auto` takes the smallest unit of the ladder
with at most `query.aggregate.auto-max-buckets` buckets; the attributes echo `timeBucket` (never
`auto`) and `timeZone`. Both are in the canonical `links.self` and id. The date range vectors of
kn-protocol `ui/conformance/date-range/` run against the same calendar
(`buckets::tests::matches_date_range_vectors`), so "this week" and a week bucket agree.

## Metrics (kn-dev spec p8/09)

A metric is a row of the config type `metrics` (`metadata/system/collections/metrics.json`): one
user collection, a measure (`count`, `sum`/`avg`/`min`/`max` of a field, or one `ratio` of two of
those), a base filter of literals, an optional `timeField`, declared `dimensions`, a `format` and a
`goodDirection`. Only setup readers read the rows (`VIEW_SETUP`); everyone else reads the projection
below.

**At an org node** (kn-dev spec p9/05 R10, R11): the routes bind the caller's node, so the
catalog and a metric are decided at that binding (`self`), and every result and driver is an
`_aggregate` read through the scope with the reach (`reach`): a record out of reach counts
nowhere, and a dimension label it would read is the referenced id.

- **The write check** is `core_authz::metrics` (a stage hook bound in `wiring::bind`, and run again by
  `config_plan::compute_plan` for changed `metrics` items against the plan's end state, so a plan
  shows it before any apply):
  `422 METRIC_INVALID`, one error per problem with `source.pointer` into the item. The normalize hook
  `metric-format-default` fills `format` (`percent` for a ratio, else `number`).
- **The routes** are `kn-core/src/metric_definitions.rs`: `GET /{slug}/api/metric-definitions`,
  `/{name}`, `/{name}/results`, `/{name}/drivers`. Each request is one `begin_tenant_read`
  (`REPEATABLE READ READ ONLY`) transaction: the rows are read in it (no cache, so nothing to
  broadcast), the metric's collection gets one `core_api::read_decision_in`, and every read is
  `core_api::aggregate_read` (the `_aggregate` route's own preparation: refused, guest and hidden
  names, the parse, `hierarchy::bind`) then `Engine::aggregate`. Reference labels take one decision
  per referenced collection in the same transaction and `Engine::labels`. No SQL of their own.
- **The query logic** is `core_query::metrics` (pure, over the `Reads` trait): `ask` checks the
  parameters (anything else is `400 INVALID_QUERY` with `source.parameter`), `range` resolves the
  `kn-protocol/ui/date-range-presets.json` presets (the link `core-query/date-range-presets.json`,
  tested on `ui/conformance/date-range/`), `previous` and `previous-year`; `results` pairs buckets by
  position and keys by value, checks `query.aggregate.max-groups` on each read and on the union, and
  serves bucket keys as instants in `timeZone`; `drivers` ranks each dimension's values by
  `abs(delta)` (at most `2 × query.metrics.max-driver-dimensions` reads; `count` and `sum` only).
- **Visibility** (R7, R8): a metric is listed, and answers, only when it is active, its collection
  reads for the caller, and every field it names is admitted by the caller's scope; otherwise
  `404 METRIC_NOT_FOUND`. The base filter and a ratio side's filter are never served.
- **Settings**: `query.metrics.max-dimensions`, `query.metrics.max-driver-dimensions`,
  `query.metrics.drivers-top`; every other bound is `_aggregate`'s.
- **R1a**: the migrate step `check-system-name-collisions` (before `load-core-metadata-package`) and
  serve's startup task `system name collisions` refuse a tenant whose user collection has the name of
  a system collection of the package (`kn-core/src/collections.rs`).

## Reports (kn-dev spec p11/01)

A report is a definition (`report.v1`): one to eight datasets, each a table of groups, a list of
records or a blend of other datasets. `POST /{slug}/api/report-checks` says whether one is sound and
`POST /{slug}/api/report-previews` runs it. Neither stores anything, both need `CREATE_REPORTS`, and
both work as the caller. The format, the problems and the result are kn-protocol's
(`openapi/core/reports.yaml`, `schemas/reporting/`).

- **`core-reporting`** has no I/O. `model` reads the definition; `check` is the only checker and the
  only maker of a `Sound` definition, which is all `run` takes; `access::resolve` is the one place a
  name becomes a field, so a hidden, a closed and a missing name read alike; `plan` lists the
  statements; `shape`, `calc` and `blend` make the table from grouped rows. No binary float anywhere.
- **`core_query::report`** is the SQL. A `Relation` is a root and the references followed from it, and
  each part is a `Scoped` (collection and `ReadScope`): a subselect with its own row conditions,
  left-joined on `id`. The report's filter stands outside those subselects, so it can only narrow
  them. There is no way to join a collection without a scope.
- **A related record out of the caller's scope** keeps the root row and falls in one group, "No
  access"; a condition on it never holds, `neq` and `isnull` included. A field the caller cannot read
  is removed and counted in `hidden`; in a filter, sort or limit it stops the dataset (`refused`).
- **Totals come from the records.** `GROUPING SETS` compute rows, subtotals and totals in one
  statement, so an average or a median of a total is right. A median is exact: the mean of two
  `percentile_disc` values, never Postgres's interpolating function, which answers a binary float.
- **At most six statements per dataset**: the dates' extent, the first n groups, the groups, "Other",
  and the last two for the comparison. `top n` is picked by the database unless a calculation decides
  the order.
- **Limits**: `reports.max-groups` answers `tooLarge` and never a cut table; `reports.max-records`
  answers `more: true`; `reports.max-live-seconds` gives each statement what is left as its timeout,
  and the datasets that finished are served beside those that are `timedOut`.
  `reports.concurrency.*` bounds the runs at once per person and per tenant, in each process.
- **The routes** are `kn-core/src/reports.rs`: one `begin_tenant_read` snapshot for the whole run,
  one access decision per collection, then `core_reporting::run` over the statements (`Reads`).
- **Saved reports** (kn-dev spec p11/02) run through the same `run`: `reports::runs` for
  `POST /api/report-runs`, live or as the queue kind `core.report.run`. `core_reporting::page` makes what
  a reader sees of a definition, `layout` checks its blocks (or makes them), and `drill` turns a cell
  into a `records` data set: the data set's filter, the cell's keys and the value's own filter, so the
  list holds exactly what the figure counted (`drill::tests`, and `records_it::reports` against
  Postgres). `list` in its answer is the same condition in the list grammar, when that can say it.
- **Tests.** `authz_it::report_access::matrix_matches_the_list` compares every group with the records
  the same caller lists; run it after any change to a scope or to `report.rs`.
  `records_it::reports::postgres_equals_evaluator` compares random reports with a second reading in
  memory (`KN_REPORT_SEED` picks others). `records_it::reports::benchmark` (nightly) times five
  reports over a million records: `reports/p11/engine-benchmark.md`, rewritten with `KN_UPDATE_DOCS=1`.

## Trees (kn-dev spec p2/42)

A `LOOKUP` field marked `hierarchical: true` that references its own collection (`fields.hierarchical`,
migration `0114`; the field validator and the package check refuse it anywhere else) is a tree:

- `filter[<ref>][ancestorsOf]=<id>` matches the records on the path from the root to `<id>`'s
  parent; with no `sort` the list answers them root first (`core_query::sql::walk_order`, the
  depth subquery). `filter[<ref>][descendantOf]=<id>` matches every record below `<id>`. Neither
  matches `<id>` itself; a value that is no UUID matches nothing.
- Each walk is one recursive CTE (`core_query::hierarchy`: `kn_walk(id, parent, depth)`, `CYCLE id
  SET kn_cycle USING kn_path`) inside the list's or aggregate's statement, in the caller's
  `TenantTx`. The tenant predicate and the read scope's conditions are on the anchor and on every
  recursive step (`hierarchy::bind`, called by `core_api::records` after the parse), so an
  unreadable step ends the walk and an unreadable start answers nothing. A walk that was never
  bound matches no row (fail closed).
- The walk stops at `query.hierarchy.max-depth` steps (the tenant's effective value, at least 1).
  When rows lie beyond, the answer's `meta.truncated` is `true` (`Engine::truncated`, one `EXISTS`
  probe per walk); otherwise the member is absent. A cycle already in the data ends the walk.
- Any other field refuses both operators with R14a's `400 INVALID_QUERY` detail, and the
  operators are in the detail's accepted list. They apply to no storage type
  (`core_catalogs::filter::Family::Hierarchy`): the collection schema lists them only on a
  hierarchical field. `core_query::eval` cannot decide a walk, so a realtime event under such a
  condition is re-read.
- Writes: pipeline stage 7 (`core_metadata::hierarchy::check`, after picklists) refuses a
  hierarchical value that is the record itself or one of its descendants with `422
  HIERARCHY_CYCLE` at `/data/relationships/<ref>`. The check is one recursive read in the write's
  transaction, not narrowed by the read scope: a cycle through a row the writer cannot read is
  still a cycle.
- Child counts are `_aggregate?groupBy=<ref>&filter[<ref>][in]=<ids>` (C7): no tree member.

## Optimistic locking (R29, R30, C5–C7)

The `ETag` of a record is `"` + base64url (no padding) of its served `updatedAt` + `"`. Every
`GET` of one record and every write answer carry it. `If-Match` on `PATCH` and `DELETE`:
a missing record is `404` first, then a tag other than the current one is `409 STALE_WRITE`
(before the body is validated), then the body is validated; `*` and a blank value skip the
check. The record is locked (`FOR UPDATE`) before the tag is compared, so two writes with the
same tag cannot both commit. `updatedAt` strictly increases on every write (microseconds).

## History (spec p1/03 → History contract)

`config` collections keep versions in `record_version` (spec p1/03 C11), and user collections
with `trackHistory` on keep them in `data_record_version` (below); a system collection's other
records' `_history` is `404`. The history routes run the same request order: `_history`, `_history/{version}` and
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

**At an org node** (kn-dev spec p9/05 R12–R16): a record's `_history`, `_history/{version}` and
`_diff` answer only a record in the binding's reach, checked in the same transaction as the
versions are read (a record out of reach is `404`, as a missing one); history follows the
record when it or its node moves (§5 Q1). A system collection's history, the collection's
`_history` (an all-row read) and `_revert` are refused below the root (`403
ORG_NODE_NOT_ENFORCED`).

### Data history (spec p2/30)

Tracking is `collections.trackHistory`, read from the served definition; a request on an older
definition retries from the database. Each create, update and delete of a tracked record writes
one version in the record's transaction (`core_metadata::history::data`), so a version that
cannot be written fails the write. A no-op update writes none, and neither does a change to a
platform-derived field alone (`field-types.platformDerived`). Stored keys are field ids, and a
companion's is `<parent id>#<suffix>`, so a rename keeps its history and a new field reusing a
name matches nothing. Deleting a field removes its keys from every version; deleting a collection
removes its versions, after the drop's lock, so a writer in flight loses them too.
No snapshot holds the value of a server-only (so every tenant `secret`) or encrypted field, or of
its companion (C8). An encrypted field is in `changedFields` when the write supplied it, compared
with nothing (a resend of the same value writes a version; a supplied `null` on create does not
count); a secret never is, so an update of secrets alone writes no version.

A read runs in this order: the gate (no read is `403`), the record through the caller's scope,
then the versions, so a narrowed miss never reaches them. A live record of an untracked
collection answers an empty list. A deleted record has versions only for an all-row reader; for
a narrowed one it is the missing record's `404`. A malformed version is reported after the record
check, so it names no record the caller may not read. Projection (`history::data::project`) drops
hidden, inactive, unknown and ambiguous keys from `snapshot` and `changedFields` separately, and
applies C10: `createdAt` and `changedBy` follow `updatedAt` and `updatedBy` (`createdAt` and
`createdBy` on version 1), and are absent, not null, when hidden. `_diff` compares the projected
sides; a key one side lacks is no change. `_revert` of a data record is `404` before the body is
read. `GET /api/{collection}/_history` takes only `filter[recordId][eq]` and
`filter[changeType][eq]`; with `updatedAt` hidden it orders by record and version.

## Rollups (spec p2/27)

A rollup is a stored field of the parent. Stage 10c of a child's create, update or delete locks the
affected parents in id order (`FOR NO KEY UPDATE`), then aggregates in a **later statement**: writes
run in `READ COMMITTED`, and a statement that waited for the lock keeps the snapshot it began with.
The value is recomputed from the child rows, never by a delta, and an unchanged value writes nothing.
A rollup write changes neither `updatedAt` nor the `ETag`, makes no record version and emits one
`record.updated`. The delete cascade recomputes each surviving parent once and no deleted parent.
A filter takes the list grammar's operators on stored single-valued child fields. A reader sees a
rollup only with READ on the child and on every field it reads; the check is static, so the stored
value still counts rows an owner scope would hide from that reader.

## Derived values (kn-dev spec p8/16)

A derived field (`fields.derive`) is a stored column. Write stage 6c sets it on create, and on an
update when the body (after the module before-save hooks) supplies one of its sources: a field its
expression reads through formula fields, a lookup's `reference`, or a derived field this write
derived first. It is evaluated on the merged record in the tenant's `formula.time-zone` with the
request's one instant. A lookup reads its target record by id in the write's transaction with the
writer's read decision (a flow's run identity), once per (reference, id). Because the value is
stored, a derived field filters, sorts, aggregates and rolls up like any field; a FORMULA field
still does not roll up. Imports and migrations (`Actor::Platform` but the approvals writer) and the
cascade's lookup clear derive nothing.

## Formulas over related records (kn-dev spec p8/40)

A formula field's paths are read before the engine runs (`core_api::related`): one statement per
relationship path for a whole page, in the request's transaction, with the caller's own read scope on
the target, and only for the formula fields the response serves. Rows the response includes are
reused. Nothing is stored: a change to the target shows on the next read, and moves neither the
record's `updatedAt` nor its `ETag`. Settings: `formulas.related.max-depth` (2, at most 3),
`formulas.related.max-paths` (10 per collection's formula fields, and per its rules) and
`formulas.related.timeout-ms` (2000). A filter, sort or group does not take a formula field, with or
without a path. A list's `sort` takes a stored field one to-one relationship away.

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
(each a `record.deleted`), and deletes the record, all in the request's transaction. Each member
collection is served as the record routes serve it (`Engine::delete`'s `member_served`: the
bundle's to-many relationships and stamp), so the cascade authority meets the collection its
bundle holds; a member read bare would never match and the delete would answer `503 DATABASE_BUSY`
(DB test `authz_it::cascades`). System
tables that reference a user record keep their own delete guards; a foreign key that still
refuses is `409 REFERENCED_RECORD`.

## Native many-string filters (p2/15)

`MULTI_PICKLIST` stores ordered `text[]`, and is never sortable. Its generated field
`operators` metadata (also `schema.properties.<field>.x-kn-operators`) comes from the same
`core_catalogs::filter` matrix as the grammar. `PICKLIST` retains scalar string operators and
lexical sorting over machine values.

| Operator | Operand | Behavior |
|---|---|---|
| `isnull` | boolean grammar | Null/non-null |
| `contains` | one exact string | Exact element membership |
| `containsAny` | JSON string array | Array overlap; `[]` matches none |
| `containsAll` | JSON string array | Every operand is present; `[]` matches every non-null array |
| `eq`, `neq` | JSON string array | Ordered array equality/inequality |

Null matches no comparison, including `neq`. Membership operands may repeat with no extra
effect. No CSV splitting occurs in these operands, so machine values containing commas remain
exact strings. Invalid JSON/nonstring items, other operators and explicit array sort return
`400 INVALID_QUERY` with the request's `source.parameter`. SQL binds native arrays; memory
evaluation uses the same order/null semantics. The PostgreSQL integration matrix checks both
empty operands and null, as well as ordered equality and exact invalid-operand pointers.

## Search (spec p2/32)

| Method | Path | Does |
|---|---|---|
| `GET` | `/{slug}/api/_search?filter[text]=…&page[size]=n` | ranked hits across every readable user collection |
| `GET` | `/{slug}/api/admin/search-indexes` | coverage, failed counts and active jobs per collection (`CUSTOMIZE_APPLICATION`) |
| `POST` | `/{slug}/api/admin/search-reindexes` | enqueue a job for one collection, or all (`202`, `Content-Location`) |
| `GET` | `/{slug}/api/admin/search-reindexes/{id}` | one job |

**At an org node** (kn-dev spec p9/05 R5–R7, C1): each branch statement carries the binding's
reach inside it (beside every other condition of the scope), before ranking and the limit, so a
hit out of reach never takes a readable one's place. `search_document` has no node column: reach
is read from the live record, so a move needs no reindex. The admin routes stay `root-only`.

`_search` takes `filter[text]` once and `page[size]`; any other parameter is `400
INVALID_QUERY`, and the response is `Cache-Control: no-store`. A query longer than
`search.query.max-length` is `400`; one with no token, or shorter than `search.query.min-length`,
answers an empty page.

**What is indexed** (`core_model::search::indexable`, the one decision the indexer, the purge
and the query share): an active field of an active user collection, when it is the display field
or has `searchable: true`, its type stores `STRING` or `TEXT` (not computed), and its catalog
entry's `search` is `fulltext` or `exact`. A server-only, encrypted, `SENSITIVE` or `SECRET` field
is never indexed, whatever the setting. Each value becomes one row: tokens cut at
`search.index.max-field-bytes` (counted in `kn.search.truncated`), lowercased NFC; `fulltext`
under the tenant's `search.text-config`, `exact` under `simple` plus the value's alphanumerics as
one lexeme. A renderer `rich_text` value is indexed as its text.

**Admission.** One read transaction: each collection is admitted through the same gate as a
list (`read_decision_in`), a 403 or 404 drops it silently, and its branch searches only the
fields the read scope admits, with the scope's row conditions inside the statement
(`record_id IN (<the filtered list>)`). Rank sums `ts_rank` over admitted rows only, ties by
collection then id. Labels come from the display field through `Engine::labels`, cut at
`search.label.max-length`. A database error is `503`, never an empty page.

**Query.** The text is tokenized like the index; terms are ORed, the last term is a prefix (from
`search.query.min-prefix-length`), and the terms joined form one more term. The query text is
bound, never logged and never a span field.

Operations: [`runbooks/search.md`](runbooks/search.md).

## Bulk record jobs (kn-dev spec p6/09)

A bulk job applies a file of rows to one user collection, every row through the record entry
as the job's owner, so permissions, field security, validation rules and hooks apply to each
row (no `MANAGE_DATA` bypass). Code: `crates/kn-core/src/bulk_jobs.rs`, `bulk_jobs/`.

- **Create.** `POST /{slug}/api/bulk-jobs` (route `core.bulk-jobs.create`) with
  `{operation, collection, matchField?, delimiter?, dryRun?, file: {name, mediaType, content}}`,
  `content` standard base64. The caller is a signed-in user (`via` none) holding
  `BULK_RECORD_JOBS` and the operation's grants on the collection. The body cap is derived from
  `bulk.max-file-bytes` (`settings::bulk_body_cap`); at most `bulk.max-concurrent-creates`
  creates parse at once per process (`503 BULK_BUSY`, `Retry-After: 2`, taken before the body is
  read). The file is parsed (CSV, JSON array, xlsx), its columns checked against the collection
  (`bulkColumn*`), and the job is written through the pipeline with its parsed rows in
  `bulk_job_row`, its first batch enqueued in the same transaction. At most
  `bulk.max-active-jobs` (tenant) and `bulk.max-active-jobs-per-user` jobs are active:
  `409 BULK_JOB_LIMIT`, counted under an advisory lock. The job records the creating credential
  (server-only `credential`): `{kind: pat, id}` from the assertion's `cpid` or `{kind: app, id}`
  from its `capp` (the route is tagged `credential-source`, so the edge signs them), `null` for a
  session. The served definition lists the create's `file` as a write-only `JSON` input
  (`RecordExtension::served_inputs`), so the seeded form's `kn.file-input` binds to it.
- **Batches.** The queue kind `core.records.bulk` runs `bulk.batch-size` rows per job, paced to
  `bulk.rows-per-second`. Each batch re-checks the owner's identity (`ACTOR_UNAVAILABLE`),
  `API_ACCESS`, `BULK_RECORD_JOBS`, the creating credential (the PAT not revoked, the app present
  and active: else `CREDENTIAL_REVOKED`; an expiry does not stop it) and the collection's id
  (`COLLECTION_GONE`); each row runs in
  its own savepoint (a dry run rolls every row back) and gets one `bulk-job-results` row. A
  match (`update`, `upsert`, `delete`) reads the collection with `filter[<matchField>][eq]` as
  the owner: none is `NOT_FOUND` (or an insert for `upsert`), two `MATCH_AMBIGUOUS`. The job's
  counters and status are a pipeline write as `PlatformWriter::BULK_JOBS`, one record event per
  batch. A batch's timeout is `bulk.batch-timeout-seconds`, enforced by the handler: a timed-out
  batch is rolled back and retried as an attempt (`BATCH_TIMED_OUT`), like a busy one; the
  queue's own timeout, 5 s later, is a backstop. A queue give-up ends the job `FAILED` `TIMEOUT`
  (the last attempt timed out), `EXHAUSTED` or `ABANDONED`.
- **Cancel.** `PATCH /{slug}/api/bulk-jobs/{id}` with `status: CANCELLED` (the only user
  change); a final job is `409 BULK_JOB_FINAL`. A delete of an active job is
  `409 BULK_JOB_ACTIVE`.
- **Results.** `GET /{slug}/api/bulk-jobs/{id}/results`: the job reads as the caller first,
  then the generic list of `bulk-job-results` ordered by `row`; `Accept: text/csv` gives a CSV
  with every cell quoted and a formula's first character prefixed `'`, streamed page by page
  (following `links.next`, one page in memory; a later page that fails cuts the answer off). `fileName`, `columns`,
  `recordId` and `errors` are computed per reader (`bulk_jobs::extension`): a non-owner sees no
  hidden field's name, no rule name without `validation-rules` read, and no record id outside
  their read scope.
- **Retention.** `core.bulk-jobs.retention` first ends orphans (`QUEUED`/`RUNNING` with no
  queue job for twice the batch timeout: `FAILED` `ABANDONED`, logged), then
  deletes final jobs older than `bulk.retention.max-age-days` with their results (dry-run while
  `bulk.retention.dry-run`).

## Usage per node (kn-dev spec p9/11 R23–R25, R27)

`GET /{slug}/api/org-node-usage` (`node_usage::api`, tag `x-kn-tree: reach`, permission
`VIEW_NODE_USAGE`, `Cache-Control: private, no-store`) answers resources of type `org-node-usage`,
one per node, with exactly one filter: `filter[orgNode][eq]=<id>` (one node, `404` outside the
caller's reach; a `page` parameter is `400 INVALID_QUERY` at `page`) or `filter[parent][eq]=<id>`
(the node's children by name, number pages up to 100; a parent out of reach is an empty page).
Each resource carries `meters`: `seats`, `portal-seats`, `nodes`, `api-calls` and `flow-runs`
(today's UTC period, `periodStart`/`periodEnd`), then one `quota:<name>` per active `records`
quota whose collection the caller may read. `used` is the subtree's total and `direct` the node's
own; at the root `used` is the live tenant total and `direct` is that less every non-root
counter. A capped non-root node's quota meter adds `limit` and `limitSource` (`override`,
`entitlement` or `default`).


## Lookups over dated reference data (kn-dev spec p10/05, `core-metadata/src/lookups.rs`)

`LOOKUP(table, field, asOf, key, value, ...)` and `LOOKUPREQUIRED` read one row of a collection with a
range key (dated) or a unique constraint (undated) whose scope is the tenant's or the root's write.
Compiling resolves the call against the tenant's `LookupTables` (from `Collection.host_data`) and
refuses a node-scoped table, a key set that matches no constraint and an unreadable result field
(`LOOKUP_TABLE_SCOPE`, `LOOKUP_KEY_MISMATCH`, `LOOKUP_NO_UNIQUE_KEY`, `LOOKUP_FIELD_TYPE`). The engine is
synchronous: a hosted evaluation answers `Pending` and notes the call, the async caller reads it under
its own `TenantTx` (`lookups::run`) and evaluates again, up to eight passes. A read is one statement
with `LIMIT 2` (a second row is `LOOKUP_AMBIGUOUS`, a defect of the constraint) under a savepoint and
the `formulas.lookup.timeout-ms` statement timeout (`LOOKUP_TIMEOUT`); the dated predicate is the
expression the exclusion constraint's gist index was built with, so it is an index scan. Within one
response the calls are deduplicated by tuple and capped by `formulas.lookup.max-per-request`; the
rest answer `LOOKUP_LIMIT`. `core_api::formulas::Projection::warm` runs the loop once per read
response so the sync rendering that follows holds every answer. The surfaces that may read reference
data are formula fields, validation rules, approval conditions and derive expressions; applicableWhen,
lifecycles, seals, triggers and value display compile pure. `lookup_refs` makes a table, a result or
key field and a decision table a `409 IN_USE` on delete while a formula names it.

### Wire ids in search, aggregates and history (kn-dev spec p10/09 R18, R19)

`_search` hits and `_aggregate` groups on `id` or a reference field serve wire ids; a version's
`id` is `rvn_…` and its `snapshot` and a diff's values serve the references of the collection's
current definition as wire ids. Bulk job results and CSV exports write wire ids: never lower-case
one (R3), and a spreadsheet function that compares text case-insensitively can confuse two ids.
