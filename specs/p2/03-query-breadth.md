# P2.03 — Query breadth: `include`, child records, aggregates

> **Status:** 🟡 Built (releases cut), not yet pinned in `distribution.yaml` (2026-11-02; → §9
> As built). Security slice: the access stage for included resources and aggregates (kn-core
> authz path, agent guide rule 10). §5's product question Q1 is decided (Craig, 2026-11-02):
> no, aggregates use the list's read scope.
> **Repos:** kn-core (core-query, core-api, core-metadata, the access stage: a security path);
> kn-protocol (record API, aggregate resource, field attribute, error codes); kn-dev
> (`acceptance/api/`) · **Extractor session:** subagent of the kn-dev orchestrator session,
> 2026-11-02 · **Implementer session:** subagent of the kn-dev orchestrator session, 2026-11-02
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. It shows the jobs,
> not the shapes: Java compatibility is dropped, and JSON:API 1.1 is the rule
> ([spec p2/40](40-jsonapi-conformance.md)).

Reference paths are relative to that checkout. `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `GT/` =
`kelta-platform/runtime/runtime-core/src/test/java/io/kelta/runtime/router/DynamicCollectionRouterGoldenTest.java`,
`GOLDEN/` = `kelta-platform/runtime/runtime-core/src/test/resources/router-golden/`, `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `HT/` =
`kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/`.

## 1. Scope

Inventory rows: `core.query.includes`, `core.query.sub-resources`, `core.query.aggregate`.

Three jobs today's users need done on the record API, each with the simplest design that does it:

1. **Read records with their related records in one call** (`include`): the reference field a
   record names, the child records that name it, and further levels (a child's own references
   and children). Built as JSON:API 1.1 compound documents: include paths are relationship names,
   full linkage, each resource once, `400` for a path the server cannot serve.
2. **Read and write a parent's child records.** Today this has its own six sub-resource routes
   (`/api/{parent}/{id}/{child}[/{childId}]`, 4,922 requests in 30 days). Kelta Next cuts them
   (p2 README → Cut or merged; Decisions Q1c): a list filter on the child's reference field and a
   create with the reference set do the same, and the parent's to-many relationship links the
   filtered list (`links.related`).
3. **Count, sum, average, minimum and maximum per group, and the latest value** (2,615 requests in
   30 days). One aggregate route returning one JSON:API resource; "the latest value" is a list
   query (`sort=-createdAt&page[size]=1`), so its own route is cut.

The security half: **every included resource and every aggregated row passes the read scope a
direct list of its collection would get** (→ Access contract). Slices 14, 24 and 25 extend that
one read scope (Cedar row predicates, field security, owner scope), so include and aggregate get
them by construction (p2 README → Definition of done, "Every read path").

The slice also settles the router goldens Phase 1 left: the reference's `include` and `child_*`
goldens (→ Router goldens). It moves the gate's `include` cases (`acceptance/api/tests/include.spec.ts`,
tagged `@p2-03`) and adds `aggregate.spec.ts`. It depends only on Phase 1. Its routes follow spec
p2/40's design: when 40 lands first, they use `kn-jsonapi`; else they are written to 40's design
and adopt the crate when it lands (p2 README → Definition of done, "JSON:API").

### Terms

| Term | Meaning |
|---|---|
| to-one relationship | A reference field of a collection (`LOOKUP`, `MASTER_DETAIL`, a system collection's reference field), and `createdBy`, `updatedBy` (spec p2/40 D6). Its `data` is the field value: `{type, id}` or `null`. |
| inverse name | The optional `inverseName` of a reference field: the name of the **to-many relationship** the field gives its target collection (→ Inverse name contract). |
| to-many relationship | `<inverseName>` on a record of the target collection: the records of the referencing (child) collection whose field holds this record's id. |
| relationship name | A to-one relationship's field name or a to-many relationship's inverse name. Both live in one namespace per collection with its field names. |
| include path | A dot-separated list of relationship names (`contacts.notes`), as JSON:API defines it. Its **prefixes** are the paths it starts with (`contacts`). |
| read scope | What the access stage answers for a read of one collection by one caller: **denied**, or a row predicate and a field set (→ Access contract). |
| primary data | The `data` of the answer: the page of a list, or the one record of a get. |

### Inverse name contract (metadata)

1. **The attribute.** `fields` gains `inverseName` (`STRING`, nullable, default `null`). In a
   package collection document and in `POST /api/collections/_define` it is
   `reference.inverseName`, next to `reference.collection` and `reference.relationshipName` (the
   display label of the relationship, unchanged). It is config: it is in the `fields` config type's
   JSON Schema (spec p2/08 generates it), in the config tree, in the metadata history, and a change
   broadcasts `ConfigChanged` (rule 3).
2. **Only on a reference field.** On any other field type: `400 VALIDATION_FAILED` on
   `/data/attributes/inverseName`, `inverseName applies only to a reference field`.
3. **A relationship name.** Spec p1/07's field-name rules apply (R9 reserved names, R10 pattern,
   C8 length), with the field-name details and the pointer `/data/attributes/inverseName`
   (`reference/inverseName` for `_define`). `links` is reserved too (spec p2/40 D7).
4. **Unique on the target.** An inverse name may not equal a field name of the target collection
   (active or not) or another inverse name on the target: `400 VALIDATION_FAILED` on
   `/data/attributes/inverseName`, `'<name>' is already a field or relationship of '<target>'`.
   The other direction: a field create (or `_define`) on a collection whose name equals an inverse
   name on it answers the same `400` on `/data/attributes/name`. A self-reference (target = own
   collection) checks against its own collection.
5. **No tenant inverse on a system collection.** A tenant's field whose target is a system
   collection (`users`, `profiles`, …) may not set `inverseName`: `400 VALIDATION_FAILED`,
   `inverseName is not supported on a reference to a system collection` (D3). Package fields may:
   the package check applies rule 4 across the package and the packages it depends on. Core's
   package seeds the inverse names in the table below.
6. **Mutable.** `inverseName` may be set, changed or cleared on an existing field (it adds or
   renames API surface; no DDL). `reference.collection` stays immutable (spec p1/07).
7. **The registry derives the to-many relationships.** The collection registry (spec p1/07 Q17,
   the user collections' `ConfigRegistry`, and the system-collection registry) holds, per
   collection, its to-many relationships: `(inverseName, child collection, child field)`. It is
   rebuilt only inside the `ConfigChanged` handler (rule 3), like the rest of the registry.

Core's package seeds (each a `MASTER_DETAIL` of core's package; the setup UI reads them together):

| Child field | Target | `inverseName` |
|---|---|---|
| `fields.collectionId` | `collections` | `fields` |
| `profile-system-permissions.profileId` | `profiles` | `systemPermissions` |
| `profile-object-permissions.profileId` | `profiles` | `objectPermissions` |
| `profile-field-permissions.profileId` | `profiles` | `fieldPermissions` |

A later slice adds the inverse names its own package collections need, in its package files (data).

### Resource contract (additions to spec p1/08 and spec p2/40 → Resources)

- **To-one** relationships are unchanged: `relationships.<field>.data` = `{type, id}` or `null`.
- **To-many**: every record resource has `relationships.<inverseName>` for each to-many
  relationship of its collection, with `links.related` =
  `/{slug}/api/<child collection>?filter[<child field>][eq]=<record id>` (built by `kn-jsonapi`'s
  link builder, so the brackets are percent-encoded, spec p2/40 D8). It has `data` only when an
  include path reaches it (→ Include contract, rule 6): an array of `{type, id}` in the child
  list's default order (`createdAt`, then `id`).
- **Sparse fieldsets** (`fields[<type>]`) may name to-many relationships; a type's fieldset applies
  to its resources in `data` and in `included` (spec p2/40 rule 9; spec p1/08 C16's promise).
- The `ETag` of a single record is unchanged by `include` or by the to-many members.

### Include contract

`include` is admitted on `GET /api/{collection}` and `GET /api/{collection}/{id}` (by id or by
display value) and nowhere else: every other record route, `_history`, `_diff`, `_revert` and
`_aggregate` refuse it through spec p2/40's layer (rule 2.3, `400 INVALID_QUERY`, `source.parameter`
`include`). On the two read routes, in this order, after the primary read's own steps (spec p1/08
Request contract steps 1–7):

1. **Parse.** The value is a comma-separated list of include paths. An empty value
   (`include=`) is no path: the answer has `included: []`. An empty path or an empty segment
   (`a,,b`, `a..b`, `.a`, `a.`) answers `400 INVALID_QUERY` `Empty relationship name in include
   path '<path>'`. Duplicate paths count once. Each path adds its prefixes (`contacts.notes`
   adds `contacts`: JSON:API requires the intermediate resources).
2. **Limits.** More than `query.include.max-paths` distinct paths, prefixes included: `400
   INVALID_QUERY` `include names more than <n> paths`. A path of more than
   `query.include.max-depth` segments: `400 INVALID_QUERY` `Include path '<path>' is deeper than
   <n>`.
3. **Resolve.** Each segment is a relationship name of the collection the previous segment
   reaches (the primary collection for the first): a to-one relationship (a reference field, or
   `createdBy`/`updatedBy`, whose target is `users`), or a to-many relationship (an inverse name).
   A name that is neither, or a relationship outside the caller's read scope field set of that
   collection (→ Access contract), answers `400 INVALID_QUERY` `Unknown relationship '<name>' on
   '<type>' in include path '<path>'`. A collection name is not a relationship name (C1). Every
   error of steps 1–3 has `source.parameter` `include` and is found before any query runs.
4. **`fields[<type>]` check.** A `fields[<type>]` whose type is neither the primary type nor the
   type a requested path reaches: `400 INVALID_QUERY` `fields[<type>] names a type that is not in
   the document`, `source.parameter` `fields[<type>]` (D11). A fieldset's unknown names answer as
   on the primary (spec p1/08 R18).
5. **Query, level by level, in the request's read snapshot.** For each path segment, one query of
   the target collection, built by core-query from the definition (spec p1/08 C19a: every value a
   bound parameter):
   - to-one: `id = ANY($ids)`, the ids the previous level's resources hold in that field;
   - to-many: `<child field> = ANY($ids)`, the previous level's resource ids, ordered by
     `<child field>`, `createdAt`, `id`;

   each `AND` the target collection's read-scope predicate, selecting the read scope's fields
   (narrowed by `fields[<type>]`). A level with no ids runs no query. A denied collection runs no
   query, for that segment or any segment under it (→ Access contract). `ids` is one array
   parameter: spec p1/08 R15's `in` cap is a client filter limit and does not apply.
6. **Linkage.** For each resource the path's previous level holds: a to-one relationship keeps
   its `data` (the field value, whatever the target's read scope); a to-many relationship gets
   `data` = the identifiers of its children the query returned. When the child collection is
   denied, the to-many relationship has `links` and no `data`: the client sees "not provided",
   never "no children" (D4). A fieldset that leaves the relationship out leaves its linkage out,
   as JSON:API allows.
7. **Once.** Each `(type, id)` appears once across `data` and `included`: a resource already in
   `data` or `included` is not added again (a path back to the primary, two paths to `users`).
8. **Complete or refused.** When the distinct included resources would exceed
   `query.include.max-resources`, the request answers `400 INCLUDE_TOO_LARGE` `include would
   return more than <n> resources; request fewer records or follow the relationship's related
   link`, `source.parameter` `include`, and nothing else: never a truncated `included` (C7). The
   count is of resources the caller may read (the predicate runs in the query), so the limit
   reveals nothing a list would not. Each to-many query fetches at most `remaining + 1` rows.
9. **Answer.** `included` is present whenever `include` was sent, `[]` when nothing is related
   (C5). Its order: paths in the order of step 1 (prefixes first), each path's resources in query
   order. The order is deterministic and not part of the contract (D12).

A failure of any include query fails the request as the primary read would (`503`/`500`), never
an answer without its included resources (C23).

### Access contract (security)

1. **One read scope.** The access stage (spec p1/08 Request contract step 7) gains
   `read_scope(actor, collection) -> ReadScope`. It runs step 7's three checks for the operation
   `read`: the anonymous rule, the permission hook (`readPermission`), the collection's access
   hooks. Its answer is `Denied`, or `Rows { predicate, fields }`: the `AND` of every narrowing
   hook's predicate and the intersection of their field sets with the served fields.
2. **Every read path takes one.** The list, the get, every include level and the aggregate build
   their SQL from a `ReadScope`, and a `ReadScope` can only be made by `read_scope` (its
   constructor is private to the access stage, as `TenantTx` is to kn-db: rule 4's pattern). The
   primary list and get keep their answers: `Denied` is `401` for an anonymous caller, else `403
   FORBIDDEN` `Insufficient permissions for read on <collection>`.
3. **Included resources.** Each include level calls `read_scope` for its target collection.
   `Denied` drops the segment and every segment under it from the answer (no query runs), and
   never fails the request (D4): a direct read would have answered `403`, and the include answers
   as if the related records were not requested. `Rows` adds the predicate to the level's query
   and limits each resource to the scope's fields (and `fields[<type>]`).
4. **Relationships outside the field set.** A to-one relationship whose field is outside the
   collection's read-scope field set is not served (spec p1/08) and is unknown to `include`
   (Include contract step 3). A to-many relationship whose child field is outside the child's
   read-scope field set is not served and is unknown to `include`: filtering by a field the
   caller may not see would reveal its values.
5. **Tenant isolation.** Every query runs in the request's `TenantTx` (spec p1/08 C30: the read
   snapshot); RLS applies to every level as to the primary.
6. **What slices 14, 24 and 25 add.** Each extends `read_scope` only: 14 a Cedar row predicate by
   partial evaluation, 24 hidden fields out of the field set, 25 owner scope as a predicate. No
   include or aggregate code changes for them, and their test maps add include and aggregate
   cases to `acceptance/authz/`.

### Child records (sub-resources cut)

- **No routes.** A path of three or more segments under `/api/` other than the history routes
  and `_aggregate` answers `404 NOT_FOUND` `No handler for <METHOD> <path>` (spec p1/08 C2, now
  permanent).
- **List the children:** `GET /api/<child>?filter[<field>][eq]=<parent id>` with the list
  grammar (filters, sort, paging, sparse fieldsets, `include`). The parent's to-many
  relationship's `links.related` is this URL.
- **Create a child:** `POST /api/<child>` with `relationships.<field>.data` = the parent.
- **Read, update, delete a child:** its record routes, `If-Match` included.
- **Authorization:** the child collection's own, on every route. Today's child-scope stage
  (a child under the wrong parent is `404`) has no counterpart: a child is addressed by its own id.

### Aggregate contract

`GET /api/{collection}/_aggregate`, registered generically beside the record routes (spec p1/08
Routing contract: a static segment wins over `{id}`, so a display value `_aggregate` is not looked
up by this path). Steps 1–7 of spec p1/08's Request contract run as for a list, with the read
scope above.

**Parameters** (implementation parameters per spec p2/40 rule 2.3; each name has an upper-case
letter):

| Parameter | Value | Rule |
|---|---|---|
| `filter[…]` | the list grammar (spec p1/08 R13–R17) | as on the list, same errors |
| `groupBy` | comma-separated field names, at most `query.aggregate.max-group-by`, distinct | each a field whose type admits `eq` (spec p1/08 R14a's matrix); a formula field answers `400` (p2 README design call 4) |
| `sumOf`, `avgOf` | comma-separated field names | numeric storage types (`integer`, `float`, `decimal`, and catalog entries over them, spec p2/05) |
| `minOf`, `maxOf` | comma-separated field names | types that admit `gt` (spec p1/08 R14a) |

Each named field must be served and in the read scope's field set. An unknown or unscoped field:
`400 INVALID_QUERY` `Field '<f>' does not exist in collection '<c>'`; a field of the wrong type:
`400 INVALID_QUERY` `<parameter> does not apply to field '<f>' of type <T>`; an empty value or an
empty name: `400 INVALID_QUERY` `<parameter> needs at least one field name`; more than the
`groupBy` cap: `400 INVALID_QUERY` `groupBy names more than <n> fields`. Each with
`source.parameter` the parameter as sent. `include`, `sort`, `page[…]` and `fields[…]` are refused
by the layer (`400`).

**Engine.** One `SELECT … GROUP BY` over every matching row in the read snapshot, never in memory
(C15): `count(*)`, `sum`, `avg`, `min`, `max` of the named columns, with the filters and the
read-scope predicate in `WHERE`. Groups are ordered by `count` descending, then the key values
ascending (collation `C`, nulls last). The query fetches at most `query.aggregate.max-groups` + 1
groups; more answers `400 AGGREGATE_TOO_LARGE` `groupBy would return more than <n> groups; narrow
the filter`, `source.parameter` `groupBy`. Without `groupBy` there is exactly one group, with key
`{}` (its `count` may be `0`).

**Answer** `200`, `application/vnd.api+json`, one resource:

```json
{
  "jsonapi": {"version": "1.1"},
  "data": {
    "type": "record-aggregates",
    "id": "3f6c0e2b9a7d41c5b0e8f2a4d6c8e0b1",
    "attributes": {
      "groupBy": ["status"],
      "total": 5,
      "groups": [
        {"key": {"status": "open"}, "count": 3, "avg": {"rating": 4}, "sum": {"rating": 8}},
        {"key": {"status": "closed"}, "count": 1, "avg": {"rating": 4}, "sum": {"rating": 4}},
        {"key": {"status": null}, "count": 1, "avg": {"rating": 1}, "sum": {"rating": 1}}
      ]
    },
    "relationships": {"collection": {"data": {"type": "collections", "id": "<collection id>"}}},
    "links": {"self": "/acme/api/tickets/_aggregate?avgOf=rating&groupBy=status&sumOf=rating"}
  },
  "links": {"self": "/acme/api/tickets/_aggregate?avgOf=rating&groupBy=status&sumOf=rating"}
}
```

- `total` is the number of matching rows (the sum of the counts). `groupBy` echoes the fields in
  request order. Each group has `key` (one member per `groupBy` field) and `count`; `sum`, `avg`,
  `min`, `max` only when requested, each an object with one member per named field.
- **Values.** Keys, `sum`, `min` and `max` render as the field's values do (spec p1/08 → Values;
  a reference key is the id string). A `null` value is its own group. `sum`, `avg`, `min`, `max`
  ignore nulls, and are `null` when every value is null. `avg` is a JSON number, the exact
  average rounded half-even to `query.aggregate.avg-scale` fractional digits.
- **Identity.** `links.self` is the canonical request: the parameters sorted by name, each value
  as parsed (field lists in request order). `id` is the lowercase hex of the first 16 bytes of the
  SHA-256 of `links.self`: one id per distinct question.
- No `ETag`, no `included`, no paging.

### Time buckets

Spec p2/43 R1–R8 add `timeBucket` and `timeZone`: calendar buckets of the first `groupBy` field
(a `DATE` or `DATETIME`) in a zone, required bounds on that field, filled answers ordered by
bucket, and `auto`. Everything above holds per bucket. The rules and their tests are there.

### Limits (setting definitions, core's package)

In spec p1/04's table form, in `metadata/system/platform/setting-definitions.json`:

| Key | Schema | Default | Scopes | Exposure | Read by | Origin |
|---|---|---|---|---|---|---|
| `query.include.max-depth` | integer 1–5 | 3 | P | platform | Include contract step 2 | new: today two levels, by collection name |
| `query.include.max-paths` | integer 1–50 | 10 | P | platform | Include contract step 2 | new: today unbounded |
| `query.include.max-resources` | integer 1–100000 | 5000 | P T N | platform | Include contract step 8 | new: today unbounded (`RC/router/JsonApiIncludeResolver.java:39-49` pages through every match) |
| `query.aggregate.max-group-by` | integer 1–5 | 3 | P | platform | Aggregate parameters | new: today one field |
| `query.aggregate.max-groups` | integer 1–100000 | 1000 | P T N | platform | Aggregate engine | new: today at most 1,000 rows are read |
| `query.aggregate.avg-scale` | integer 0–12 | 6 | P T N | platform | Aggregate values | new: today one decimal, as a double |

None is `protected`: a tenant admin may lower a limit for its own tenant, or raise it within the
schema's range; `api.request-timeout-seconds` bounds every request either way.

### Router goldens

Phase 1 left the reference's `include` and `child_*` router goldens to this slice (spec p1/08
Q16, X1). Java compatibility is dropped, and their bodies are the reference's shapes (includes by
collection name, unknown paths skipped, sub-resource routes), so they are **not replayed**
black-box (D10). Each golden's scenario is a Kelta Next case, and kn-core's own router goldens
(`records_it::golden`, `insta`) gain the include and aggregate requests below.

| Reference golden (`GT/`) | Kelta Next |
|---|---|
| `list_include_field_name`, `get_include_field_name` | `include.spec.ts › list include by field name`, `› get include by field name` |
| `list_include_has_many`, `get_include_has_many` | `› list include has-many`, `› get include has-many` |
| `list_include_nested_has_many` (`contacts,notes`) | `› a two-level has-many path includes both levels` (`contacts.notes`) |
| `list_include_transitive_belongs_to` (`contacts,companies`) | `› a has-many then to-one path` (`contacts.company`) |
| `list_include_belongs_to` (`regions`, a collection name) | `› a collection name is not a relationship` (C1) |
| `list_include_users_audit` (`users`) | `› createdBy includes the user once` |
| `list_include_unknown` (`bogus,contacts`) | `› an unknown relationship is 400` (C3) |
| `list_include_empty_result` | `› included is empty, not absent` (C5) |
| `list_shared_system_rows_include_fields` (`collections?include=fields`), `get_system_include_skips_cache` | `› a system collection includes its seeded to-many` (no cache: C12) |
| `child_list`, `child_list_filter_paging`, `child_get`, `child_create`, `child_put`, `child_patch_*`, `child_delete*` | `› the related link lists the children` and the record routes' own cases (spec p1/08) |
| `child_list_include_ignored`, `child_*_no_relationship`, `child_*_unknown_*`, `child_*_wrong_parent_not_found` | `records.spec.ts › a sub-resource path is 404` (C13) |
| `child_*_read_only`, `child_*_validation_error`, `child_*_other_tenant_not_found`, `child_get_shared_system_field`, `child_get_platform_non_system_field_not_found` | the same rules on the record routes: spec p1/08's and spec p1/03's cases |

kn-core `records_it::golden::include_golden` adds, on its seeded tenant (`list_include_unknown` stays in `router_golden`): `list_include_field_name`,
`list_include_has_many`, `list_include_two_levels`, `list_include_has_many_then_to_one`,
`list_include_audit_user`, `list_include_back_to_primary`, `list_include_unknown`,
`list_include_empty`, `get_include_field_name`, `get_include_has_many`,
`get_include_denied_collection`, `list_include_too_large`, `aggregate_group_by`,
`aggregate_no_group`, `aggregate_measures`, `aggregate_unknown_field`, `aggregate_too_many_groups`,
`routing_sub_resource_404`.

## 2. Behavior to keep

The jobs, not the shapes. Where the shape changes, §3 says how.

| # | Rule | Reference |
|---|---|---|
| R1 | A list or get with `include` answers the requested related records with the primary data, each a full resource of its own collection. | `RC/router/DynamicCollectionRouter.java:205-233`, `:268-310`; `RC/router/JsonApiIncludeResolver.java:119-140` |
| R2 | A reference field of the primary collection includes the records it names (to-one), the audit user fields included. | `RC/router/JsonApiIncludeResolver.java:353-401`; `GOLDEN/list_include_field_name.json`, `get_include_field_name.json`, `list_include_users_audit.json` |
| R3 | The children that reference a primary record can be included (has-many). | `RC/router/JsonApiIncludeResolver.java:161-180`; `GOLDEN/list_include_has_many.json`, `get_include_has_many.json` |
| R4 | A second level: a child's children, or a child's referenced record. | `RC/router/JsonApiIncludeResolver.java:223-320`; `GOLDEN/list_include_nested_has_many.json`, `list_include_transitive_belongs_to.json` |
| R5 | `included` is complete: no silent truncation. | `RC/router/JsonApiIncludeResolver.java:39-49` (the comment on the old 1,000 cap) |
| R6 | An included record is served only when a direct read of it would serve it: its own collection's read decision and row rules, never the primary's. A denied include is dropped from the answer, never a `403` for the whole request; a primary the caller may not read brings nothing along. | `W/interceptor/CerbosRecordAuthorizationAdvice.java:39-47`, `:175-231`, `:428-470`; `HT/IncludedResourceAuthorizationScenarioTest.java:58-140` |
| R7 | Included rows get the same tenant scoping as a list. | `RC/router/JsonApiIncludeResolver.java:425` (`injectTenantFilter`) |
| R8 | System collections take `include` like user collections (`collections?include=fields`). | `GT/:366-367`, `:413-414` |
| R9 | A request with `include` is never answered from a cache. | `RC/router/DynamicCollectionRouter.java:206`, `:268-276`; spec p1/08 R38 |
| R10 | The children of one parent: list with filters and paging; create one under the parent; read, update (with `If-Match`) and delete one; another tenant's child is `404`. | `RC/router/DynamicCollectionRouter.java:508-718`; `GOLDEN/child_*.json` |
| R11 | Aggregate: one group per distinct value of a field, with its count and the average of a numeric field, over the records the list filters match; the total count. | `RC/router/CollectionAggregateController.java:81-142` |
| R12 | Aggregate needs only the collection-level read the list needs. | `RC/router/CollectionAggregateController.java:39-52` |
| R13 | The latest value: the named fields of the most recently created matching record, or nothing. | `RC/router/LatestRecordController.java:58-106` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Include paths are relationship names**, dot-separated. Today a name is first tried as a collection (has-many when it references the primary, belongs-to through *every* field that targets it, then transitive through an included collection), then as a field. `include=<collection name>` and `include=users` are `400` unless that name is also a relationship. | yes | JSON:API 1.1 (→ Inclusion of Related Resources); one meaning per name; no first-match guessing (`RC/router/SubResourceResolver.java`). |
| C2 | **Has-many needs an inverse name** on the child's reference field (Inverse name contract), and the parent's resource gets that to-many relationship with `links.related`. Today the child collection's name worked whenever the child references the parent. | yes | A to-many relationship needs a member name on the parent (JSON:API full linkage); an explicit name is unambiguous when a child references the parent twice (D2). |
| C3 | **An unknown path is `400`.** Today it is skipped silently (`GOLDEN/list_include_unknown.json`). | yes | JSON:API MUST; a typo fails loudly (spec p2/40 D4). |
| C4 | **Intermediate resources are included and linked**: `contacts.notes` includes the contacts, and each contact's `notes` relationship has `data`. Today a transitive include returned the grandchildren with no linkage from the primary. | yes | Full linkage. |
| C5 | **`included` is present whenever `include` was sent**, `[]` when nothing is related. Today it is left out when empty (`GOLDEN/list_include_empty_result.json`). | yes | JSON:API MUST. |
| C6 | **Each resource once** across `data` and `included`. Today a record could appear twice (two fields naming it, or a path back to the primary). | yes | JSON:API MUST. |
| C7 | **Limits, and no truncation**: path count, depth and the number of included resources are settings; past the last, `400 INCLUDE_TOO_LARGE`. Today include paging is unbounded. | yes, at the limits | Bounded work per request; complete or refused (R5). |
| C8 | **Authorization runs in the query.** Each level's SQL carries the read-scope predicate; today the advice drops denied resources after they were fetched and serialized. | no: the same resources are served | The limit counts readable rows only; no unreadable row leaves the database (D5). |
| C9 | **A denied to-many relationship has no `data`**, only `links`. Today the primary's linkage is left as is. | yes | "Not provided" and "no children" differ (D4). |
| C10 | **`include` only on the two read routes**; every other route refuses it (`400`). | yes | Spec p2/40 rule 2.3. |
| C11 | **`fields[<type>]` applies to included resources**; a type not in the document is `400`. | yes | JSON:API sparse fieldsets; spec p1/08 C16's promise; D11. |
| C12 | **No include cache.** Today system-collection reads are cached in Redis without `include`. Every include is computed in the request's read snapshot. | no | Redis is dropped (ROADMAP → Infrastructure; inventory row `why`); one snapshot is consistent. |
| C13 | **No sub-resource routes**: `/api/{parent}/{id}/{child}[/{childId}]` stays `404`. | yes | p2 README → Cut or merged; Decisions Q1c. |
| C14 | **The aggregate is `GET /api/{collection}/_aggregate`**, a JSON:API `record-aggregates` resource; `groupBy` takes several fields; `sumOf`, `avgOf`, `minOf`, `maxOf` replace `avg`. Today `/aggregate` answers `{"totalCount", "groups": [{"key", "count", "avg"}]}`. | yes | Spec p2/40 (a document is JSON:API; an implementation parameter has a non a-z letter, so `avg` cannot be one); `_` marks a non-record segment as `_history` does (D7). |
| C15 | **Aggregates run in SQL over every matching row.** Today grouping is in memory over at most 1,000 rows, so a larger set answers a silently partial count. Past `query.aggregate.max-groups` groups: `400 AGGREGATE_TOO_LARGE`. | yes, past 1,000 rows | Correct counts; bounded answers. |
| C16 | **Aggregates see the list's rows** (the read scope's predicate). Today they deliberately see every row of the collection, beyond row-level visibility. | yes, once a row rule exists (slices 14, 25) | One read rule on every path (p2 README → Definition of done). Q1. |
| C17 | **`null` is a group; values are not trimmed.** Today null and blank keys are dropped and keys are trimmed strings. | yes | An aggregate counts every row; a key is the stored value. |
| C18 | **`avg` is exact**, rounded to `query.aggregate.avg-scale` digits. Today it is a double rounded to one decimal. | yes | Decimal fields stay exact (`rust_decimal`). |
| C19 | **Groups order by count, then key.** Today ties keep insertion order. | yes | Deterministic answers. |
| C20 | **`/latest` is cut**: `GET /api/{c}?filter[…]&sort=-createdAt&page[size]=1&fields[{c}]=<f>,createdAt` does the job; `recordedAt` is `createdAt`. | yes | Cut a feature an existing one covers (D8). |
| C21 | **`groupBy` is optional**: without it, one group over every matching row. Today it is `400`. | yes | Totals and averages over a whole filter are the same job. |
| C22 | **Aggregate errors are JSON:API error documents** with codes. Today `400` and `404` have no body. | yes | Spec p1/08 error envelope; spec p2/40. |
| C23 | **A failing include query fails the request.** Today it is logged and the answer has no included rows for that name (`RC/router/JsonApiIncludeResolver.java:437-441`). | yes, on failure | No silently partial answer (a reference bug, fixed). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The sub-resource routes and their child-scope stage | cut: the list filter, the record routes and `links.related` do the job (C13) | `RC/router/DynamicCollectionRouter.java:508-718`; `RC/router/RecordWritePipeline.java:26-45`; p2 README → Cut or merged |
| `/api/{collection}/latest` | cut: a list query does it (C20) | `RC/router/LatestRecordController.java` |
| Includes by collection name (has-many, belongs-to through every field, transitive) | replaced by relationship paths (C1, C2) | `RC/router/JsonApiIncludeResolver.java:141-320` |
| `child_list_include_ignored` | the route is gone | `GT/:678` |
| The include cache split (`get_system_include_skips_cache`) | there is no cache (C12) | spec p1/08 R38 |
| A failed include query answering without its resources | a reference bug, fixed (C23) | `RC/router/JsonApiIncludeResolver.java:437-441` |
| `QueryEngine.aggregate` (`AggregationSpec`) | internal; rollups are slice p2/16's, built on core-query there | `RC/query/AggregationSpec.java` |

## 5. Open questions

### Product decision for Craig

- **Q1. May an aggregate count rows the caller cannot list?** Today `/aggregate` and `/latest`
  deliberately ignore row-level visibility: a caller who may read only their own rows still gets
  counts and averages over every row, and the latest value of any row (the reference's comment:
  "a materially smaller disclosure than a raw list"). *Recommendation:* no. Aggregates use the
  list's read scope (C16), the rule the p2 README sets for every read path. The disclosure is
  real: a group of one is that row's value, and `minOf`/`maxOf` return values. If a tenant needs
  population-wide figures for row-limited callers, a later slice adds an object-grant action
  (`aggregate`, beside `read`) that a profile holds explicitly; nothing in this slice blocks it.
  Until slices 14 and 25 add row rules, the two answers are the same. **Decided (Craig,
  2026-11-02): no**, as recommended.

### Design calls (recommended; the slice is built with them)

- **D1. Relationship paths only** (C1). JSON:API defines `include` as relationship paths; the
  collection-name forms guess (first match wins) and cannot express two references to one
  collection.
- **D2. Inverse names are explicit data.** No name is derived at run time (from the child
  collection's name, say): a derived name changes meaning when a second reference or a same-named
  field appears. Setting it is one attribute; the field editor (slice 19, generated from the
  `fields` schema) offers it, and Phase 7's tenant port sets the child collection's name where a
  tenant used today's has-many form.
- **D3. No tenant inverse names on system collections.** A tenant name on `users` would share a
  namespace with core's future fields of `users`, and a core release could not add a field
  without checking every tenant. A list filter (`/api/<child>?filter[owner][eq]=<user id>`) does
  the job. Packages may, under the package check. Revisit if a tenant needs it.
- **D4. A denied include is omitted, not `403`.** It keeps today's behavior (R6) and a list
  usable by callers with different rights; the client learns nothing a direct read would not tell
  it (a direct read answers `403`). The to-many relationship then has no `data` (C9).
- **D5. The read scope is a type.** Records are queried only through a `ReadScope` the access
  stage made, so a read path cannot skip authorization, and slices 14, 24 and 25 change one
  function for every path. It is the same pattern as `TenantTx` (rule 4).
- **D6. Complete or refused** (C7): a truncated `included` looks complete to a client; a `400`
  with the related link as the way forward does not.
- **D7. One aggregate resource on `_aggregate`.** One singleton resource with a `groups`
  attribute rather than one resource per group: groups have no identity of their own and no
  links, and the answer is bounded by `max-groups`. Not on the list route: a list's `data` is
  records.
- **D8. `latest` is a list query** (C20): the same filters, a sort and a page of one. The one
  thing it added was reading beyond row visibility, which Q1 decides.
- **D9. Sub-resources cut** (p2 README, Decisions Q1c), with `links.related` so a client finds
  the children from the parent without building the filter.
- **D10. No black-box replay of the reference's include and child goldens** (Router goldens):
  their bodies are shapes Kelta Next does not keep. Each scenario is a case.
- **D11. `fields[<type>]` for a type not in the document is `400`**, as an unknown name is (spec
  p2/40 D4: a typo fails loudly).
- **D12. `included` order is deterministic and not contract**: goldens can compare it; clients
  must not depend on it (JSON:API sets no order).

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `include.spec.ts › list include by field name`, `› get include by field name` | `acceptance/api/` |
| R1, R3, C2 | `› list include has-many`, `› get include has-many` | `acceptance/api/` |
| R2, C6 | `› createdBy includes the user once` | `acceptance/api/` |
| R4, C4 | `› a two-level has-many path includes both levels`, `› a has-many then to-one path` | `acceptance/api/` |
| C6 | `› a path back to the primary adds nothing` | `acceptance/api/` |
| C5 | `› included is empty, not absent` | `acceptance/api/` |
| C1 | `› a collection name is not a relationship` | `acceptance/api/` |
| C3 | `› an unknown relationship is 400`, `› an empty segment is 400`, `› a path deeper than the limit is 400` | `acceptance/api/` |
| C10 | `› include is refused on a write` | `acceptance/api/` |
| C11, D11 | `› fields applies to included resources` | `acceptance/api/` |
| R8 | `› a system collection includes its seeded to-many` | `acceptance/api/` |
| C2, R10, C13, D9 | `› the related link lists the children`, `› a to-many has data only when included` | `acceptance/api/` |
| C13 | `records.spec.ts › a sub-resource path is 404` | `acceptance/api/` |
| R6, D4 | `› an include the caller may not read is left out` (member and `users`) | `acceptance/api/` (`MEMBER_TOKEN`) |
| C7 | `› past max-resources the include is refused` | `acceptance/api/` (`ALLOW_MUTATION`) |
| Inverse name contract 2–5 | `include.spec.ts › inverse names › only on a reference field`, `› unique on the target`, `› a target field cannot take an inverse name`, `› not on a reference to a system collection` | `acceptance/api/` |
| R11, C14, C17, C19 | `aggregate.spec.ts › group by one field`, `› measures per group` | `acceptance/api/` |
| C14 | `› group by two fields`, `› a reference key is the id` | `acceptance/api/` |
| C21 | `› without groupBy one group` | `acceptance/api/` |
| R11 | `› filters as on the list` | `acceptance/api/` |
| C14, C22 | `› the answer is a record-aggregates resource`, `› parameter errors` | `acceptance/api/` |
| R12, C16 | `› counts match the list`, `› a member reads as on the list` | `acceptance/api/` |
| C15 | `› past max-groups the aggregate is refused` | `acceptance/api/` (`ALLOW_MUTATION`) |
| R13, C20 | `› the latest value is a list query` | `acceptance/api/` |
| Access 1–2, D5 | `core_authz::read_scope::tests::only_the_access_stage_builds_a_scope` (a `compile_fail` doc test), `::denied_maps_to_401_or_403` | kn-core unit |
| Access 3, R6 | `core_query::include::tests::denied_segment_runs_no_query`, `::predicate_is_in_every_level` | kn-core unit |
| Access 4 | `core_query::include::tests::relationship_outside_field_set_is_unknown` | kn-core unit |
| Access 5, R7 | `records_it::include::include_never_crosses_tenants` | kn-core integration |
| Include 5, C8 | `core_query::include::tests::one_query_per_level_with_bound_ids`, `records_it::include::include_reads_one_snapshot` | kn-core |
| Include 7, C6 | `core_query::include::tests::each_resource_once` | kn-core unit |
| Include 8, C7 | `core_query::include::tests::limit_counts_readable_rows` | kn-core unit |
| C23 | `records_it::include::failed_include_fails_the_request` | kn-core integration |
| Inverse 7 | `records_it::include::to_many_rebuilt_on_config_changed` | kn-core integration |
| Inverse 5 (packages) | `core_model::package::tests::inverse_names_unique_per_target` | kn-core unit |
| Aggregate engine, C15, C18 | `core_query::aggregate::tests::group_by_sql_is_bound`, `::avg_is_exact_and_rounded`, `records_it::include::aggregate_counts_every_row` | kn-core |
| Router goldens | `records_it::golden::include_golden` (the 17 new requests above) and `router_golden` (`list_include_unknown`) | kn-core |
| Routes | the route-table snapshot (`_aggregate` added) | kn-core |

## 7. Contracts touched

kn-protocol ([kelta-io/kn-protocol#33](https://github.com/kelta-io/kn-protocol/pull/33)):

- `openapi/core/records.yaml`: the `include` parameter (relationship paths, the limits, the
  errors), the to-many relationship on the record resource, the sub-resource paths `404` for good,
  and `GET /api/{collection}/_aggregate` with `groupBy`, `sumOf`, `avgOf`, `minOf`, `maxOf`.
- `schemas/core/record-aggregate.v1.schema.json` (new): the `record-aggregates` resource.
- `schemas/metadata/collection-definition.v1.schema.json`: `reference.inverseName`.
- `errors.yaml`: `INCLUDE_TOO_LARGE` (`400`), `AGGREGATE_TOO_LARGE` (`400`).

Generated by the implementer: `schemas/metadata/package.v1.schema.json` (`reference.inverseName`,
from kn-core's `core-model`), the `fields` config type schema (spec p2/08's generator). Spec p2/40
rewrites `records.yaml` for its own faults; whichever lands second merges the other.

## 8. Docs to update

- kn-core `docs/query.md` (include, the read scope, aggregates), `docs/schema.md` (`inverseName`),
  `CLAUDE.md` (core-query's `include` and `aggregate` modules; the read scope).
- kn-core `metadata/system/platform/setting-definitions.json`: the six settings.
- kn-core's package collection files: the inverse names of the seed table.
- kn-dev `acceptance/api/README.md` (the cases, the inventory rows), `acceptance/gate/p1.yaml`
  (the suite's case count).
- Inventory rows `core.query.includes`, `core.query.sub-resources`, `core.query.aggregate`: this
  spec, their tests; the `include` deferred lines of `core.query.record-crud` and
  `core.query.list-query` when built.
- This status line; the p2 README slice row.

## 9. As built

Built 2026-11-02 by the implementer session (not the extractor). Releases:

- kn-core 0.26.0 (kelta-io/kn-core#59): `core_query::include`, `core_query::aggregate`,
  `core_authz::read_scope`, migration `0013_field_inverse_name.sql`, the six `query.*` settings,
  core's seeded inverse names, the router goldens (`records_it::golden::include_golden`).
- kn-protocol#45: the generated `package.v1` and `fields` config type schemas with
  `reference.inverseName`.
- The kn-dev `kn/Cargo.toml` pin waits for kn-identity and kn-edge to move to kn-sdk-rust v0.15.0
  (the p2/40 chain); kn-core v0.26.0 is ready to pin.

Design calls made while building (the spec left them open):

- **D5's "private constructor" across crates.** Rust has no friend crates, so `ReadScope` has
  private fields and one `#[doc(hidden)]` constructor, `ReadScope::from_access_stage`, which only
  `core_authz::read_scope` calls. `read_scope::tests::only_the_access_stage_builds_a_scope` reads
  every crate's sources and fails on another caller; a `compile_fail` doc test shows a struct
  literal does not compile. Test gates use constructors behind core-query's `testing` feature
  (dev-dependencies only).
- **Test map locations.** kn-core's goldens are `records_it::golden` (not `tests/router_golden.rs`);
  the include and aggregate requests are a second test, `include_golden`, on the same seed plus
  `contacts` and `notes`, with `query.include.max-resources` 6 and `query.aggregate.max-groups` 3.
  `list_include_unknown` stays in `router_golden` (it now answers C3's detail). Inverse 7's test
  is `records_it::include::to_many_rebuilt_on_config_changed` (user collections derive their
  to-many list from `UserCollections`, which only the `ConfigChanged` handler replaces; there is
  no `core_metadata::registry`). The other integration rules are `records_it::include::*`.
- **What is not a relationship.** A by-key `STRING` reference (to a platform resource or a
  catalog) is not includable: `include` names it as unknown (`400`). Only by-id references and
  inverse names are relationships.
- **Field set.** An included resource is limited to its level's read-scope field set at render
  time, then to `fields[<type>]`. A hidden name in `include` is `403 FORBIDDEN`, one error per
  offending parameter (spec p2/24 contract §7, which supersedes Access contract item 4's "unknown"
  and the aggregate `400` for a hidden field: the name scan runs before the grammar).
- **D11 only with `include`.** Without `include`, `fields[<type>]` for another type keeps spec
  p1/08's rule (ignored), as `list-query.spec.ts › a bracket for another type is ignored` expects;
  with `include`, a type not in the document is `400`.
- **Included user collections resolve from the registry** (`Fresh::Registry`); C21's definition
  check covers the primary collection. A level whose table no longer matches its definition fails
  the request (C23) instead of being retried.
- **Repeated names count once.** `groupBy=a,a` and `sumOf=a,a` are deduplicated silently, in
  request order.
- **No formula check.** Spec 03 refuses aggregates over formula fields; no `FORMULA` type exists
  yet (slice 15), so slice 15 adds the check.
- **`minOf`/`maxOf` on text** use the database collation (`C` in every deployment: byte order).
- **Aggregate SQL.** Each group is one `jsonb_build_object` (`count`, `k<i>`, `sum<j>` …), so one
  bound statement answers every measure; keys sort by `convert_to(<col>, 'UTF8')` for byte order
  whatever the collation; averages are `CAST(avg(CAST(c AS numeric)) AS text)` rounded with
  `rust_decimal` half-even and served as JSON numbers.

