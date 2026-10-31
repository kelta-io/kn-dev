# P1.03 — Kernel metamodel + core metadata package loader; metadata contract items 1, 2, 5, 6, 8 as framework (validators, generic CRUD, history, broadcast, provenance)

> **Status:** ⚪ Draft
> **Repos:** kn-core · **Extractor session:** subagent of the "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`,
`SYS/` = `RC/model/system/`, `W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`,
`GOLDEN/` = `kelta-platform/runtime/runtime-core/src/test/resources/router-golden/`,
`errors.md` = `kelta-marketing/src/content/docs/api/errors.md`. "Spec 02" is
[`02-kn-db.md`](02-kn-db.md); its `TenantTx`, `PlatformTx`, `TableTenancy`, migrate step list and
baseline tables are used here as defined there.

## 1. Scope

Inventory rows: `core.metadata.system-collections-package`, `core.metadata.field-types`.

This slice gives kn-core its metamodel and the framework every system collection gets for free.
It delivers:

- **The kernel** (`core-model`): six collections declared in Rust (`tenants`, `users`,
  `profiles`, `collections`, `fields`, `field-types`) and the `CollectionSpec` / `FieldSpec`
  types that the kernel and the package share.
- **The core metadata package format** and its loader: `kn-core/metadata/system/`, embedded in
  the binary, validated at build time and at migrate time, applied by `kn-core migrate` as
  post-migrate step 1 (spec 02 R24), read by `serve` to build the system-collection registry.
- **The `field-types` catalog** (`core-catalogs`): the closed set of storage types and one
  catalog entry per field type, with the Phase 1 basic types seeded.
- **Contract item 1, schema + validator** (`core-metadata`): the generic record validator
  driven by a collection definition, returning field errors with a `source.pointer`, plus
  validator hooks bound to a collection by name.
- **Contract item 2, generic CRUD hook-up** (`core-metadata`): the ordered write-pipeline
  stages for system collections that slice 08's engine runs. Slice 08 owns the query engine,
  the router, the error envelope and the system-collection cache.
- **Contract item 5, history** (`core-metadata`): a metadata version per write to a config
  collection, in the same transaction, plus diff and revert.
- **Contract item 6, broadcast** (`core-events`): a generic `ConfigChanged` event per write to
  a config collection, and the `ConfigRegistry<T>` type, whose mutation needs a delivery token
  only the broadcast path can create. Slice 05 owns the outbox relay and the JetStream stream.
- **Contract item 8, provenance** (`core-metadata`): `core` / `module:<id>` / `tenant`, the
  content hash, and the upgrade rule that never overwrites a tenant edit.
- Migration `0004_field_type.sql` in kn-core (the `field_type` table and its policy).

Gate suites moved: none directly. The Phase 1 gate journeys (collections-crud,
collection-fields, record-crud) run on this validator and these field types. The new-stack-only
`metadata-contract/` suite starts here with its items 1, 2, 5, 6 and 8 cases.

Out of scope, owned elsewhere: the collections/fields API, field-type input checks and DDL
(slice 07); tenants and users endpoints (slice 06); the record query engine, router, error
envelope rendering and system-collection response cache (slice 08); the outbox, its relay and
the config stream (slice 05); settings (slice 04); metadata contract items 3, 4, 7, 9, 10 and 11,
tenant-defined field types and the Phase 2 field types (Phase 2); module packages (Phase 6);
the setup audit trail and record versions for user collections (`core.audit.*`, Phase 2).

### Terms

| Term | Meaning |
|---|---|
| system collection | A collection the platform declares. Today: the 95 collections in the 15 `<Area>SystemCollections` classes. |
| kernel collection | One of the six system collections declared in Rust: `tenants`, `users`, `profiles`, `collections`, `fields`, `field-types`. |
| package collection | A system collection declared in a metadata package file. |
| core package | kn-core's own metadata package, `kn-core/metadata/system/`. |
| module package | The same format, shipped by a module (Phase 6). |
| system definition rows | The `collection` and `field` rows that describe system collections: system tenant, `system_collection = true`. |
| kind | A package collection's `kind`: `config` (configuration: history and `ConfigChanged`), `data` (business or runtime data: record-change events only, slice 05), `log` (append-only, written by the platform: neither). |
| natural key | The field values that identify a record across installs (for example a field is `<collection name>.<field name>`). |
| provenance | Who put a record there: `core`, `module:<id>`, or `tenant` (no provenance row). |
| content hash | SHA-256 of a record's canonical JSON, taken when the package applied it (R28). |
| metadata version | One `record_version` row written by the history stage for a config collection. |
| registry | Any in-memory structure built from configuration (the system-collection registry, the field-type catalog, later layouts, flows, routes). |
| delivery | A `ConfigDelivery` value: proof that a `ConfigChanged` event arrived from the broadcast, or was committed to the outbox on this pod. |
| storage type | One of the closed set of column kinds a field type is built on (Appendix B). |
| basic types | The field types Phase 1 serves: `STRING`, `TEXT`, `INTEGER`, `LONG`, `DOUBLE`, `BOOLEAN`, `DATE`, `DATETIME`, `JSON`, `LOOKUP`, `MASTER_DETAIL` (Q5). |

### Kernel contract

The five existing kernel collections keep today's definitions field for field
(`SYS/CoreSystemCollections.java:25-219`): names, columns, types, required flags, lengths,
defaults, enum values, references and collection-level immutable fields. The key constraints:

| Collection | Table | Tenancy | Display field | Notable constraints |
|---|---|---|---|---|
| `tenants` | `tenant` | self | `slug` | `slug` required, ≤ 63, unique, pattern `^[a-z][a-z0-9-]{1,61}[a-z0-9]$`; `name` required ≤ 200; `edition` required, default `PROFESSIONAL`, enum `FREE`/`PROFESSIONAL`/`ENTERPRISE`/`UNLIMITED`; `status` default `PROVISIONING`, enum `PROVISIONING`/`ACTIVE`/`SUSPENDED`/`DECOMMISSIONED`; `ipAllowlistEnabled` default `false`; `parentTenantId` lookup → `tenants` |
| `users` | `platform_user` | tenant | `email` | immutable `tenantId`, `userType`; `email` required ≤ 320; `userType` default `INTERNAL`, enum `INTERNAL`/`PORTAL`; `status` default `ACTIVE`, enum `ACTIVE`/`INACTIVE`/`LOCKED`/`PENDING_ACTIVATION`/`ANONYMIZED`; `locale` default `en_US`; `timezone` default `UTC`; `loginCount` default `0`; `mfaEnabled` default `false`; `profileId` lookup → `profiles`; `managerId` lookup → `users` |
| `profiles` | `profile` | tenant | `name` | `name` required ≤ 255; `isSystem` default `false` |
| `collections` | `collection` | shared | `name` | `name` required ≤ 100, unique; `currentVersion` required, default `1`; `active` default `true`; `systemCollection` default `false` (system-maintained here, C23); `ownerScope` ≤ 10, default `NONE`; `ownerScopeReads` default `true`; `displayFieldId` lookup → `fields` |
| `fields` | `field` | shared | `name` | immutable `collectionId` (master-detail → `collections`); `name` required ≤ 100; `type` required ≤ 50; `systemMaintained` default `false`; `referenceCollectionId` lookup → `collections` |

The new kernel collection `field-types` (table `field_type`, tenancy shared, display field
`displayName`, kind config, read-only through the API in Phase 1, Q5):

| Field | Type | Rules |
|---|---|---|
| `key` | STRING | required, ≤ 50, pattern `^[A-Z][A-Z0-9_]*$`, unique per tenant; the natural key |
| `displayName` | STRING | required, ≤ 100 |
| `description` | STRING | ≤ 500 |
| `storageType` | STRING | required, enum = the storage types of Appendix B |
| `storageConfig` | JSON | storage parameters (`maxLength`, `bits`, `precision`, `scale`, `dimension`, `many`) |
| `validation` | JSON | default rules (`pattern`, `minLength`, `maxLength`, `minValue`, `maxValue`) |
| `aliases` | JSON | input names accepted for this key (array of strings) |
| `relationship` | STRING | enum `LOOKUP`/`MASTER_DETAIL`; only on reference entries |
| `renderer` | STRING | UI control key (slice 11 catalog) |
| `formatter` | STRING | formatter key (Phase 2) |
| `masking` | JSON | masking default (Phase 2) |
| `search` | STRING | enum `none`/`fulltext`/`exact` (Phase 2) |
| `active` | BOOLEAN | default `true` |

### Package format contract

Format version 1. JSON Schema `kn-protocol/schemas/metadata/package.v1.schema.json`, generated
by `schemars` from the Rust types and checked in. Module packages (Phase 6) use the same schema.

```
kn-core/metadata/system/
  package.json                  {"formatVersion": 1, "id": "core"}
  collections/<name>.json       one collection definition per file
  records/<collection>.json     records the package seeds into a collection, keyed by natural key
```

Kernel collections are not in `collections/`. Their Rust definitions are `CollectionSpec`
values and serialize to the same schema (a test checks this). Example, today's
`migration-steps` (`SYS/AuditLogSystemCollections.java:363-385`), descriptions shortened:

```json
{
  "name": "migration-steps",
  "displayName": "Migration Steps",
  "table": "migration_step",
  "readOnly": true,
  "tenancy": { "child": "migrationRunId" },
  "kind": "log",
  "naturalKey": ["migrationRunId", "stepNumber"],
  "fields": [
    { "name": "migrationRunId", "type": "MASTER_DETAIL", "column": "migration_run_id",
      "reference": { "collection": "migration-runs", "relationshipName": "Migration Run" },
      "description": "Migration run this step belongs to." },
    { "name": "stepNumber", "type": "INTEGER", "column": "step_number", "required": true },
    { "name": "operation", "type": "STRING", "required": true, "validation": { "maxLength": 100 } },
    { "name": "status", "type": "STRING", "required": true, "default": "PENDING",
      "enum": ["PENDING", "RUNNING", "COMPLETED", "FAILED", "SKIPPED"] },
    { "name": "details", "type": "JSON" },
    { "name": "errorMessage", "type": "STRING", "column": "error_message",
      "validation": { "maxLength": 2000 } }
  ]
}
```

Collection keys. Every feature the 95 definitions use today has a key; the count is how many
times today's definitions use it (`SYS/*SystemCollections.java`):

| Key | Value | Default | Today | Uses |
|---|---|---|---|---|
| `name` | `^[a-z][a-z0-9-]*$`, ≤ 100 | required | `systemBuilder(name, …)` | 95 |
| `displayName` | string ≤ 100 | required | builder argument | 95 |
| `description` | string ≤ 500 | `null` | `.description(…)` | — |
| `table` | Postgres identifier, in `public` | required | `StorageConfig.physicalTable` | 95 |
| `readOnly` | boolean | `false` | `readOnlySystemBuilder` | 26 |
| `tenancy` | `"tenant"`, `"shared"`, `"self"`, or `{"child": "<master-detail field>"}` | `"tenant"` | `tenantScoped(false)` + `SystemCollectionTenancy` sets | 12 non-default |
| `kind` | `"config"`, `"data"`, `"log"` | `"config"` | new | — |
| `displayField` | a field name | `null` | `displayFieldName` | 61 |
| `naturalKey` | field names; a reference field contributes its target's natural key | `["name"]` when a `name` field exists, else required | `PackageImportService.naturalKeyFor` | — |
| `immutableFields` | field names | `[]` | `addImmutableField` | 21 |
| `owner` | `{"field", "scope": "PORTAL" or "ALL", "scopeReads"}` | `null` | `ownerField` / `ownerScope` / `ownerScopeReads` | 4 |
| `fields` | array, at least one | required | `addField` | — |

The API path is always `/api/<name>` (no system collection overrides `ApiConfig`;
`SYS/SystemCollectionBuilders.java:24-31`, `:48-55`). The four audit fields are implicit (R2).

Field keys:

| Key | Value | Default | Today | Uses |
|---|---|---|---|---|
| `name` | `^[a-zA-Z][a-zA-Z0-9_]*$`, ≤ 100 | required | factory argument | — |
| `type` | a `field-types` key, canonical (no alias) | required | factory type | 10 distinct |
| `column` | Postgres identifier | snake_case of `name` | `withColumnName` | 596 |
| `displayName` | string | `name` | (none; seeder writes the name) | — |
| `description` | string ≤ 500 | `null` | `withDescription` | 854 |
| `required` | boolean | `false`; `true` for `MASTER_DETAIL` | `requiredX` factories, `withNullable` | 20 overrides |
| `unique` | boolean | `false` | `withUnique` | 4 |
| `default` | any JSON value | `null` | `withDefault` | 158 |
| `enum` | array of strings | `null` | `withEnumValues`, `enumField` | 63 |
| `validation` | `{minLength, maxLength, minValue, maxValue, pattern}` | `null` | `string(name, n)`, `withValidation` | 4 `withValidation` |
| `reference` | `{"collection", "relationshipName"}`; required for `LOOKUP` and `MASTER_DETAIL`, refused otherwise | `null` | `lookup`, `masterDetail` | 35, 59 |
| `immutable` | boolean | `false` | `withImmutable` | 6 |
| `serverOnly` | boolean | `false` | `withServerOnly` | 6 |
| `systemMaintained` | boolean | `false` | `withSystemMaintained` | 0 (kernel uses it, C22, C23) |
| `typeConfig` | object | `null` | `fieldTypeConfig` | 0 |

Types used by today's system collections: `STRING` (including the misnamed `text()` factory,
`RC/model/FieldDefinition.java:384-396`), `INTEGER`, `LONG`, `DOUBLE`, `BOOLEAN`, `DATE`,
`DATETIME`, `JSON`, `LOOKUP`, `MASTER_DETAIL`.

A record file is `{"collection": "<name>", "records": [ {attributes…} ]}`. Each record is
identified by the collection's natural key. Phase 1 record files: `field-types` (the basic
type entries) and `profiles` (the seven rows spec 02 seeds in `0003`, adopted, Q2).

**Package checks.** The build (a kn-core test) and `migrate` run the same checks, and report
every problem before failing:

1. The files match the JSON Schema.
2. Collection names are unique across the kernel and the package, and none equals a
   non-collection route segment in the core route-table snapshot (slice 01).
3. Field names are unique in a collection. None is `id`, `tenantId`, `type`, `attributes`,
   `relationships` or an audit field name.
4. Every `type` is a `field-types` key. Every `reference.collection` is a known collection.
5. `tenancy.child` names a `MASTER_DETAIL` field whose target is tenant-scoped.
6. `naturalKey`, `displayField`, `immutableFields` and `owner.field` name existing fields;
   `owner.field` is a `LOOKUP` to `users`.
7. Every `default` passes its own field's validation. Every `pattern` compiles (Q16).
8. At migrate only: the table exists in `public`, and every field's column exists with a type
   the field type allows (Appendix B, column "Column"). Missing tables or columns are reported
   per collection.

### Loader contract

**`serve`** builds the system-collection registry from the kernel and the embedded package. It
reads no definition from the database. It does read the ids of the system definition rows
(collection and field ids are foreign-key targets and appear in responses). A startup task
(slice 01) does this. If a kernel or package collection, or one of its fields, has no row, the
task fails and retries with the log line "metadata behind: run `kn-core migrate`", so the
process stays not ready (C2).

**`migrate`** runs step 1, `load-core-metadata-package`, after the schema migrations. It runs
the package checks. Then, in one `PlatformTx`:

1. **System definition rows.** For each kernel and package collection, in file order:
   - the `collection` row (system tenant, by `name`): insert if absent; update `display_name`,
     `description`, `path` (`/api/<name>`), `active` (`true`), `current_version` (`1`) and
     `system_collection` (`true`) if any differs;
   - the `field` rows (by collection id and name), in field order, audit fields first: insert
     if absent; update any projected attribute that differs (R21 lists them); set
     `active = false` on a row whose field the definition no longer has;
   - fill `reference_collection_id` from `reference_target` once every collection row exists.
2. **Orphans.** A system definition row whose collection is in neither the kernel nor the
   package gets `active = false` and an `ORPHANED` report line. Nothing is deleted.
3. **Records.** Apply each record file with the provenance rule below, as `core`, in the
   system tenant. Tenant-scoped package records for other tenants are applied by tenant
   provisioning (slice 06) with the same function.
4. For each inserted, updated or deactivated row of a config collection: one metadata version
   (`change_source = SYSTEM`, `changed_by = system`) and one `ConfigChanged` (tenant = system
   tenant).

The step prints one JSON line per item (`collection`, `naturalKey`, `action`) and a summary.
Actions: `CREATE`, `UPDATE`, `DEACTIVATE`, `ADOPT`, `KEEP`, `KEEP_MODIFIED`, `KEEP_DELETED`,
`ORPHANED`, `FAILED`. Any `FAILED` makes `migrate` exit non-zero (spec 02 R19). On an
up-to-date database the step writes nothing: no row, no version, no event.

### Write-pipeline contract (for slice 08)

Slice 08's engine runs these stages, in this order, for every write to a system collection.
User collections run the same stages minus history and `ConfigChanged` (slice 07/08). The order
comes from `RC/router/RecordWritePipeline.java:20-44` (pinned by the router goldens) and
`RC/query/DefaultQueryEngine.java:261-518`.

1. **Read-only.** A `readOnly` collection refuses every API write (R4). No other stage runs.
2. **Server-only.** Drop any server-only attribute from the body (R5).
3. **Tenant column.** On a tenant-scoped collection, refuse a `tenantId` that is not the bound
   tenant; set it from the `TenantTx` (C22).
4. **System-maintained.** Refuse an API caller's write to a system-maintained field (R6).
5. **Identity and audit.** On update, drop `id`, `createdAt`, `createdBy`. Refuse a real change
   to an immutable field; drop a same or blank value (R7, C8).
6. **Coerce** (R13), then **defaults** on create (R14).
7. **Validate** the body with the generic validator (R8–R16); collect every error.
8. **Validator hooks** bound to the collection, in registration order (R11, C21).
9. **Stamp** `id` (UUIDv7, C25), `createdAt`, `updatedAt`, `createdBy`, `updatedBy` from the
   request principal (R3).
10. **Store** in the request's `TenantTx`.
11. **History**: one metadata version if the kind is `config` and a tracked attribute changed
    (C12).
12. **Events**: enqueue one `ConfigChanged` (config kind) and the record-change event
    (slice 05) in the same transaction (C16).
13. **Commit.** Then the same-pod local echo (C17) and the response.

### Field-type catalog contract

The catalog key is today's `FieldType` name (`RC/model/FieldType.java:11-118`), so stored user
field types and `/api/collections/{name}/schema` output do not change (R24). An entry adds:
storage type and parameters, accepted JSON values, coercions, default validation, input
aliases, renderer, and later formatter, masking and search behavior. Code implements one
validator, one coercer and one column mapper per **storage type**. Nothing switches on a field
type key. Appendix B maps all 28 of today's types.

Storage types (closed; additions are a kn-core release, Q3):

| Storage type | Postgres column | Accepted JSON value | Parameters |
|---|---|---|---|
| `string` | `TEXT`, or `VARCHAR(n)` with `maxLength`; `TEXT[]` with `many` | string (array of strings with `many`) | `maxLength`, `many` |
| `text` | `TEXT` | string | — |
| `integer` | `INTEGER` (`bits: 32`) or `BIGINT` (`bits: 64`) | integral number in range | `bits` |
| `float` | `DOUBLE PRECISION` | number | — (Q3) |
| `decimal` | `NUMERIC(p,s)` | number | `precision`, `scale` |
| `boolean` | `BOOLEAN` | boolean | — |
| `date` | `DATE` | `YYYY-MM-DD` or an ISO date-time | — |
| `datetime` | `TIMESTAMP` | ISO instant, ISO local date-time, or `YYYY-MM-DD` | — |
| `json` | `JSONB` | any JSON value | — |
| `uuid` | `VARCHAR(36)` until spike l | canonical UUID string | — (no Phase 1 entry) |
| `vector` | `vector(n)` | array of numbers | `dimension` 1–16000, default 1536 |
| `bytes` | `BYTEA` | never served; written as `Secret<Vec<u8>>` | — (Q3) |
| `reference` | `VARCHAR(36)` | string id | `relationship` on the entry |

The Phase 1 entries are the basic types (Q5). The catalog's `resolve(tenant, input)` maps an
alias to its key (`number` → `DOUBLE`, `object` → `JSON`, `array` → `JSON`, `reference` →
`MASTER_DETAIL`, a lowercase key → its key) for slice 07. A Phase 2 entry exists in the catalog
only when its package version ships it.

### History contract (item 5)

- **What.** Each committed create, update or delete of a record in a `config` collection
  writes one `record_version` row (spec 02 `0001`) in the same transaction. `kind = data` and
  `kind = log` collections write none. An update that changes no tracked attribute writes none.
- **Columns.** `id` (UUIDv7); `tenant_id` = the bound tenant (system tenant for `migrate`);
  `collection_id` = the system collection's definition row id; `record_id`; `version_number`
  = previous + 1 per (tenant, collection, record), starting at 1, under the same per-record
  advisory lock as today (`W/repository/RecordVersionRepository.java:77-95`); `change_type`
  `CREATED` / `UPDATED` / `DELETED`; `snapshot` = the record after the change (before it, for a
  delete) without server-only fields; `changed_fields` = non-audit attributes that are non-null
  (create), changed (update) or `[]` (delete); `changed_by` = the request principal's user id,
  or `system`; `change_source` = `API` (HTTP), `WORKFLOW` (flows), `SYSTEM` (`migrate`),
  `IMPORT` (package or module apply).
- **Failure.** A failed version write fails the request (C12).
- **Read.** New endpoints, authorized as a read of the record itself:
  - `GET /api/{collection}/{id}/_history`: the versions, newest first, as `record-versions`
    resources. They stay readable after the record is deleted.
  - `GET /api/{collection}/{id}/_history/{version}`: one version.
  - `GET /api/{collection}/{id}/_diff?from={version}&to={version|current}`: one
    `metadata-diffs` resource, `attributes.changes` = `[{field, from, to}]` over tracked
    attributes, in field order.
  Field names must start with a letter, today and in kn
  (`kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/FieldLifecycleHook.java:88`), so these segments never collide
  with a relationship name. Slice 08 mounts them in its router and route-table snapshot.
- **Revert.** `POST /api/{collection}/{id}/_revert` with
  `{"data": {"type": "metadata-reverts", "attributes": {"version": n}}}`. It writes the
  snapshot's attributes as an ordinary update through the whole pipeline, as the caller. It
  leaves out audit, server-only, system-maintained and immutable fields, and fields the
  collection no longer has. Validation errors answer `400` as usual. Success answers `200`
  with the record and writes a new version. Reverting to the current state writes nothing.
  Undelete is not supported in Phase 1 (`404` for a deleted record, Q12).
- **`/api/record-versions`**, once served (row `core.audit.record-versions`, Phase 2), keeps
  excluding rows of system collections until per-collection snapshot authorization exists (C15).
- **Retention.** Phase 1 keeps every metadata version (Q7).

### `ConfigChanged` contract (item 6)

- **When.** Stage 12 enqueues one event per committed write to a `config` collection, through
  the outbox (slice 05), in the write's transaction. `migrate` does the same for the rows it
  changes. Rolled-back writes publish nothing.
- **Subject.** `kn.config.<collection>.changed.<tenantId>`, with the collection name verbatim
  (Q11). A change to a system-tenant row (shared rows, `migrate`) carries the system tenant id,
  and every consumer treats it as a change for all tenants.
- **Payload** (`kn-protocol/schemas/events/config-changed.v1.schema.json`), ids only, never
  record data:

  ```json
  {
    "eventId": "<UUIDv7, also the Nats-Msg-Id>",
    "tenantId": "<uuid>",
    "collection": "fields",
    "recordId": "<id>",
    "change": "created | updated | deleted | reloaded",
    "version": 3,
    "changedFields": ["displayName"],
    "parents": { "collectionId": "<id>" },
    "userId": "<id or system>",
    "correlationId": "<request id>",
    "occurredAt": "2026-10-31T00:00:00Z"
  }
  ```

  `parents` holds the value of every `MASTER_DETAIL` field of the record (taken before a
  delete), so a consumer can find the parent after the child is gone. The envelope around it
  is slice 05's.
- **Registry rule.** A registry is a `ConfigRegistry<T>`. Construction at startup is not a
  mutation. After that, the only mutator is `apply(&self, delivery: &ConfigDelivery, …)`.
  `ConfigDelivery` has no public constructor. Two functions in `core-events` create one: the
  NATS dispatcher, for a received event; and `local_echo(receipt)`, for the writing pod, where
  the `OutboxReceipt` exists only after the transaction that enqueued the event has committed.
  So a refresh on one pod without the broadcast does not compile (kn-dev rule 3).
- **Startup.** Each registry subscribes before its initial load and applies deliveries that
  arrive during the load after it.
- **Missed events.** When the consumer reconnects or detects a sequence gap (slice 05), every
  registry receives a `reloaded` delivery and rebuilds from the database.
- **Idempotency.** Handlers remember applied `eventId`s for the stream's de-duplication window,
  so the local echo and the later NATS delivery of the same event apply once.
- **Handlers** are registered explicitly in `main()` per collection name. Startup refuses an
  unknown name (C21).

### Provenance contract (item 8)

- **Values.** `core` (kn-core's package), `module:<id>` (Phase 6), `tenant` (a record with no
  provenance row: the tenant made it).
- **Store.** `module_provisioned_resource` (spec 02 `0001`, reference
  `MIG/V190__module_provisioned_resource.sql:14-27`), one row per package-applied record:
  `module_id` = `core` or the module id (the id `core` is reserved), `resource_type` = the
  collection name, `natural_key`, `resource_id`, `ownership` `CREATED` / `ADOPTED`,
  `content_hash`, `module_version` = the package version that last wrote it (Q8).
- **Content hash.** As today (R28): SHA-256 over the UTF-8 canonical JSON (keys sorted at every
  level) of the record read back through its collection, without `id`, `tenantId`,
  `createdAt`, `updatedAt`, `createdBy`, `updatedBy` and server-only fields.
- **Apply rule** for each package record, by natural key, in one tenant:

  | Row in DB | Provenance row | Current hash vs recorded | Action |
  |---|---|---|---|
  | absent | none | — | `CREATE`; record `CREATED` + hash |
  | present | none | — | `ADOPT`; record `ADOPTED` + current hash; never write the row |
  | present | `ADOPTED` | equal | `KEEP`; never write an adopted row |
  | present | `CREATED` | equal, package content unchanged | `KEEP` |
  | present | `CREATED` | equal, package content changed | `UPDATE` to the package content; record the new hash |
  | present | `CREATED` or `ADOPTED` | different (tenant edited it) | `KEEP_MODIFIED`; never overwrite |
  | absent | `CREATED` or `ADOPTED` | — (tenant deleted it) | `KEEP_DELETED`; never re-create |
  | any | a row for a key the package no longer has | — | `ORPHANED`; never delete on upgrade |

  The rows are exclusive: find the row by the first two columns, then by the hash.

- **Removal** (module uninstall, Phase 6) uses today's decisions (R29).
- Provenance is not served through the API in Phase 1 (Q10).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Every system collection is served at `/api/<name>` with today's name and table (Appendix A). In kn, every kernel collection and every collection of an installed package is served there. | `SYS/SystemCollectionBuilders.java:24-31`, `:48-55`; `docs/authoring/system-collections.md` |
| R2 | Every system collection has four audit fields, first in field order: `createdAt` (DATETIME, `created_at`), `createdBy` (LOOKUP → `users`, `created_by`, relationship "Created By"), `updatedAt` (DATETIME, `updated_at`), `updatedBy` (LOOKUP → `users`, `updated_by`, relationship "Updated By"). | `SYS/SystemCollectionBuilders.java:32-39`, `:56-63` |
| R3 | The platform sets identity and audit values. Create sets a new `id`, `createdAt = updatedAt = now`, and `createdBy = updatedBy =` the acting user. Update sets `updatedAt` and `updatedBy`, and ignores caller-supplied `id`, `createdAt` and `createdBy`. | `RC/query/DefaultQueryEngine.java:277-282`, `:354-360`; `RC/router/RecordWritePipeline.java:105-110`; `GOLDEN/create_system_collection.json` |
| R4 | Any write (POST, PUT, PATCH, DELETE, also through a child-resource path) to a read-only collection answers `403`, code `READ_ONLY_COLLECTION`, title `Forbidden`, detail `Collection '<name>' is read-only`, `meta.path` and `meta.requestId`. No user lookup, validation or storage call happens first. Reads work as usual. 26 system collections are read-only today. | `RC/router/GlobalExceptionHandler.java:614-618`; `RC/router/RecordWritePipeline.java:27-30`, `:95-96`, `:129-130`, `:168-169`; `RC/query/DefaultQueryEngine.java:266-268`, `:341-343`; `GOLDEN/create_read_only.json`, `put_read_only.json`, `delete_read_only.json` |
| R5 | A server-only field is never served: not in record reads, lists, includes, `/api/collections/{name}/schema`, history snapshots or events. A caller-supplied value on create or update is dropped without an error. Filter, sort or aggregation on it is refused (code owned by slice 08). | `RC/model/FieldDefinition.java:28-34`; `RC/query/DefaultQueryEngine.java:270-273`, `:349-352`; `W/controller/CollectionSchemaController.java:108-113`; `W/listener/RecordVersionHook.java:194-212` |
| R6 | A system-maintained field refuses an API caller's create with a non-null value, or update with a different value: `400`, code `systemMaintained`, detail `Field '<f>' on collection '<c>' is system-maintained and cannot be written through the API`. Re-sending the stored value is accepted and not rewritten. Platform writers (flows, `migrate`, hooks) may write it. | `RC/query/DefaultQueryEngine.java:770-809`; `RC/model/FieldDefinition.java:35-40` |
| R7 | A collection-level immutable field (`users.tenantId`, `users.userType`, `fields.collectionId`, and 18 more) refuses an update with a different non-blank value: `400`, code `immutable`, detail `Field is immutable and cannot be updated`. A blank, null or equal value is accepted and not rewritten. Several errors come sorted by field name. | `RC/query/DefaultQueryEngine.java:362-397`; `SYS/CoreSystemCollections.java:62-63`, `:165` |
| R8 | The validator checks each field in this order: required → type → rules (min/max value, min/max length, pattern) → enum → unique → reference. A null value skips the rest (after the required check). A type error skips the rest. All fields' errors return together. On update, only fields present in the body are checked. | `RC/validation/DefaultValidationEngine.java:83-168` |
| R9 | Error codes and details: `nullable` "Field is required"; `type` "Invalid type, expected `<KEY>`"; `minValue` "Value must be >= `<n>`"; `maxValue` "Value must be <= `<n>`"; `minLength` "Length must be >= `<n>`"; `maxLength` "Length must be <= `<n>`"; `pattern` "Value does not match required pattern"; `enum` "Value must be one of: `<a, b>`"; `picklist` "Value '`<v>`' is not a valid picklist option"; `unique` "Value must be unique"; `immutable` "Field is immutable and cannot be updated"; `reference` "Referenced record '`<v>`' does not exist in collection '`<c>`' (field `<f>`)". | `RC/validation/FieldError.java:48-190`; `RC/validation/DefaultValidationEngine.java:338-361`; `errors.md:41-42` |
| R10 | Each field error renders as one error object: status `400`, code = the constraint, title `Validation Error`, detail = the message, `source.pointer` `/data/attributes/<field>`, `meta` = the error's meta plus `requestId`. Several problems give several objects. | `RC/router/GlobalExceptionHandler.java:68-102`; `errors.md:9-41`; `GOLDEN/create_validation_error.json`, `patch_validation_error.json` |
| R11 | A validator hook error with no field points at `/data/attributes/_record`. One with no code renders `VALIDATION_FAILED`. | `RC/query/DefaultQueryEngine.java:897-920`; `errors.md:95` |
| R12 | Accepted values for the basic types: `STRING`/`TEXT` a string; `INTEGER` an integral number within 32 bits; `LONG` an integral number within 64 bits; `DOUBLE` any number; `BOOLEAN` a boolean; `DATE` an ISO date or date-time; `DATETIME` an ISO instant or local date-time; `JSON` any JSON value (object, array, string, number, boolean); `LOOKUP`/`MASTER_DETAIL` a string id. | `RC/validation/DefaultValidationEngine.java:170-288` |
| R13 | Values are coerced before validation: a numeric string becomes a number for `INTEGER`, `LONG`, `DOUBLE` (and `"10.0"` becomes `10` for `INTEGER`); `"true"`/`"false"` in any case, trimmed, become booleans; date and date-time strings are parsed. A value that cannot be coerced stays as sent, and the type check reports it. | `RC/validation/TypeCoercionService.java:91-290` |
| R14 | On create, defaults fill absent fields before validation. | `RC/query/DefaultQueryEngine.java:294`, `:611-630` |
| R15 | A `unique` field refuses a value another record of the collection holds (`400` `unique`); on update the record itself does not count. | `RC/validation/DefaultValidationEngine.java:364-382` |
| R16 | A reference value must name an existing record of the target: else `400` `reference` with `meta.field`, `meta.value`, `meta.targetCollection`. A target collection that does not exist gives `reference` with `meta.field`, `meta.targetCollection` and detail "Referenced collection does not exist: `<c>`". | `RC/validation/DefaultValidationEngine.java:388-410`; `RC/validation/FieldError.java:158-190` |
| R17 | An attribute the collection does not define is ignored, not an error. | `RC/storage/PhysicalTableStorageAdapter.java:505-533` |
| R18 | Rows of a tenant-scoped system collection belong to the bound tenant. Another tenant's row answers `404` `NOT_FOUND`. | `RC/router/RecordTenantScope.java:61-128`; `GOLDEN/get_system_other_tenant.json`, `create_system_collection.json` |
| R19 | `collections` and `fields` share system rows: every tenant reads the system definition rows, and none writes them. Another tenant's non-system rows answer `404`. | `SYS/SystemCollectionTenancy.java:32`, `:72`; `RC/router/RecordTenantScope.java:169-262`; `GOLDEN/get_shared_system_row.json`, `get_shared_system_field.json`, `get_platform_non_system_row_not_found.json` |
| R20 | `tenants` is self-scoped: a tenant reads only its own row. | `SYS/SystemCollectionTenancy.java:43`, `:64` |
| R21 | System definition rows: one `collection` row per system collection in the system tenant, with `name`, `display_name`, `description`, `path` `/api/<name>`, `active = true`, `current_version = 1`, `system_collection = true`. One `field` row per field with `field_order` = position, `display_name` = name, `required` = not nullable, `unique_constraint`, `indexed` = unique or reference, `default_value` (JSON), `constraints` (JSON with any of `minLength`, `maxLength`, `pattern`, `minValue`, `maxValue`, `enumValues`), `field_type_config`, `reference_target`, `reference_collection_id`, `relationship_type`, `relationship_name`, `cascade_delete`, `column_name`, `immutable` (field-level), `active = true`, `track_history = false`. | `SYS/SystemCollectionSeeder.java:40-70`, `:225-285`, `:363-385` |
| R22 | Loading keeps existing row ids and deletes nothing. | `SYS/SystemCollectionSeeder.java:130-220` |
| R23 | The five existing kernel definitions are exactly today's (kernel contract above). | `SYS/CoreSystemCollections.java:25-219` |
| R24 | Field type keys are today's `FieldType` names: stored user field types and the `type` in `/api/collections/{name}/schema` stay the same. Input aliases stay: the lowercase names in `VALID_FIELD_TYPES` (no lowercase `integer`, `long` or `double`), `number` → `DOUBLE`, `object` → `JSON`, `array` → `JSON`, `reference` → `MASTER_DETAIL`. | `RC/model/FieldType.java:11-118`; `W/controller/CollectionSchemaController.java:155`; `kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/FieldLifecycleHook.java:27-58`, `:142-151` |
| R25 | A collection or field change on one pod reaches every pod: schema, validation and `/schema` output follow it. | `W/config/NatsSubscriptionConfig.java:130`; `W/listener/CollectionSchemaListener.java:72-127`; `W/listener/CollectionConfigEventPublisher.java:125-140` |
| R26 | A write to any system collection evicts cached responses for (tenant, collection) and (no tenant, collection) on every pod. | `W/listener/SystemCollectionCacheInvalidationListener.java:34-71`; `GOLDEN/patch_system_collection.json`, `delete_system_collection.json` |
| R27 | On the writing pod, a request right after a collection or field write sees the change. | `W/listener/CollectionConfigEventPublisher.java:83`; `W/listener/FieldConfigEventPublisher.java:141-146`; reference `CLAUDE.md` rule 1 (#910) |
| R28 | Provenance: a resource the package creates is `CREATED`; an existing one is `ADOPTED` and never written. The content hash is the SHA-256 of the canonical JSON (keys sorted at every level, UTF-8) of the row read back through its collection, without `id`, `tenantId`, `createdAt`, `updatedAt`, `createdBy`, `updatedBy`. `CREATED` is sticky and keeps the hash taken right after creation. | `W/module/ModuleMetadataProvisioner.java:36-54`, `:164-184`, `:426-440`; `W/module/ModuleProvenanceStore.java`; `MIG/V190__module_provisioned_resource.sql:14-27` |
| R29 | Removal by provenance: `ADOPTED` → keep; resource gone → nothing to do; no recorded hash → keep (unverifiable); hash differs → keep (modified); `CREATED` and unchanged → remove. | `W/module/ModuleUninstaller.java:160-182` |
| R30 | Natural keys keep today's string form: a field is `<collection>.<name>`; a picklist value `<source>:<value>`; a validation rule, page layout, list view or approval process `<collection>:<name>`; a unique constraint `<collection>:<sorted fields>`; a UI page its path or name; a menu item `<menu>:<parent label>:<label>`; anything else its name. | `W/service/PackageImportService.java:404-430` |
| R31 | A version snapshot leaves out server-only fields. Changed fields leave out audit fields. An update that changes nothing writes no version. Version numbers count from 1 per (tenant, collection, record) under a per-record lock. A delete version holds the record as it was. | `W/listener/RecordVersionHook.java:46-60`, `:103-175`, `:194-212`; `W/repository/RecordVersionRepository.java:77-95`; `MIG/V174__record_versioning.sql:9-56` |
| R32 | Version retention knobs and defaults: age window 365 days, per-record cap 0 (none), dry-run on. | `W/service/RecordVersionRetentionSweep.java:23-63` |
| R33 | The system tenant `00000000-0000-0000-0000-000000000001` owns the system definition rows. | `SYS/SystemCollectionDefinitions.java:42`; `SYS/SystemCollectionSeeder.java:40-41` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Only the kernel is Rust. Every other system collection is a JSON file in a package, embedded with the binary and applied by `migrate`. `serve` builds the registry from the embedded package and never reads a definition from the database. Today 15 Java classes declare 95 collections, and the worker uses the Java definition for system collections and the database for user ones (`W/service/CollectionLifecycleManager.java:579-588`). | no | ROADMAP self-describing core; modules use the same format |
| C2 | `serve` stays not ready while a kernel or package collection, or one of its fields, has no definition row. | Operators: yes (a pod waits for `migrate`) | Slice 01 readiness; spec 02 C14 |
| C3 | Collections are present only where their package is installed. The 37 vertical collections (Appendix A) move to module packages (Phase 6) and answer `404` on a tenant without the module. Each core-package file ships with its owning slice (Q2). | yes, from Phase 6 | ROADMAP "vertical system collections registered for every tenant → module metadata packages" |
| C4 | `migrate` reconciles system definition rows to the package: it updates changed attributes and deactivates removed fields and collections, in one transaction, with a version and a `ConfigChanged` per changed row. Today the seeder only adds missing fields and never updates one (`SYS/SystemCollectionSeeder.java:201-220`), so a changed definition never reaches existing rows. | yes (`/api/fields` reflects the current definition) | One source of truth |
| C5 | System field rows store the catalog key as `type` (`DOUBLE`, `LOOKUP`) and store each field's description. Today the seeder stores lossy lowercase names (`number` for `INTEGER`, `LONG`, `DOUBLE`, `CURRENCY`, `PERCENT`, `GEOLOCATION`; `SYS/SystemCollectionSeeder.java:317-348`) and no description. | yes (`/api/fields` for system collections) | Lossless; same keys as user fields (Q4) |
| C6 | A `field-types` catalog replaces the `FieldType` enum and every switch on it (`RC/model/FieldType.java`, `RC/storage/CollectionTableDdl.java:424-462`, `RC/validation/DefaultValidationEngine.java:170-195`, `RC/validation/TypeCoercionService.java:91-100`, `SYS/SystemCollectionSeeder.java:317-348`, `W/service/CollectionLifecycleManager.java:1160-1190`, `FieldLifecycleHook.java:27-58`, the UI `CONTROLS` map). `/api/field-types` is a new kernel collection, read-only in Phase 1. | yes (new endpoint) | ROADMAP catalogs; rule 1 nothing hardcoded |
| C7 | Code works per storage type from a closed set (Appendix B). A tenant field type (Phase 2) is data over a storage type. | no | ROADMAP `field-types` row |
| C8 | One immutability rule. A field-level `immutable` field now behaves like a collection-level one: only a real change is refused; a same or blank value is accepted and not rewritten. Today field-level immutability refuses any update that carries the field, even with the stored value (`RC/validation/DefaultValidationEngine.java:128-132`); 6 fields use it (`SYS/IntegrationSystemCollections.java:35`, `:79`, `:153-162`). | yes (re-sending a stored value succeeds) | Full-record round trips from forms, the #1330 reasoning at `RC/query/DefaultQueryEngine.java:362-369` |
| C9 | A pattern that does not compile is refused when the definition is saved or loaded. Today the check is skipped silently on every write (`RC/validation/DefaultValidationEngine.java:321-331`). | Package: no. Tenant fields (slice 07): yes | A rule that never runs is a hidden hole |
| C10 | The package is checked at build time and at `migrate` (package checks above), and `migrate` lists every problem before failing. Today definition mistakes surface at run time, for example an unknown reference target answers `reference` on every write (`RC/validation/DefaultValidationEngine.java:396-401`). | no | Fail at deploy, not at the first request |
| C11 | Each package collection has a `kind`. Only `config` collections get history and `ConfigChanged`; `data` collections publish record-change events only (slice 05); `log` collections neither. Today about 13 config types have hand-written publishers, and cache eviction listens to every system collection. | no | One generic rule; no history of history |
| C12 | Metadata history for every `config` collection, in the write's transaction. A failed version write fails the request. Today system collections have no history (`W/listener/RecordVersionHook.java:183`), and a failed version write is logged and dropped (`W/listener/RecordVersionHook.java:214-221`). | yes (new endpoints) | ROADMAP contract item 5 |
| C13 | `changed_by` is the request principal and `change_source` follows the write path (`API`, `WORKFLOW`, `SYSTEM`, `IMPORT`). Today the author is taken from the record (`updatedBy`, then `createdBy`) and every non-platform write is `UI` (`W/listener/RecordVersionHook.java:226-242`). | yes (new rows only) | Who changed what must be the actor |
| C14 | History, diff and revert endpoints: `GET /api/{collection}/{id}/_history`, `GET …/_history/{version}`, `GET …/_diff`, `POST …/_revert` (history contract). | yes (new endpoints, new-stack only) | ROADMAP contract item 5 |
| C15 | History is read through the record's own authorization. `/api/record-versions` (Phase 2) keeps excluding system-collection rows. | no | Today's advice protects fields of the referenced collection (`W/interceptor/RecordVersionSecurityAdvice.java:33-52`); object-level checks per referenced collection arrive with Cedar (Phase 2) |
| C16 | One generic `ConfigChanged` per write to a config collection, enqueued through the outbox on `kn.config.<collection>.changed.<tenantId>`, ids only. It replaces 13 hand-written publishers and the `kelta.config.*` subjects (§4). It fixes today's gaps: a field delete publishes nothing (`W/listener/FieldConfigEventPublisher.java:108-114`); a field change publishes no tenant (`:116-140`), so other pods skip the Cerbos eviction and search rebuild (`W/service/CerbosAuthorizationService.java:598-601`, `W/listener/CollectionSchemaListener.java:123-127`); a publish is dropped when the in-flight cap is reached (`kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsEventPublisher.java:151-156`); a crash after commit loses the event. | no (internal subjects; no external poller subscribes) | Rules 3 and 8 |
| C17 | `ConfigRegistry<T>` mutates only with a `ConfigDelivery`, which only the NATS dispatcher or a post-commit `local_echo(OutboxReceipt)` can create. Today the rule is a comment: "Callers MUST still publish the NATS config event" (`W/service/CollectionLifecycleManager.java:421-434`). | no | Rule 3 by construction |
| C18 | Registries subscribe before their initial load and replay deliveries that arrive during it. A consumer gap or reconnect triggers a full reload. Today a missed `collection.changed` leaves a pod stale until the next change to that collection. | no | No silent drift |
| C19 | Delivery handling is idempotent by `eventId`. | no | The local echo and the NATS delivery both arrive |
| C20 | Provenance for every package-applied record, with the apply rule above: unedited `CREATED` rows are updated on upgrade; edited, adopted and tenant-deleted rows are never written or re-created; nothing is deleted on upgrade. Today a module upgrade never updates even an unedited row (import with `ConflictMode.SKIP`, `W/module/ModuleMetadataProvisioner.java:186-190`) and re-creates a row the tenant deleted: an absent row plans `CREATE` even when provenance owns it (`:260-261`), and core seeds have no provenance at all (spec 02 `0003`). | yes (after a kn upgrade, unedited core records get new content) | ROADMAP contract item 8 and module protocol v2 |
| C21 | Validator hooks and `ConfigChanged` handlers are bound to collection names explicitly in `main()`. Startup refuses a name that is not a known collection. There is no switch that turns the hook registry off. Today hooks are Spring beans keyed by unchecked strings (`W/service/AuditBeforeSaveHook.java:50`, `:67` name `groups` and `governor-limits`, which match no collection), and `kelta.flow.enabled=false` removes the whole hook registry, every platform guard included (`W/config/FlowConfig.java:63-85`, `W/config/BeforeSaveHookRegistrar.java:30`, `:44-50`). | no | Rule 6 |
| C22 | On a tenant-scoped system collection, a body `tenantId` other than the bound tenant answers `400` `systemMaintained` at `/data/attributes/tenantId`; the same value is accepted. Today atomic operations already refuse it (`RC/router/AtomicOperationExecutor.java:137-141`), but the router keeps a caller-supplied `tenantId` (`RC/router/RecordWritePipeline.java:113-114`, `RC/router/RecordTenantScope.java:264-269`, `GOLDEN/create_system_explicit_tenant.json`), hooks run under that tenant (`RC/query/DefaultQueryEngine.java:872-885`), and only RLS stops the insert. | yes (`400` instead of a storage error); `GOLDEN/create_system_explicit_tenant.json` inverts | Tenant isolation by type (rule 4) |
| C23 | `collections.systemCollection` is system-maintained: an API write that sets it answers `400` `systemMaintained`. An API write to a system definition row (a `collections` or `fields` row with `systemCollection = true`) answers `403` `FORBIDDEN` (Q9). Today nothing refuses the flag, and the reserved-name check is skipped when the body says `systemCollection: true` (`W/listener/ReservedCollectionNameHook.java:63-66`). | yes | Packages own system definitions |
| C24 | A user collection may not take the name of a system collection (kernel, core package or a module installed for the tenant): `400` `RESERVED_COLLECTION_NAME`, enforced by slice 07 with this slice's registry. Today only gateway static segments are reserved (`W/interceptor/GatewayStaticRoutes.java:35-47`, `W/listener/ReservedCollectionNameHook.java:67-73`). | yes | One name, one collection per tenant |
| C25 | New record ids are UUIDv7 in the same 36-character form. Today they are random v4 (`RC/query/DefaultQueryEngine.java:278`). | no (ids are opaque) | kn-dev code conventions |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The 15 `<Area>SystemCollections` classes, `SystemCollectionBuilders`, and the registration order in `SystemCollectionDefinitions.all()` pinned by `SystemCollectionDefinitionsSplitTest` | JSON package files (C1). The registry is keyed by name; field order is file order | `SYS/SystemCollectionDefinitions.java:53-200` |
| `SystemCollectionSeeder` as an `ApplicationRunner` on every worker start | `migrate` writes system definition rows only (spec 02 C21) | `W/config/SystemCollectionSeederConfig.java:24-42` |
| `mapFieldType` and `reverseMapFieldType`, and the `number` → `DOUBLE` guess for DB rows | Catalog keys (C5) | `SYS/SystemCollectionSeeder.java:317-348`; `W/service/CollectionLifecycleManager.java:1160-1190` |
| `SystemCollectionTenancy`'s hard-coded name sets | `tenancy` in each definition | `SYS/SystemCollectionTenancy.java:32`, `:43` |
| The hand-written config publishers and their subjects: `CollectionConfigEventPublisher`, `FieldConfigEventPublisher`, `TenantEmailConfigEventPublisher`, the layout publishers, `CustomDomainConfigEventPublisher`, `ApiSpecConfigHook`, the translation, system-feature, credential, menu, flow, UI-page, IP-allowlist and module-config publishers; `kelta.config.*` and stream `KELTA_CONFIG` | Generic `ConfigChanged` (C16). Two of them have no subscriber anywhere: `kelta.config.page.changed` and `kelta.config.api-spec.changed` | `W/listener/*ConfigEventPublisher.java`; `W/listener/UIPageConfigEventPublisher.java:27`; `W/listener/ApiSpecConfigHook.java:25`; `W/config/NatsSubscriptionConfig.java:110-262` |
| `CollectionChangedPayload` carrying the whole collection and its fields | Ids-only payload; consumers re-read | `kelta-platform/runtime/runtime-events/src/main/java/io/kelta/runtime/event/CollectionChangedPayload.java` |
| `BeforeSaveHookRegistrar` (bean post-processor discovery) and per-collection order uniqueness by convention | Explicit registration in `main()` (C21) | `W/config/BeforeSaveHookRegistrar.java:34-52` |
| The `kelta.flow.enabled` switch around the hook registry | No conditional wiring (rule 6) | `W/config/FlowConfig.java:63-85` |
| `CollectionLifecycleManager.refreshOrInitializeLocally` as a public method | `local_echo(OutboxReceipt)` (C17) | `W/service/CollectionLifecycleManager.java:421-434` |
| `REFERENCE` as a catalog entry | Deprecated since master-detail; the input alias `reference` → `MASTER_DETAIL` stays (R24). Usage check of stored `REFERENCE` / `reference` rows is owed before Phase 7 (inventory note) | `RC/model/FieldType.java:40-42` |
| Per-collection `ApiConfig`, `StorageConfig.adapterConfig`, `columnMapping`, `AuthzConfig`, `version`, `trackHistory` and `captureGeo` on system collections | No system collection sets them; path is always `/api/<name>`; `readOnly` covers `ApiConfig.readOnly`; `kind` covers history | `SYS/SystemCollectionBuilders.java:24-31`; 0 uses in `SYS/*SystemCollections.java` |
| The `text()` / `requiredText()` factories that produce `STRING` | Package files name the type | `RC/model/FieldDefinition.java:384-396` |
| `SystemCollectionsReferenceTest` as the generator of the system-collections doc | Generated from the package files | `docs/authoring/system-collections.md` |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Slice order: 03 needs 05's outbox.** Rule 8 says every event goes through the outbox,
  and 05 depends only on 02. *Recommendation:* build 05 first (or alongside) and make 03
  depend on 02 and 05 in `specs/p1/README.md`. If 03 starts first, it codes against an
  `Outbox` port with an in-memory test implementation, and the cross-pod drafts wait for 05.
- **Q2. What ships in the Phase 1 core package?** *Recommendation:* the kernel plus the
  collections whose inventory row is Phase 1: `migration-runs` and `migration-steps`. Every
  other core-package file lands with its owning slice. A collection the shell needs earlier
  (slice 11) may ship with `readOnly: true` until its slice lands. A format-coverage test
  converts all 95 reference definitions (a JSON dump generated at the SHA and checked in) and
  round-trips them through the schema, without shipping them. The `profiles` record file
  adopts the seven `0003` seed rows (spec 02 Q10).
- **Q3. The ROADMAP storage set misses types today's data needs.** `DOUBLE PRECISION` (the
  `number` alias, so every UI-created number field, and 5 system fields), `BYTEA`
  (`ENCRYPTED`), `TEXT[]` (`MULTI_PICKLIST`), companion columns (`CURRENCY`, `GEOLOCATION`)
  and no-column types (`FORMULA`, `ROLLUP_SUMMARY`). The gate journey `collection-fields`
  creates a `number` field (`e2e-tests/tests/admin/collections/collection-fields.spec.ts:39`).
  *Recommendation:* add `float` and `bytes` storage types; give `string` a `many` parameter
  for `TEXT[]`; let an entry declare `companions` (Phase 2); let a computed entry have no
  storage type (Phase 2). Update the ROADMAP catalog row.
- **Q4. `type` on system field rows.** Keep today's lossy lowercase strings for exact
  `/api/fields` output, or store catalog keys (C5)? *Recommendation:* catalog keys. The UI
  normalizes both (`kelta-ui/app/src/utils/normalizeFieldType.ts:8-49`), user fields already
  store keys, and the lossy form cannot be read back correctly.
- **Q5. Phase 1 basic types and `field-types` writability.** *Recommendation:* the 10 types
  system collections use plus `TEXT` (Terms). `EMAIL`, `PHONE`, `URL` and the rest wait for
  Phase 2 with their formatters and renderers. In Phase 1 slice 07 refuses a Phase 2 type the
  way today refuses an unknown one. `field-types` is read-only through the API in Phase 1;
  tenant entries open in Phase 2.
- **Q6. Is `users` config or data?** As config it would get history (who changed a profile
  assignment), but snapshots keep personal data after anonymization, and every login writes
  `lastLoginAt`/`loginCount`. *Recommendation:* `data` in Phase 1. Revisit in Phase 2 together
  with history scrubbing on anonymization.
- **Q7. History retention.** *Recommendation:* keep every metadata version in Phase 1 (volume
  is small). Phase 2 `core-audit` adds the sweep as a job type with settings
  `history.max-age-days` (default 365), `history.max-versions-per-record` (default 0) and
  dry-run (default on), as today (R32), but never removes a record's newest version. Today's
  age window can remove every version of an old record.
- **Q8. Provenance table.** Reuse `module_provisioned_resource` with `module_id = core` and
  `resource_type` = collection name, or add a table? *Recommendation:* reuse it. Reserve the
  module id `core`. At cutover (Phase 7) one migration maps today's 18 upper-case resource
  types (`W/service/PackageImportService.java:353-430`) to collection names.
- **Q9. Error for API writes to system definition rows.** *Recommendation:* `403` `FORBIDDEN`
  with detail "Collection '`<name>`' is defined by the core metadata package and cannot be
  changed through the API". It is an existing code (`errors.md`), and `READ_ONLY_COLLECTION`
  would claim the whole collection is read-only.
- **Q10. Show provenance through the API?** *Recommendation:* not in Phase 1 (the `migrate`
  report only). Phase 2's admin editors show `meta.provenance: {source, modified}` on system
  records.
- **Q11. Subject token.** ROADMAP's example is `kn.config.ui-route.changed.<tenant>`
  (singular). *Recommendation:* the collection name verbatim (`kn.config.ui-routes.changed…`),
  so no singular-name table exists. Fix the ROADMAP example.
- **Q12. Undelete through revert.** Re-creating a deleted collection or field also needs DDL
  and impact checks. *Recommendation:* no undelete in Phase 1; add it with impact analysis
  (contract item 11) in Phase 2.
- **Q13. Inventory rows look wrong.**
  - `core.metadata.system-collections-package` owns nothing and lists only router goldens,
    which slice 08 replays. *Recommendation:* it owns `metadata-package:core` and
    `nats-subject:kn.config.*`; its tests are the `p1-03` drafts plus the goldens in §6.
  - `core.metadata.field-types` is Phase 1, but its tests are Phase 2 gate journeys
    (`field-types-journey`, `record-parity`). *Recommendation:* split it: Phase 1 basic types
    and the catalog (tests: `p1-03` drafts), Phase 2 the remaining types (tests: the journeys).
  - Contract item 5 has no row. `core.metadata.schema-history` (Phase 2) owns
    `collection-versions` and `field-versions`, which are migration-planner snapshots, not
    metadata history. *Recommendation:* add `core.metadata.history` (Phase 1, kn-core).
  - `core.events.config-broadcast` (slice 05) and this slice both claim the registry rule.
    *Recommendation:* 05 owns transport, stream and gap detection; 03 owns per-collection
    emission and `ConfigRegistry`. Say so in both rows.
  - ROADMAP lists "Metadata history + revert + diff" as foundational P2 (`ROADMAP.md:200`)
    while Phase 1 lists contract item 5 (`ROADMAP.md:736-737`). *Recommendation:* Phase 1
    records history and serves the endpoints; Phase 2 adds the admin UI.
  - The reference `CLAUDE.md` NATS table says `kelta.config.collection.changed.<tenantId>`;
    the code uses the collection id (`W/listener/CollectionConfigEventPublisher.java:41`).
    Only matters for the parity notes.
- **Q14. Two "who changed what" records.** Today's setup audit trail
  (`setup-audit-entries`, Phase 2 row `core.audit.setup-audit-trail`) and the new metadata
  history overlap. *Recommendation:* in Phase 2, serve `setup-audit-entries` as a read model
  over metadata history instead of porting `AuditBeforeSaveHook`, which attributes every
  update to the record's creator (finding list in the report).
- **Q15. Reference fixes worth landing in today's Kelta** (generic bug fixes, allowed while
  Phase 0 ships): the forged-tenant hook run (C22), the field delete broadcast and the
  missing tenant on field events (C16), the setup-audit attribution (Q14), and the hook
  registry switch (C21).
- **Q16. Regex dialect.** Today patterns are Java regex. Rust's `regex` crate has no
  look-around or back-references, so some tenant field patterns may not compile on the new
  stack (C9). *Recommendation:* use `regex` (linear time, no catastrophic backtracking). The
  Phase 7 cutover report lists every tenant pattern that does not compile, and the tenant
  fixes it before cutover. The four system patterns compile in both.

## 6. Test map

Black-box drafts are in `acceptance-drafts/p1-03/`. None has run yet. Those marked "should pass"
check behavior kept from today and must pass on today's stack before kn-acceptance adopts them;
"new-stack only" checks a deliberate change. HTTP drafts first run on kn at the Phase 1 gate,
because they need slices 06, 07, 08, 09a and 10. Router goldens are replayed by slice 08's
golden suite; they are listed here for the rules they pin.

Internal tests use `sqlx::test` databases from spec 02's harness. "golden dump" means a JSON
dump of every reference definition, generated once at the SHA by a throwaway Java program and
checked into kn-core `tests/fixtures/reference-definitions.json`.

| Rule | Test | Where |
|---|---|---|
| R1 | `system-collections.spec.ts › every listed system collection answers a list read` | `kn-acceptance` `api/` (should pass; not yet run) |
| R1 | `core_model::tests::every_collection_is_served_at_api_name` | kn-core unit |
| R2 | `system-collections.spec.ts › a created system record carries the four audit fields` | `kn-acceptance` `api/` (should pass; not yet run) |
| R2 | `package-rows.sh › audit field rows come first` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R3 | `system-collections.spec.ts › create stamps audit fields`, `› update keeps createdBy and createdAt` | `kn-acceptance` `api/` (should pass; not yet run) |
| R3 | `GOLDEN/create_system_collection.json`, `patch_system_collection.json` | slice 08 golden replay |
| R4 | `system-collections.spec.ts › read-only collections refuse every write` | `kn-acceptance` `api/` (should pass; not yet run) |
| R4 | `GOLDEN/create_read_only.json`, `put_read_only.json`, `delete_read_only.json`, `child_create_read_only.json`, `child_put_read_only.json`, `child_delete_read_only.json`, `list_read_only_system.json` | slice 08 golden replay |
| R5 | `system-collections.spec.ts › server-only fields are never served` (skips collections the stack does not serve) | `kn-acceptance` `api/` (should pass; not yet run) |
| R5 | `core_metadata::pipeline::tests::server_only_dropped_on_write_and_absent_on_read` | kn-core unit |
| R6 | `validation.spec.ts › system-maintained field refuses an API value` | `kn-acceptance` `api/` (should pass; not yet run) |
| R6 | `core_metadata::pipeline::tests::system_maintained_rules` | kn-core unit |
| R7 | `validation.spec.ts › fields.collectionId is immutable` | `kn-acceptance` `api/` (should pass; not yet run) |
| R7 | `core_metadata::pipeline::tests::collection_immutable_rules` | kn-core unit |
| R8 | `validation.spec.ts › several invalid fields give several errors` | `kn-acceptance` `api/` (should pass; not yet run) |
| R8 | `core_metadata::validate::tests::rule_order_and_short_circuits` (table-driven) | kn-core unit |
| R9 | `core_metadata::validate::tests::messages_match_reference` (`insta` snapshot of every error) | kn-core unit |
| R9 | `validation.spec.ts › an enum value outside the list is refused`, `› a too-long value is refused` (plus the messages asserted in the R6–R16 cases) | `kn-acceptance` `api/` (should pass; not yet run) |
| R10 | `validation.spec.ts › each error carries code, pointer and requestId` | `kn-acceptance` `api/` (should pass; not yet run) |
| R10 | `GOLDEN/create_validation_error.json`, `patch_validation_error.json`, `child_create_validation_error.json` | slice 08 golden replay |
| R11 | `core_metadata::validate::tests::hook_error_without_field_or_code` | kn-core unit |
| R12 | `validation.spec.ts › wrong value types are refused per type` | `kn-acceptance` `api/` (should pass; not yet run) |
| R12 | `core_catalogs::field_types::tests::accepted_values_per_basic_type` (`proptest`) | kn-core unit |
| R13 | `validation.spec.ts › numeric and boolean strings are coerced` | `kn-acceptance` `api/` (should pass; not yet run) |
| R13 | `core_catalogs::field_types::tests::coercions_match_reference` | kn-core unit |
| R14 | `validation.spec.ts › defaults fill absent fields` | `kn-acceptance` `api/` (should pass; not yet run) |
| R15 | `validation.spec.ts › a duplicate unique value is refused` | `kn-acceptance` `api/` (should pass; not yet run) |
| R16 | `validation.spec.ts › an unresolved reference is refused with meta` | `kn-acceptance` `api/` (should pass; not yet run) |
| R17 | `validation.spec.ts › an unknown attribute is ignored` | `kn-acceptance` `api/` (should pass; not yet run) |
| R18 | `system-collections.spec.ts › another tenant's system record is 404` (needs a second tenant) | `kn-acceptance` `api/` (should pass; not yet run) |
| R18 | `GOLDEN/get_system_other_tenant.json` | slice 08 golden replay |
| R19 | `system-collections.spec.ts › system definitions are visible from a second tenant` (needs a second tenant) | `kn-acceptance` `api/` (should pass; not yet run) |
| R19 | `GOLDEN/get_shared_system_row.json`, `get_shared_system_field.json`, `list_shared_system_rows.json`, `list_shared_system_rows_include_fields.json`, `get_platform_non_system_row_not_found.json`, `get_platform_non_system_field_not_found.json`, `child_get_shared_system_field.json`, `child_get_platform_non_system_field_not_found.json` | slice 08 golden replay |
| R20 | `system-collections.spec.ts › tenants lists only the caller's tenant` (needs a second tenant) | `kn-acceptance` `api/` (should pass; not yet run) |
| R21 | `package-rows.sh › one active definition row per served system collection`, `› field rows follow the projection`, `› indexed means unique or reference`, `› constraints keys are the known six` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R22 | `package-rows.sh › a second migrate keeps every id` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R22 | `core_model::loader::tests::apply_never_deletes` | kn-core integration |
| R23 | `core_model::kernel::tests::kernel_matches_reference` (kernel `CollectionSpec`s vs the golden dump) | kn-core unit |
| R24 | `validation.spec.ts › the number alias is stored as DOUBLE` | `kn-acceptance` `api/` (should pass; not yet run) |
| R24 | `core_catalogs::field_types::tests::aliases_resolve_like_reference` | kn-core unit |
| R25 | `config-broadcast.sh › a field added on pod A is used on pod B` | `kn-acceptance` `platform/` (should pass; not yet run; needs two replicas) |
| R26 | `config-broadcast.sh › a system record changed on pod A is fresh on pod B` | `kn-acceptance` `platform/` (should pass; not yet run; needs two replicas) |
| R26 | `GOLDEN/create_system_collection.json`, `patch_system_collection.json`, `delete_system_collection.json` (`cache.evict` after the write) | slice 08 golden replay |
| R27 | `config-broadcast.sh › read-after-write on the writing pod` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R28 | `core_metadata::provenance::tests::hash_matches_reference_vectors` (vectors computed with the reference algorithm) and `::create_then_adopt` | kn-core unit + integration |
| R29 | `core_metadata::provenance::tests::removal_decisions` | kn-core unit |
| R30 | `core_metadata::natural_key::tests::formats_match_reference` | kn-core unit |
| R31 | `history.spec.ts › a no-op update writes no version` (new-stack only: today system collections have no history) | `kn-acceptance` `metadata-contract/` (not yet run) |
| R31 | `core_metadata::history::tests::snapshot_without_server_only`, `::versions_serialized_per_record` | kn-core integration |
| R32 | `core_metadata::history::tests::retention_defaults_recorded` (setting definitions only; the sweep is Phase 2) | kn-core unit |
| R33 | `package-rows.sh › definition rows belong to the system tenant` | `kn-acceptance` `platform/` (should pass; not yet run) |
| C1 | `core_model::registry::tests::built_from_embedded_package_without_db` | kn-core unit |
| C1 | `package-rows.sh › kernel and package rows exist after migrate` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C2 | `core_model::startup::tests::not_ready_while_definition_rows_missing` | kn-core integration |
| C3 | `system-collections.spec.ts › collections outside the installed packages are 404` (new-stack only) | `kn-acceptance` `api/` (not yet run) |
| C4 | `core_model::loader::tests::updates_changed_attribute`, `::deactivates_removed_field`, `::writes_version_and_event_per_changed_row` | kn-core integration |
| C4 | `package-rows.sh › a second migrate writes nothing` (new-stack only: counts versions and outbox rows) | `kn-acceptance` `platform/` (not yet run) |
| C5 | `package-rows.sh › system field types are catalog keys` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C5 | `system-collections.spec.ts › system field rows carry catalog keys and descriptions` (new-stack only) | `kn-acceptance` `api/` (not yet run) |
| C6 | `system-collections.spec.ts › field-types lists the basic types and refuses writes` (new-stack only) | `kn-acceptance` `metadata-contract/` (not yet run) |
| C6 | `core_catalogs::field_types::tests::field_type_rows_are_shared_system_rows` (RLS: readable by every tenant, writable by none) | kn-core integration |
| C7 | `core_catalogs::storage::tests::storage_set_is_closed` (exhaustive `match` + `insta` snapshot of the set) | kn-core unit |
| C8 | `validation.spec.ts › a field-level immutable field accepts its stored value` (new-stack only; skips without `FIELD_IMMUTABLE_PROBE`, because no Phase 1 collection has a field-level immutable field) | `kn-acceptance` `api/` (not yet run) |
| C8 | `core_metadata::pipeline::tests::field_immutable_same_value_accepted` | kn-core unit |
| C9 | `core_model::package::tests::invalid_pattern_refused` | kn-core unit |
| C10 | `core_model::package::tests::files_match_schema`, `::semantic_checks_report_every_problem`, `::format_covers_reference_definitions` (golden dump round trip) | kn-core unit |
| C10 | `core_model::loader::tests::migrate_fails_on_missing_column` | kn-core integration |
| C11 | `core_metadata::pipeline::tests::data_and_log_kinds_write_no_version_or_config_event` | kn-core unit |
| C12 | `core_metadata::history::tests::version_in_same_transaction`, `::version_failure_fails_write` | kn-core integration |
| C13 | `history.spec.ts › a version names the caller and source API` (new-stack only) | `kn-acceptance` `metadata-contract/` (not yet run) |
| C14 | `history.spec.ts › history lists versions newest first`, `› diff shows the changed field`, `› revert restores and writes a new version`, `› revert to the current state writes nothing`, `› history outlives the record` (new-stack only) | `kn-acceptance` `metadata-contract/` (not yet run) |
| C15 | `history.spec.ts › record-versions has no system-collection rows` (new-stack only; skips while `record-versions` is not served) | `kn-acceptance` `metadata-contract/` (not yet run) |
| C15 | `core_metadata::history::tests::history_read_needs_record_read` | kn-core integration |
| C16 | `core_metadata::pipeline::tests::one_config_changed_per_committed_write`, `::rollback_enqueues_nothing`; `kn-protocol` schema check of the payload | kn-core integration |
| C16 | `config-broadcast.sh › a field deleted on pod A is gone on pod B` (expected `XFAIL` on today's stack) | `kn-acceptance` `platform/` (not yet run) |
| C17 | trybuild: `ConfigDelivery` cannot be built outside `core-events`; `apply` without a delivery does not compile; `local_echo` refuses a receipt from an uncommitted transaction | kn-core compile-fail |
| C18 | `core_events::registry::tests::deliveries_during_initial_load_are_applied`, `::gap_triggers_full_reload` | kn-core integration |
| C19 | `core_events::registry::tests::duplicate_event_applied_once` | kn-core unit |
| C20 | `core_metadata::provenance::tests::upgrade_updates_unedited_created`, `::keeps_edited_and_adopted`, `::never_recreates_deleted`, `::never_deletes` | kn-core integration |
| C20 | `package-rows.sh › core records have provenance rows` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C21 | `kn_core::wiring::tests::startup_refuses_unknown_binding` + `insta` snapshot of every hook and handler binding | kn-core unit |
| C22 | `system-collections.spec.ts › a foreign tenantId is refused` (new-stack only) | `kn-acceptance` `api/` (not yet run) |
| C22 | `GOLDEN/create_system_explicit_tenant.json`, new-stack expectation `400` | slice 08 golden replay |
| C23 | `system-collections.spec.ts › systemCollection cannot be set through the API`, `› system definition rows refuse API writes` (new-stack only) | `kn-acceptance` `api/` (not yet run) |
| C24 | `system-collections.spec.ts › a user collection cannot take a system collection name` (new-stack only) | `kn-acceptance` `api/` (not yet run) |
| C25 | `core_metadata::pipeline::tests::new_ids_are_uuid_v7` | kn-core unit |

Totals: 33 rules, 25 changes, 86 test-map rows (43 name a kn-acceptance draft, 7 a golden
replay, 36 an internal kn-core test).

## 7. Contracts touched

- `kn-protocol`:
  - `schemas/metadata/package.v1.schema.json` (manifest, collection document, field, record
    file), generated by `schemars` from `core-model` and checked in.
  - `schemas/metadata/field-type.v1.schema.json` (a `field-types` record).
  - `schemas/events/config-changed.v1.schema.json` and the event-type entry
    `kn.config.changed` for the `event-types` catalog.
  - OpenAPI: `/api/field-types` (generic collection paths), and for every system collection
    `GET /api/{collection}/{id}/_history`, `GET /api/{collection}/{id}/_history/{version}`,
    `GET /api/{collection}/{id}/_diff`, `POST /api/{collection}/{id}/_revert`, with the
    `metadata-diffs` and `metadata-reverts` resource types. No new error code (Q9).
- NATS: `kn.config.<collection>.changed.<tenantId>`. Slice 05 provisions the stream and the
  native de-duplication window.
- Database (kn-core `docs/schema.md`): migration `0004_field_type.sql` creates `field_type`
  (id, tenant_id, the `field-types` columns, audit columns, unique `(tenant_id, key)`) with
  spec 02's shared-system-rows policy in the pinned, fail-closed form and the app-role grants.
  `record_version` and `module_provisioned_resource` are used as spec 02 creates them. The
  migrate step list gains step 1, `load-core-metadata-package`.
- Rust API (kn-core, rustdoc): `core_model::{CollectionSpec, FieldSpec, Tenancy, Kind,
  SystemCollectionRegistry, kernel, Package}`, `core_catalogs::field_types::{StorageType,
  FieldTypeEntry, FieldTypeCatalog}`, `core_metadata::{validate, FieldError, WriteStage,
  history, provenance, apply_package}`, `core_events::{ConfigChanged, ConfigRegistry,
  ConfigDelivery, OutboxReceipt, local_echo}`.

## 8. Docs to update

- kn-core `CLAUDE.md`: how to add a system collection (package file + migration for its table
  + explicit bindings in `main()`), how to pick its `kind`, the registry rule ("mutate only
  through `ConfigRegistry::apply`"), and the pitfall entries for unknown binding names and
  same-pod refresh.
- kn-core `docs/metadata-package.md`: the package format, checks, loader and apply rule.
- kn-core `docs/system-collections.md` and `docs/field-types.md`: generated from the package
  and the catalog by a test that fails when they are stale.
- kn-core `docs/schema.md`: `field_type` and the step list.
- `ROADMAP.md`: storage set (Q3), subject example (Q11), history phase wording (Q13). Craig
  edits these after review.
- `specs/p1/README.md`: slice 03 dependency on 05 (Q1) and status.
- `inventory/features.yaml`: the rows in Q13; status green when the drafts pass on both stacks.
- This status line.

## Appendix A — the 95 system collections and their targets

"Today" flags: `RO` read-only, `not TS` not tenant-scoped. Tenancy uses the package format
values. Kind is given for kernel and core-package collections; a module package picks its own.
Target "kernel" means declared in Rust; "core package" means `kn-core/metadata/system/`, shipped
with the slice that owns its inventory row (Q2).

Totals: 6 kernel (5 today + `field-types`), 53 core package, 37 module package (Phase 6 repos;
`kn-identity` and `kn-files` rows are Phase 5, `kn-notify` rows Phase 2 and 5).


| # | Collection | Table | Today | Tenancy | Kind | Target | Inventory row (phase) |
|---|---|---|---|---|---|---|---|
| 0 | `tenants` | `tenant` | not TS | self | config | kernel | `core.tenancy.tenants` (1) |
| 1 | `users` | `platform_user` | — | tenant | data | kernel | `core.identity-data.users` (1) |
| 2 | `profiles` | `profile` | — | tenant | config | kernel | `core.authz.profiles` (2) |
| 3 | `collections` | `collection` | — | shared | config | kernel | `core.metadata.collections` (1) |
| 4 | `fields` | `field` | — | shared | config | kernel | `core.metadata.fields` (1) |
| 5 | `user-groups` | `user_group` | — | tenant | config | core package | `core.authz.groups` (2) |
| 6 | `group-memberships` | `group_membership` | — | tenant | config | core package | `core.authz.groups` (2) |
| 7 | `profile-system-permissions` | `profile_system_permission` | — | tenant | config | core package | `core.authz.profiles` (2) |
| 8 | `profile-object-permissions` | `profile_object_permission` | — | tenant | config | core package | `core.authz.profiles` (2) |
| 9 | `profile-field-permissions` | `profile_field_permission` | — | tenant | config | core package | `core.authz.profiles` (2) |
| 10 | `delegated-admin-scopes` | `delegated_admin_scope` | — | tenant | config | core package | `core.authz.delegated-admin` (2) |
| 11 | `page-layouts` | `page_layout` | — | tenant | config | core package | `core.ui-meta.page-layouts` (2) |
| 12 | `layout-sections` | `layout_section` | — | tenant | config | core package | `core.ui-meta.page-layouts` (2) |
| 13 | `layout-fields` | `layout_field` | — | tenant | config | core package | `core.ui-meta.page-layouts` (2) |
| 14 | `layout-related-lists` | `layout_related_list` | — | tenant | config | core package | `core.ui-meta.page-layouts` (2) |
| 15 | `layout-assignments` | `layout_assignment` | — | tenant | config | core package | `core.ui-meta.layout-assignments` (2) |
| 16 | `layout-rules` | `layout_rule` | — | tenant | config | core package | `core.ui-meta.layout-rules` (2) |
| 17 | `list-views` | `list_view` | — | tenant | config | core package | `core.ui-meta.list-views` (2) |
| 18 | `user-ui-preferences` | `user_ui_preference` | — | tenant | data | core package | `core.ui-meta.saved-views-favorites` (2) |
| 19 | `ui-pages` | `ui_page` | — | tenant | config | core package | `core.ui-meta.page-builder` (2) |
| 20 | `ui-menus` | `ui_menu` | — | tenant | config | core package | `core.ui-meta.menus` (2) |
| 21 | `ui-menu-items` | `ui_menu_item` | — | tenant | config | core package | `core.ui-meta.menus` (2) |
| 22 | `ui-translations` | `ui_translation` | — | tenant | config | core package | `core.ui-meta.translations` (2) |
| 23 | `global-picklists` | `global_picklist` | — | tenant | config | core package | `core.metadata.picklists` (2) |
| 24 | `picklist-values` | `picklist_value` | — | tenant | config | core package | `core.metadata.picklists` (2) |
| 25 | `picklist-dependencies` | `picklist_dependency` | — | tenant | config | core package | `core.metadata.picklists` (2) |
| 26 | `record-types` | `record_type` | — | tenant | config | core package | `core.metadata.record-types` (2) |
| 27 | `record-type-picklists` | `record_type_picklist` | not TS | child of `recordTypeId` | config | core package | `core.metadata.record-types` (2) |
| 28 | `validation-rules` | `validation_rule` | — | tenant | config | core package | `core.metadata.validation-rules` (2) |
| 29 | `record-scripts` | `record_script` | — | tenant | config | core package | `core.scripts.record-scripts` (3) |
| 30 | `record-shares` | `record_share` | — | tenant | data | core package | `core.authz.record-shares` (2) |
| 31 | `quick-actions` | `quick_action` | — | tenant | config | core package | `core.ui-meta.quick-actions` (2) |
| 32 | `scripts` | `script` | — | tenant | config | core package | `core.scripts.scripts` (3) |
| 33 | `script-triggers` | `script_trigger` | not TS | child of `scriptId` | config | core package | `core.scripts.script-triggers` (3) |
| 34 | `flows` | `flow` | — | tenant | config | core package | `core.flows.definitions` (3) |
| 35 | `approval-processes` | `approval_process` | — | tenant | config | core package | `core.approvals.processes` (3) |
| 36 | `approval-steps` | `approval_step` | not TS | child of `approvalProcessId` | config | core package | `core.approvals.processes` (3) |
| 37 | `approval-instances` | `approval_instance` | — | tenant | data | core package | `core.approvals.runtime` (3) |
| 38 | `approval-step-instances` | `approval_step_instance` | not TS | child of `approvalInstanceId` | data | core package | `core.approvals.runtime` (3) |
| 39 | `scheduled-jobs` | `scheduled_job` | — | tenant | config | core package | `core.flows.scheduled-jobs` (3) |
| 40 | `email-templates` | `email_template` | — | tenant | (module decides) | module package `kn-notify` | `notify.email-templates` (2) |
| 41 | `campaigns` | `email_campaign` | RO | tenant | (module decides) | module package `kn-campaigns` | `campaigns.campaigns` (6) |
| 42 | `campaign-recipients` | `email_campaign_recipient` | RO | tenant | (module decides) | module package `kn-campaigns` | `campaigns.campaigns` (6) |
| 43 | `email-suppressions` | `email_suppression` | RO | tenant | (module decides) | module package `kn-notify` | `notify.suppression-unsubscribe` (5) |
| 44 | `chat-queues` | `chat_queue` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.chat` (6) |
| 45 | `chat-conversations` | `chat_conversation` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.chat` (6) |
| 46 | `chat-messages` | `chat_message` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.chat` (6) |
| 47 | `chat-participants` | `chat_participant` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.chat` (6) |
| 48 | `mailboxes` | `mailbox` | RO | tenant | (module decides) | module package `kn-support` | `support.mailbox-admin` (6) |
| 49 | `mailbox-access` | `mailbox_access` | RO | tenant | (module decides) | module package `kn-support` | `support.mailbox-admin` (6) |
| 50 | `mailbox-threads` | `mailbox_thread` | RO | tenant | (module decides) | module package `kn-support` | `support.console` (6) |
| 51 | `mailbox-messages` | `mailbox_message` | RO | tenant | (module decides) | module package `kn-support` | `support.console` (6) |
| 52 | `mailbox-attachments` | `mailbox_attachment` | RO | tenant | (module decides) | module package `kn-support` | `support.console` (6) |
| 53 | `mailbox-inbound-events` | `mailbox_inbound_event` | RO | tenant | (module decides) | module package `kn-support` | `support.inbound-ingest` (6) |
| 54 | `mailbox-templates` | `mailbox_template` | — | tenant | (module decides) | module package `kn-support` | `support.auto-reply` (6) |
| 55 | `telehealth-availability` | `telehealth_availability` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.provider-availability` (6) |
| 56 | `telehealth-appointments` | `telehealth_appointment` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.scheduling` (6) |
| 57 | `video-sessions` | `video_session` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.video` (6) |
| 58 | `telehealth-archives` | `telehealth_archive` | — | tenant | (module decides) | module package `kn-telehealth` | `telehealth.archival` (6) |
| 59 | `watch-targets` | `watch_target` | — | tenant | (module decides) | module package `kn-alerting` | `alerting.watch-model` (6) |
| 60 | `watches` | `watch` | — | tenant | (module decides) | module package `kn-alerting` | `alerting.watch-model` (6) |
| 61 | `analytics-events` | `analytics_event` | RO | tenant | (module decides) | module package `kn-analytics` | `analytics.capture` (6) |
| 62 | `wins` | `win` | — | tenant | (module decides) | module package `kn-alerting` | `alerting.wins` (6) |
| 63 | `seo-pages` | `seo_page` | RO | tenant | (module decides) | module package `kn-alerting` | `alerting.seo-pages` (6) |
| 64 | `connected-apps` | `connected_app` | — | tenant | config | core package | `core.identity-data.connected-apps` (5) |
| 65 | `connected-app-tokens` | `connected_app_token` | not TS | child of `connectedAppId` | data | core package | `core.identity-data.connected-apps` (5) |
| 66 | `oidc-providers` | `oidc_provider` | — | tenant | (module decides) | module package `kn-identity` | `identity.oidc-federation` (5) |
| 67 | `saml-providers` | `saml_provider` | — | tenant | (module decides) | module package `kn-identity` | `identity.saml-sso` (5) |
| 68 | `credentials` | `credential` | — | tenant | config | core package | `core.tenancy.credentials-vault` (3) |
| 69 | `credential-oauth-tokens` | `credential_oauth_token` | RO | tenant | data | core package | `core.tenancy.credentials-vault` (3) |
| 70 | `api-specs` | `api_spec` | — | tenant | (module decides) | module package `kn-external-data` | `external-data.api-specs` (6) |
| 71 | `api-operations` | `api_operation` | RO | tenant | (module decides) | module package `kn-external-data` | `external-data.api-specs` (6) |
| 72 | `reports` | `report` | — | tenant | (module decides) | module package `kn-analytics` | `analytics.reports` (6) |
| 73 | `report-folders` | `report_folder` | — | tenant | (module decides) | module package `kn-analytics` | `analytics.reports` (6) |
| 74 | `dashboards` | `dashboard` | — | tenant | (module decides) | module package `kn-analytics` | `analytics.dashboards` (6) |
| 75 | `dashboard-components` | `dashboard_component` | — | tenant | (module decides) | module package `kn-analytics` | `analytics.dashboards` (6) |
| 76 | `notes` | `note` | — | tenant | (module decides) | module package `kn-files` | `files.notes` (5) |
| 77 | `attachments` | `file_attachment` | — | tenant | (module decides) | module package `kn-files` | `files.attachments` (5) |
| 78 | `bulk-jobs` | `bulk_job` | — | tenant | (module decides) | module package `kn-dataops` | `dataops.bulk-jobs` (6) |
| 79 | `packages` | `package` | — | tenant | data | core package | `core.tenancy.packages` (2) |
| 80 | `package-items` | `package_item` | not TS | child of `packageId` | data | core package | `core.tenancy.packages` (2) |
| 81 | `migration-runs` | `migration_run` | — | tenant | data | core package | `core.storage.schema-migrations` (1) |
| 82 | `security-audit-logs` | `security_audit_log` | RO | tenant | log | core package | `core.audit.security-audit-log` (2) |
| 83 | `setup-audit-entries` | `setup_audit_trail` | RO | tenant | log | core package | `core.audit.setup-audit-trail` (2) |
| 84 | `field-history` | `field_history` | RO | tenant | log | core package | `core.audit.field-history` (2) |
| 85 | `record-versions` | `record_version` | RO | tenant | log | core package | `core.audit.record-versions` (2) |
| 86 | `script-execution-logs` | `script_execution_log` | RO | tenant | log | core package | `core.scripts.scripts` (3) |
| 87 | `flow-executions` | `flow_execution` | RO | tenant | log | core package | `core.flows.executions` (3) |
| 88 | `job-execution-logs` | `job_execution_log` | RO not TS | child of `jobId` | log | core package | `core.flows.scheduled-jobs` (3) |
| 89 | `bulk-job-results` | `bulk_job_result` | RO not TS | child of `bulkJobId` | (module decides) | module package `kn-dataops` | `dataops.bulk-jobs` (6) |
| 90 | `email-logs` | `email_log` | RO | tenant | (module decides) | module package `kn-notify` | `notify.email-send` (2) |
| 91 | `login-history` | `login_history` | RO | tenant | log | core package | `core.audit.login-history` (2) |
| 92 | `collection-versions` | `collection_version` | RO not TS | child of `collectionId` | log | core package | `core.metadata.schema-history` (2) |
| 93 | `field-versions` | `field_version` | RO not TS | child of `collectionVersionId` | log | core package | `core.metadata.schema-history` (2) |
| 94 | `migration-steps` | `migration_step` | RO not TS | child of `migrationRunId` | log | core package | `core.storage.schema-migrations` (1) |
| new | `field-types` | `field_type` | — | shared | config | kernel | `core.metadata.field-types` (1) |

## Appendix B — the 28 field types

One row per `FieldType` constant at the SHA (`RC/model/FieldType.java:15-118`). "Column today"
is `RC/storage/CollectionTableDdl.java:424-488`; the kn column is the same, so package check 8
and slice 07's DDL accept exactly it. "Accepted today" is
`RC/validation/DefaultValidationEngine.java:170-288`; "Coerced" is
`RC/validation/TypeCoercionService.java:91-290`. "Renderer" is the UI control key after
`kelta-ui/app/src/utils/normalizeFieldType.ts:8-49` and
`kelta-ui/app/src/components/fieldControl/controls.tsx:410-439` (an unknown key falls back to
`string`, `kelta-ui/app/src/components/fieldControl/registry.tsx:15`). "Aliases" are the inputs
other than the key itself that slice 07 accepts
(`kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/FieldLifecycleHook.java:27-58`,
`:142-151`); every key is also accepted as written.

| Key | Column today | Storage type (parameters) | Accepted today | Coerced | Renderer | Aliases | Phase |
|---|---|---|---|---|---|---|---|
| `STRING` | `TEXT` | `string` | string | — | `string` | `string` | 1 |
| `TEXT` | `TEXT` | `text` | string | — | `string` | `text` | 1 |
| `INTEGER` | `INTEGER` | `integer` (`bits: 32`) | integral number in 32-bit range | numeric string; integral double; `"10.0"` | `number` | — | 1 |
| `LONG` | `BIGINT` | `integer` (`bits: 64`) | integral number in 64-bit range | numeric string | `number` | — | 1 |
| `DOUBLE` | `DOUBLE PRECISION` | `float` | any number | numeric string | `number` | `number` | 1 |
| `BOOLEAN` | `BOOLEAN` | `boolean` | boolean | `"true"`/`"false"`, any case, trimmed | `boolean` | `boolean` | 1 |
| `DATE` | `DATE` | `date` | ISO date or date-time | parsed to a date | `date` | `date` | 1 |
| `DATETIME` | `TIMESTAMP` | `datetime` | ISO instant, local date-time (as UTC), or date (start of day) | parsed to an instant | `datetime` | `datetime` | 1 |
| `JSON` | `JSONB` | `json` | object, array, string, number or boolean | — | `json` | `json`, `object`, `array` | 1 |
| `LOOKUP` | `VARCHAR(36)`, FK `ON DELETE SET NULL` | `reference` (`relationship: LOOKUP`) | string id | — | `master_detail` | `lookup` | 1 |
| `MASTER_DETAIL` | `VARCHAR(36)`, FK `ON DELETE CASCADE` | `reference` (`relationship: MASTER_DETAIL`) | string id | — | `master_detail` | `master_detail`, `reference` | 1 |
| `REFERENCE` | `VARCHAR(36)` | — | string id | — | `master_detail` | — | not ported (§4) |
| `ARRAY` | `JSONB` | `json`, array values only | array | — | `json` | — (lowercase `array` → `JSON`) | 2 |
| `PICKLIST` | `VARCHAR(255)` | `string` (`maxLength: 255`) | string in the value set | — | `picklist` | `picklist` | 2 |
| `MULTI_PICKLIST` | `TEXT[]` | `string` (`many: true`) | array of strings in the value set (`picklist` error) | — | `multi_picklist` | `multi_picklist` | 2 |
| `CURRENCY` | `NUMERIC(18,2)` + `<col>_currency_code VARCHAR(3)` | `decimal` (`precision: 18`, `scale: 2`) + companion `string` (`maxLength: 3`) | any number | numeric string | `currency` | `currency` | 2 |
| `PERCENT` | `NUMERIC(8,4)` | `decimal` (`precision: 8`, `scale: 4`) | any number | numeric string | `percent` | `percent` | 2 |
| `AUTO_NUMBER` | `VARCHAR(100)` | `string` (`maxLength: 100`), system-maintained | string or number | — | `auto_number` | `auto_number` | 2 |
| `PHONE` | `VARCHAR(40)` | `string` (`maxLength: 40`), pattern `^[+]?[0-9() \-.ext]+$` | matching string or empty | — | `phone` | `phone` | 2 |
| `EMAIL` | `VARCHAR(320)` | `string` (`maxLength: 320`), pattern `^[^@\s]+@[^@\s]+\.[^@\s]+$` | matching string or empty | — | `email` | `email` | 2 |
| `URL` | `VARCHAR(2048)` | `string` (`maxLength: 2048`), pattern `^(https?\|ftp)://.*` | matching string or empty | — | `url` | `url` | 2 |
| `RICH_TEXT` | `TEXT` | `text` | string | — | `rich_text` | `rich_text` | 2 |
| `ENCRYPTED` | `BYTEA` | `bytes` | string (encrypted before storage, never served) | — | `encrypted` | `encrypted` | 2 |
| `EXTERNAL_ID` | `VARCHAR(255)` + unique index | `string` (`maxLength: 255`), unique | string | — | `external_id` | `external_id` | 2 |
| `GEOLOCATION` | `DOUBLE PRECISION` (latitude) + `<col>_longitude DOUBLE PRECISION` | `float` + companion `float` | object or array | — | `geolocation` | `geolocation` | 2 |
| `FORMULA` | none | none (computed; result type from `returnType`) | anything (not stored) | — | `formula` | `formula` | 2 |
| `ROLLUP_SUMMARY` | none | none (computed) | anything (not stored) | — | `rollup_summary` | `rollup_summary` | 2 |
| `VECTOR` | `vector(n)`, `n` 1–16000, default 1536 | `vector` (`dimension`) | array of numbers | — | `string` | `vector` | 2 |

Notes:

- No lowercase `integer`, `long` or `double` alias exists today, and none is added (R24). The UI
  creates every number field as `number`, so as `DOUBLE`.
- Lowercase `array` creates a `JSON` field through the field API, while
  `W/service/CollectionLifecycleManager.java:1177` reads a stored `array` row as `ARRAY`. kn
  keeps the field API's mapping; stored rows always hold keys (C5).
- `REFERENCE` stored rows, if any exist, are mapped at cutover (Phase 7); the inventory owes the
  usage check.
- The URL pattern is written here in its equivalent single-anchor form; the reference pattern
  is `^https?://.*` or `^ftp://.*`.
