# P1.07 — Collections, fields (basic types), relationships, DDL + reconcile, wizard API

> **Current contract:** For current collection creation, [P10/09 R7](../p10/09-wire-ids.md) requires a unique three-letter `idPrefix` on every tenant-defined collection. Current record and reference linkage follows that slice’s wire-ID rules.

> **Status:** ✅ Built (2026-11-01). Merged: kelta-io/kn-sdk-rust#10 `v0.8.0` (the DDL session),
> kelta-io/kn-core#10 `v0.8.0` (the slice body), #12 (`_define` answers every error at once) and
> #14 `v0.11.0` (the routes behind core-authz's caller check; security path, reviewed by Craig),
> kelta-io/kn-protocol#8, kelta-io/kn-acceptance#14, and kn-dev (`kn` on kn-core `v0.11.0` and
> kn-identity `v0.1.1`). Moved to slice
> 08: the `displayFieldId` relationship pointer (C22), the error envelope's `meta.requestId`, and
> replacing `_define`'s interim permission check with the `collections` collection's
> `writePermission` data. §9 "As built" lists what differs from the text, marked "(build
> 2026-11-01)".
> Spec reviewed 2026-11-01 by the main Claude session under Craig's delegation
> ("use your best judgement"): every §5 recommendation accepted as written, the product
> decisions Q1–Q3 included. The spec 03 parts of Q5, Q6, Q8 and Q9 (effect and delete hooks,
> the kernel `fields` attributes `immutable` and `columnName`, `UNIQUE (tenant_id, id)` on every
> tenant table, `step` on the migrate report lines) are built by slice 03 and amended in spec 03
> by its build PR. The spec 02 parts of Q4, Q7 and Q9 are built by this slice (spec 02 §9).
> **Repos:** kn-core; kn-sdk-rust `kn-db` (the DDL session, Q4) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** subagent of kn-dev orchestrator session, 2026-11-01
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`,
`ST/` = `RC/storage/`, `HK/` =
`kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`,
`E2E/` = `e2e-tests/`, `HAR/` = `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/`,
`GOLDEN/` = `kelta-platform/runtime/runtime-core/src/test/resources/router-golden/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`. "Spec 02" … "spec 05" are
[`02-kn-db.md`](02-kn-db.md), [`03-kernel-metadata.md`](03-kernel-metadata.md),
[`04-settings.md`](04-settings.md) and [`05-outbox-events.md`](05-outbox-events.md); their terms
(`TenantTx`, `PlatformTx`, `TenantScope`, the write pipeline, `ConfigChanged`,
`ConfigRegistry`, the field-type catalog, the package format) are used here as defined there.

## 1. Scope

Inventory rows: `core.metadata.collections`, `core.metadata.collection-wizard` (the API; the
wizard page is slice 11), `core.metadata.fields`, `core.metadata.relationships`,
`core.storage.physical-ddl`.

This slice lets a tenant define its own data. A tenant admin creates a **user collection** and
its **fields** through the generic CRUD of the `collections` and `fields` kernel collections
(spec 03; served by slice 08's engine), or in one call through the wizard API. Each definition
change creates, alters or drops the collection's **user table** in the tenant's **data schema**
in the same transaction as the definition rows, so a definition and its table never disagree.
`kn migrate` reconciles every tenant's user tables to their definitions. Slice 08 then serves
records of user collections over JSON:API. The slice moves these gate suites: collections-crud,
collection-fields and collection-wizard (API side), and, with slice 08, record-crud and
record-list on user collections.

It delivers, in kn-core:

- **Collection and field hooks** (`core-metadata`): the validator hooks and effect hooks bound
  to `collections` and `fields` (§2, §3).
- **The DDL engine** (a new crate, here called `core-storage`): plans DDL from a definition
  change and applies it through `kn-db`'s DDL session (Q4), under the storage contract below.
- **The reconcile step** `reconcile-collection-tables`: a `kn migrate` post-migrate step after
  spec 03's package install.
- **The user-collection registry**: every tenant's user collection definitions in a
  `ConfigRegistry`, updated by `ConfigChanged` on `collections` and `fields` (Q17).
- **Two endpoints**: `POST /api/collections/_define` (the wizard API) and
  `GET /api/collections/{name}/schema`.
- **One migration**, `NNNN_collections_fields.sql`: unique indexes on `field`
  `(tenant_id, collection_id, name)` and `(tenant_id, collection_id, column_name)`, so two
  fields of a collection never share a name or a column, active or not (C7); and the schema
  default privilege (storage contract, item 1).

And in kn-sdk-rust `kn-db`: the DDL session (Q4).

### Terms

| Term | Meaning |
|---|---|
| user collection | A `collections` row with `system_collection = false`: a collection a tenant defined. |
| user table | The table that holds a user collection's records. |
| data schema | The tenant's own Postgres schema, `TenantScope::data_schema()` (spec 02). Every user table of the tenant is in it, and nothing else is. |
| definition | A collection row plus its field rows, active or not. |
| definition version | `collection.current_version`: a counter that every committed definition change increases (storage contract, item 10). |
| audit fields | `createdAt`, `createdBy`, `updatedAt`, `updatedBy` (spec 03 R2). |
| DDL session | `kn-db`'s scoped way to run DDL on the data schema inside a `TenantTx` (Q4). |
| confirmation | `?force=true` on a `DELETE` that would destroy stored values (C11, C12). |

### Storage contract (what slice 08 and the converter rely on)

1. **Data schema.** Its name is `TenantScope::data_schema()`, which slice 06 writes to
   `tenant.data_schema` when it creates a tenant. Value: `t_` followed by the slug with hyphens as
   underscores, shortened with an md5 suffix past 63 characters (spec 02 Q10, confirmed here; it
   was the tenant id's hex until migration `0210`). The DDL engine
   creates it on first use: `CREATE SCHEMA IF NOT EXISTS <schema> AUTHORIZATION kn_platform`.
   Tenant provisioning creates nothing for it. This slice's migration runs
   `ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT USAGE ON SCHEMAS TO <app role>` (the
   app role from `session_user`, as spec 02 R18 does), so every data schema is usable by the
   app role without a per-schema grant.
2. **Table name** = the collection name, verbatim (kebab-case allowed, as today:
   `ST/CollectionTableDdl.java:172-173`), always quoted. It is resolved only by
   `TenantTx::user_table(name)` (spec 02 C7). Collection names are ≤ 63 bytes (C8), so the
   name is never truncated.
3. **System columns.** Every user table is a spec 02 tenant table with exactly these columns
   and constraints (names: item 9):

   ```sql
   CREATE TABLE "<schema>"."<collection name>" (
     id         uuid        NOT NULL,
     tenant_id  uuid        NOT NULL,
     created_at timestamptz NOT NULL DEFAULT now(),
     created_by uuid,
     updated_at timestamptz NOT NULL,
     updated_by uuid,
     CONSTRAINT <pk> PRIMARY KEY (id),
     CONSTRAINT <tenant key> UNIQUE (tenant_id, id),
     CONSTRAINT <tenant check> CHECK (tenant_id = '<tenant id>'::uuid)  -- spec p2/12
   );
   ALTER TABLE "<schema>"."<collection name>" ENABLE ROW LEVEL SECURITY;
   ALTER TABLE ONLY "<schema>"."<collection name>" FORCE ROW LEVEL SECURITY;
   CREATE POLICY tenant_isolation ON "<schema>"."<collection name>" FOR ALL …  -- spec 02 policy contract, verbatim
   ```

   There is no other system column: no `record_type_id`, no geo columns, no version column, no
   deleted flag. `id` is a UUIDv7 set by the application. `created_by` and `updated_by` have no
   foreign key (spec 03, Field-type catalog contract). The owner is `kn_platform`; the app role
   has `SELECT, INSERT, UPDATE, DELETE` through spec 02's default privileges, and nothing more.
   Since spec p2/12 a user table has no foreign key to `public.tenant` (it made every `DROP
   TABLE` wait for every tenant's writes): `<tenant check>` pins `tenant_id` to the data
   schema's own tenant.
4. **Field columns.** Each field of the collection, except the four audit fields (they are the
   system columns), has one column named by `field.column_name`. The hook sets it once, on
   create, to the snake_case of the field name with today's algorithm
   (`ST/SqlIdentifiers.java:94-102`: `([a-z])([A-Z])` → `$1_$2`, then `([A-Z]+)([A-Z][a-z])` →
   `$1_$2`, then lower case). It never changes. Slice 08 reads the column from the definition and
   never derives it.
5. **Column types** (the Phase 1 keys; spec 03 Field-type catalog contract, storage types):

   | Field type | Storage type | Column |
   |---|---|---|
   | `STRING` | `string` | `text` |
   | `TEXT` | `text` | `text` |
   | `INTEGER` | `integer` (`bits: 32`) | `integer` |
   | `LONG` | `integer` (`bits: 64`) | `bigint` |
   | `DOUBLE` | `float` | `double precision` |
   | `BOOLEAN` | `boolean` | `boolean` |
   | `DATE` | `date` | `date` |
   | `DATETIME` | `datetime` | `timestamptz` |
   | `JSON` | `json` | `jsonb` |
   | `LOOKUP` | `reference` | `uuid` |
   | `MASTER_DETAIL` | `reference` | `uuid` |

   The engine maps a **storage type** to a column, never a field type key (spec 03 C6).
6. **No database rules on field columns.** Every field column is nullable, has no default and
   no `CHECK`. Required, defaults, lengths, ranges, patterns and enums are write-pipeline rules
   (spec 03 stages 6–8), so changing one never needs DDL (C5).
7. **References.** A `LOOKUP` or `MASTER_DETAIL` column gets
   `FOREIGN KEY (tenant_id, <column>) REFERENCES <target table> (tenant_id, id)`, with
   `ON DELETE SET NULL (<column>)` for `LOOKUP` and `ON DELETE CASCADE` for `MASTER_DETAIL`
   (spec 03; today's semantics, `ST/CollectionTableDdl.java:168-181`). The target table is a
   user table in the same data schema, or a system collection's table in `public` (Q8). So a
   user reference never blocks a delete: no user-table delete answers `23503` because of a user
   reference.
8. **Indexes.** One index on `(tenant_id, <column>)` per reference column, and one unique index
   on `(tenant_id, <column>)` per field with `uniqueConstraint = true` (`unique` in a package or
   a `_define` document). One system index on every user table, `co_<t>` on
   `(tenant_id, created_at, id)`, created with the table and added by reconcile where it is missing
   (kn-dev spec ops/db-query-load B1, B2: the default list order and cursor pages read it). No other
   index. The field's `indexed` attribute is derived: `uniqueConstraint` or reference (spec 03 R21).
9. **Object names** are deterministic, so reconcile finds them by name. With `<t>` the table
   name and `<c>` the column: `pk_<t>`, `tk_<t>` (the `(tenant_id, id)` key), `ck_<t>_tenant`
   (spec p2/12; `fk_<t>_tenant` before it),
   `fk_<t>_<c>`, `ix_<t>_<c>`, `uq_<t>_<c>`, `co_<t>` (the creation-order index, kn-dev spec
   ops/db-query-load B1; kn-db `names::creation_order`); the policy is `tenant_isolation`. A name longer
   than 63 bytes becomes its first bytes plus `_` plus the first 8 hex digits of the SHA-256 of
   the full name, 63 bytes in all (the job of `ST/SqlIdentifiers.java:175-189`, with a hash that
   is the same on every platform).
10. **Definition version.** A collection is created with `current_version` `1` (its audit
    fields, and in `_define` its other fields, are part of that create). After that, every
    transaction that creates, updates or deletes the collection's `collections` row or one of
    its `fields` rows increases `current_version` by exactly 1, once, before it commits. The
    DDL engine does it with a direct `UPDATE` that writes no metadata version and no event of
    its own (the write already has both). It never touches `updated_at`, so the collection's
    ETag does not change. Slice 08 uses it to detect a stale definition (Q10).
11. **Definition and table commit together.** A definition row is visible to another
    transaction if and only if its table or column is (C1). An inactive collection or field
    keeps its table or column (R22).
12. **Deletes drop.** Deleting a field drops its column; deleting a collection drops its table
    (C11, C12).

### DDL engine contract

- **One plan per definition change.** The effect hooks (Q5) turn a committed-to-be change into
  DDL operations, applied in the write's own `TenantTx` through one DDL session:

  | Change | DDL |
  |---|---|
  | collection created | schema if missing; `CREATE TABLE` with the system columns; RLS; policy |
  | field created | `ADD COLUMN`; for a reference, its foreign key and index; for `uniqueConstraint`, its unique index |
  | field `uniqueConstraint` turned on / off | `CREATE UNIQUE INDEX` / `DROP INDEX` |
  | field deleted | `DROP COLUMN` (its foreign key and indexes go with it) |
  | collection deleted | `DROP TABLE` (after its field rows are deleted, C12) |
  | anything else (`displayName`, `required`, `active`, rules, …) | none |

- **Serialized per tenant.** Opening a DDL session takes a transaction-scoped advisory lock
  keyed by the tenant, after setting `lock_timeout` to the setting
  `metadata.ddl.lock-timeout-ms` (new, core package, default `5000`). The same timeout bounds
  every DDL statement, so an `ALTER TABLE` never queues the tenant's record writes behind a long
  reader. A DDL statement on a user table that references a system table (Q8) also locks that
  shared table briefly, one more reason to keep the bound short. A timeout answers `503`
  `SCHEMA_BUSY` with `Retry-After: 1`, detail `The collection's table is busy; retry the
  change`.
- **On the writing pod only.** Other pods never run DDL. They update their registry from the
  `ConfigChanged` events of the write (C2).
- **Errors map, never leak.** A DDL failure rolls the whole write back. `23505` while creating a
  unique index answers `400` `unique` on `/data/attributes/uniqueConstraint`, detail
  `Field '<f>' has duplicate values; remove them before making it unique`. `54011` (too many
  columns) answers `400` `TOO_MANY_COLUMNS` (Q16).

### Reconcile contract (`reconcile-collection-tables`)

A `kn migrate` post-migrate step, listed in `kn::steps()` right after spec 03's package
install.

1. It lists the tenants the package install considers (every tenant not `DECOMMISSIONED`) and
   opens one `TenantTx` per tenant (Q9).
2. Per tenant: **desired** = every user collection's definition (active or not); **actual** =
   the data schema's catalog, read through the DDL session.
3. It creates what is missing: the schema, a table, a system column, a field column, a
   constraint, an index, RLS or the policy (action `CREATE`).
4. It never drops or alters. A table in the data schema with no collection row, or a column
   with no field row, is reported (action `ORPHANED`) and kept. A column whose type differs from
   its field's storage type, or a named object whose definition differs, is reported (action
   `FAILED`), and that tenant's transaction rolls back.
5. A tenant with a `FAILED` item rolls back alone; the step then fails and `migrate` exits `1`.
6. Report: spec 03's format (Loader contract, report format), with `"step":
   "reconcile-collection-tables"` on every line so its lines can be told from the package
   install's. Item lines: `{"kind": "item", "step": …, "tenant": "<id>", "collection": "<name>",
   "object": "<kind> <name>", "action": "CREATE" | "ORPHANED" | "FAILED", "detail": "…"}`, where
   `<kind>` is `schema`, `table`, `column`, `constraint`, `index`, `rls` or `policy`, `collection`
   is absent on an orphaned table, and `detail` is present on `FAILED` only. Summary:
   `{"kind": "summary", "step": …, "actions": {"CREATE": n, "ORPHANED": n, "FAILED": n},
   "tenants": {"reconciled": n, "current": n, "failed": n}}`.
   An up-to-date run prints no item line except `ORPHANED` ones.
7. It is idempotent: a second run creates nothing.

The converter (Phase 7) and anything else that needs a tenant's tables use the same engine:
write the definition rows, then run the planner for that tenant.

### Wizard API contract

`POST /api/collections/_define` creates a collection, its fields and its table in one
transaction.

```json
{"data": {"type": "collection-definitions", "attributes": {
  "name": "projects", "displayName": "Projects", "description": "…", "active": true,
  "displayField": "title",
  "fields": [
    {"name": "title", "type": "STRING", "required": true, "validation": {"maxLength": 200}},
    {"name": "budget", "type": "number"},
    {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users", "relationshipName": "Owner"}},
    {"name": "account", "type": "MASTER_DETAIL", "reference": {"collection": "accounts"}}
  ]}}}
```

- **Attributes** (spec p2/21 adds `encrypted` and `classification`; `serverOnly` stays refused to a
  tenant, whose secret is `classification: secret`) are spec 03's package collection document (Package format contract), limited
  to what a tenant may set: collection keys `name`, `displayName`, `description`, `active`,
  `displayField` (a field name); field keys `name`, `type`, `displayName`, `description`,
  `required`, `unique`, `default`, `enum`, `validation`, `reference` (`collection` by name,
  `relationshipName`), `immutable`, `systemMaintained`, `typeConfig`. Unlike a package, `type`
  accepts the aliases of spec 03 R24. Any other key (`table`, `readOnly`, `tenancy`, `kind`,
  `naturalKey`, `immutableFields`, `owner`, `column`, `serverOnly`) answers `400`
  `VALIDATION_FAILED` on its pointer, detail `'<key>' cannot be set by a tenant`.
- **All or nothing.** It checks the whole document first and answers `400` with every error,
  pointers `/data/attributes/<key>` and `/data/attributes/fields/<i>/<key>` (and
  `/data/attributes/fields/<i>/reference/collection`). Then, in one `TenantTx`, it writes the
  collection, the four audit fields and each field in order through spec 03's write pipeline
  (so each row gets its history version and `ConfigChanged`), sets `displayFieldId`, and
  commits. Any later failure rolls back everything; nothing is left behind.
- **Answer.** `201`, `Location: /api/collections/<id>`, `data` = the `collections` resource,
  `included` = its `fields` resources in field order (audit fields first).
- **Same rules.** Every rule of §2 and §3 for a collection or a field applies, with the same
  codes; only the pointers differ.

### Schema endpoint contract

`GET /api/collections/{name}/schema` keeps today's plain-JSON shape
(`W/controller/CollectionSchemaController.java:90-122`):
`{name, displayName, systemCollection, fields: [{name, type, required, isRelationship,
description, systemMaintained, default?, enum?, reference?: {target, targetField,
relationshipType, relationshipName}}]}`, active fields only, in field order, server-only fields
left out. An unknown or inactive collection answers `404` `COLLECTION_NOT_FOUND`. For a user
collection the list now starts with the four audit fields (C16).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A collection create without `name` answers `400` `VALIDATION_FAILED` on `/data/attributes/name`, detail `Collection name is required`. | `HK/CollectionLifecycleHook.java:48-51`; hook errors without a code become `VALIDATION_FAILED`: `RC/query/DefaultQueryEngine.java:925-932` |
| R2 | A collection name must match `^[a-z][a-z0-9_-]*$`, else `400` `VALIDATION_FAILED`, detail `Collection name must start with a lowercase letter and contain only lowercase letters, numbers, underscores, and hyphens`. | `HK/CollectionLifecycleHook.java:56-59` |
| R3 | A create fills `currentVersion` `1`, `active` `true` and `path` `/api/<name>`. | `HK/CollectionLifecycleHook.java:65-77` |
| R4 | A collection name is unique per tenant: a duplicate answers `400` `unique` (spec 03 R9, R15). | `RC/model/system/CoreSystemCollections.java:119-159` (`name` unique) |
| R5 | A collection's name cannot change. Detail `Collection name cannot be changed after creation (it is '<name>'); change the display name instead` (code: C10). | `HK/CollectionLifecycleHook.java:93-114` |
| R6 | A name that is a platform API segment answers `400` `RESERVED_COLLECTION_NAME`, detail `Collection name '<name>' is reserved by the platform API (/api/<name>); choose another name` (the set: C14). | `W/listener/ReservedCollectionNameHook.java:27`, `:70-81`; `W/interceptor/GatewayStaticRoutes.java:35-50` |
| R7 | `systemCollection` cannot be set or changed through the API (spec 03 C23 decides the code). | `HK/CollectionLifecycleHook.java:43-45`, `:96-100`, `:123-127` |
| R8 | A field create without `name` answers `400` `VALIDATION_FAILED`, detail `Field name is required`. | `HK/FieldLifecycleHook.java:75-77` |
| R9 | Reserved field names: `id`, `createdAt`, `updatedAt`, `createdBy`, `updatedBy`, `tenantId`, `type`, `attributes`, `relationships`: `400` `VALIDATION_FAILED`, detail `Field name '<name>' is reserved and cannot be used`. | `HK/FieldLifecycleHook.java:61-64`, `:82-85` |
| R10 | A field name must match `^[a-zA-Z][a-zA-Z0-9_]*$`, else `400` `VALIDATION_FAILED`, detail `Field name must start with a letter and contain only letters, numbers, and underscores`. | `HK/FieldLifecycleHook.java:88-91` |
| R11 | A field type outside the accepted set answers `400` `VALIDATION_FAILED` on `/data/attributes/type`, detail `Invalid field type: '<type>'`. Phase 1 accepts the basic types and their aliases (spec 03 Q5, R24); a Phase 2 type is refused the same way. | `HK/FieldLifecycleHook.java:27-46`, `:98-101` |
| R12 | An alias is stored as its canonical key (`number` → `DOUBLE`, `object` and `array` → `JSON`, `reference` → `MASTER_DETAIL`, `string` → `STRING`, …). | `HK/FieldLifecycleHook.java:54-59`, `:102-105`, `:133-137` |
| R13 | A field create fills `active` `true`. | `HK/FieldLifecycleHook.java:108-110` |
| R14 | Each field has one column of its type, named with today's snake_case rule; a record write stores each value in it and a read returns it. | `ST/CollectionTableDdl.java:113-185`, `:424-462`; `ST/SqlIdentifiers.java:94-102`, `:200-213` |
| R15 | Creating a collection creates its table, and adding a field adds its column, so records can be written right after the definition call returns. | `W/service/CollectionLifecycleManager.java:272-333`, `:345-399`; `W/listener/CollectionSchemaListener.java:90-117`; `E2E/helpers/data-factory.ts:209-258` |
| R16 | A `LOOKUP` column: deleting the target record clears the reference (`ON DELETE SET NULL`). | `ST/CollectionTableDdl.java:168-181`; kn-acceptance `api/tests/router-golden/delete.spec.ts:66-68` (comment) |
| R17 | A `MASTER_DETAIL` column: deleting the parent record deletes its children (`ON DELETE CASCADE`). | `ST/CollectionTableDdl.java:168-181` |
| R18 | A reference target is given by `referenceTarget` (the collection name) or by `referenceCollectionId`; either one is enough (that both are then stored: C17). | `W/service/CollectionLifecycleManager.java:667-729`; `E2E/helpers/data-factory.ts:230-258` (`referenceTarget`); kn-acceptance `api/support/collections.ts` (`referenceCollectionId`) |
| R19 | A `unique` field refuses a duplicate value (`400` `unique`, spec 03 R15), backed by a unique index. | `ST/CollectionTableDdl.java:133-135` |
| R20 | Deleting a collection removes its definition, its fields and its table with its records. | `W/listener/CollectionDeletionGuardHook.java:198-240`; `ST/PhysicalTableStorageAdapter.java:153-175` |
| R21 | A delete that would destroy stored data needs `?force=true`; without it the delete is refused and the detail says `Retry with ?force=true to confirm`. With it, the delete succeeds (`204`). (What counts and the status: C12.) | `W/listener/CollectionDeletionGuardHook.java:158-185`, `:339-348`; `HAR/CollectionDeletionScenarioTest.java:111-134`; `E2E/helpers/data-factory.ts:639-660` |
| R22 | An inactive collection or field is not served; its table or column and data stay, so reactivating it brings them back. | `W/service/CollectionLifecycleManager.java:54-101` (loads `active = true` only), `:446-458` (teardown keeps data) |
| R23 | `GET /api/collections/{name}/schema` shape and its `404` `COLLECTION_NOT_FOUND` (Schema endpoint contract). | `W/controller/CollectionSchemaController.java:90-122` |
| R24 | Every active collection's table is brought up to date by the migrate job before the new version serves; `serve` itself runs no schema DDL at boot. | `W/service/CollectionLifecycleManager.java:229-251`; inventory `core.storage.physical-ddl` notes |
| R25 | Schema sync adds missing columns and never drops one. | `ST/SchemaMigrationEngine.java:578-660` |
| R26 | A user collection's records are served at `/api/<name>`, so a collection's name is part of its API and event subject (spec 05: `kelta.record.changed.<tenantId>.<collectionName>`). | `HK/CollectionLifecycleHook.java:76`; spec 05 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **One transaction.** The definition write and its DDL commit or roll back together. Today the DDL runs after the commit, in a NATS listener (`W/listener/CollectionSchemaListener.java:90-117`), and the table drop runs after the delete commits and only logs a failure (`W/listener/CollectionDeletionGuardHook.java:198-211`, `ST/PhysicalTableStorageAdapter.java:153-175`), so a failure leaves a definition without a table or a table without a definition. | only on failure: an error instead of silent drift | Postgres DDL is transactional; drift is impossible by construction |
| C2 | **DDL runs on the writing pod only.** Other pods update their registry from `ConfigChanged`. Today every pod runs the same DDL on every `collection.changed` and tolerates the races (`ST/CollectionTableDdl.java:205-219`). | no | One writer; rule 3 for the registry |
| C3 | **Per-tenant schema `t_<slug>`.** Today the schema is the tenant slug (`ST/CollectionTableDdl.java:69-99`) and resolution falls back to `public` without one (`ST/PhysicalTableStorageAdapter.java:750-766`; spec 02 C7). | no | A slug rename never renames a schema (spec 02 Q10) |
| C4 | **Spec 02 table shape.** `uuid` ids and audit references, `tenant_id` with the `tenant_isolation` policy, `timestamptz`, no `record_type_id`. Today: `VARCHAR(36)` ids, `TIMESTAMP`, no `tenant_id`, no policy (`ST/CollectionTableDdl.java:101-108`). | no (ids stay strings in JSON) | Spec 02 conventions 1–6; isolation by the database |
| C5 | **No `NOT NULL` and no defaults on field columns.** `required` and defaults are pipeline rules only. Today a column is `NOT NULL` if the field was required when the table was created (`ST/CollectionTableDdl.java:129-131`) but never when it is added later (`ST/SchemaMigrationEngine.java:990-1030`). | no | One rule, applied the same way to every field; changing `required` needs no DDL |
| C6 | **The column name is stored.** `field.column_name` is set at create and never changes. Today it is derived on every use (`ST/SqlIdentifiers.java:200-213`). | no | A later rename can keep the column (Q2) |
| C7 | **Column clashes are refused.** A field whose column equals a system column (`tenant_id`, `created_at`, …) or another field's column, active or not (`fooBar` then `foo_bar`), answers `400` `COLUMN_NAME_CONFLICT` on `/data/attributes/name`, detail `Field '<name>' would use column '<column>', which <the platform \| field '<other>'> already uses; choose another name`. Today the field silently shares the column (`ST/CollectionTableDdl.java:119-123` skips system columns). | yes | Two fields must never share storage |
| C8 | **63-byte identifiers.** A collection name longer than 63 bytes answers `400` `VALIDATION_FAILED`, detail `Collection name must be at most 63 characters`; a field whose column would be longer answers `400` `VALIDATION_FAILED`, detail `Field name '<name>' is too long: its column '<column>' exceeds 63 bytes`. Today Postgres silently truncates the name. | yes | No silent truncation |
| C9 | **Field `name`, `type` and reference target cannot change** after create: `400` `immutable` (spec 03 R9), detail `Field <name\|type\|reference target> cannot be changed after creation (it is '<value>')`. Today the API accepts a rename, which adds a new empty column and deprecates the old one, and a type change, which runs `ALTER … TYPE` (`HK/FieldLifecycleHook.java:119-138`; `ST/SchemaMigrationEngine.java:261-294`, `:1106-1122`); the UI already locks both (`UI/components/FieldEditor/FieldEditor.tsx:935`, `:1014-1019`). Re-sending the stored value is accepted (spec 03 C8). | yes | A rename lost the data; type changes are Phase 2 (Q2) |
| C10 | The collection rename refusal (R5) uses code `immutable` instead of `VALIDATION_FAILED`. | yes (code only) | One code for one rule |
| C11 | **Field delete drops its column.** If the column holds any non-null value, the delete needs `?force=true`, else `409` `CONFIRMATION_REQUIRED`, detail `Deleting field '<name>' would permanently destroy its values in <n> records. Retry with ?force=true to confirm.`, `meta: {"records": n}`. Today the column is kept with a deprecation comment and its data is unreachable (`ST/SchemaMigrationEngine.java:261-294`, `:1037-1050`); a new field with the same name would find the old values. | yes | Q1 |
| C12 | **Collection delete counts its own records.** A collection whose table holds any record needs `?force=true`, else `409` `CONFIRMATION_REQUIRED`, detail `Deleting this collection would permanently destroy <n> records. Retry with ?force=true to confirm.`, `meta: {"records": n}`. Then, in one transaction: each field row is deleted through the pipeline (a version and a `ConfigChanged` each), then the collection row, then the table is dropped. Today only child configuration is counted (`W/listener/CollectionDeletionGuardHook.java:97-111`), so a collection full of records is dropped without confirmation; the guard answers `400`; a failed count counts as zero (`:264-280`). Later slices add their own dependent counts to the same guard (Q5). | yes | Q1; never destroy data unconfirmed |
| C13 | **A referenced collection cannot be deleted.** If a field of another collection references it, the delete answers `409` `COLLECTION_REFERENCED`, detail `Collection '<name>' is referenced by <collection>.<field>[, …]; delete or change those fields first`, `meta: {"fields": [ids]}` (replaced by spec p2/08 C5: `IN_USE` with `meta.dependants` and `meta.dependantCount`). Today `DROP TABLE` without `CASCADE` fails after the commit and the table leaks (`ST/PhysicalTableStorageAdapter.java:153-175`). | yes | No dangling references |
| C14 | **Reserved names** are the system collections served to the tenant (spec 03 C24) plus the first path segments of kn-core's non-collection `/api/` routes, read from the router at startup, and, from Phase 6, each installed module's route segments. Today they are a hand-kept list (`W/interceptor/GatewayStaticRoutes.java:35-50`). | yes (the set differs) | Rule 7: routes come from the router, not a list |
| C15 | **No field on a system collection.** A `fields` create whose collection is a system collection answers `403` `FORBIDDEN`, detail `Collection '<name>' is a system collection; its fields come from its package` (spec 03 C23 for system definition rows). Today it creates a field row with no column (`ST/PhysicalTableStorageAdapter.java:126-137` skips system collections). | yes | Packages own system definitions |
| C16 | **Audit fields are field rows.** Creating a user collection also creates its four audit field rows (spec 03 R2: types, columns, `systemMaintained`, first in field order). An API write to one answers `403` `FORBIDDEN`, detail `Field '<field>' on collection '<collection>' is a system field and cannot be written through the API`. Today a user collection's audit columns have no field rows (`ST/PhysicalTableStorageAdapter.java:82-85`). | yes: `/api/fields` and the schema endpoint list them | One definition model for system and user collections |
| C17 | **Derived reference attributes.** `relationshipType` = the type (`LOOKUP` or `MASTER_DETAIL`), `cascadeDelete` = `MASTER_DETAIL`, `indexed` = `uniqueConstraint` or reference, `referenceCollectionId` and `referenceTarget` filled from each other (R18). A body value that differs answers `400` `systemMaintained` (spec 03 R6), and `referenceTarget` and `referenceCollectionId` that name different collections answer `400` `VALIDATION_FAILED` on `/data/attributes/referenceTarget`. Reference columns get an index. Today `cascadeDelete` and `indexed` are stored and do nothing, and reference columns have no index (`ST/CollectionTableDdl.java:113-185`). | yes | The attribute states what the storage does |
| C18 | **Reference targets are checked.** A reference must name an active collection served to the tenant, user or system, other than `tenants`; else `400` `VALIDATION_FAILED` on `/data/attributes/referenceTarget`, detail `Reference target '<name>' is not an active collection`. `tenants` has no `tenant_id` to compose a key with. | yes | A foreign key needs a real target |
| C19 | **The definition version counts.** `current_version` increases with every definition change (storage contract, item 10). Today it is `1` forever: only the create hook writes it (`HK/CollectionLifecycleHook.java:65-67`). `path` and `currentVersion` are platform-set: a body value that differs answers `400` `systemMaintained`. | yes | Slice 08 can tell a stale definition (Q10) |
| C20 | **The wizard writes in one call.** `POST /api/collections/_define` (Wizard API contract). Today the wizard page creates the collection, then each field, then permissions, in separate calls, so a failure halfway leaves a partial collection (`UI/pages/CollectionWizardPage/CollectionWizardPage.tsx:401-473`). | yes (new endpoint) | All or nothing; the same document format as packages |
| C21 | **Reconcile is a migrate step** with spec 03's report (Reconcile contract). Today `SchemaBootstrapRunner` and `reconcileSchema` add columns quietly (`ST/SchemaMigrationEngine.java:578-660`). It now also creates missing tables, constraints, indexes and policies, reports orphans and fails on a type mismatch. | no | Visible, safe, repeatable |
| C22 | **`displayFieldId` names a field of the same collection**, else `400` `VALIDATION_FAILED` on `/data/relationships/displayFieldId`, detail `Display field must be a field of this collection`. | yes | The display field must exist |
| C23 | **A `unique` change is checked.** Turning `unique` on runs the unique index build in the write's transaction; duplicates answer `400` `unique` (DDL engine contract). Today the flag changes the metadata only. | yes | The flag states what the storage does |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `kelta_migrations` (per-collection DDL log, 275,979 rows) | Write-only: nothing reads it in production. The definition history is spec 03's metadata history; DDL can no longer drift from it (C1). | `ST/SchemaMigrationEngine.java:835-871` (`getMigrationHistory`, `getAllMigrationHistory`) have no caller outside tests |
| Type compatibility matrix and `ALTER … TYPE` | Field types cannot change in Phase 1 (C9); the migration planner is `core.storage.schema-migrations` (later). | `ST/SchemaMigrationEngine.java:84-151`, `:1106-1122`; inventory `core.storage.schema-migrations` (later, 0 use) |
| Deprecated-column comments | Deleting a field drops its column (C11). | `ST/SchemaMigrationEngine.java:1037-1050` |
| `record_type_id` column | Record types are later (`core.metadata.record-types`: 1 tenant, 5 rows). That slice adds the column through the engine. | `ST/CollectionTableDdl.java:108` |
| `created_geo` / `updated_geo` columns, `captureGeo` | `edge.geo` is later. | `ST/PhysicalTableStorageAdapter.java:82-85` |
| Companion columns, `vector`, HNSW indexes, `EXTERNAL_ID` index | Their field types are Phase 2 (`core.metadata.extended-field-types`). | `ST/CollectionTableDdl.java:137-166` |
| `storageConfig.tableName` and external storage adapters | No collection uses an external adapter (`external-data.storage-adapters`, later); the table name is the collection name. | `ST/SqlIdentifiers.java:29-34` |
| Wizard templates (Contact, Account, Task) | Hardcoded UI constants using Phase 2 types (email, phone, currency, url). Q3. | `UI/pages/CollectionWizardPage/CollectionWizardPage.tsx:86-125` |
| Wizard Authorization step (`setObjectPermissions` per profile) | Profiles and object permissions are Phase 2 (`core.authz.profiles`). | `UI/pages/CollectionWizardPage/CollectionWizardPage.tsx:71-76`, `:401-473` |
| Child route `/api/collections/{id}/fields` and `?include=fields` | Generic sub-resources and includes are Phase 2 (`core.query.sub-resources`, `core.query.includes`). Fields are written at `/api/fields` with `collectionId` (Q13). | inventory `core.metadata.fields` notes; `E2E/helpers/data-factory.ts:230-258` |
| Child configuration purge on collection delete (attachments, reports, layouts, …) | None of those collections exists in Phase 1. Their slices add a dependent count and a delete step to the guard (C12, Q5). | `W/listener/CollectionDeletionGuardHook.java:97-111` |

C1–C23 also change behavior; the parity report lists them.

## 5. Open questions

The extractor's recommendation follows each question. **Product decisions for Craig** come
first; the rest are design calls this spec recommends.

### Product decisions for Craig

- **Q1. Deleting stored data: confirmed hard delete or a trash?** Deleting a field or a
  collection that holds values needs `?force=true` and then drops the column or table in the
  same transaction (C11, C12). The alternative is a recoverable trash (rename and purge later).
  *Recommendation:* confirmed hard delete in Phase 1. It is today's job (with the gaps closed),
  and a trash is a new feature with no usage evidence; it can come later as a generic feature.
- **Q2. Field rename and type change.** Phase 1 refuses both after create (C9). Today's API
  allowed a rename that lost the data and a type change through `ALTER … TYPE`; today's UI
  blocks both. *Recommendation:* refuse both now. Because the column name is stored (C6), a
  rename can later be a metadata-only change that keeps the data, once the slices that store
  field names (filters, layouts, flows) can show what it breaks. Type changes wait for the
  migration planner.
- **Q3. Wizard templates.** Today's wizard offers Contact, Account, Task and Custom; the first
  three are UI constants that use Phase 2 types. *Recommendation:* Phase 1 offers Custom only;
  later, templates are package data (collection documents in the format `_define` accepts),
  never UI constants. The gate's `collection-wizard › template custom` case uses Custom.

### Design calls (recommended)

- **Q4. `kn-db` needs a DDL session (spec 02 `kn-db` API contract; spec 02 C6; agent guide
  rule 4).** The app role cannot run DDL (spec 02 role contract), and the definition write runs
  in a `TenantTx`. *Recommendation:* add to `kn-db`:
  `TenantTx::ddl(&mut self, lock_timeout) -> Result<DdlSession<'_>>`. Opening it sets
  `lock_timeout`, runs `SET LOCAL ROLE kn_platform` and takes the per-tenant advisory lock;
  `finish()` runs `SET LOCAL ROLE NONE`; dropping it unfinished leaves the transaction
  unusable, so it rolls back. It offers `catalog()` (the data schema's tables, columns,
  constraints, indexes and policies) and `apply(&DdlOp)`, where `DdlOp` is a closed enum
  (`CreateSchema`, `CreateTable`, `AddColumn`, `DropColumn`, `AddReference`, `CreateIndex`,
  `DropIndex`, `DropTable`, `EnableRls`, `CreatePolicy`) with a closed column-type enum.
  `kn-db` renders every statement, validates every identifier, and allows only the
  transaction's own data schema, plus a `public` table as a reference target. It runs no DML
  and no free SQL, so it is not a "run as platform" helper; `SET ROLE` stays inside `kn-db`, so
  spec 02 C6's guard needs no change. A trybuild test proves no other path elevates.
- **Q5. The write pipeline needs effect hooks and delete hooks (spec 03 Write-pipeline
  contract).** The stages have validator hooks (stage 8) but nothing that runs after Store in
  the same transaction, and no delete-path stages. *Recommendation:* add stage 10b, **effect
  hooks** bound to a collection by name, run after Store with the stored record and the
  previous one, in the same `TenantTx` (here: the DDL and the version bump). Add the same two
  hook kinds to the delete path: a **delete guard** (before the delete, with the request's
  `confirmed` flag from `?force=true`; it may answer `409` `CONFIRMATION_REQUIRED` with counts)
  and a **delete effect** (after it). Later slices register their dependent counts and purges
  as delete guards and effects of `collections`.
- **Q6. The kernel `fields` needs `immutable` and `columnName` (spec 03 R23 against spec 03's
  Kernel contract follow-up and its C8 test).** R23 keeps the five kernel definitions exactly as
  today, and today's `fields` API definition has neither
  (`RC/model/system/CoreSystemCollections.java:162-219`), while spec 03 says slice 07's field
  API accepts `immutable`, its C8 test writes it, and its Tables give `field` both columns. *Recommendation:* add to the kernel `fields`:
  `immutable` (BOOLEAN, default `false`) and `columnName` (STRING, ≤ 63, system-maintained and
  collection-level immutable; the field hook writes it on create, C6).
- **Q7. User tables waive spec 02 convention 7 (names) (spec 02 Schema conventions).** A user
  table is named by the collection name, which may be plural and kebab-case, and lives outside
  `public`; `kn_db::testing::check_catalog` only reads `public`. *Recommendation:* keep the
  collection name as the table name (as today; storage contract, item 2) and apply
  conventions 1–6 to user tables. `check_catalog` gains a schema list, and kn-core's tests run
  it on a data schema with a convention-7 `Exception` that cites this spec.
- **Q8. Every tenant system table needs `UNIQUE (tenant_id, id)` (spec 02 convention 2; spec 03
  Tables).** Convention 2 asks for it only on tables other tables reference, but a user field may
  reference any system collection but `tenants` (C18), and the composite foreign key needs it.
  *Recommendation:* spec 03's migration gives every tenant table that key (one more index per
  table). Until then, a reference to a system collection whose table lacks it answers `400`
  `VALIDATION_FAILED`, detail `Collection '<name>' cannot be a reference target`.
- **Q9. A migrate step that opens `TenantTx`s (spec 02 Migrate contract, step 5).** Step 5 says
  each step opens its own `PlatformTx`s, and spec 03's package install opens one per tenant.
  Reconcile needs each tenant's `TenantScope` (its data schema) and should read the tenant's
  definitions under RLS. *Recommendation:* allow a step to open `TenantTx`s from the scopes of
  slice 06's tenant registry loader (agent guide rule 4: cross-tenant work loops tenants, one
  `TenantTx` each). The report lines carry `step`; spec 03's lines have none, so the two steps'
  lines can only be told apart by their keys today. Spec 03 may add `step` to its own lines.
- **Q10. Stale definitions on other pods (for slice 08).** A record write on a pod that has not
  yet applied a field's `ConfigChanged` would ignore the new attribute (unknown attributes are
  ignored, spec 03 R17), which is today's silent drop (`E2E/helpers/data-factory.ts:250-256`).
  *Recommendation:* slice 08 reads `current_version` in the write's transaction after its DML;
  if it differs from the registry's, it rolls back, builds the definition from the database for
  that request only (the registry is untouched, rule 3) and retries once; a `42703` (unknown
  column) is handled the same way. The order is safe because DDL holds the table lock until it
  commits with the version.
- **Q11. No DDL-template readiness gate in Phase 1.** The user-table template (storage contract,
  item 3) is version 1. *Recommendation:* no gate now. The first change to the template adds a
  platform row with the applied template version, written by reconcile and checked by `serve`
  like spec 03's `package_state`, so a new binary never serves tables the old template made.
- **Q12. `MASTER_DETAIL` cascades skip the pipeline.** A cascade deletes child rows in the
  database, so they get no record-change event and no hooks, as today. *Recommendation:* keep
  the database cascade; slice 08 decides whether a parent delete publishes events for its
  children.
- **Q13. Fields at `/api/fields` only (contradicts the P1.05 suite's fixture).** Phase 1 writes
  fields with `POST /api/fields` and `collectionId`, and reads them with
  `GET /api/fields?filter[collectionId][eq]=<id>` or the schema endpoint. The child route and
  `?include=fields` are Phase 2 (§4). `acceptance/platform/support/events.ts` (the P1.05
  suite, `createFixture`) and today's e2e data factory use both. *Recommendation:* change that
  suite before 07 and 08 land, and the e2e data factory when it is ported; build no one-off
  alias.
- **Q14. Build order.** Collections and fields are served by slice 08's engine, router and error
  envelope; 07's own endpoints need them too. *Recommendation:* 07 lands its hooks, engine,
  reconcile and registry with kn-core integration tests that call the pipeline in process (spec
  03 runs it without HTTP); its black-box drafts run when 08 lands.
- **Q15. Attributes with no Phase 1 effect.** The kernel keeps today's `adapterConfig`,
  `trackHistory`, `captureGeo`, `ownerField`, `ownerScope`, `ownerScopeReads`, `searchable`,
  `autoNumberSequenceName` and `fieldTypeConfig` (spec 03 R23). *Recommendation:* store them
  and ignore them until their slices land; the converter keeps their values.
- **Q16. Postgres's 1600-column limit.** It counts dropped columns until the table is rewritten.
  *Recommendation:* answer `54011` with `400` `TOO_MANY_COLUMNS`, detail `Collection '<name>'
  has reached PostgreSQL's column limit; dropped fields count until the table is rewritten`.
  The quota `quota.max-fields-per-collection` stays Phase 2 (spec 04).
- **Q17. The registry loads every tenant at startup.** Rule 3 allows a registry to change only
  through a delivery, so a lazy fill per tenant is not allowed. *Recommendation:* load every
  tenant's user collections at startup (one `TenantTx` per tenant); at today's scale (27
  tenants, 379 collections, 3,621 fields) that is small. A tenant created later has no user
  collections until its first `ConfigChanged`, which loads that collection.

## 6. Test map

Black-box drafts are in [`../../acceptance-drafts/p1-07/`](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/acceptance-drafts/p1-07/README.md);
none has run yet. kn-core tests use `kn_db::testing::TestDatabase` (`postgres: true`).

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3, R4 | `collections.spec.ts › create fills the platform values`, `› name is required`, `› name must match the pattern`, `› a duplicate name is refused` | `acceptance/api/`, Kelta Next suite (runs when 08 lands) |
| R1–R4 | `core_metadata::collections::tests::create_rules` | kn-core unit |
| R5, C10 | `collections.spec.ts › a collection cannot be renamed` | `acceptance/api/` |
| R6, C14 | `collections.spec.ts › a route segment is a reserved name`; `core_metadata::collections::tests::reserved_names_come_from_the_router` | `acceptance/api/`; kn-core unit |
| R7 | spec 03 `system-collections.spec.ts › systemCollection cannot be set through the API` | spec 03 draft |
| R8, R9, R10 | `fields.spec.ts › name is required, reserved and patterned` | `acceptance/api/` |
| R11, R12, R13 | `fields.spec.ts › basic types and aliases are stored canonical`, `› a Phase 2 type is refused` | `acceptance/api/` |
| R11, R12 | `core_metadata::fields::tests::type_resolution` (table-driven, every key and alias) | kn-core unit |
| R14 | `user-collection-storage.spec.ts › each basic type round-trips through a record` | kn-acceptance `api/` `@contract` (today's Kelta first; not yet run) |
| R14 | `user-tables.sh › field columns have their storage type` | `acceptance/platform/` |
| R15, C2 | `fields.spec.ts › a new field is writable at once` (many writes through the edge, any replica) | `acceptance/api/` |
| R15 | `core_storage::it::create_collection_then_record` | kn-core integration |
| R16 | `user-collection-storage.spec.ts › deleting a LOOKUP target clears the reference` | kn-acceptance `api/` `@contract` |
| R17 | `user-collection-storage.spec.ts › deleting a MASTER_DETAIL parent deletes its children` | kn-acceptance `api/` `@contract` |
| R16, R17 | `user-tables.sh › reference keys are composite with SET NULL or CASCADE` | `acceptance/platform/` |
| R18, C17 | `fields.spec.ts › a reference target by name or by id fills the other`, `› derived reference attributes` | `acceptance/api/` |
| R19 | spec 03 `api/validation.spec.ts › a duplicate unique value is refused`; `user-tables.sh › unique and reference indexes` | spec 03 draft; `acceptance/platform/` |
| R20, R21, C12 | `collections.spec.ts › an empty collection deletes without confirmation`, `› a collection with records needs confirmation` | `acceptance/api/` |
| R22 | `collections.spec.ts › an inactive collection is not served and keeps its records`; `fields.spec.ts › an inactive field is not served and keeps its values` | `acceptance/api/` |
| R23 | `collection-schema.spec.ts › the schema lists active fields in order`, `› an unknown or inactive collection is 404` | `acceptance/api/` |
| R24, R25, C21 | `reconcile.sh › a second migrate creates nothing`, `› a missing column is recreated`, `› an orphan is reported and kept`, `› a type mismatch fails migrate` | `acceptance/platform/` |
| R24, R25, C21 | `core_storage::reconcile::it::creates_missing_objects`, `::idempotent`, `::orphans_reported_not_dropped`, `::type_mismatch_fails_only_that_tenant`, `::report_lines` | kn-core integration |
| R26 | spec 05 `record-events.spec.ts › create publishes one record.created event` (subject carries the name) | `acceptance/platform/` (spec 05) |
| C1 | `core_storage::it::failed_ddl_rolls_back_the_definition`, `::failed_definition_write_rolls_back_the_ddl`, `::drop_table_in_delete_transaction` | kn-core integration |
| C1 | `user-tables.sh › every field row has its column` | `acceptance/platform/` |
| C2 | spec 03 `config-broadcast.sh` (registry refresh on the other replica); `core_storage::it::only_the_writer_runs_ddl` | spec 03 draft; kn-core integration |
| C3, C4 | `user-tables.sh › data schema is t_ and the tenant id`, `› system columns and keys`, `› RLS is forced with one tenant_isolation policy`, `› owned by kn_platform, DML only for the app role` | `acceptance/platform/` |
| C4, Q7 | `core_storage::it::user_table_passes_check_catalog` | kn-core integration |
| C5 | `user-tables.sh › field columns are nullable with no default` | `acceptance/platform/` |
| C6 | `core_metadata::fields::tests::column_name_is_snake_case_of_name` (today's examples, table-driven) | kn-core unit |
| C7 | `fields.spec.ts › a column clash is refused` | `acceptance/api/` |
| C8 | `collections.spec.ts › a name over 63 characters is refused`; `fields.spec.ts › a column over 63 bytes is refused` | `acceptance/api/` |
| C9 | `fields.spec.ts › name, type and reference target cannot change` | `acceptance/api/` |
| C11 | `fields.spec.ts › deleting a field with values needs confirmation`, `› deleting an empty field drops its column` | `acceptance/api/` |
| C13 | `collections.spec.ts › a referenced collection cannot be deleted` | `acceptance/api/` |
| C15 | `fields.spec.ts › a field on a system collection is refused` | `acceptance/api/` |
| C16 | `collections.spec.ts › a new collection has the four audit fields first`, `› audit fields refuse API writes` | `acceptance/api/` |
| C18 | `fields.spec.ts › a reference target must be an active collection` | `acceptance/api/` |
| C19 | `collections.spec.ts › every definition change increases currentVersion`, `› path and currentVersion are platform-set` | `acceptance/api/` |
| C20 | `collection-wizard.spec.ts › one call creates collection, fields and table`, `› an invalid field creates nothing`, `› a taken name creates nothing`, `› every error is reported with its pointer`, `› package-only keys are refused` | `acceptance/api/` |
| C20 | `core_metadata::define::it::all_or_nothing` | kn-core integration |
| C22 | `collections.spec.ts › the display field must belong to the collection` | `acceptance/api/` |
| C23 | `fields.spec.ts › turning unique on with duplicates is refused` | `acceptance/api/` |
| Q4 | `kn_db::tests::ddl_session_only_in_own_schema`, `::ddl_session_drop_rolls_back`, `::no_elevation_outside_ddl_session` (trybuild) | kn-sdk-rust unit and compile-fail |
| Q10 | `core_storage::it::version_increases_with_each_definition_write` | kn-core integration |
| Q8 | `core_storage::it::reference_to_a_system_collection` (composite key to a `public` table; refusal without `UNIQUE (tenant_id, id)`) | kn-core integration |
| Q17 | `core_storage::it::registry_loads_every_tenant_and_applies_deliveries` | kn-core integration |
| DDL contract | `core_storage::it::lock_timeout_answers_schema_busy`, `::concurrent_field_adds_serialize`, `::object_names_are_bounded` (unit, long names) | kn-core integration and unit |

Only R14, R16 and R17 are `@contract`: they are record CRUD on a user collection. Every other
rule is about admin and metadata APIs, internals or the database, which may change (agent guide
rule 2).

## 7. Contracts touched

`kn-protocol`:

- OpenAPI: `POST /api/collections/_define` (request type `collection-definitions`, `201`
  answer with `included` fields, `400`, `503`); `GET /api/collections/{name}/schema` (answer
  schema, `404`).
- JSON Schema: `metadata/collection-definition.v1.schema.json`, the tenant-settable subset of
  `package.v1.schema.json` with type aliases allowed.
- Error catalog: `COLUMN_NAME_CONFLICT`, `CONFIRMATION_REQUIRED`, `COLLECTION_REFERENCED`,
  `TOO_MANY_COLUMNS`, `SCHEMA_BUSY` (new); `RESERVED_COLLECTION_NAME`,
  `COLLECTION_NOT_FOUND` (today's).
- The `fields` resource gains `immutable` and `columnName` (Q6).
- The migrate report line schema gains `step` and this step's actions (Reconcile contract).

kn-core core package: one setting definition, in spec 04's table form:

| Key | Schema | Default | Scopes | Exposure | Read by | Origin |
|---|---|---|---|---|---|---|
| `metadata.ddl.lock-timeout-ms` | integer 100–60000 | 5000 | P | platform | this slice's DDL session (`lock_timeout`) | new (DDL engine contract) |

## 8. Docs to update

- kn-core `CLAUDE.md` and `.claude/docs/`: the storage contract, the DDL engine and its
  per-tenant lock, the effect and delete hooks, the reconcile step and its report, and the
  pitfall "DDL only through the DDL session, only on the writing pod".
- kn-sdk-rust `kn-db` docs and `CLAUDE.md`: the DDL session (Q4); `check_catalog` schemas (Q7).
- kn-dev `CLAUDE.md`: rule 4 names the DDL session as the one scoped elevation; the all-in-one
  section lists `reconcile-collection-tables` in `kn::steps()`.
- Specs 02 and 03 when Q4–Q9 are decided: spec 02's `kn-db` API contract, conventions 2 and 7
  and Migrate contract step 5; spec 03's Write-pipeline contract, kernel `fields` and Tables.
- `acceptance/platform/support/events.ts` and, when ported, the e2e data factory (Q13).
- `inventory/features.yaml`: `core.metadata.collections`, `core.metadata.fields`,
  `core.metadata.relationships`, `core.storage.physical-ddl` and the API half of
  `core.metadata.collection-wizard` turn green when built; `kelta_migrations` is noted as not
  ported (§4).
- This status line, and the row in [`README.md`](README.md).

## 9. As built (build 2026-11-01)

What was built:

- kn-sdk-rust #10 (`v0.8.0`): `TenantTx::ddl` and `DdlSession` (`schema()`, `apply(&DdlOp)`,
  `catalog()`, `finish()`), `DbError::LockTimeout` and `DdlUnfinished`, `check_catalog` over a
  schema list, convention 2 widened, the trybuild proof (spec 02 §9).
- kn-core #10 (`v0.8.0`): migration `0006`, crate `core-storage`, the definition hooks,
  `_define` and the schema read as functions, the `UserCollections` registry, the reconcile step,
  the setting `metadata.ddl.lock-timeout-ms`. #12: `_define` reads the tenant's collections
  before any write, so a taken name and a bad reference target are answered with the
  document's other errors (C20; found by kn-acceptance).
- kn-protocol #8: `openapi/core/collections.yaml`, the `collection-definition`,
  `collection-schema` and `reconcile-report-line` schemas, seven error codes.
- kn-acceptance #14: `api/tests/user-collection-storage.spec.ts` (`@contract`, R14, R16, R17;
  `make contract-oracle` 64/64 twice on fresh stacks) and the Kelta Next suites, gated on
  `KN_SLICES` (06, 07, 08, 09a, 10).
- kn-dev: `kn` pinned to kn-core `v0.10.0` and kn-sdk-rust `v0.8.1`; `kn::steps()` now runs
  `reconcile-collection-tables` after the package install. With core-authz in `v0.10.0`, `kn`
  needs `KN_ASSERTION_PUBLIC_KEYS`: compose sets a dev public key until slice 10's edge derives
  it. (slice p1/10 wiring, 2026-11-01) Done: `kn serve` derives it from the edge's key.

- kn-core #14 (`v0.11.0`, security path, reviewed by Craig): `POST /api/collections/_define`
  and `GET /api/collections/{name}/schema` behind core-authz's `Authenticator`; the router maps
  `SCHEMA_BUSY`'s `Retry-After` and keeps a `409`'s `meta`; `core_metadata::resource` renders a
  record as a JSON:API resource (spec 08 R7).
- kn-dev: `kn` on kn-core `v0.11.0`, with kn-identity `v0.1.1` (kelta-io/kn-identity#2, a pin-only
  bump) so the binary links one kn-core.

Where the build differs from the text above:

1. **`DdlOp` has two more operations**, `AddSystemColumn` and `AddKey`: reconcile recreates a
   missing system column or key (`pk_`, `tk_`, `ck_<t>_tenant` since spec p2/12) one at a time instead of
   recreating the table.
2. **Hook API (spec 03's write pipeline).** `HookContext` gains `pipeline` (the nested writes of
   the audit fields and of a deleted collection's fields) and `correlation_id`.
   `DeleteGuard` gains `prepare`, run after every guard's `check` and before the row's delete:
   the collection delete deletes its field rows there, through the pipeline, so each gets its
   version and `ConfigChanged` (the composite key's `CASCADE` would remove them silently).
   `WriteError` gains `Unavailable { code, detail, retry_after_secs }` (`503`), and `Conflict`
   gains `meta` (C13's `meta.fields`).
3. **Definition version** (item 10). `collection.definition_xact` (`xid8`, migration `0006`)
   holds the last transaction that counted: a bump is `UPDATE … WHERE definition_xact IS
   DISTINCT FROM pg_current_xact_id()`, and a create marks its own transaction, so `_define` and
   a create with its audit fields stay at version 1.
4. **The audit field rows are written by the platform actor `definitions`**
   (`core_metadata::definitions::DEFINITIONS`), with `systemMaintained` true. Their
   `createdBy` is therefore null, like every platform write. Their `indexed` is false: the
   audit lookups have no key and no index (spec 03).
5. **A collection delete's nested field deletes skip their column drops and their C11
   confirmation**: the table drop follows in the same transaction, and C12 already confirmed.
6. **Messages the spec left open:** a reference field without a target answers `A reference
   field needs referenceTarget or referenceCollectionId` on `referenceTarget`; a target the
   database refuses (no `UNIQUE (tenant_id, id)`, Q8) answers `Collection '<name>' cannot be a
   reference target`; a field column over 63 bytes answers `Field name '<name>' is too long: its
   column '<column>' exceeds 63 bytes`.
7. **Pointers.** The pipeline names attributes (`displayFieldId`, `uniqueConstraint`); the
   router turns them into pointers, so C22's `/data/relationships/displayFieldId` is the
   route PR's. `_define` errors carry `fields/<i>/<key>` (document keys: `unique`, `default`,
   `reference/collection`, `validation`, `typeConfig`) and the router prefixes
   `/data/attributes/`.
8. **`_define` checks in two passes before writing** (#12): `define::check` needs no database;
   `stored_errors` reads the tenant's collections for a taken name and each reference target.
   A field may reference the collection the document defines. The reserved route segments are
   checked by the collection hook during the write (same code and pointer).
9. **The reconcile step's lock timeout** is the platform value of
   `metadata.ddl.lock-timeout-ms`, read through `core_settings::layers::job_registry` (migrate
   has no settings registry).
10. **Test locations.** The integration tests the test map names `core_storage::it::…`,
    `core_storage::reconcile::it::…` and `core_metadata::define::it::all_or_nothing` live in
    kn-core `collections::it` (only the core crate has the migrations and the hooks wired
    together): `create_collection_then_record`, `failed_ddl_rolls_back_the_definition`,
    `failed_definition_write_rolls_back_the_ddl`, `drop_table_in_delete_transaction`,
    `only_the_writer_runs_ddl`, `user_table_passes_check_catalog`,
    `version_increases_with_each_definition_write`, `reference_to_a_system_collection`,
    `registry_loads_every_tenant_and_applies_deliveries`, `lock_timeout_answers_schema_busy`,
    `concurrent_field_adds_serialize`, `reconcile_creates_missing_objects_and_is_idempotent`,
    `reconcile_reports_orphans_and_keeps_them`, `reconcile_type_mismatch_fails_only_that_tenant`,
    `reconcile_step_runs_in_migrate`, `all_or_nothing`, plus `definition_rules`,
    `reference_attributes`, `deletes_that_destroy_data`, `audit_fields_refuse_api_writes`,
    `unique_follows_the_flag` and `schema_lists_active_fields_in_order` for the §2/§3 rules the
    HTTP drafts cover. `reserved_names_come_from_the_router` is kn-core
    `wiring::tests` (the router is there); `core_metadata::collections::tests` has
    `create_rules` and `reserved_name_is_refused`. C6's table-driven test is
    `core_storage::naming::tests::column_name_is_snake_case_of_name` (the algorithm lives there);
    `core_metadata::fields::tests::column_is_bounded_to_an_identifier` covers C8.
    `object_names_are_bounded` is kn-db's (`names::bounded`).
11. **No `step` schema existed** for migrate report lines in kn-protocol: the reconcile line has
    its own schema, `reconcile-report-line.v1.schema.json`.
12. **Interim permission check** (#14). `_define` requires `CUSTOMIZE_APPLICATION` or
    `MODIFY_ALL_DATA`, checked before the body is parsed; the schema read needs only a signed-in
    caller. Slice 08 replaces the constant pair with the `collections` collection's
    `writePermission` data.
13. **`core_metadata::resource`** (#14): a record → JSON:API resource renderer following spec 08
    R7; `_define`'s answer is built with it.
14. **Reserved names** (#14). A route under a kernel collection's own path segment
    (`/api/collections/_define`) does not reserve a name, or the startup check would refuse the
    `collections` collection itself. The reserved-name test had matched no route since the
    `/{slug}` prefix; it is fixed.
15. **Field error codes** (#14). A field error's `code` is its constraint (`unique`, `reserved`,
    `COLUMN_NAME_CONFLICT`, …) with title `Validation Error`, as spec 03 R10 and the kn-acceptance
    suites expect; this also changes slice 06's routes, which answered `VALIDATION_FAILED` with the
    constraint in `meta.constraint`.
16. **The `displayFieldId` relationship pointer (C22) moves to slice 08**: only the generic
    record router reaches `/data/relationships/displayFieldId`.
17. (fix 2026-11-01) **A collection without user fields is valid and served.** A collection
    created with a name only (or `_define` with `fields: []`) has its four audit fields and no
    other. Its records answered `500` "a collection needs at least one field" until
    kelta-io/kn-core#30 (`v0.19.1`): that rule is spec 03's package-file check, and
    `resolve_user` no longer applies it (spec 08 §9 item 18).
18. (fix 2026-11-01, gate triage) **A tenant's definition writes take their locks in one order:**
    the `collections` row, then the tenant's DDL lock, then the rows they write. A create stored
    its row first, which holds `ROW SHARE` on `public.tenant` (the row's foreign key) until
    commit, then waited for the DDL lock. A collection delete holding that lock runs `DROP
    TABLE`, which needs `ACCESS EXCLUSIVE` on `public.tenant` (the table's `fk_<t>_tenant`). The
    two deadlocked, and acceptance/ui suite, run in parallel, got `500` from `_define`.
    Since kelta-io/kn-core#36 and #37, a stage 1a hook (`ddl-lock-first`) on every
    `collections` and `fields` write takes the DDL lock before anything is stored. That includes
    deletes, whose history and outbox rows hold `public.tenant` too. A delete or an update
    locks its own row first, in the pipeline's find. A field create first locks its parent
    `FOR KEY SHARE`, so it waits for a delete of that collection and then answers `400` on
    `collectionId`. Two deadlocks are left: a `_define` that references a collection being
    deleted, and a field update or delete next to its collection's delete. They answer `503
    DATABASE_BUSY` with `Retry-After`, like every `40P01` (spec 08 C23). A `40P01` inside a DDL
    session answers `503 SCHEMA_BUSY`. Tests: kn-core
    `collections::it::a_create_never_deadlocks_with_a_drop`,
    `a_delete_never_deadlocks_with_a_drop` and
    `a_field_add_never_deadlocks_with_its_collection_delete`. kn/ui in parallel: 108/0/2.
    Not changed: a user table's `DROP TABLE` still waits for every open write in any tenant
    that holds `public.tenant`, and it stalls new writes while it waits. Removing the tenant key
    from user tables (Storage contract) would end that wait. It is not a gate failure, so it was
    left open; spec p2/12 removed the key (`ck_<t>_tenant` replaces it), so a drop now waits
    only for writers of a system table its reference points at.
