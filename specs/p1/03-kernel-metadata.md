# P1.03 — Kernel metamodel + core metadata package loader; metadata contract items 1, 2, 5, 6, 8 as framework (validators, generic CRUD, history, broadcast, provenance)

> **Status:** ✅ Built (kelta-io/kn-protocol#3, kelta-io/kn-sdk-rust#6 `v0.5.0`,
> kelta-io/kn-core#6 `v0.5.0`, kelta-io/kn-acceptance#7, kelta-io/kn-dev#39) on 2026-11-01.
> Where the build departs from the text, §9 "As built" says so and the text is marked "(build
> 2026-11-01)". Later specs' reviews amended it the same day, marked "(spec 06 review
> 2026-11-01)", "(spec 07 review 2026-11-01)" and "(spec 08 review 2026-11-01)". The HTTP
> black-box cases wait for slices 04, 06, 07, 08, 09a and 10; their inventory rows stay open
> until they pass. Spec reviewed 2026-11-01 by the main Claude session under Craig's delegation
> ("use your best judgement"): every §5 recommendation accepted, amended by "Review decisions" below.
> Revised 2026-11-01 for spec 02's new database and schema conventions.
> Each changed rule, change or question is marked "(revised 2026-11-01)"; new ones are marked
> "(added 2026-11-01)"; text changed by the review is marked "(review 2026-11-01)". The first
> draft is in git history (commit `b273679`).
> **Repos:** kn-core · **Extractor session:** subagent of the "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31 · **Implementer session:** subagent of the "Kelta Rust rewrite plan" session, 2026-11-01
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`,
`SYS/` = `RC/model/system/`, `W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`,
`GOLDEN/` = `kelta-platform/runtime/runtime-core/src/test/resources/router-golden/`,
`errors.md` = `kelta-marketing/src/content/docs/api/errors.md`. "Spec 02" is
[`02-kn-db.md`](02-kn-db.md); its `TenantTx`, `PlatformTx`, `TableTenancy`, schema conventions,
policy contract and migrate contract are used here as defined there. (revised 2026-11-01)
Kelta Next has a new database with its own schema (spec 02 C8, C9). There is no baseline copied
from today's Kelta: this slice creates every table it uses in its own migration and records each
table's mapping from today's tables (Tables below), which the Phase 7 converter implements.

## 1. Scope

Inventory rows: `core.metadata.system-collections-package`, `core.metadata.field-types`,
`core.metadata.history` (Q13).

This slice gives kn-core its metamodel and the framework every system collection gets for free.
It delivers:

- **The kernel** (`core-model`): six collections declared in Rust (`tenants`, `users`,
  `profiles`, `collections`, `fields`, `field-types`) and the `CollectionSpec` / `FieldSpec`
  types that the kernel and the package share.
- **The core metadata package format** and its loader: `kn-core/metadata/system/`, embedded in
  the binary, validated at build time and at migrate time, installed into every tenant by
  `kn-core migrate` as a post-migrate step (spec 02 migrate contract, step 5) and into each new
  tenant by tenant provisioning (slice 06) and the converter (Phase 7), read by `serve` to build
  the system-collection registry (revised 2026-11-01).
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
  a config collection or a platform resource, and the bindings of `ConfigRegistry<T>`, whose
  mutation needs a delivery token only the broadcast path can create. (review 2026-11-01) The
  types `ConfigChanged`, `ConfigRegistry`, `ConfigDelivery` and `local_echo` live in kn-sdk-rust
  `kn_nats::config` (spec 05 Q24, built first); `core-events` re-exports them. Slice 05 owns the
  outbox relay and the JetStream stream.
- **Contract item 8, provenance** (`core-metadata`): `core` / `module:<id>` / `tenant`, the
  content hash, and the upgrade rule that never overwrites a tenant edit.
- (revised 2026-11-01) One kn-core migration, `NNNN_kernel_metadata.sql` (head + 1 when the
  slice lands; `0002` if it lands right after slice 02): the kernel tables, `record_version`,
  `package_resource`, `package_install`, `package_state` and (review 2026-11-01)
  `package_platform_resource`, each with its mapping from today's tables (Tables below).
- (review 2026-11-01) **Platform content** in the package format: rows of platform tables that
  a package ships (Phase 1: spec 04's setting definitions and tiers), applied once per
  deployment by `migrate`, not per tenant, with their own apply rule and provenance.

Gate suites moved: none directly. The Phase 1 gate journeys (collections-crud,
collection-fields, record-crud) run on this validator and these field types. The new-stack-only
`metadata-contract/` suite starts here with its items 1, 2, 5, 6 and 8 cases.

Out of scope, owned elsewhere: the collections/fields API, field-type input checks and DDL
(slice 07; follow-up 2026-11-01: its field API accepts `systemMaintained` and field-level
`immutable` on a tenant's own field, Kernel contract); tenants and users endpoints (slice 06);
the record query engine, router, error envelope rendering and system-collection response cache
(slice 08); the outbox, its relay and the config stream (slice 05); settings (slice 04); metadata contract items 3, 4, 7, 9, 10 and 11,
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
| system definition rows | The `collection` and `field` rows that describe system collections, `system_collection = true`. (revised 2026-11-01) Each tenant has its own, written by the package install; there is no system tenant and no shared row (C26). |
| package install | (added 2026-11-01) Applying a package to one tenant: its definition rows, its records with provenance, and the tenant's `package_install` row. |
| package hash | (added 2026-11-01) SHA-256 over the canonical JSON of the kernel definitions and every file of the package. It changes whenever the content does. |
| kind | A package collection's `kind`: `config` (configuration), `data` (business or runtime data) or `log` (append-only, written by the platform). (review 2026-11-01) Every kind emits the record-change event (spec 05 R1, C5); `kind` decides only history and `ConfigChanged`, which `config` collections get and `data` and `log` collections do not (C11). |
| platform content | (review 2026-11-01) Rows of a platform table that a package ships under `platform/` (Package format contract), applied once per deployment. |
| platform resource | (review 2026-11-01) A platform table that platform content or a platform write path fills, declared by the slice that creates it under a resource name. Phase 1 (spec 04): `setting-definitions` (`setting_definition`), `setting-platform-values` (`setting_platform_value`), `tiers` (`tier`). |
| natural key | The field values that identify a record across installs (for example a field is `<collection name>.<field name>`). |
| provenance | Who put a record there: `core`, `module:<id>`, or `tenant` (no provenance row). |
| content hash | SHA-256 of a record's canonical JSON, taken when the package applied it (R28). |
| metadata version | One `record_version` row written by the history stage for a config collection. |
| registry | Any in-memory structure built from configuration (the system-collection registry, the field-type catalog, later layouts, flows, routes). |
| delivery | A `ConfigDelivery` value: proof that a `ConfigChanged` event arrived from the broadcast, or was committed to the outbox on this pod. |
| storage type | One of the closed set of column kinds a field type is built on (Appendix B). |
| basic types | The field types Phase 1 serves: `STRING`, `TEXT`, `INTEGER`, `LONG`, `DOUBLE`, `BOOLEAN`, `DATE`, `DATETIME`, `JSON`, `LOOKUP`, `MASTER_DETAIL` (Q5). |

### Kernel contract

The five existing kernel collections keep today's API definitions field for field
(`SYS/CoreSystemCollections.java:25-219`): names, types, required flags, lengths, defaults, enum
values, references and collection-level immutable fields, except where the kept-field list and
the values below say otherwise (review 2026-11-01). (revised 2026-11-01) Tables and
columns are kn's own under spec 02's conventions (`uuid` ids and references, `text`,
`timestamptz`); the Table column names today's table, which kn keeps where it fits those
conventions. This slice's migration creates them (Tables below). The key constraints:

| Collection | Table | Tenancy | Display field | Notable constraints |
|---|---|---|---|---|
| `tenants` | `tenant` | self | `slug` | `slug` required, ≤ 63, unique, pattern `^[a-z][a-z0-9-]{1,61}[a-z0-9]$`; `name` required ≤ 200; (review 2026-11-01) `edition` required text ≤ 20 with no enum, no `CHECK` list and no default (slice 04 validates it against the `tier` registry and fills it from `tenancy.default-tier`, Q24); `status` default `PROVISIONING`, enum `PROVISIONING`/`ACTIVE`/`SUSPENDED`/`DECOMMISSIONED`; `parentTenantId` lookup → `tenants` |
| `users` | `platform_user` | tenant | `email` | immutable `tenantId`, `userType`; `email` required ≤ 320; `userType` default `INTERNAL`, enum `INTERNAL`/`PORTAL`; `status` default `ACTIVE`, enum `ACTIVE`/`INACTIVE`/`LOCKED`/`PENDING_ACTIVATION`/`ANONYMIZED`; (review 2026-11-01) `locale` ≤ 10 and `timezone` ≤ 50 with no default in code (slice 04 fills them from `users.locale.default` and `users.timezone.default`, Q24); `loginCount` default `0`; `mfaEnabled` default `false`; `profileId` lookup → `profiles`; `managerId` lookup → `users` |
| `profiles` | `profile` | tenant | `name` | `name` required ≤ 255; `isSystem` default `false` |
| `collections` | `collection` | tenant (revised 2026-11-01; today shared) | `name` | `name` required ≤ 100, unique per tenant; `currentVersion` required, default `1`; `active` default `true`; `systemCollection` default `false` (system-maintained here, C23); `ownerScope` ≤ 10, default `NONE`; `ownerScopeReads` default `true`; `displayFieldId` lookup → `fields` |
| `fields` | `field` | tenant (revised 2026-11-01; today shared) | `collectionId`, `name` (build 2026-11-01: the pair, joined by `.`) | immutable `collectionId` (master-detail → `collections`); `name` required ≤ 100; `type` required ≤ 50; `systemMaintained` default `false`; `referenceCollectionId` lookup → `collections`; (spec 07 review 2026-11-01; Q6) `immutable` BOOLEAN default `false`; `columnName` STRING ≤ 63, system-maintained, immutable after create (collection-level `immutableFields`) |

(follow-up 2026-11-01) A tenant may set `systemMaintained` and field-level `immutable` on its
own fields, as today: both are `fields` attributes, so the need is met by metadata, not code.
Slice 07's field API accepts both flags on a user collection's field, and the write pipeline
applies them to that field as it does to a package field (R6, C8).

Kept `tenants` and `users` fields (review 2026-11-01; C31), besides `id` and the four audit
fields:

- `tenants`: `slug`, `name`, `edition`, `status`, `parentTenantId`.
- `users`: `tenantId`, `email`, `userType`, `username`, `firstName`, `lastName`, `status`,
  `locale`, `timezone`, `profileId`, `managerId`, `lastLoginAt`, `loginCount`, `mfaEnabled`.
- Dropped from today's API definitions: `tenants.settings` and `tenants.limits` (spec 04 C7,
  B.1, B.3), `tenants.ipAllowlistEnabled` and `tenants.ipAllowlistCidrs` (the settings
  `edge.ip-allowlist.enabled` and `.cidrs`, spec 04 B.1), and `users.settings` (spec 04 C7).
- Today's `tenant` columns outside the API definition get no column either: the email columns
  (`email_smtp_credential_id`, `email_from_address`, `email_from_name`),
  `auto_invite_on_create` and `cell_id` (spec 04 B.1).

The new kernel collection `field-types` (table `field_type`, tenancy tenant, display field
`displayName`, kind config, read-only through the API in Phase 1, Q5). (revised 2026-11-01)
Each tenant gets the core entries as records of the core package, installed like any other
package content; there is no shared catalog row (Q18).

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

### Tables and their mapping from today's schema (added 2026-11-01)

This slice's migration creates the tables below under spec 02's schema conventions: `uuid` ids
(UUIDv7 from the application); on every tenant table `tenant_id uuid NOT NULL REFERENCES
tenant(id)`, `UNIQUE (tenant_id, id)` and one `tenant_isolation` policy; composite foreign keys
`(tenant_id, <parent id>)` to a parent tenant table; RLS on and no policy on a platform table;
`text`, `timestamptz`, `jsonb`; no Postgres enum (a value list is a `CHECK` or catalog data).
`kn_db::testing::check_catalog` enforces them. The Converter column is what
`kn-migrate-from-kelta` (Phase 7) does with a moving tenant's rows. Rows of today's system tenant
are never copied: the package install creates each tenant's own (C26).

| Table | Kind | Holds | Today's source | Converter |
|---|---|---|---|---|
| `tenant` | self-scoped (spec 02 `0001`) | `tenants`. This migration adds the columns of the kept kernel fields that `0001` lacks (`name`, `edition`, `parent_tenant_id`; Q17; review 2026-11-01). | `tenant` | The moving tenant's row. The system tenant and the `'system'` row are never copied. Its `settings`, `limits`, IP allowlist and email columns become setting values and credentials (spec 04 B.5); `cell_id` is dropped. |
| `platform_user` | tenant | `users` | `platform_user` | The tenant's rows. The `'system'` user is not copied; a reference to it becomes `NULL` (C27). `settings` is dropped (spec 04 C7). |
| `profile` | tenant | `profiles` | `profile` | The tenant's rows. A row that matches a core-package profile by natural key and is unedited gets a `CREATED` provenance row (Q19). |
| `collection` | tenant | `collections` | `collection` | The tenant's user collections (`system_collection = false`). System rows are not copied. |
| `field` | tenant; child of `collection` | `fields` | `field` | The fields of the tenant's user collections. `type` becomes the catalog key (C5); a stored `REFERENCE` becomes `MASTER_DETAIL` (Appendix B). |
| `field_type` | tenant | `field-types` | none (today an enum) | Nothing: the package install creates the core entries. |
| `record_version` | tenant | metadata versions (history contract) | `record_version` (`MIG/V174__record_versioning.sql:9-56`) | The tenant's metadata rows: `change_source` `UI` → `API`, `changed_by` `'system'` → `NULL`. User collections' versions are `data_record_version` (spec p2/30); Phase 7 converts today's rows to it. |
| `package_resource` | tenant | provenance (Q8) | `module_provisioned_resource` (`MIG/V190__module_provisioned_resource.sql:14-27`) | The tenant's rows: `module_id` → `package_key` (follow-up 2026-11-01: was `package_id`); today's 18 upper-case resource types → collection names. |
| `package_install` | tenant | per tenant and package: version, package hash, install time (Q20). (follow-up 2026-11-01) Columns: `id`, `tenant_id`, `package_key` (`text`: `core` or the module id), `version` (`text`), `package_hash` (`text`), `installed_at` (`timestamptz`); unique `(tenant_id, package_key)` | `tenant_module` for modules (Phase 6); none for core | Nothing for core: the converter's import ends with a core package install. Module rows come with Phase 6. |
| `package_state` | platform | per package: the package hash that the last successful `migrate` installed into every tenant (`serve` readiness, C2). (follow-up 2026-11-01) Columns: `id`, `package_key` (`text`, unique), `version` (`text`), `package_hash` (`text`), `installed_at` (`timestamptz`) | none | Nothing. |
| `package_platform_resource` | platform | (review 2026-11-01) provenance of platform content (C33): `package_key` (follow-up 2026-11-01: was `package_id`), `resource_type` (the platform resource name), `natural_key`, `resource_id` (`uuid`), `content_hash`, `package_version`, `state` (`CHECK (state IN ('CURRENT', 'ORPHANED'))`); unique `(package_key, resource_type, natural_key)` | none (today's platform data is code) | Nothing: `migrate` writes it. |

(follow-up 2026-11-01) Column names. Every table has spec 02's `id` (`uuid` primary key); a
tenant table has `tenant_id uuid NOT NULL` with its foreign key to `tenant`; a system
collection's table has the audit columns `created_at`, `created_by`, `updated_at`,
`updated_by` (R2). A kernel field's column is the snake_case of its name (Field keys, `column`).
(follow-up 2026-11-01) The column that names a package is `package_key` (`text`: `core` or the
module id) in all four package tables (`package_resource`, `package_install`, `package_state`,
`package_platform_resource`). It is not `package_id`: a `…_id` column is a `uuid` reference
(spec 02 convention 1), and a package key is text. The definition rows of R21 use these
columns:

- `collection`: `name`, `display_name`, `description`, `path`, `active`, `current_version`,
  `system_collection`.
- `field`: `collection_id`, `name`, `type`, `description`, `field_order`, `display_name`,
  `required`, `unique_constraint`, `indexed`, `default_value` (`jsonb`), `constraints`
  (`jsonb`), `field_type_config` (`jsonb`), `reference_target`, `reference_collection_id`,
  `relationship_type`, `relationship_name`, `cascade_delete`, `column_name`, `immutable`,
  `active`, `track_history`.

The converter gives every source id a new UUIDv7 (spec 02 C10), and every reference to a
remapped row follows it. A reference from a user field or record to one of today's system rows
(for example a user field's `reference_collection_id` that points at the shared `users`
collection row) is remapped by collection name to the tenant's own definition row.

### Package format contract

Format version 1. JSON Schema `kn-protocol/schemas/metadata/package.v1.schema.json`, generated
by `schemars` from the Rust types and checked in. Module packages (Phase 6) use the same schema.

```
kn-core/metadata/system/
  package.json                  {"formatVersion": 1, "id": "core", "settingNamespaces": [...]}
  collections/<name>.json       one collection definition per file
  records/<collection>.json     records the package seeds into a collection, keyed by natural key
  platform/<resource>.json      platform content: rows of one platform resource (review 2026-11-01)
```

(review 2026-11-01) `settingNamespaces` lists the setting-key namespaces the package owns (spec
04 definition contract, check 1); core's list is in spec 04. A module package lists its own.

Kernel collections are not in `collections/`. Their Rust definitions are `CollectionSpec`
values and serialize to the same schema (a test checks this). Example, today's
`migration-steps` (`SYS/AuditLogSystemCollections.java:363-385`), descriptions shortened:

```json
{
  "name": "migration-steps",
  "displayName": "Migration Steps",
  "table": "migration_step",
  "readOnly": true,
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

(revised 2026-11-01) The example has no `tenancy` line. Today `migration-steps` has no
`tenant_id` and is isolated through its run; in kn its table carries `tenant_id` and references
its run by composite foreign key (spec 02 C11), so it is an ordinary tenant collection.
(follow-up 2026-11-01) The example shows the format only: `migration-steps` does not ship in
Phase 1 (Q2).

Collection keys. Every feature the 95 definitions use today has a key; the count is how many
times today's definitions use it (`SYS/*SystemCollections.java`):

| Key | Value | Default | Today | Uses |
|---|---|---|---|---|
| `name` | `^[a-z][a-z0-9-]*$`, ≤ 100 | required | `systemBuilder(name, …)` | 95 |
| `displayName` | string ≤ 100 | required | builder argument | 95 |
| `description` | string ≤ 500 | `null` | `.description(…)` | — |
| `table` | Postgres identifier, in `public` | required | `StorageConfig.physicalTable` | 95 |
| `readOnly` | boolean | `false` | `readOnlySystemBuilder` | 26 |
| `tenancy` | (revised 2026-11-01) `"tenant"`, or `"self"` for the kernel `tenants` only. No `"shared"` (C26) and no `{"child": …}` (spec 02 C11) | `"tenant"` | `tenantScoped(false)` + `SystemCollectionTenancy` sets | 12 non-default today; 0 in kn |
| `kind` | `"config"`, `"data"`, `"log"` | `"config"` | new | — |
| `displayField` | a field name | `null` | `displayFieldName` | 61 |
| `naturalKey` | field names; a reference field contributes its target's natural key | `["name"]` when a `name` field exists, else required | `PackageImportService.naturalKeyFor` | — |
| `immutableFields` | field names | `[]` | `addImmutableField` | 21 |
| `naturalKeySeparator` | (build 2026-11-01) string joining a composite natural key's parts | `:` (`fields`: `.`) | new | — |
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
identified by the collection's natural key. (build 2026-11-01) A field's `type` resolves against
the package's own `field-types` records when the registry is built, never against a tenant's
rows. Phase 1 record files: `field-types` (the basic
type entries) and `profiles` (the seven profiles today's `TenantProvisioningHook` gives every
tenant, with today's names and descriptions, as package content installed into every tenant,
Q2; revised 2026-11-01; review 2026-11-01).

**Platform content** (review 2026-11-01). A platform file is
`{"resource": "<platform resource>", "records": [ {attributes…} ]}`; each record is identified
by the resource's natural key (`key` for `setting-definitions`, `code` for `tiers`). It is
applied once per deployment, never per tenant, and no tenant transaction reads it (spec 02
convention 5). Phase 1 platform files ship with slice 04: `platform/setting-definitions.json`
and `platform/tiers.json`. Apply rule, by natural key, in one `PlatformTx` per resource:

| Row in DB | Provenance row | Action |
|---|---|---|
| absent | — | `CREATE`; record provenance with the hash |
| present | `CURRENT`, hash equals the package content | `KEEP` |
| present | `CURRENT`, package content changed | `UPDATE` to the package content; record the new hash |
| present | none, or another package's | `FAILED`: the package does not own the row (no adopt; spec 04 definition check 6) |
| any | a row for a key the package no longer has | `ORPHANED`: provenance `state` becomes `ORPHANED`; the row stays and keeps working; never deleted on upgrade |

No API writes platform content, so there is no tenant edit to keep: the package owns its rows.
Provenance is `package_platform_resource` (platform table, Tables). Each `CREATE` and `UPDATE`
emits one platform `ConfigChanged` on `kn.config.<resource>.changed` (`ConfigChanged`
contract). Removing an orphaned row for good is an explicit migration or, for a module, its
uninstall (Phase 6).

**Package checks.** The build (a kn-core test) and `migrate` run the same checks, and report
every problem before failing:

1. The files match the JSON Schema. (build 2026-11-01) In kn-core: the typed parse refuses an
   unknown key, and a test checks the published schemas are the generated ones; kn-protocol
   validates its examples against them.
2. Collection names are unique across the kernel and the package, and none equals a
   non-collection route segment in the core route-table snapshot (slice 01) or a declared
   platform resource name (review 2026-11-01).
3. Field names are unique in a collection. None is `id`, `tenantId`, `type`, `attributes`,
   `relationships` or an audit field name. (build 2026-11-01) The reserved names apply to
   package files; kernel collections are Rust and the kernel `users` declares `tenantId`.
4. Every `type` is a `field-types` key. Every `reference.collection` is a known collection.
5. (revised 2026-11-01) `tenancy` is `"tenant"` in every package file; only the kernel
   `tenants` is `"self"`. A `MASTER_DETAIL` field's target is a tenant collection.
6. `naturalKey`, `displayField`, `immutableFields` and `owner.field` name existing fields;
   `owner.field` is a `LOOKUP` to `users`.
7. Every `default` passes its own field's validation. Every `pattern` compiles (Q16).
   (build 2026-11-01) So do the records of every record and platform file
   (`core_metadata::checks::package_problems`). A record file's natural key is plain fields in
   Phase 1: a reference part is refused.
8. At migrate only: the table exists in `public`, and every field's column exists with the
   column type of its field type's storage type (Field-type catalog contract; revised
   2026-11-01). Missing tables or columns are reported per collection. The table's tenancy,
   policy and foreign keys are spec 02's catalog check, which kn-core's tests run.
9. (review 2026-11-01) `settingNamespaces` holds distinct names matching
   `^[a-z][a-z0-9-]*$`. Every `platform/<resource>.json` names a declared platform resource,
   its records are unique by natural key, and they pass that resource's own checks (spec 04's
   definition checks for `setting-definitions`).

### Loader contract

**`serve`** builds the system-collection registry from the kernel and the embedded package. It
reads no definition from the database. (revised 2026-11-01) It reads no definition row at
startup either: definition rows are per tenant (C26), so a stage that needs a definition row's
id (history, events) reads it by collection name in the request's `TenantTx`. A startup task
(slice 01) reads the `package_state` row of `core`. If the row is missing or its hash differs
from the embedded package hash, the task fails and retries with the log line "metadata behind:
run `kn-core migrate`", so the process stays not ready (C2). An older release's `migrate` on
rollback writes its own hash (it installs its own package), so its pods become ready.

**`migrate`** runs the post-migrate step `load-core-metadata-package` after the schema
migrations. (revised 2026-11-01) It runs the package checks once. (review 2026-11-01) It then
applies the package's platform content once, by the platform-content apply rule (Package format
contract), one `PlatformTx` per resource, before any tenant install; a `FAILED` line there fails
the step before any tenant is touched. Then it takes every tenant
whose `status` is not `DECOMMISSIONED` and whose `package_install` row for `core` does not hold
the embedded package hash, and installs the package into each, in one `PlatformTx` per tenant
(Q21):

1. **System definition rows.** For each kernel and package collection, in file order:
   - the tenant's `collection` row (by `name`): insert if absent; update `display_name`,
     `description`, `path` (`/api/<name>`), `active` (`true`), `current_version` (`1`) and
     `system_collection` (`true`) if any differs;
   - the `field` rows (by collection id and name), in field order, audit fields first: insert
     if absent; update any projected attribute that differs (R21 lists them); set
     `active = false` on a row whose field the definition no longer has;
   - fill `reference_collection_id` from `reference_target` once every collection row of the
     tenant exists.
2. **Orphans.** A system definition row of the tenant whose collection is in neither the kernel
   nor the package gets `active = false` and an `ORPHANED` report line. Nothing is deleted.
3. **Records.** Apply each record file to the tenant with the provenance rule below, as `core`.
4. For each inserted, updated or deactivated row of a config collection: one metadata version
   (`change_source = SYSTEM`, `changed_by` `NULL`, C27) and one `ConfigChanged` for the tenant.
5. Upsert the tenant's `package_install` row (`core`, package version, package hash).

A tenant whose install fails is rolled back alone and reported, and the step goes on with the
next tenant. When every tenant succeeded, the step upserts `package_state` (`core`, package
hash) in its own `PlatformTx`. Tenant provisioning (slice 06) and the converter's import
(Phase 7) install the package into a new tenant with the same function, in the transaction that
creates the tenant. (revised 2026-12-29, spec [ops/tenant-provisioning](../ops/tenant-provisioning.md)
Part C) There step 4 writes the versions and no `ConfigChanged` per row: the `tenants` event and one
`authz-generations` event announce the tenant.

The step prints one JSON line per item other than `KEEP` (`tenant`, `collection`, `naturalKey`,
`action`; for platform content `resource` instead of `collection` and no `tenant`) and a
summary (Report format below; follow-up 2026-11-01). Actions: `CREATE`, `UPDATE`,
`DEACTIVATE`, `ADOPT`, `KEEP`, `KEEP_MODIFIED`, `KEEP_DELETED`, `ORPHANED`, `FAILED`. Any `FAILED` makes `migrate` exit non-zero (spec 02 R15).
On an up-to-date database the step writes nothing: every platform row is `KEEP`, every tenant
is skipped by its `package_install` hash, `package_state` already matches, and no row, version
or event is written.

(follow-up 2026-11-01) Report format. The report goes to stdout, one JSON object per line.
Logs go to stderr, this step's and every other `migrate` step's, so a log line can never look
like a report line. Each item line has `"kind": "item"` and the fields above. A `KEEP` item
gets no line: the report lists what the step changed or flagged, so an up-to-date run prints
no item line. A failed tenant's lines are its `FAILED` items only, because its other changes
rolled back. The run ends with one `"kind": "summary"` line: `actions` counts the item lines
per action (every action but `KEEP`, zeros included), and `tenants` counts the tenants the
step considered (every tenant not `DECOMMISSIONED`) per outcome: `installed`, `skipped` (its
`package_install` hash was current) and `failed`.
(spec 07 review 2026-11-01; spec 07 Q9) Every item and summary line also carries `"step"`, the
migrate step's name (`load-core-metadata-package` here), because later steps (slice 07's
reconcile) print lines in the same report. (build 2026-11-01) A `FAILED` line carries `error`,
the reason; a tenant that failed as a whole (its transaction could not start or commit) gets one
`FAILED` line with `tenant` and `error` and no `collection` or `naturalKey`. An item line with no
natural key (a definition row is named by its collection) leaves `naturalKey` out.

```json
{"kind": "item", "step": "load-core-metadata-package", "tenant": "<id>", "collection": "profiles", "naturalKey": "Standard User", "action": "CREATE"}
{"kind": "item", "step": "load-core-metadata-package", "resource": "tiers", "naturalKey": "PROFESSIONAL", "action": "UPDATE"}
{"kind": "summary", "step": "load-core-metadata-package", "actions": {"CREATE": 1, "UPDATE": 1, "DEACTIVATE": 0, "ADOPT": 0, "KEEP_MODIFIED": 0, "KEEP_DELETED": 0, "ORPHANED": 0, "FAILED": 0}, "tenants": {"installed": 1, "skipped": 4, "failed": 0}}
```

(spec 07 review 2026-11-01) A migrate step may open one `TenantTx` per tenant instead of a
`PlatformTx` labelled for it, when its work is one tenant's rows (spec 07's reconcile). This
step keeps one `PlatformTx` per tenant (Q21).

### Write-pipeline contract (for slice 08)

Slice 08's engine runs these stages, in this order, for every write to a system collection.
User collections run the same stages minus history and `ConfigChanged` (slice 07/08). The order
comes from `RC/router/RecordWritePipeline.java:20-44` (pinned by the router goldens) and
`RC/query/DefaultQueryEngine.java:261-518`.

1. **Read-only.** A `readOnly` collection refuses every API write (R4). No other stage runs.
2. **Server-only.** Drop any server-only attribute from the body (R5).
3. **Tenant column.** On a tenant-scoped collection, refuse a `tenantId` that is not the bound
   tenant; set it from the `TenantTx` (C22).
   (spec 08 review 2026-11-01; X9, Q20) Then drop the caller's `createdAt`, `createdBy`,
   `updatedAt` and `updatedBy` from the body, on create and on update, and `id` on update
   ((build 2026-11-01) on create too: ids are always the server's UUIDv7, C25). The values are
   ignored, not refused, so stage 4 never answers `400 systemMaintained` for them; stage 9
   stamps them. This holds for system collections now and for user collections from slice 07
   (spec 07 C16 makes the audit fields `systemMaintained` field rows). Test:
   `core_metadata::pipeline::tests::body_audit_values_are_ignored` (create and update).
4. **System-maintained.** Refuse an API caller's write to a system-maintained field (R6).
5. **Immutable.** Refuse a real change to an immutable field; drop a same or blank value (R7,
   C8). (spec 08 review 2026-11-01) `id` and the audit fields are already gone (stage 3).
6. **Coerce** (R13), then **defaults** on create (R14).
7. **Validate** the body with the generic validator (R8–R16); collect every error.
8. **Validator hooks** bound to the collection, in registration order (R11, C21).
9. **Stamp** `id` (UUIDv7, C25), `createdAt`, `updatedAt`, `createdBy`, `updatedBy` from the
   write's `Actor` (R3). (spec 06 review 2026-11-01) Every pipeline write takes an explicit
   `Actor` (Rust, `core_metadata::Actor`):
   - `User { tenant_id, user_id }`: a user of a tenant, acting through the API;
   - `PlatformAdmin { user_id, home_tenant_id }`: a platform operator acting in a tenant;
   - `Platform(&'static str)`: no user; the label names the path: `migrate`,
     `package-install`, `converter`, `provisioning`, `login-recording`.

   The user id is stamped only for `Actor::User` whose `tenant_id` is the transaction's tenant.
   Every other actor stamps `NULL` and history `change_source` `SYSTEM` (`IMPORT` for the
   `converter` label); `User` gives `API`. A foreign user id never lands in another tenant's
   audit columns (C27). The API caller of R6 and the read-only and server-only stages is
   `User` or `PlatformAdmin`. Tests construct the `Actor` directly; slice 08 maps the request
   principal to one.
10. **Store** in the request's `TenantTx`.
    (spec 07 review 2026-11-01; Q5) 10b. **Effect hooks** bound to the collection, in
    registration order, in the same `TenantTx`, with the stored record and the previous one
    (`None` on create). An effect's error fails the write.
11. **History**: one metadata version if the kind is `config` and a tracked attribute changed
    (C12).
12. **Events**: enqueue one `ConfigChanged` (config kind only) and the record-change event
    (every kind; slice 05 R1, C5; review 2026-11-01) in the same transaction (C16).
13. **Commit.** Then the same-pod local echo (C17) and the response.

(spec 07 review 2026-11-01) **Delete** runs: read-only (stage 1); **delete guards** bound to
the collection, which get `confirmed` (the request's `?force=true`) and may answer `409
CONFIRMATION_REQUIRED` with counts in `meta`; Store (the row's delete); **delete effects**, in
the same `TenantTx` with the deleted record; history (a `DELETED` version, config kind); events.
(spec 06 review 2026-11-01) The record-change and `ConfigChanged` envelopes carry `userId` only
for `Actor::User` (C27).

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
| `string` | `TEXT`; `TEXT[]` with `many`. `maxLength` is a validator rule, not `VARCHAR(n)` (revised 2026-11-01) | string (array of strings with `many`) | `maxLength`, `many` |
| `text` | `TEXT` | string | — |
| `integer` | `INTEGER` (`bits: 32`) or `BIGINT` (`bits: 64`) | integral number in range | `bits` |
| `float` | `DOUBLE PRECISION` | number | — (Q3) |
| `decimal` | `NUMERIC(p,s)` | number | `precision`, `scale` |
| `boolean` | `BOOLEAN` | boolean | — |
| `date` | `DATE` | `YYYY-MM-DD` or an ISO date-time | — |
| `datetime` | `TIMESTAMPTZ` (revised 2026-11-01) | ISO instant, ISO local date-time, or `YYYY-MM-DD` | — |
| `json` | `JSONB` | any JSON value | — |
| `uuid` | `UUID` (revised 2026-11-01) | canonical UUID string | — (no Phase 1 entry) |
| `vector` | `vector(n)` | array of numbers | `dimension` 1–16000, default 1536 |
| `bytes` | `BYTEA` | never served; written as `Secret<Vec<u8>>` | — (Q3) |
| `reference` | `UUID`, with the composite foreign key `(tenant_id, <column>)` to the target's table (revised 2026-11-01) | string id; a string that is not a canonical UUID names no record and fails the `reference` check (R16) | `relationship` on the entry |

(revised 2026-11-01) The columns follow spec 02's conventions, so three differ from today's
(Appendix B, "Column today"): `TEXT` instead of `VARCHAR(n)`, `TIMESTAMPTZ` instead of
`TIMESTAMP`, and `UUID` instead of `VARCHAR(36)` for ids and references (C28). Values served
through the API keep today's form. A `LOOKUP` foreign key is `ON DELETE SET NULL (<column>)`
(PostgreSQL 15+), so a deleted target clears the reference and keeps `tenant_id`; a
`MASTER_DETAIL` foreign key is `ON DELETE CASCADE`, as today. The two audit reference
columns (`created_by`, `updated_by`) are `UUID` without a foreign key: users are anonymized, never
deleted, a platform write stamps `NULL`, and `tenant` (self-scoped) has no `tenant_id` to
compose one with.

The Phase 1 entries are the basic types (Q5). The catalog's `resolve(tenant, input)` maps an
alias to its key (`number` → `DOUBLE`, `object` → `JSON`, `array` → `JSON`, `reference` →
`MASTER_DETAIL`, a lowercase key → its key) for slice 07. A Phase 2 entry exists in the catalog
only when its package version ships it.

### History contract (item 5)

- **What.** Each committed create, update or delete of a record in a `config` collection
  writes one `record_version` row (this slice's migration; revised 2026-11-01) in the same
  transaction. `kind = data` and
  `kind = log` collections write none. An update that changes no tracked attribute writes none.
- **Columns.** (revised 2026-11-01) `id` (UUIDv7); `tenant_id` = the tenant whose record
  changed (the bound tenant; for `migrate`, the tenant being installed); `collection_id` = the
  collection's definition row id in that tenant (composite foreign key to `collection`);
  `record_id` (`uuid`, no foreign key, so history outlives the record); `version_number`
  = previous + 1 per (tenant, collection, record), starting at 1; `change_type`
  `CREATED` / `UPDATED` / `DELETED`; `snapshot` (`jsonb`) = the record after the change (before
  it, for a delete) without server-only fields; `changed_fields` (`jsonb`) = non-audit
  attributes that are non-null (create), changed (update) or `[]` (delete); `changed_by` = the
  request principal's user id, or `NULL` for a platform write (C27); `change_source` = `API`
  (HTTP), `WORKFLOW` (flows), `SYSTEM` (`migrate`), `IMPORT` (package or module apply);
  (follow-up 2026-11-01) `created_at` (`timestamptz`) = when the version was written.
- **Resource.** (follow-up 2026-11-01) A version is served as a `record-versions` resource
  whose `id` is the row's `id`. Its attributes are `collectionId`, `recordId`, `versionNumber`,
  `changeType`, `changeSource`, `changedBy`, `changedFields`, `snapshot` and `createdAt`, and
  no others. They map 1:1 to the columns `collection_id` (the collection's definition row id
  in the tenant), `record_id`, `version_number`, `change_type`, `change_source`,
  `changed_by`, `changed_fields`, `snapshot` and `created_at`. (follow-up 2026-11-01)
  `collectionId`, not `collection`: the value is an id, not the collection name (today's
  `record-versions` attribute is `collectionId` too).
- **Version order.** (revised 2026-11-01) Versions of one record are serialized by the
  record's own row lock, which the write's `UPDATE` or `DELETE` already holds (a create is
  version 1), with `UNIQUE (tenant_id, collection_id, record_id, version_number)` as a
  backstop. Today takes an extra advisory lock per record
  (`W/repository/RecordVersionRepository.java:77-95`); kn does not need one (Q23).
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
- **No `/api/record-versions`** (spec p2/30 C1). Versions are served only under the record's
  `_history` routes, through the record's authorization (C15).
- **Retention.** Phase 1 keeps every metadata version (Q7). The Phase 2 sweep reads the
  `history.retention.*` settings (spec 04 Q22; review 2026-11-01).

### `ConfigChanged` contract (item 6)

- **When.** Stage 12 enqueues one event per committed write to a `config` collection, through
  the outbox (slice 05), in the write's transaction. `migrate` does the same for the rows it
  changes. (review 2026-11-01) A write to a platform resource (platform content, spec 04's
  platform and tier values) enqueues one platform event through `enqueue_platform` (spec 05
  C25). Rolled-back writes publish nothing.
- **Subject.** `kn.config.<collection>.changed.<tenantId>`, with the collection name verbatim
  (Q11). (revised 2026-11-01) Every tenant event names the one tenant whose row changed. There
  is no system-tenant event that stands for all tenants: `migrate` emits one event per changed
  row in each tenant it installs. (review 2026-11-01) There is one `ConfigChanged` type. A
  change to a platform resource is a platform event (spec 05 C27): envelope `tenantId` `null`,
  no `X-Tenant-Id`, subject `kn.config.<resource>.changed`. A subscriber that wants both kinds
  for one name subscribes to `kn.config.<name>.>`.
- **Payload** (`kn-protocol/schemas/events/config-changed.v1.schema.json`), ids only, never
  record data. (review 2026-11-01, spec 05 Q20) It holds only what the envelope does not:
  `eventId`, `tenantId`, `userId` (`null` for a platform write, C27), `correlationId` and the
  `timestamp` are the `PlatformEvent` envelope's (spec 05 Envelope contract).

  ```json
  {
    "collection": "fields",
    "recordId": "<id>",
    "change": "created | updated | deleted | reloaded",
    "version": 3,
    "changedFields": ["displayName"],
    "parents": { "collectionId": "<id>" }
  }
  ```

  `collection` is the collection name, or the platform resource name on a platform event.
  `version` is the metadata version the write added, or `null` when it added none (a platform
  resource). `parents` holds the value of every `MASTER_DETAIL` field of the record (taken
  before a delete), so a consumer can find the parent after the child is gone; it is `{}` on a
  platform event.
- **Registry rule.** A registry is a `ConfigRegistry<T>`. Construction at startup is not a
  mutation. After that, the only mutator is `apply(&self, delivery: &ConfigDelivery, …)`.
  `ConfigDelivery` has no public constructor. Two functions in kn-sdk-rust `kn_nats::config`
  create one (review 2026-11-01; spec 05 Q24; `core-events` re-exports them): the NATS
  dispatcher, for a received event; and `local_echo(receipt)`, for the writing pod, where
  the `OutboxReceipt` exists only after the transaction that enqueued the event has committed.
  So a refresh on one pod without the broadcast does not compile (kn-dev rule 3).
- **Startup.** Each registry subscribes before its initial load and applies deliveries that
  arrive during the load after it.
- **Missed events.** When the consumer reconnects or detects a sequence gap (slice 05), every
  registry receives a `reloaded` delivery and rebuilds from the database.
- **Idempotency.** Handlers remember applied `eventId`s for the stream's de-duplication window,
  so the local echo and the later NATS delivery of the same event apply once.
- **Handlers** are registered explicitly in `main()` per collection name or (review
  2026-11-01) declared platform resource name (Phase 1: `setting-definitions`,
  `setting-platform-values`, `tiers`, over the platform tables `setting_definition`,
  `setting_platform_value`, `tier`). Startup refuses a name that is neither (C21).

### Provenance contract (item 8)

- **Values.** `core` (kn-core's package), `module:<id>` (Phase 6), `tenant` (a record with no
  provenance row: the tenant made it).
- **Store.** (revised 2026-11-01) `package_resource`, a tenant table this slice's migration
  creates (Q8; today's `module_provisioned_resource`,
  `MIG/V190__module_provisioned_resource.sql:14-27`), one row per package-applied record:
  `package_key` (`text`; follow-up 2026-11-01: was `package_id`) = `core` or the module id
  (the key `core` is reserved), `resource_type` = the collection name, `natural_key`,
  `resource_id` (`uuid`), `ownership` `CREATED` / `ADOPTED`, `content_hash`,
  `package_version` = the package version that last wrote it. (build 2026-11-01)
  `content_hash` is nullable, as today's: a converted row may have none (R29 keeps it). All four
  package tables also have `created_at` and `updated_at` (spec 02 convention 6).
- **Content hash.** As today (R28): SHA-256 over the UTF-8 canonical JSON (keys sorted at every
  level) of the record read back through its collection, without `id`, `tenantId`,
  `createdAt`, `updatedAt`, `createdBy`, `updatedBy`, server-only fields and (since spec p3/04
  B13) system-maintained fields, which no tenant writes: a scheduled job's `nextRunAt` written by
  the scheduler never makes a package row read as modified. A hash recorded under the earlier
  rule still reads as unedited while it matches the row, and the package loader re-records it.
  So does a hash recorded before a field joined the collection: the row read back without the
  member then and with it unset (`null`, or the field's default) now, so its unset members are
  tried left out (a value set or changed since is never unset on both sides). Without this,
  adding a field to a package collection made every installed row read as tenant-modified, and
  no upgrade reached it (kn-core `provenance::tests::db::a_hash_from_before_a_field_reads_as_unedited`).
  The general subset search is bounded at ten unset members. For older `field-types` rows
  already above that bound, the two exact historical read-back shapes omit nullable `behavior`
  (before migration 0330), or both nullable `codec` and `behavior` (before migration 0113).
  These fixed candidates omit members only when null, preserve all other content, and must
  match the original recorded SHA-256 under one of the existing hash rules. Unverified or
  genuinely changed rows remain modified. The ordinary loader re-records matched provenance
  and applies its normal ownership and upgrade rules.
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
- Provenance is not served through the API in Phase 1 (Q10; served from Phase 2 by the config items API, spec p2/08 C11).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Every system collection is served at `/api/<name>` with today's name (Appendix A). In kn, every kernel collection and every collection of a package installed for the tenant is served there. (revised 2026-11-01) The table behind it is kn's own (Tables; spec 02 C9). | `SYS/SystemCollectionBuilders.java:24-31`, `:48-55`; `docs/authoring/system-collections.md` |
| R2 | Every system collection has four audit fields, first in field order: `createdAt` (DATETIME, `created_at`), `createdBy` (LOOKUP → `users`, `created_by`, relationship "Created By"), `updatedAt` (DATETIME, `updated_at`), `updatedBy` (LOOKUP → `users`, `updated_by`, relationship "Updated By"). | `SYS/SystemCollectionBuilders.java:32-39`, `:56-63` |
| R3 | The platform sets identity and audit values. Create sets a new `id`, `createdAt = updatedAt = now`, and `createdBy = updatedBy =` the acting user. Update sets `updatedAt` and `updatedBy`, and ignores caller-supplied `id`, `createdAt` and `createdBy`. | `RC/query/DefaultQueryEngine.java:277-282`, `:354-360`; `RC/router/RecordWritePipeline.java:105-110`; `GOLDEN/create_system_collection.json` |
| R4 | Any write (POST, PUT, PATCH, DELETE, also through a child-resource path) to a read-only collection answers `403`, code `READ_ONLY_COLLECTION`, title `Forbidden`, detail `Collection '<name>' is read-only`, `meta.path` and `meta.requestId`. No user lookup, validation or storage call happens first. Reads work as usual. 26 system collections are read-only today. | `RC/router/GlobalExceptionHandler.java:614-618`; `RC/router/RecordWritePipeline.java:27-30`, `:95-96`, `:129-130`, `:168-169`; `RC/query/DefaultQueryEngine.java:266-268`, `:341-343`; `GOLDEN/create_read_only.json`, `put_read_only.json`, `delete_read_only.json` |
| R5 | A server-only field is never served: not in record reads, lists, includes, `/api/collections/{name}/schema`, history snapshots or events. A caller-supplied value on create or update is dropped without an error. Filter, sort or aggregation on it is refused (code owned by slice 08). This is a package `serverOnly` field. A tenant's secret is `classification: secret` (spec p2/21 R10): written, sealed and never served. | `RC/model/FieldDefinition.java:28-34`; `RC/query/DefaultQueryEngine.java:270-273`, `:349-352`; `W/controller/CollectionSchemaController.java:108-113`; `W/listener/RecordVersionHook.java:194-212` |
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
| R17 | An attribute the collection does not define is ignored, not an error. **Reversed by spec p2/08 C16** (Kelta Next refuses it, `400` `unknownAttribute`). | `RC/storage/PhysicalTableStorageAdapter.java:505-533` |
| R18 | Rows of a tenant-scoped system collection belong to the bound tenant. Another tenant's row answers `404` `NOT_FOUND`. | `RC/router/RecordTenantScope.java:61-128`; `GOLDEN/get_system_other_tenant.json`, `create_system_collection.json` |
| R19 | (revised 2026-11-01) Every tenant reads, through `collections` and `fields`, the definition rows of the system collections served to it, and none writes them. Another tenant's rows answer `404`. Today the definition rows are one shared set; in kn each tenant has its own (C26). | `SYS/SystemCollectionTenancy.java:32`, `:72`; `RC/router/RecordTenantScope.java:169-262`; `GOLDEN/get_shared_system_row.json`, `get_shared_system_field.json`, `get_platform_non_system_row_not_found.json` |
| R20 | `tenants` is self-scoped: a tenant reads only its own row. | `SYS/SystemCollectionTenancy.java:43`, `:64` |
| R21 | System definition rows: one `collection` row per system collection in each tenant that has the package (revised 2026-11-01; today in the system tenant), with `name`, `display_name`, `description`, `path` `/api/<name>`, `active = true`, `current_version = 1`, `system_collection = true`. One `field` row per field with `field_order` = position, `display_name` = name, `required` = not nullable, `unique_constraint`, `indexed` = unique or reference, `default_value` (JSON), `constraints` (JSON with any of `minLength`, `maxLength`, `pattern`, `minValue`, `maxValue`, `enumValues`), `field_type_config`, `reference_target`, `reference_collection_id`, `relationship_type`, `relationship_name`, `cascade_delete`, `column_name`, `immutable` (field-level), `active = true`, `track_history = false`. The names are today's columns; kn's columns carry the same attributes (follow-up 2026-11-01: under the same names, listed in Tables → Column names). | `SYS/SystemCollectionSeeder.java:40-70`, `:225-285`, `:363-385` |
| R22 | Loading keeps existing row ids and deletes nothing. | `SYS/SystemCollectionSeeder.java:130-220` |
| R23 | The five existing kernel definitions are exactly today's API definitions (kernel contract above). (revised 2026-11-01) Tables and columns are kn's own. (review 2026-11-01) The fields C31 drops are left out, and `edition`, `locale` and `timezone` carry no enum or default in code (C32). (spec 07 review 2026-11-01; Q6) `fields` also has `immutable` and `columnName`, which today's API definition lacks (today they are seeder-only columns); the reference test leaves them out. | `SYS/CoreSystemCollections.java:25-219` |
| R24 | Field type keys are today's `FieldType` names: stored user field types and the `type` in `/api/collections/{name}/schema` stay the same. Input aliases stay: the lowercase names in `VALID_FIELD_TYPES` (no lowercase `integer`, `long` or `double`), `number` → `DOUBLE`, `object` → `JSON`, `array` → `JSON`, `reference` → `MASTER_DETAIL`. | `RC/model/FieldType.java:11-118`; `W/controller/CollectionSchemaController.java:155`; `kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/FieldLifecycleHook.java:27-58`, `:142-151` |
| R25 | A collection or field change on one pod reaches every pod: schema, validation and `/schema` output follow it. | `W/config/NatsSubscriptionConfig.java:130`; `W/listener/CollectionSchemaListener.java:72-127`; `W/listener/CollectionConfigEventPublisher.java:125-140` |
| R26 | A write to any system collection evicts cached responses for (tenant, collection) on every pod. (revised 2026-11-01) Today it also evicts the (no tenant, collection) key of shared rows, which kn does not have (C26). | `W/listener/SystemCollectionCacheInvalidationListener.java:34-71`; `GOLDEN/patch_system_collection.json`, `delete_system_collection.json` |
| R27 | On the writing pod, a request right after a collection or field write sees the change. | `W/listener/CollectionConfigEventPublisher.java:83`; `W/listener/FieldConfigEventPublisher.java:141-146`; reference `CLAUDE.md` rule 1 (#910) |
| R28 | Provenance: a resource the package creates is `CREATED`; an existing one is `ADOPTED` and never written. The content hash is the SHA-256 of the canonical JSON (keys sorted at every level, UTF-8) of the row read back through its collection, without `id`, `tenantId`, `createdAt`, `updatedAt`, `createdBy`, `updatedBy`. `CREATED` is sticky and keeps the hash taken right after creation. | `W/module/ModuleMetadataProvisioner.java:36-54`, `:164-184`, `:426-440`; `W/module/ModuleProvenanceStore.java`; `MIG/V190__module_provisioned_resource.sql:14-27` |
| R29 | Removal by provenance: `ADOPTED` → keep; resource gone → nothing to do; no recorded hash → keep (unverifiable); hash differs → keep (modified); `CREATED` and unchanged → remove. | `W/module/ModuleUninstaller.java:160-182` |
| R30 | Natural keys keep today's string form: a field is `<collection>.<name>`; a picklist value `<source>:<value>`; a validation rule, page layout, list view or approval process `<collection>:<name>`; a unique constraint `<collection>:<sorted fields>`; a UI page its path or name; a menu item `<menu>:<parent label>:<label>`; anything else its name. | `W/service/PackageImportService.java:404-430` |
| R31 | A version snapshot leaves out server-only fields. Changed fields leave out audit fields. An update that changes nothing writes no version. Version numbers count from 1 per (tenant, collection, record) under a per-record lock. A delete version holds the record as it was. | `W/listener/RecordVersionHook.java:46-60`, `:103-175`, `:194-212`; `W/repository/RecordVersionRepository.java:77-95`; `MIG/V174__record_versioning.sql:9-56` |
| R32 | Version retention knobs and defaults: age window 365 days, per-record cap 0 (none), dry-run on. (review 2026-11-01) Kept in Phase 2 with the `core-audit` sweep, as the settings `history.retention.*` (spec 04 Q22); Phase 1 keeps every version and has no test for it. | `W/service/RecordVersionRetentionSweep.java:23-63` |
| R33 | Withdrawn (revised 2026-11-01). Today the system tenant `00000000-0000-0000-0000-000000000001` owns the system definition rows. Kelta Next has no system tenant (spec 02 C12): each tenant owns its own definition rows (C26). The number stays so citations hold. | `SYS/SystemCollectionDefinitions.java:42`; `SYS/SystemCollectionSeeder.java:40-41` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Only the kernel is Rust. Every other system collection is a JSON file in a package, embedded with the binary and applied by `migrate`. `serve` builds the registry from the embedded package and never reads a definition from the database. Today 15 Java classes declare 95 collections, and the worker uses the Java definition for system collections and the database for user ones (`W/service/CollectionLifecycleManager.java:579-588`). | no | ROADMAP self-describing core; modules use the same format |
| C2 | (revised 2026-11-01) `serve` stays not ready until `package_state` records that the binary's core package is installed in every tenant. It no longer reads definition rows at startup: they are per tenant, read in the request's `TenantTx` (Loader contract). | Operators: yes (a pod waits for `migrate`) | Slice 01 readiness; spec 02 C16 |
| C3 | Collections are present only where their package is installed. The 37 vertical collections (Appendix A) move to module packages (Phase 6) and answer `404` on a tenant without the module. Each core-package file ships with its owning slice (Q2). | yes, from Phase 6 | ROADMAP "vertical system collections registered for every tenant → module metadata packages" |
| C4 | `migrate` reconciles system definition rows to the package: it updates changed attributes and deactivates removed fields and collections, in every tenant, one transaction per tenant (revised 2026-11-01), with a version and a `ConfigChanged` per changed row. Today the seeder only adds missing fields and never updates one (`SYS/SystemCollectionSeeder.java:201-220`), so a changed definition never reaches existing rows. | yes (`/api/fields` reflects the current definition) | One source of truth |
| C5 | System field rows store the catalog key as `type` (`DOUBLE`, `LOOKUP`) and store each field's description. Today the seeder stores lossy lowercase names (`number` for `INTEGER`, `LONG`, `DOUBLE`, `CURRENCY`, `PERCENT`, `GEOLOCATION`; `SYS/SystemCollectionSeeder.java:317-348`) and no description. | yes (`/api/fields` for system collections) | Lossless; same keys as user fields (Q4) |
| C6 | A `field-types` catalog replaces the `FieldType` enum and every switch on it (`RC/model/FieldType.java`, `RC/storage/CollectionTableDdl.java:424-462`, `RC/validation/DefaultValidationEngine.java:170-195`, `RC/validation/TypeCoercionService.java:91-100`, `SYS/SystemCollectionSeeder.java:317-348`, `W/service/CollectionLifecycleManager.java:1160-1190`, `FieldLifecycleHook.java:27-58`, the UI `CONTROLS` map). `/api/field-types` is a new kernel collection, read-only in Phase 1. | yes (new endpoint) | ROADMAP catalogs; rule 1 nothing hardcoded |
| C7 | Code works per storage type from a closed set (Appendix B). A tenant field type (Phase 2) is data over a storage type. | no | ROADMAP `field-types` row |
| C8 | One immutability rule. A field-level `immutable` field now behaves like a collection-level one: only a real change is refused; a same or blank value is accepted and not rewritten. Today field-level immutability refuses any update that carries the field, even with the stored value (`RC/validation/DefaultValidationEngine.java:128-132`); 6 fields use it (`SYS/IntegrationSystemCollections.java:35`, `:79`, `:153-162`). | yes (re-sending a stored value succeeds) | Full-record round trips from forms, the #1330 reasoning at `RC/query/DefaultQueryEngine.java:362-369` |
| C9 | A pattern that does not compile is refused when the definition is saved or loaded. Today the check is skipped silently on every write (`RC/validation/DefaultValidationEngine.java:321-331`). | Package: no. Tenant fields (slice 07): yes | A rule that never runs is a hidden hole |
| C10 | The package is checked at build time and at `migrate` (package checks above), and `migrate` lists every problem before failing. Today definition mistakes surface at run time, for example an unknown reference target answers `reference` on every write (`RC/validation/DefaultValidationEngine.java:396-401`). | no | Fail at deploy, not at the first request |
| C11 | Each package collection has a `kind`. (review 2026-11-01) Every collection, whatever its kind, emits the record-change event through the write pipeline (spec 05 R1, C5). `kind` decides only history and `ConfigChanged`: `config` collections get both, `data` and `log` collections neither. Today about 13 config types have hand-written publishers, and cache eviction listens to every system collection. | no | One generic rule; no history of history |
| C12 | Metadata history for every `config` collection, in the write's transaction. A failed version write fails the request. Today system collections have no history (`W/listener/RecordVersionHook.java:183`), and a failed version write is logged and dropped (`W/listener/RecordVersionHook.java:214-221`). | yes (new endpoints) | ROADMAP contract item 5 |
| C13 | `changed_by` is the request principal and `change_source` follows the write path (`API`, `WORKFLOW`, `SYSTEM`, `IMPORT`). Today the author is taken from the record (`updatedBy`, then `createdBy`) and every non-platform write is `UI` (`W/listener/RecordVersionHook.java:226-242`). | yes (new rows only) | Who changed what must be the actor |
| C14 | History, diff and revert endpoints: `GET /api/{collection}/{id}/_history`, `GET …/_history/{version}`, `GET …/_diff`, `POST …/_revert` (history contract). | yes (new endpoints, new-stack only) | ROADMAP contract item 5 |
| C15 | History is read through the record's own authorization. There is no `/api/record-versions`: versions are served only under the record's `_history` routes (spec p2/30 C1). | no | Today's advice protects fields of the referenced collection (`W/interceptor/RecordVersionSecurityAdvice.java:33-52`); object-level checks per referenced collection arrive with Cedar (Phase 2) |
| C16 | One generic `ConfigChanged` per write to a config collection, enqueued through the outbox on `kn.config.<collection>.changed.<tenantId>`, ids only; a write to a platform resource is one platform event on `kn.config.<resource>.changed` (spec 05 C27; review 2026-11-01). It replaces 13 hand-written publishers and the `kelta.config.*` subjects (§4). It fixes today's gaps: a field delete publishes nothing (`W/listener/FieldConfigEventPublisher.java:108-114`); a field change publishes no tenant (`:116-140`), so other pods skip the Cerbos eviction and search rebuild (`W/service/CerbosAuthorizationService.java:598-601`, `W/listener/CollectionSchemaListener.java:123-127`); a publish is dropped when the in-flight cap is reached (`kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsEventPublisher.java:151-156`); a crash after commit loses the event. | no (internal subjects; no external poller subscribes) | Rules 3 and 8 |
| C17 | `ConfigRegistry<T>` mutates only with a `ConfigDelivery`, which only the NATS dispatcher or a post-commit `local_echo(OutboxReceipt)` can create. Today the rule is a comment: "Callers MUST still publish the NATS config event" (`W/service/CollectionLifecycleManager.java:421-434`). | no | Rule 3 by construction |
| C18 | Registries subscribe before their initial load and replay deliveries that arrive during it. A consumer gap or reconnect triggers a full reload. Today a missed `collection.changed` leaves a pod stale until the next change to that collection. | no | No silent drift |
| C19 | Delivery handling is idempotent by `eventId`. | no | The local echo and the NATS delivery both arrive |
| C20 | Provenance for every package-applied record, with the apply rule above: unedited `CREATED` rows are updated on upgrade; edited, adopted and tenant-deleted rows are never written or re-created; nothing is deleted on upgrade. Today a module upgrade never updates even an unedited row (import with `ConflictMode.SKIP`, `W/module/ModuleMetadataProvisioner.java:186-190`) and re-creates a row the tenant deleted: an absent row plans `CREATE` even when provenance owns it (`:260-261`), and today's core seeds (the seven profiles and the rest of `MIG/V1__baseline.sql`'s seed rows) have no provenance at all (revised 2026-11-01). | yes (after a kn upgrade, unedited core records get new content) | ROADMAP contract item 8 and module protocol v2 |
| C21 | Validator hooks and `ConfigChanged` handlers are bound to collection names explicitly in `main()`; a `ConfigChanged` handler may also bind to a declared platform resource (review 2026-11-01). Startup refuses a name that is neither. There is no switch that turns the hook registry off. Today hooks are Spring beans keyed by unchecked strings (`W/service/AuditBeforeSaveHook.java:50`, `:67` name `groups` and `governor-limits`, which match no collection), and `kelta.flow.enabled=false` removes the whole hook registry, every platform guard included (`W/config/FlowConfig.java:63-85`, `W/config/BeforeSaveHookRegistrar.java:30`, `:44-50`). | no | Rule 6 |
| C22 | On a tenant-scoped system collection, a body `tenantId` other than the bound tenant answers `400` `systemMaintained` at `/data/attributes/tenantId`; the same value is accepted. (follow-up 2026-11-01) At the inventory's reference SHA today already does this for single writes and atomic operations (`RC/router/AtomicOperationExecutor.java:137-141`; `GOLDEN/create_system_foreign_tenant.json`, `patch_system_foreign_tenant.json` answer `400`, `create_system_matching_tenant.json` answers `201`). The row stays because Kelta Next refuses it in the kernel, before any hook runs, instead of in the router. | no | Tenant isolation by type (rule 4) |
| C23 | `collections.systemCollection` is system-maintained: an API write that sets it answers `400` `systemMaintained`. An API write to a system definition row (a `collections` or `fields` row with `systemCollection = true`) answers `403` `FORBIDDEN` (Q9). (follow-up 2026-11-01) On a `collections` row the detail is Q9's; on a `fields` row it is `Field '<field>' on collection '<collection>' is a system definition and cannot be written through the API`. Today nothing refuses the flag, and the reserved-name check is skipped when the body says `systemCollection: true` (`W/listener/ReservedCollectionNameHook.java:63-66`). | yes | Packages own system definitions |
| C24 | A user collection may not take the name of a system collection (kernel, core package or a module installed for the tenant): `400` `RESERVED_COLLECTION_NAME`, enforced by slice 07 with this slice's registry. Today only gateway static segments are reserved (`W/interceptor/GatewayStaticRoutes.java:35-47`, `W/listener/ReservedCollectionNameHook.java:67-73`). | yes | One name, one collection per tenant |
| C25 | New record ids are UUIDv7 in the same 36-character form. Today they are random v4 (`RC/query/DefaultQueryEngine.java:278`). | no (ids are opaque) | kn-dev code conventions |
| C26 | (added 2026-11-01) No system tenant and no shared rows. Each tenant has its own definition rows for the system collections served to it, its own `field-types` entries and its own package records, all written by the package install (Loader contract). (revised 2026-12-29, spec [ops/tenant-provisioning](../ops/tenant-provisioning.md) Part A) Except a collection that declares `packageRows: "shared"` (`ui-messages`): its unedited package records are kept once, and a tenant gets its copy at its first edit. Today the system tenant `00000000-0000-0000-0000-000000000001` owns one set (`SYS/SystemCollectionSeeder.java:40-41`) that a `FOR SELECT` policy shows to every tenant (`MIG/V200__rls_system_rows_readable.sql:24-36`), and the router has a shared-row branch (`RC/router/RecordTenantScope.java:169-262`). | yes: a system collection's definition row has a different id in each tenant | Spec 02 C12 and Q9; agent guide rules 0 and 4 |
| C27 | (added 2026-11-01) No `'system'` user id. A platform write (`migrate`, a package install, the converter) stamps `createdBy` and `updatedBy` `NULL`; its metadata version has `changed_by` `NULL` and `change_source` `SYSTEM` or `IMPORT`; its `ConfigChanged` envelope has `userId: null`. Today a seeded `platform_user` row with the non-UUID id `'system'` stands for the platform (spec 02 C10). | yes: `createdBy` of package-installed records is `null` | Spec 02 C10: no non-UUID ids |
| C28 | (added 2026-11-01) Field storage follows spec 02's conventions: `string` is `TEXT` (`maxLength` is a validator rule), `datetime` is `TIMESTAMPTZ`, `uuid` and `reference` are `UUID`, and a reference between tenant tables has a composite foreign key. Today: `VARCHAR(n)`, `TIMESTAMP`, `VARCHAR(36)` (Appendix B). | no (served values keep today's form); only to SQL readers | Spec 02 conventions 1, 3 and 6; spike l's question no longer arises (spec 02 C10) |
| C29 | (added 2026-11-01) This slice's tables are kn's own, created by its own migration, with the mapping from today's tables that the converter implements (Tables). The kernel tables come from this slice, not from a baseline (Q17). Today they come from `MIG/V1__baseline.sql` and later Flyway migrations. | no | Spec 02 C8, C9 and Q7 |
| C30 | (added 2026-11-01) Package installs are recorded: `package_install` per tenant and package (version, package hash), `package_state` per package (the hash the last successful `migrate` installed everywhere). `migrate` skips a tenant whose install is current and installs the others one transaction per tenant; one tenant's failure does not roll back another's. Today the seeder writes the one shared set on every worker start and records nothing. | Operators: yes (the `migrate` report names the tenant) | One writer, cheap no-op runs, failure isolation (Q20, Q21) |
| C31 | (review 2026-11-01) The `tenants` and `users` kernel collections keep only the fields listed in the kernel contract. `tenants.settings`, `tenants.limits`, `tenants.ipAllowlistEnabled`, `tenants.ipAllowlistCidrs` and `users.settings` are gone; their content becomes setting values and credentials (spec 04 C7, B.1, B.5). Today's `tenant` email columns, `auto_invite_on_create` and `cell_id` get no column. | yes: `GET /api/tenants/{id}` and `/api/users/{id}` no longer carry those attributes | Settings are one mechanism (spec 04); a free-form bag has no schema or permission |
| C32 | (review 2026-11-01) No value list or default in code for `tenants.edition`, `users.locale` and `users.timezone`. In this slice `edition` is required text; slice 04 validates it against the `tier` registry and fills a missing one from `tenancy.default-tier`, and fills `locale` and `timezone` from `users.locale.default` and `users.timezone.default`. Today the enum and the defaults are Java constants (`SYS/CoreSystemCollections.java:35-37`, `:85`, `:87`). | yes: an edition outside the `tier` rows answers `400` from slice 04 on, instead of the fixed enum | Agent guide rule 1 (Q24) |
| C33 | (review 2026-11-01) Packages carry platform content (`platform/<resource>.json`), applied once per deployment by its own rule (create, update when changed, mark `ORPHANED`, never adopt or delete) with provenance in `package_platform_resource`. Today platform data such as tiers and property defaults is code (spec 04 Appendix A, B.3). | no | Platform data ships the way tenant content does, as package data (spec 02 C12: no shared rows) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The 15 `<Area>SystemCollections` classes, `SystemCollectionBuilders`, and the registration order in `SystemCollectionDefinitions.all()` pinned by `SystemCollectionDefinitionsSplitTest` | JSON package files (C1). The registry is keyed by name; field order is file order | `SYS/SystemCollectionDefinitions.java:53-200` |
| `SystemCollectionSeeder` as an `ApplicationRunner` on every worker start | `migrate` writes system definition rows only (spec 02 C22; revised 2026-11-01) | `W/config/SystemCollectionSeederConfig.java:24-42` |
| `mapFieldType` and `reverseMapFieldType`, and the `number` → `DOUBLE` guess for DB rows | Catalog keys (C5) | `SYS/SystemCollectionSeeder.java:317-348`; `W/service/CollectionLifecycleManager.java:1160-1190` |
| `SystemCollectionTenancy`'s hard-coded name sets | `tenancy` in each definition (`tenant` or `self`); children carry `tenant_id` (spec 02 C11; revised 2026-11-01) | `SYS/SystemCollectionTenancy.java:32`, `:43` |
| (added 2026-11-01) The system tenant as owner of the definition rows, the shared-row read path for `collections` and `fields`, and the `system_rows_read` policy | Per-tenant install (C26) | `SYS/SystemCollectionSeeder.java:40-41`; `RC/router/RecordTenantScope.java:169-262`; `MIG/V200__rls_system_rows_readable.sql:24-36` |
| (added 2026-11-01) The `'system'` user id on platform writes | `NULL` for a platform write (C27) | spec 02 C10 |
| (added 2026-11-01) The per-record advisory lock for version numbers | The write's own row lock (history contract, Q23) | `W/repository/RecordVersionRepository.java:77-95` |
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

**Review decisions (2026-11-01).** Every recommendation below is accepted, amended by these
decisions of the cross-check of specs 03–05. The body above already follows them.

- **Platform events.** One `ConfigChanged` type; a platform-resource change is a platform event
  on `kn.config.<resource>.changed` (spec 05 C27); subscribers use `kn.config.<name>.>`.
- **IP allowlist.** `ipAllowlistEnabled` (and `ipAllowlistCidrs`) leave the `tenants` kernel
  fields; they are spec 04's `edge.ip-allowlist.*` settings.
- **Platform content.** The package format gains `platform/<resource>.json`, applied once per
  deployment with its own rule and provenance table `package_platform_resource` (C33); the
  manifest gains `settingNamespaces`.
- **Kernel fields.** The kept `tenants` and `users` fields are listed; the settings bag,
  `limits`, the email columns, `auto_invite_on_create`, `cell_id` and `users.settings` go
  (C31); R23's golden test excludes them.
- **No enum or defaults in code.** `edition` is required text with no enum, `CHECK` or default;
  slice 04 adds the `tier` validation and every default (C32, Q24).
- **Registry home.** `ConfigChanged`, `ConfigRegistry`, `ConfigDelivery` and `local_echo` live in
  kn-sdk-rust `kn_nats::config` (spec 05 Q24); `core-events` re-exports them.
- **Record events.** Every kind emits the record-change event; `kind` controls only history and
  `ConfigChanged` (Terms, C11).
- **Payload.** `ConfigChanged` is `{collection, recordId, change, version, changedFields,
  parents}`; the envelope fields are spec 05's (Q20 there).
- **Retention keys.** `history.retention.*` (spec 04 Q22); R32 has no Phase 1 test (Q7).
- **Handler binding.** A `ConfigChanged` handler binds to a collection or a declared platform
  resource (C21).
- **Test location.** Kelta Next suites live under kn-acceptance `kn/<suite>/`;
  `metadata-contract/` keeps its name, because `inventory/gen/check.py` and
  `inventory/features.yaml` name it.
- **Profiles.** The core package ships the seven profiles today's `TenantProvisioningHook` gives
  every tenant, without `MANAGE_TENANTS` or module permissions; Portal User is kn-identity's
  `profileTemplate` (Q2, Q19).
- **`@contract` boundary.** Only the validator and error-envelope rules run on record CRUD of a
  user collection are `@contract`; system-collection admin APIs are Kelta Next tests (Q22, §6).
- **Regex.** `fancy-regex` with a backtrack limit setting (Q16).
- **Spec 02 follow-ups.** Stated in §8; spec 02's text is the p1/02 build session's.

- **Q1. Slice order: 03 needs 05's outbox.** Rule 8 says every event goes through the outbox,
  and 05 depends only on 02. *Recommendation:* build 05 first (or alongside) and make 03
  depend on 02 and 05 in `specs/p1/README.md`. If 03 starts first, it codes against an
  `Outbox` port with an in-memory test implementation, and the cross-pod drafts wait for 05.
  (revised 2026-11-01) The order also fixes migration numbers: this slice's migration is head
  + 1 when it lands, whichever slice landed before it.
- **Q2. What ships in the Phase 1 core package?** *Recommendation:* the kernel only. Every
  other core-package file lands with its owning slice, together with the migration that
  creates its table (revised 2026-11-01). (follow-up 2026-11-01) `migration-runs` and
  `migration-steps` do not ship in Phase 1: their row `core.storage.schema-migrations` is
  `later` (no plan run in 30 days; DDL reconcile, `core.storage.physical-ddl`, covers field
  changes). A collection the shell needs earlier
  (slice 11) may ship with `readOnly: true` until its slice lands. A format-coverage test
  converts all 95 reference definitions (a JSON dump generated at the SHA and checked in) and
  round-trips them through the schema, without shipping them. (revised 2026-11-01) The
  `profiles` record file ships the profiles today gives every tenant as package content: the
  install creates them in every tenant with new UUIDv7 ids and `CREATED` provenance, so a
  later release can update the unedited ones. They are not seed rows of a migration (spec 02
  C14). A moving tenant's existing profiles follow Q19. (review 2026-11-01) The source is
  today's `TenantProvisioningHook` (`W/listener/TenantProvisioningHook.java:198-236`), with
  today's names and descriptions: System Administrator, Standard User, Read Only, Marketing
  User, Contract Manager, Solution Manager and Minimum Access. Their permission grants ship
  with `profile-system-permissions` (Phase 2, `core.authz.profiles`) and leave out
  `MANAGE_TENANTS` (no profile of a new tenant holds it today either) and every permission a
  module owns: mailbox (`VIEW_SUPPORT_MAILBOX`, `MANAGE_SUPPORT_MAILBOX`), campaigns
  (`MANAGE_CAMPAIGNS`), chat (`MANAGE_CHAT`), billing (`MANAGE_BILLING`) and the like. Each
  module grants its own through `permissions.defines[]` and `profileTemplates[]` (ROADMAP
  reverse-coupling table). The hook's eighth profile, Portal User, is kn-identity's
  `profileTemplate`, not core content.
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
  is small). Phase 2 `core-audit` adds the sweep as a job type with settings (review
  2026-11-01: spec 04 Q22's names) `history.retention.max-age-days` (default 365),
  `history.retention.max-versions-per-record` (default 0) and `history.retention.dry-run`
  (default on), as today (R32), but never removes a record's newest version. Today's age
  window can remove every version of an old record. Phase 1 has no retention test (R32).
- **Q8. Provenance table.** (revised 2026-11-01) The first draft reused today's
  `module_provisioned_resource` from spec 02's `0001`; kn has no such table now.
  *Recommendation:* a new tenant table `package_resource` in this slice's migration, named for
  what it holds (core and module packages alike): `package_key` (`text`; `core` reserved, or a
  module id; follow-up 2026-11-01: was `package_id`), `resource_type` = collection name,
  `resource_id` `uuid`. The converter (Phase 7) maps today's rows into it, and today's 18
  upper-case resource types (`W/service/PackageImportService.java:353-430`) to collection
  names.
- **Q9. Error for API writes to system definition rows.** *Recommendation:* `403` `FORBIDDEN`
  with detail "Collection '`<name>`' is defined by the core metadata package and cannot be
  changed through the API". It is an existing code (`errors.md`), and `READ_ONLY_COLLECTION`
  would claim the whole collection is read-only. (follow-up 2026-11-01) That detail is for a
  `collections` row. A write to a system `fields` row answers the same `403` `FORBIDDEN` with
  detail "Field '`<field>`' on collection '`<collection>`' is a system definition and cannot
  be written through the API".
- **Q10. Show provenance through the API?** *Recommendation:* not in Phase 1 (the `migrate`
  report only). Phase 2's admin editors show `meta.provenance: {source, modified}` on system
  records. Lifted by spec p2/08 C11: the config items API serves each item's `provenance`,
  `modified`, `personal` and `inTree`.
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
    (revised 2026-11-01) It also owns the tables this slice creates except `record_version`
    (`table:collection`, `table:field`, `table:field_type`, `table:profile`,
    `table:platform_user`, `table:package_resource`, `table:package_install`,
    `table:package_state`, and, review 2026-11-01, `table:package_platform_resource`) until
    slices 06 and 07 take the rows of their kernel collections.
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
  *Decided at review (2026-11-01), replacing the recommendation:* use the `fancy-regex` crate.
  It runs a plain pattern through `regex`'s linear engine and keeps look-around and
  back-references working, so no tenant rewrites a pattern. Its backtracking is capped by the
  platform setting `metadata.validation.regex-backtrack-limit` (seeded 1 000 000, spec 04
  seeded definitions; compiled in until slice 04 lands). A value whose check hits the cap fails
  with the field's `pattern` error; it never hangs a request. The Phase 7 cutover report lists
  only patterns that neither engine compiles.
- **Q17. Which slice creates the kernel tables?** (added 2026-11-01) Spec 02 Q7 has `0001`
  create a minimal `tenant` and says "slice 06 adds the rest". But this slice declares all six
  kernel collections, and package check 8 needs every kernel field's column at `migrate`.
  *Recommendation:* this slice's migration creates `collection`, `field`, `field_type`,
  `profile` and `platform_user`, and adds to `tenant` the columns of the `tenants` kernel
  fields. Slices 06 and 07 add endpoints, hooks and any column outside the kernel definitions.
  Spec 02 Q7's wording changes to match. The other choice, a kernel whose collections switch
  on as later slices add their tables, is conditional wiring (agent guide rule 6).
- **Q18. Core `field-types` entries: per tenant or one platform table?** (added 2026-11-01)
  *Recommendation:* per tenant. `field_type` is a tenant table; the core entries are core
  package records, installed into every tenant with provenance. Phase 2 tenant entries go in
  the same table with no provenance row. The generic engine then serves `/api/field-types`
  like any tenant collection, and the catalog merge (core + modules + tenant, ROADMAP
  `core-catalogs`) is one query. A platform table for core entries plus a tenant table for
  tenant entries would give one collection two read paths.
- **Q19. Package content a moving tenant already has.** (added 2026-11-01) Today the seven
  profiles are seed rows with no provenance, so after the converter imports them the install
  would find them present with no provenance and adopt them: never updated again.
  *Recommendation:* the converter compares each imported row that matches a core-package
  record by natural key with the package content (review 2026-11-01: for profiles, the seven of
  Q2, by `name`, against today's `TenantProvisioningHook` names and descriptions; a tenant's
  Portal User profile is left to kn-identity's `profileTemplate`). Equal: it writes a `CREATED` provenance row
  with kn's hash, so later releases update it while the tenant leaves it alone. Different (the
  tenant edited it): no provenance row, so the install adopts it and never writes it. Today's
  `module_provisioned_resource` rows map as Q8 says.
- **Q20. How `migrate` and `serve` know a package is installed.** (added 2026-11-01)
  *Recommendation:* two small tables (C30). `package_install` (tenant table): one row per
  tenant and package with version and package hash; the step skips a tenant whose hash is
  current, so an up-to-date run reads one row per tenant and writes nothing, and Phase 6 module
  installs use the same table. `package_state` (platform table): one row per package with the
  hash the last fully successful step installed; `serve` readiness reads only this row, like
  spec 02's schema check. A per-tenant readiness check would keep every new pod not ready
  because of one tenant. Known gap: an old pod that creates a tenant during a rollout would
  install old content. *Recommendation for slice 06:* provisioning answers `503` (retryable)
  when the pod's embedded package hash differs from `package_state`, so only up-to-date pods
  create tenants.
- **Q21. One transaction per tenant.** (added 2026-11-01) Spec 02's migrate contract (step 5)
  runs each post-migrate step in its own `PlatformTx`; spec 02 R7 says cross-tenant work loops
  tenants, one transaction each. *Recommendation:* this step opens one `PlatformTx` per tenant
  (short locks, one tenant's failure rolls back only that tenant), skips `DECOMMISSIONED`
  tenants, and writes `package_state` only when every tenant succeeded. Spec 02 step 5 then
  reads "each step runs in one or more `PlatformTx`".
- **Q22. Where the tests run.** (added 2026-11-01) The first draft marked kept behavior
  "should pass on today's stack". Under the new rule only `@contract` tests must pass on
  today's Kelta (agent guide, Spec workflow). *Recommendation:* the API-surface rules (paths,
  JSON:API shapes, error codes: R1–R10, R12–R20 and R24 through the API) are `@contract`; SQL probes
  (`package-rows.sh`), cross-pod checks (`config-broadcast.sh`), history and every §3 change
  are Kelta Next suites (§6). *Decided at review (2026-11-01), narrowing the recommendation*
  (ROADMAP Guiding rule 1): `@contract` covers only the validator and error-envelope rules run
  against record CRUD on a user collection (R8–R10, R12–R17). System-collection admin APIs
  (`/api/collections`, `/api/fields`, `/api/tenants`, `/schema`, definition rows, the R24
  alias) are Kelta Next tests, under kn-acceptance `kn/<suite>/`. The drafts in `acceptance-drafts/p1-03/` were written for the
  first draft (system tenant, shared rows, today's tables) and are rewritten against this
  revision once it is reviewed: `package-rows.sh` reads kn's tables, its R33 case goes, and the
  shared-row cases become "each tenant has its own" cases. (follow-up 2026-11-01) Done: the
  drafts were rewritten in kn-dev#27, and the open points of that rewrite were settled in
  kn-dev#30.
- **Q23. Simpler than the reference** (added 2026-11-01, Craig's principle: same jobs,
  simpler design). *Recommendation:*
  - History version numbers use the record's own row lock, which the write already holds, plus
    a unique constraint, instead of today's extra per-record advisory lock (history contract).
  - `serve` reads no definition rows at startup; a stage that needs one reads it in the
    request's `TenantTx` (C2). Startup only checks one `package_state` row.
  - The audit reference columns carry no foreign key (Field-type catalog contract): no
    self-reference on `platform_user`, none on the self-scoped `tenant`.
  - `tenancy` has two values, not four (`tenant`, `self`): children carry `tenant_id`.
- **Q24. Values fixed in code that a tenant or operator may want different** (added
  2026-11-01, agent guide rule 1). *Recommendation:*
  - `tenants.edition` (today enum `FREE`/`PROFESSIONAL`/`ENTERPRISE`/`UNLIMITED`, default
    `PROFESSIONAL`). (review 2026-11-01) No enum, no `CHECK` list and no default in code. In
    slice 03 it is required text (≤ 20). Slice 04 adds the validator hook that checks it
    against the `tier` registry (today's four are seeded `tier` rows, spec 04 Q28) and the
    defaults-stage entry that fills a missing one from the platform setting
    `tenancy.default-tier` (seeded `PROFESSIONAL`).
  - `users.locale` (`en_US`) and `users.timezone` (`UTC`) defaults: (review 2026-11-01) spec
    04's settings `users.locale.default` and `users.timezone.default`, with today's values
    seeded; slice 04 wires them into the defaults stage (R14) for `users`. Slice 03's kernel has
    no default for them.
  - Validator messages (R9): one table keyed by code in `core-metadata`, the seed of the
    Phase 2 `error-messages` catalog (translatable); Phase 1 serves today's text unchanged.
  - Already data here: field types (catalog), profiles (package records), retention (settings,
    Q7), each collection's `kind` and `readOnly`.
  - Stays in code (mechanism: code branches on the value): lifecycle states (`tenants.status`,
    `users.status`, `users.userType`), `change_type`, `change_source`, the storage-type set (C7).

## 6. Test map

Black-box drafts are in `acceptance-drafts/p1-03/`. None has run yet. (follow-up 2026-11-01)
They were rewritten against the reviewed spec in kn-dev#27 (Q22), and the open points of that
rewrite were settled in kn-dev#30. (revised 2026-11-01) Only a test of the external contract
(ROADMAP Guiding rule 1: `/api/…` paths, JSON:API shapes, error codes) is
`@contract`: it must pass on today's Kelta first, then on Kelta Next. Every other black-box test
is a Kelta Next suite and runs on Kelta Next only. (review 2026-11-01) `@contract` covers only
the validator and error-envelope rules run against record CRUD on a user collection (R8–R10,
R12–R17, Q22); each test creates its user collection through its stack's own admin API, and
that fixture is not contract. Every system-collection test is a Kelta Next test. Kelta Next
suites live in kn-acceptance under `kn/<suite>/` (`acceptance/api/`, `acceptance/platform/`), because every
untagged test in the reference folders (`api/`, `platform/`, …) is a reference test of today's
Kelta (ROADMAP → Acceptance); `metadata-contract/` keeps its top-level name, because
`inventory/gen/check.py` and `inventory/features.yaml` name it. HTTP drafts first run on kn at the Phase 1
gate, because they need slices 06, 07, 08, 09a and 10 (follow-up 2026-11-01: and 04, whose
`setting-values` is the Phase 1 core-package collection the system-collection cases list, Q2).
Router goldens are replayed by slice 08's golden suite; they are listed here for the rules they
pin.

(follow-up 2026-11-01) The R9 `enum` case puts `constraints.enumValues` on a `STRING` field,
because Phase 1 has no `PICKLIST` (Q5). (build 2026-11-01) Today's Kelta accepts it and answers
`400 enum` "Value must be one of: draft, done": the case stays `@contract`.

(build 2026-11-01) The `@contract` cases were merged into kn-acceptance's
`api/tests/errors/validation.spec.ts` (the `api/` suite, kn-acceptance #3, not yet on `main`),
using that suite's fixtures and test-title style, so the R8–R17 names below are that file's.
Existing reference tests there took the tag where they assert the same behavior (`pattern`,
`minValue`, `maxValue`, `maxLength`, `unique`, `reference`, several problems in one create);
the PICKLIST and MULTI_PICKLIST reference tests got their own collection so a `--grep
@contract` run on Kelta Next Phase 1 does not fail at setup. 54 `@contract` tests passed twice
on fresh reference stacks. The branch `feature/p1-03-contract-validation` holds the merge and
lands after #3 (rebase onto `main` then).

(follow-up 2026-11-01) `config-broadcast.sh` (R25–R27, C16) addresses each replica's own
public listener with the same `Authorization: Bearer` token a client sends through the edge.
There is no replica-private header and no unauthenticated back door. In the all-in-one `kn`
binary each replica serves the edge routes itself; in the split topology the script addresses
each `kn-core` replica. It takes a list of replica base URLs and one token.

Internal tests use `sqlx::test` databases from spec 02's harness. "golden dump" means a JSON
dump of every reference definition, generated once at the SHA by a throwaway Java program and
checked into kn-core `tests/fixtures/reference-definitions.json`.

| Rule | Test | Where |
|---|---|---|
| R1 | `system-collections.spec.ts › every listed system collection answers a list read` | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R1 | `core_model::tests::every_collection_is_served_at_api_name` | kn-core unit |
| R2 | `system-collections.spec.ts › a created system record carries the four audit fields` | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R2 | `package-rows.sh › audit field rows come first` | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| R3 | `system-collections.spec.ts › create stamps audit fields`, `› update keeps createdBy and createdAt` | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R3 | `GOLDEN/create_system_collection.json`, `patch_system_collection.json` | slice 08 golden replay |
| R3 | (spec 08 review 2026-11-01) `core_metadata::pipeline::tests::body_audit_values_are_ignored` (create and update: body `id` and audit values ignored, stamped from the `Actor`) | kn-core integration |
| R4 | `system-collections.spec.ts › read-only collections refuse every write` | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R4 | `GOLDEN/create_read_only.json`, `put_read_only.json`, `delete_read_only.json`, `child_create_read_only.json`, `child_put_read_only.json`, `child_delete_read_only.json`, `list_read_only_system.json` | slice 08 golden replay |
| R5 | `system-collections.spec.ts › server-only fields are never served` (skips collections the stack does not serve) | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R5 | `core_metadata::pipeline::tests::server_only_dropped_on_write_and_absent_on_read` | kn-core unit |
| R6 | `validation.spec.ts › system-maintained field refuses an API value` (follow-up 2026-11-01: creates its own tenant field with `systemMaintained: true`; runs when 07 lands) | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R6 | `core_metadata::pipeline::tests::system_maintained_rules` | kn-core unit |
| R7 | `validation.spec.ts › fields.collectionId is immutable` | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R7 | `core_metadata::pipeline::tests::collection_immutable_rules` | kn-core unit |
| R8 | `errors/validation.spec.ts › several problems in one create produce one entry per field, sharing one requestId`, `› a null value stops at nullable and a wrong type stops at type: no rule entry follows either`, `› a PATCH checks only the attributes in its body: a required field it leaves out is not reported` (build 2026-11-01: merged into the `api/` suite's file) | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R8 | `core_metadata::validate::tests::rule_order_and_short_circuits` (table-driven) | kn-core unit |
| R9 | `core_metadata::validate::tests::messages_match_reference` (`insta` snapshot of every error) | kn-core unit |
| R9 | `errors/validation.spec.ts › enum: a STRING value outside the field's enumValues answers 400 enum`, `› maxLength: a string longer than the field's maximum answers 400 maxLength`, `› pattern: …`, `› minValue: …`, `› maxValue: …` (plus the messages asserted in the R8–R16 cases) | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R10 | `errors/validation.spec.ts › several problems in one create produce one entry per field, sharing one requestId` | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R10 | `GOLDEN/create_validation_error.json`, `patch_validation_error.json`, `child_create_validation_error.json` | slice 08 golden replay |
| R11 | `core_metadata::validate::tests::hook_error_without_field_or_code` | kn-core unit |
| R12 | `errors/validation.spec.ts › type: a string for a BOOLEAN field answers 400 type`, `› type: a wrong value for INTEGER, DOUBLE and DATE fields answers one 400 type entry per field` | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R12 | `core_catalogs::field_types::tests::accepted_values_per_basic_type` (`proptest`) | kn-core unit |
| R13 | `errors/validation.spec.ts › numeric and boolean strings are coerced before validation and stored as numbers and booleans` | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R13 | `core_catalogs::field_types::tests::coercions_match_reference` | kn-core unit |
| R14 | `errors/validation.spec.ts › a create fills a field it leaves out with the field's defaultValue` | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R15 | `errors/validation.spec.ts › unique: a value another record of a uniqueConstraint field holds answers 400 unique`, `› unique: an update that sends the record's own unique value back answers 200` | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R16 | `errors/validation.spec.ts › reference: a LOOKUP to a record that does not exist answers 400 reference with meta.field, meta.targetCollection and meta.value` | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R17 | `errors/validation.spec.ts › an attribute the collection does not define is ignored: 201, and the record does not carry it` | `kn-acceptance` `api/` `@contract`, on a user collection (build 2026-11-01: passes on today's Kelta, two fresh-stack `make contract-oracle` runs, 54/54; lands with the `api/` suite, kn-acceptance #3, from branch `feature/p1-03-contract-validation`; Kelta Next at the Phase 1 gate) |
| R18 | `system-collections.spec.ts › another tenant's system record is 404` (needs a second tenant) | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R18 | `GOLDEN/get_system_other_tenant.json` | slice 08 golden replay |
| R18 | (build 2026-11-01) `core_metadata::store::tests::every_statement_carries_the_tenant` (every store statement and history read, with RLS and under `kn_db::testing::predicate_only_tx`) | kn-core integration |
| R19 | `system-collections.spec.ts › each tenant reads its own system definitions` (needs a second tenant; follow-up 2026-11-01: renamed from "system definitions are visible from a second tenant") | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R19 | `GOLDEN/get_shared_system_row.json`, `get_shared_system_field.json`, `list_shared_system_rows.json`, `list_shared_system_rows_include_fields.json`, `get_platform_non_system_row_not_found.json`, `get_platform_non_system_field_not_found.json`, `child_get_shared_system_field.json`, `child_get_platform_non_system_field_not_found.json` | slice 08 golden replay (revised 2026-11-01: on kn the shared-row goldens read the tenant's own definition row id, C26) |
| R20 | `system-collections.spec.ts › tenants lists only the caller's tenant` (needs a second tenant) | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R21 | `package-rows.sh › each tenant has one active definition row per served system collection` (revised 2026-11-01), `› field rows follow the projection`, `› indexed means unique or reference`, `› constraints keys are the known six` | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| R22 | `package-rows.sh › a second migrate keeps every id` | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| R22 | `core_metadata::loader::tests::apply_never_deletes` | kn-core integration |
| R23 | `core_model::kernel::tests::kernel_matches_reference` (kernel `CollectionSpec`s vs the golden dump, without table and column names; revised 2026-11-01; review 2026-11-01: without the fields C31 drops, and without `edition`'s enum and default and the `locale` and `timezone` defaults, C32) | kn-core unit |
| R24 | `validation.spec.ts › the number alias is stored as DOUBLE` | `acceptance/api/`, Kelta Next suite (not yet run: waits for slices 06–08, 10; review 2026-11-01: was `api/` `@contract`) |
| R24 | `core_catalogs::field_types::tests::aliases_resolve_like_reference` | kn-core unit |
| R25 | `config-broadcast.sh › a field added on pod A is used on pod B` | `acceptance/platform/`, Kelta Next suite (not yet run; needs two replicas) |
| R26 | `config-broadcast.sh › a system record changed on pod A is fresh on pod B` | `acceptance/platform/`, Kelta Next suite (not yet run; needs two replicas) |
| R26 | `GOLDEN/create_system_collection.json`, `patch_system_collection.json`, `delete_system_collection.json` (`cache.evict` after the write) | slice 08 golden replay |
| R27 | `config-broadcast.sh › read-after-write on the writing pod` | `acceptance/platform/`, Kelta Next suite (not yet run) |
| R28 | `core_metadata::provenance::tests::hash_matches_reference_vectors` (vectors computed with the reference algorithm) and `core_metadata::provenance::tests::db::create_then_adopt` | kn-core unit + integration |
| R29 | `core_metadata::provenance::tests::removal_decisions` | kn-core unit |
| R30 | `core_metadata::natural_key::tests::formats_match_reference` | kn-core unit |
| R31 | `history.spec.ts › a no-op update writes no version` (today system collections have no history) | `acceptance/metadata-contract/`, Kelta Next suite (not yet run) |
| R31 | `core_metadata::history::tests::snapshot_without_server_only`, `::versions_serialized_per_record` (concurrent updates of one record under its row lock, no advisory lock; revised 2026-11-01) | kn-core integration |
| R32 | None in Phase 1 (review 2026-11-01): retention is Phase 2; the `core-audit` sweep's spec tests the `history.retention.*` settings (spec 04 Q22). | — |
| R33 | Withdrawn (revised 2026-11-01): no test. The `package-rows.sh` case "definition rows belong to the system tenant" is removed (Q22); C26 covers per-tenant ownership. | — |
| C1 | `core_model::registry::tests::built_from_embedded_package_without_db` | kn-core unit |
| C1 | `package-rows.sh › kernel and package rows exist after migrate` | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| C2 | `kn_core::startup::tests::not_ready_until_package_state_matches` (missing row, other hash; revised 2026-11-01) | kn-core integration |
| C3 | `system-collections.spec.ts › collections outside the installed packages are 404` | `acceptance/api/`, Kelta Next suite (not yet run) |
| C4 | `core_metadata::loader::tests::updates_changed_attribute`, `::deactivates_removed_field`, `::writes_version_and_event_per_changed_row` | kn-core integration |
| C4 | `package-rows.sh › a second migrate writes nothing` (counts versions; follow-up 2026-11-01: reads the `seq` identity sequences of `outbox` and `platform_outbox`, not row counts, because relayed rows are deleted, spec 05) | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| C5 | `package-rows.sh › system field types are catalog keys` | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| C5 | `system-collections.spec.ts › system field rows carry catalog keys and descriptions` | `acceptance/api/`, Kelta Next suite (not yet run) |
| C6 | `field-types.spec.ts › field-types lists the basic types and refuses writes` (follow-up 2026-11-01: was in a second `system-collections.spec.ts`) | `acceptance/metadata-contract/`, Kelta Next suite (not yet run) |
| C6 | `core_metadata::loader::tests::each_tenant_gets_its_own_core_entries` (installed per tenant; tenant A reads none of B's; revised 2026-11-01) | kn-core integration |
| C7 | `core_catalogs::storage::tests::storage_set_is_closed` (exhaustive `match` + `insta` snapshot of the set) | kn-core unit |
| C8 | `validation.spec.ts › a field-level immutable field accepts its stored value` (follow-up 2026-11-01: creates its own tenant field with `immutable: true`; runs when 07 lands) | `acceptance/api/`, Kelta Next suite (not yet run) |
| C8 | `core_metadata::pipeline::tests::field_immutable_same_value_accepted` | kn-core unit |
| C9 | `core_model::package::tests::invalid_pattern_refused` | kn-core unit |
| C10 | `core_model::package::tests::files_match_schema`, `::semantic_checks_report_every_problem`, `::format_covers_reference_definitions` (golden dump round trip) | kn-core unit |
| C10 | `core_metadata::loader::tests::migrate_fails_on_missing_column` | kn-core integration |
| C10 | (build 2026-11-01) `kn_core::wiring::tests::core_registry_builds`, `core_metadata::checks::tests::core_package_passes_check_7`, `::defaults_and_records_are_validated`; `kn-core` `tests/metadata_docs.rs` (generated `docs/system-collections.md` and `docs/field-types.md` are current) | kn-core unit |
| C11 | `core_metadata::pipeline::tests::data_and_log_kinds_write_no_version_or_config_event`, `::every_kind_emits_the_record_event` (review 2026-11-01) | kn-core unit |
| C12 | `core_metadata::history::tests::version_in_same_transaction`, `::version_failure_fails_write` | kn-core integration |
| C13 | `history.spec.ts › a version names the caller and source API` | `acceptance/metadata-contract/`, Kelta Next suite (not yet run) |
| C14 | `history.spec.ts › history lists versions newest first`, `› diff shows the changed field`, `› revert restores and writes a new version`, `› revert to the current state writes nothing`, `› history outlives the record` | `acceptance/metadata-contract/`, Kelta Next suite (not yet run) |
| C15 | `record-history.spec.ts › /api/record-versions is not served` | `acceptance/authz/` (spec p2/30) |
| C15 | `core_metadata::history::tests::history_read_needs_record_read` | kn-core integration |
| C16 | `core_metadata::pipeline::tests::one_config_changed_per_committed_write`, `::rollback_enqueues_nothing`; `kn-protocol` schema check of the payload | kn-core integration |
| C16 | `config-broadcast.sh › a field deleted on pod A is gone on pod B` | `acceptance/platform/`, Kelta Next suite (not yet run) |
| C17 | trybuild: `ConfigDelivery` cannot be built outside `kn_nats::config`; `apply` without a delivery does not compile; `local_echo` refuses a receipt from an uncommitted transaction | kn-sdk-rust compile-fail (`kn_nats::config`, spec 05 Q24; review 2026-11-01: was kn-core) |
| C18 | `kn_nats::config::tests::deliveries_during_initial_load_are_applied`, `::gap_triggers_full_reload` (review 2026-11-01: the registry lives in `kn_nats::config`) | kn-sdk-rust integration |
| C19 | `kn_nats::config::tests::duplicate_event_applied_once` (review 2026-11-01) | kn-sdk-rust unit |
| C20 | `core_metadata::provenance::tests::db::upgrade_updates_unedited_created`, `::keeps_edited_and_adopted`, `::never_recreates_deleted`, `::never_deletes` | kn-core integration |
| C20 | `package-rows.sh › core records have provenance rows` | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| C21 | `kn_core::wiring::tests::startup_refuses_unknown_binding`, `::binding_accepts_declared_platform_resource` (review 2026-11-01) + `insta` snapshot of every hook and handler binding | kn-core unit |
| C22 | `system-collections.spec.ts › a foreign tenantId is refused` | `acceptance/api/`, Kelta Next suite (not yet run) |
| C22 | `GOLDEN/create_system_foreign_tenant.json`, `patch_system_foreign_tenant.json` (`400`), `create_system_matching_tenant.json` (`201`) | slice 08 golden replay |
| C23 | `system-collections.spec.ts › systemCollection cannot be set through the API`, `› system definition rows refuse API writes` | `acceptance/api/`, Kelta Next suite (not yet run) |
| C24 | `system-collections.spec.ts › a user collection cannot take a system collection name` | `acceptance/api/`, Kelta Next suite (not yet run) |
| C25 | `core_metadata::pipeline::tests::new_ids_are_uuid_v7` | kn-core unit |
| C26 | `core_metadata::loader::tests::install_gives_each_tenant_its_own_definition_rows` (two tenants; no row outside a tenant; no `system_rows_read` policy) | kn-core integration |
| C26 | `system-collections.spec.ts › each tenant has its own system definition rows` (same name, different ids, each tenant's `404` for the other's id) | `acceptance/api/`, Kelta Next suite (not yet run) |
| C27 | `core_metadata::pipeline::tests::platform_write_stamps_null_actor` (`createdBy`, `updatedBy`, `changed_by`, `userId`) | kn-core integration |
| C27 | (spec 06 review 2026-11-01) `core_metadata::actor::tests::only_a_user_of_the_tenant_is_stamped` (stamp only for `Actor::User` of the transaction's tenant; `change_source` per actor) | kn-core unit |
| C28 | `core_catalogs::storage::tests::column_types_follow_conventions` (`insta` snapshot of storage type → column); spec 02's `catalog_follows_conventions` on this slice's tables (`uuid` ids and references, composite foreign keys) | kn-core unit; kn-core integration |
| C29 | `kn_core::schema::tests::core_tables_are_exactly` (spec 02 C9 snapshot, updated with this slice's tables) | kn-core integration (insta) |
| C30 | `core_metadata::loader::tests::skips_current_tenants`, `::one_tenant_failure_rolls_back_only_that_tenant`, `::package_state_written_only_when_all_succeed`, `::skips_decommissioned_tenants`, `::second_run_reads_only_package_install` (follow-up 2026-11-01) | kn-core integration |
| C30 | `package-rows.sh › the migrate report names each tenant`, `› a second migrate reports nothing` (follow-up 2026-11-01: an empty item list and a summary of zeros, every tenant `skipped`; was "a second migrate reads only package_install", now the kn-core test above) | `acceptance/platform/`, Kelta Next suite (build 2026-11-01: passes on the dev stack, all-in-one `kn`) |
| C31 | `core_model::kernel::tests::kept_tenant_and_user_fields` (exact field lists; review 2026-11-01) | kn-core unit |
| C31 | `system-collections.spec.ts › tenants and users carry no settings, limits or IP allowlist attribute` (review 2026-11-01) | `acceptance/api/`, Kelta Next suite (not yet run) |
| C32 | `core_model::kernel::tests::no_enum_or_default_for_edition_locale_timezone` (review 2026-11-01; slice 04 tests the `tier` validation and the setting defaults) | kn-core unit |
| C33 | `core_metadata::loader::tests::platform_content_applied_once_per_deployment`, `::platform_content_updates_changed_and_marks_orphans`, `::platform_row_without_own_provenance_fails`, `::platform_change_emits_one_platform_event` (review 2026-11-01) | kn-core integration |
Totals (review 2026-11-01): 33 rules (R33 withdrawn), 33 changes, 97 test-map rows (45 name a
kn-acceptance draft: 9 `@contract`, 36 Kelta Next suite; 7 a golden replay; 43 an internal
test, 40 in kn-core and 3 in kn-sdk-rust; 2 have no Phase 1 test, the withdrawn R33 and R32).
(build 2026-11-01) 101 rows: four kn-core rows added (R3, R18, C10, C27), so 47 internal, 44 in
kn-core.

## 7. Contracts touched

- `kn-protocol`:
  - `schemas/metadata/package.v1.schema.json` (manifest with `settingNamespaces`, collection
    document, field, record file, platform file; review 2026-11-01), generated by `schemars`
    from `core-model` and checked in.
  - `schemas/metadata/field-type.v1.schema.json` (a `field-types` record).
  - `schemas/events/config-changed.v1.schema.json`: (review 2026-11-01) the payload
    `{collection, recordId, change, version, changedFields, parents}` only; `eventId`,
    `tenantId` (`null` on a platform event), `userId` (`null` for a platform write, C27),
    `correlationId` and `timestamp` are spec 05's envelope. Plus the event-type entry
    `kn.config.changed` for the `event-types` catalog.
  - OpenAPI: `/api/field-types` (generic collection paths), and for every system collection
    `GET /api/{collection}/{id}/_history`, `GET /api/{collection}/{id}/_history/{version}`,
    `GET /api/{collection}/{id}/_diff`, `POST /api/{collection}/{id}/_revert`, with the
    `metadata-diffs` and `metadata-reverts` resource types. No new error code (Q9).
    (build 2026-11-01) This slice mounts no route, so kn-protocol#3 adds the resource schemas
    `schemas/metadata/record-version.v1.schema.json`, `metadata-diff.v1.schema.json` and
    `metadata-revert.v1.schema.json`; the OpenAPI paths land with slice 08, which mounts them.
    The package and field-type schemas are copied byte for byte from kn-core's generated files
    (`core_model::package::tests::files_match_schema` fails when kn-core's copy is stale).
- NATS: `kn.config.<collection>.changed.<tenantId>` (tenant events) and (review 2026-11-01)
  `kn.config.<resource>.changed` (platform events, spec 05 C27). Slice 05 provisions the
  stream and the native de-duplication window.
- Database (kn-core `docs/schema.md`; revised 2026-11-01): migration
  `NNNN_kernel_metadata.sql` (head + 1) creates the tenant tables `collection`, `field`,
  `field_type` (unique `(tenant_id, key)`), `profile`, `platform_user`, `record_version`,
  `package_resource` and `package_install`, each with the `tenant_isolation` policy of spec 02;
  the platform tables `package_state` and (review 2026-11-01) `package_platform_resource`
  with RLS on and no policy; and the kept `tenants` kernel columns on `tenant` (Q17, C31). The
  default privileges of spec 02 `0001` cover the grants. The migrate step list gains
  `load-core-metadata-package`, which applies the package's platform content once and installs
  the core package into every tenant (Loader contract). Each table's mapping from today's schema is in Tables.
- Rust API (kn-core, rustdoc): `core_model::{CollectionSpec, FieldSpec, Tenancy, Kind,
  SystemCollectionRegistry, kernel, Package}`, `core_catalogs::field_types::{StorageType,
  FieldTypeEntry, FieldTypeCatalog}`, `core_metadata::{validate, FieldError, WriteStage,
  history, provenance, apply_package}` (`apply_package(&mut PlatformTx, TenantId, &Package)`,
  shared by `migrate`, slice 06 provisioning and the converter; revised 2026-11-01),
  `core_metadata::apply_platform_content(&mut PlatformTx, &Package)` (review 2026-11-01).
  (build 2026-11-01) As built: `core_metadata::{Pipeline, Request, Written, Actor, Record, Tx,
  FieldError, WriteError, Hooks, HooksBuilder, HookContext}` (no `WriteStage`: the stages are
  `Pipeline::create`, `update`, `delete` and `revert`); the package install is
  `core_metadata::loader::Loader::install(&mut PlatformTx, TenantId, &mut Vec<Item>)` on a
  `Loader` built from the registry and an `Emitter` (the registry holds the `Package`);
  platform content is `Loader::apply_platform_content(&Db, …)`, one `PlatformTx` per resource
  it opens itself; the whole step is `core_metadata::loader::step` (`Loader::run`); and
  `core_events`, which re-exports `kn_nats::config::{ConfigChanged, ConfigRegistry,
  ConfigDelivery, local_echo}` and `kn_outbox::OutboxReceipt` (kn-sdk-rust, spec 05 Q24;
  review 2026-11-01).

## 8. Docs to update

- kn-core `CLAUDE.md`: how to add a system collection (package file + migration for its table
  + explicit bindings in `main()`), how to pick its `kind`, the registry rule ("mutate only
  through `ConfigRegistry::apply`"), and the pitfall entries for unknown binding names and
  same-pod refresh.
- kn-core `docs/metadata-package.md`: the package format, checks, loader and apply rule.
- kn-core `docs/system-collections.md` and `docs/field-types.md`: generated from the package
  and the catalog by a test that fails when they are stale.
- kn-core `docs/schema.md`: this slice's tables, their mapping from today's tables, and the
  step list (revised 2026-11-01).
- `ROADMAP.md`: storage set (Q3), subject example (Q11), history phase wording (Q13). Craig
  edits these after review.
- (added 2026-11-01; review 2026-11-01) Spec 02 follow-ups. The p1/02 build session owns spec
  02's text; this slice needs:
  - Q7's wording: slice 03's migration adds the kept `tenants` kernel columns to `tenant` (Q17,
    C31), not slice 06.
  - Migrate contract step 5: "each step runs in one or more `PlatformTx`", so this step can
    open one per tenant and one per platform resource (Q21, C33).
  - The post-migrate step list: `load-core-metadata-package` after spec 05's
    `provision-streams`.
  - (follow-up 2026-11-01) `migrate` logs to stderr only; stdout carries only step reports,
    such as this step's (Loader contract → Report format).
- (follow-up 2026-11-01) P1.02's fixture tenants. The slice 03 implementer updates P1.02's
  `plant_tenant` fixture (`acceptance-drafts/p1-02/lib.sh`, or its kn-acceptance copy in
  `acceptance/platform/` once it has landed): fill `name` and `edition`, and use an upper-case
  `status`. It lands in the same PR as the migration that adds those columns. Until then the
  P1.02 drafts keep the slice 02 schema.
- `specs/p1/README.md`: slice 03 dependency on 05 (Q1) and status (done at review).
- (review 2026-11-01) Spec 04: platform content replaces its `records/setting-definitions.json`
  and `records/tiers.json` (done in the same review).
- `inventory/features.yaml`: the rows in Q13; status green when the `@contract` drafts pass on
  both stacks and the Kelta Next suites pass on Kelta Next (revised 2026-11-01).
- `acceptance-drafts/p1-03/`: (follow-up 2026-11-01) done. Rewritten against the reviewed spec
  in kn-dev#27 (Q22); the open points of that rewrite were settled in kn-dev#30.
- This status line.

## 9. As built (build 2026-11-01)

Built in kn-protocol (#3: the package, field-type, record-version, metadata-diff and
metadata-revert schemas), kn-sdk-rust v0.5.0 (`migrate` logs to stderr), kn-core v0.5.0 (crates
`core-catalogs`, `core-model`, `core-metadata`; migration `0003_kernel_metadata.sql`; `wiring`;
the `package check` startup task; the `load-core-metadata-package` step) and kn-dev (`kn` pinned
to both). Where the build differs from the text above:

1. **Rust names** (§7). `core_metadata::Pipeline` (`create`, `update`, `delete`, `revert`, each
   with a `Request { actor, correlation_id }`) replaces `WriteStage`; `Loader::install` replaces
   `apply_package`; `Loader::apply_platform_content(&Db, …)` opens one `PlatformTx` per resource
   itself; `loader::step(registry, print)` is the migrate step (`Loader::run`). The registry
   holds the parsed `Package`. Hook kinds: defaults (stage 6), validator (8), effect (10b),
   delete guard and delete effect; `kn_core::wiring::bind` is the one place they are bound.
2. **`Actor` and the audit drop** are built as the spec 06 and spec 08 reviews say (Write-pipeline
   contract). Body `id` is ignored on create too: ids are always the server's UUIDv7 (C25).
3. **The loader emits no record event.** A package install writes the metadata version and the
   tenant `ConfigChanged` per changed config row (Loader contract step 4), not the
   record-change event the pipeline emits for API writes: a package install is not a record
   write any client watches, and the `ConfigChanged` already carries the change.
4. **Report details.** Every line carries `step`; a `FAILED` line carries `error`; a tenant that
   failed as a whole is one `FAILED` line with `tenant` and `error` only; a definition row's line
   has no `naturalKey`. A platform row is reported `ORPHANED` once, on the transition; a tenant
   record whose key left the package is reported `ORPHANED` on each install of that tenant
   (an install runs only when the package hash changes). `package_state` is written even when
   there is no tenant yet, so a fresh install's `serve` becomes ready.
5. **Package format.** A collection may set `naturalKeySeparator` (default `:`; the kernel
   `fields` uses `.`, so a field's key is `<collection>.<name>`, R30). Check 3's reserved field
   names apply to package files only: the kernel `users` declares `tenantId`. A record file's
   natural key must be plain fields in Phase 1 (no reference part), so package records never
   carry a tenant-specific id. Check 1 is the typed parse (`deny_unknown_fields`) plus a test
   that the checked-in schemas are the generated ones; kn-protocol validates its examples with
   ajv. Check 7 runs in `core_metadata::checks`, since it needs the validator; the registry build
   runs checks 1–6 and 9.
6. **Field types resolve from the embedded catalog.** The registry resolves a field's `type`
   against the package's `field-types` records at build time, not against a tenant's
   `field_type` rows, so `serve` reads no tenant row to build it (C26 still installs the rows
   into every tenant for the API).
7. **String lengths** are counted in UTF-16 code units, as today's `String.length()`, so
   `maxLength` and `minLength` answer the same as today for any text.
8. **Schema.** `package_resource.content_hash` is nullable, as today's
   `module_provisioned_resource.content_hash`: a converted row may have none, and removal (R29)
   keeps a row whose hash cannot be checked. The four package tables also have `created_at` and
   `updated_at` (spec 02 convention 6); `tenant` gains `created_by` and `updated_by` with
   `name`, `edition`, `status` and `parent_tenant_id`; `status` has its `CHECK`.
9. **`migrate` output.** kn-sdk-rust v0.5.0 sends every `migrate` log line to stderr, so stdout
   carries only step reports (Report format). kn-dev's `kn` process test asserts it.
10. **Readiness.** The startup task is named `package check`; while `package_state` is missing or
    differs it logs ``metadata behind: run `<migrate command>` (the core package is not
    installed)`` or ``(… differs)``.
11. **Settings are compiled defaults** until slice 04: the regex backtrack limit
    (`metadata.validation.regex-backtrack-limit`, `DEFAULT_REGEX_BACKTRACK_LIMIT`) and the
    emitter's payload limit. `wiring::platform_resources()` declares none yet; slice 04 adds
    `setting-definitions`, `setting-platform-values` and `tiers`, its `platform/*.json` files,
    its `settingNamespaces`, and the defaults hooks for `edition`, `locale` and `timezone`
    through `wiring::bind`.
12. **Tests.** §6 names the built tests; the loader and startup tests moved to
    `core_metadata::loader::tests` and `kn_core::startup::tests`, the provenance database tests
    to `core_metadata::provenance::tests::db`. Added: `body_audit_values_are_ignored`,
    `every_statement_carries_the_tenant` (RLS off via `predicate_only_tx`), the actor stamp
    test, and `tests/metadata_docs.rs`. Black-box: `package-rows.sh` passes on the dev stack
    (12 cases, twice); the `@contract` validation cases pass on today's Kelta (two fresh-stack
    runs, 54/54 `@contract`) and land with kn-acceptance's `api/` suite (#3); every other HTTP
    draft waits for slices 04, 06–08, 09a and 10.
13. **Not built here.** No route: the history, diff and revert endpoints and every
    `/api/<collection>` path are slice 08's (their OpenAPI too). `config-broadcast.sh` waits for
    slices 07 and 08 and two replicas. kn-acceptance's P1.02 probes other than `lib.sh` are still
    drafts in kn-dev.
14. (fix 2026-11-01) **One report, one summary per reporting step** (Report format; spec 07
    Q9). `kn migrate` prints one report: every line names its `step`, and each reporting step
    ends with its own summary (five in the all-in-one binary). `acceptance/platform/package-rows.sh` expected one summary in all; it now reads the lines of
    `load-core-metadata-package` and still refuses any stdout line that is not an item or a
    summary with a `step` (kelta-io/kn-acceptance#33).

## Appendix A — the 95 system collections and their targets

"Today" flags: `RO` read-only, `not TS` not tenant-scoped. (revised 2026-11-01) "Table today"
and "Tenancy today" describe today's Kelta. In Kelta Next every collection is a tenant table
except `tenants` (self-scoped): a "shared" row becomes per-tenant rows (C26), and a "child of"
row becomes a tenant table with a composite foreign key to its parent (spec 02 C11). The
owning slice names the table under spec 02's conventions and records its mapping. Kind is given for kernel and core-package collections; a module package picks its own.
Target "kernel" means declared in Rust; "core package" means `kn-core/metadata/system/`, shipped
with the slice that owns its inventory row (Q2).

Totals: 6 kernel (5 today + `field-types`), 53 core package, 37 module package (Phase 6 repos;
`kn-identity` and `kn-files` rows are Phase 5, `kn-notify` rows Phase 2 and 5).


| # | Collection | Table today | Today | Tenancy today | Kind | Target | Inventory row (phase) |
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
| 81 | `migration-runs` | `migration_run` | — | tenant | data | core package | `core.storage.schema-migrations` (later; follow-up 2026-11-01: was (1), Q2) |
| 82 | `security-audit-logs` | `security_audit_log` | RO | tenant | log | core package | `core.audit.security-audit-log` (2) |
| 83 | `setup-audit-entries` | `setup_audit_trail` | RO | tenant | log | core package | `core.audit.setup-audit-trail` (2) |
| 84 | `field-history` | `field_history` | RO | tenant | log | core package | `core.audit.field-history` (2) |
| 85 | none: not a collection (spec p2/30 C1); `record_version` is served through `_history` | `record_version` | RO | tenant | log | core package | `core.audit.record-versions` (2) |
| 86 | `script-execution-logs` | `script_execution_log` | RO | tenant | log | core package | `core.scripts.scripts` (3) |
| 87 | `flow-executions` | `flow_execution` | RO | tenant | log | core package | `core.flows.executions` (3) |
| 88 | `job-execution-logs` | `job_execution_log` | RO not TS | child of `jobId` | log | core package | `core.flows.scheduled-jobs` (3) |
| 89 | `bulk-job-results` | `bulk_job_result` | RO not TS | child of `bulkJobId` | (module decides) | module package `kn-dataops` | `dataops.bulk-jobs` (6) |
| 90 | `email-logs` | `email_log` | RO | tenant | (module decides) | module package `kn-notify` | `notify.email-send` (2) |
| 91 | `login-history` | `login_history` | RO | tenant | log | core package | `core.audit.login-history` (2) |
| 92 | `collection-versions` | `collection_version` | RO not TS | child of `collectionId` | log | core package | `core.metadata.schema-history` (2) |
| 93 | `field-versions` | `field_version` | RO not TS | child of `collectionVersionId` | log | core package | `core.metadata.schema-history` (2) |
| 94 | `migration-steps` | `migration_step` | RO not TS | child of `migrationRunId` | log | core package | `core.storage.schema-migrations` (later; follow-up 2026-11-01: was (1), Q2) |
| new | `field-types` | — (kn: `field_type`) | — | — (kn: tenant) | config | kernel | `core.metadata.field-types` (1) |

## Appendix B — the 28 field types

One row per `FieldType` constant at the SHA (`RC/model/FieldType.java:15-118`). "Column today"
is `RC/storage/CollectionTableDdl.java:424-488`. (revised 2026-11-01) The kn column is the
column of the storage type (Field-type catalog contract), which differs from today's only where
spec 02's conventions require it: `TEXT` instead of `VARCHAR(n)`, `TIMESTAMPTZ` instead of
`TIMESTAMP`, `UUID` instead of `VARCHAR(36)` (C28). Package check 8 and slice 07's DDL accept
the kn column. "Accepted today" is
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
| `AUTO_NUMBER` | `VARCHAR(100)` + unique index | `string` (`maxLength: 100`), system-maintained; `autoNumber` config (spec p2/27) | not writable | — | `text` | `auto_number` | 2 |
| `PHONE` | `VARCHAR(40)` | `string` (`maxLength: 40`), pattern `^[+]?[0-9() \-.ext]+$` | matching string or empty | — | `phone` | `phone` | 2 |
| `EMAIL` | `VARCHAR(320)` | `string` (`maxLength: 320`), pattern `^[^@\s]+@[^@\s]+\.[^@\s]+$` | matching string or empty | — | `email` | `email` | 2 |
| `URL` | `VARCHAR(2048)` | `string` (`maxLength: 2048`), pattern `^(https?\|ftp)://.*` | matching string or empty | — | `url` | `url` | 2 |
| `RICH_TEXT` | `TEXT` | `text` | string | — | `rich_text` | `rich_text` | 2 |
| `ENCRYPTED` | `BYTEA` | `bytes` | string (encrypted before storage, never served) | — | `encrypted` | `encrypted` | 2 |
| `EXTERNAL_ID` | `VARCHAR(255)` + unique index | `string` (`maxLength: 255`), unique | string | — | `external_id` | `external_id` | 2 |
| `GEOLOCATION` | `DOUBLE PRECISION` (latitude) + `<col>_longitude DOUBLE PRECISION` | `float` + companion `float` | object or array | — | `geolocation` | `geolocation` | 2 |
| `FORMULA` | none | none (computed; result type from `returnType`) | anything (not stored) | — | `formula` | `formula` | 2 |
| `ROLLUP_SUMMARY` | `NUMERIC(28,10)` (spec p2/27) | `decimal`, system-maintained | not writable | — | `number` | `rollup_summary` | 2 |
| `ROLLUP_SUMMARY_DATE`, `ROLLUP_SUMMARY_DATETIME` | `DATE`, `TIMESTAMPTZ` (spec p2/27) | `date`, `datetime`, system-maintained | not writable | — | `date`, `datetime` | `rollup_summary_date`, `rollup_summary_datetime` | 2 |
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
