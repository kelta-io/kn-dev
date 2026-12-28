# User collections in kn-core (spec p1/07)

The contract is kn-dev `specs/p1/07-collections-fields.md`. This page maps it onto the code. The
HTTP routes `POST /{slug}/api/collection-definitions` and `GET
/{slug}/api/collection-definitions/{name}` (spec p2/40 → `collection-definitions`; they were
`_define` and `…/{name}/schema`) are core-authz's (`core_authz::collections`, a security path):
they verify the caller, and the `POST` needs `CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA` before
its body is parsed. The
generic `collections`/`fields` CRUD is slice p1/08's.

## Data

| What | Where | Written by |
|---|---|---|
| Collection definitions | `collection` rows with `system_collection` not true | the pipeline (`collections`), with the `user-definitions` hooks |
| Field definitions | `field` rows of those collections | the pipeline (`fields`); the four audit rows by `DEFINITIONS` |
| Definition version | `collection.current_version`, `collection.definition_xact` | `core_storage::definition::{mark_created, bump_version}`, once per transaction |
| Data schema | `tenant.data_schema` (`t_<32 hex>`) | the DDL engine, on the tenant's first collection |
| User tables | `<data_schema>.<collection name>` | the DDL engine (`core_storage::engine`), in the definition write's `TenantTx` |
| Lock timeout | `metadata.ddl.lock-timeout-ms` (platform setting, default 5000) | operators |

## A definition write

`core_metadata::definitions::bind` binds, on `collections` and `fields`, after the system
definition guard (spec p1/03 C23: a system row is refused before these run):

| Stage | `collections` (`CollectionRules`) | `fields` (`FieldRules`) |
|---|---|---|
| access (1a), `ddl-lock-first` | the tenant's DDL lock (`engine::lock`) before anything is stored | create: the parent row `FOR KEY SHARE` (`store::lock_key`), then the DDL lock; update, delete: the DDL lock |
| normalize (6) | create: name rules (R1, R2, C8, R6); `path`, `currentVersion` platform-set. Update: name immutable (C10) | update: alias of the stored type kept canonical; `indexed` follows `uniqueConstraint`; derived attributes (C17) |
| defaults (6) | | create: system parent refused for the API (C15); name rules (R8–R10); `columnName` (C6, C8); canonical type (R11, R12); derived attributes; reference target by name or id (R18, C18); `fieldOrder` last |
| validator (8) | `displayFieldId` is a field of this collection (C22) | update: audit rows refuse the API (C16); name, type, target immutable (C9). Create: duplicate name, column clash (C7); a name taken by an inverse name on this collection. `inverseName` (spec p2/03): only on a reference, a relationship name, not on a tenant field to a system collection, unique on the target against its fields and inverse names (SQL) |
| effect (10b) | create: table, then the four audit field rows through the nested pipeline. Update: version | create: column, reference key, indexes, version. Update: unique index on a `uniqueConstraint` change (C23), version |
| delete guard | referenced → `409 COLLECTION_REFERENCED` (C13); records → confirmation (C12); `prepare`: delete its field rows through the pipeline | audit row → `403` (C16); values → confirmation (C11), except when confirmed or written by `DEFINITIONS` |
| delete effect | drop the table | drop the column (not for `DEFINITIONS`: the table drop follows), version |

**Lock order** (spec p1/07 §9). A tenant's definition writes take, in this order: the
`collections` row (a delete's or update's first stage, a field create's `lock_key`), the
tenant's DDL lock, then the rows they write. Before spec p2/12 a row written first held `ROW
SHARE` on `public.tenant` (its foreign key) while it waited for the DDL lock, and a user table's
`DROP TABLE` under that lock needed `ACCESS EXCLUSIVE` there: a deadlock. User tables no longer
reference `public.tenant` (`ck_<t>_tenant` pins the tenant instead), so a drop locks only the
tenant's own tables, plus a system table its reference points at (`users`, `profiles`: the drop
waits for that table's writers, up to the lock timeout). The order stays: it is the one lock
order of definition writes, and system-reference drops still lock a shared table. `a_create_never_deadlocks_with_a_drop`,
`a_delete_never_deadlocks_with_a_drop` and
`a_field_add_never_deadlocks_with_its_collection_delete` hold each order. The deadlocks that are
left answer `503 DATABASE_BUSY` (`WriteError::is_busy`, spec p1/08 C23). They are a `_define`
that references a collection being deleted, and a field update or delete that runs next to its
collection's delete (the field row, then the DDL lock).

`DdlOp`s come from `core_storage::plan` and apply through `core_storage::engine::apply`, one
kn-db DDL session per call. Its errors map in `definitions::storage_error`: `55P03` or `40P01` →
`503 SCHEMA_BUSY` (`Retry-After: 1`), `54011` → `400 TOO_MANY_COLUMNS`, `23505` on a unique
index → `400 unique` on `uniqueConstraint`, `42830` on a reference → `400` on
`referenceTarget`. Any error leaves the transaction unusable: the caller rolls back.

## `_define` and the schema read

`core_metadata::define::define(pipeline, tx, request, body)` checks the whole document first
(`check`, no database: every problem on its pointer, `fields/<i>/<key>`), then writes the
collection, each field in order (`fieldOrder` 4 + i) and `displayFieldId`, each through the
pipeline. A later error is moved under its element's pointer (`at`). The caller commits with
`Defined::pending` or rolls back.

`core_metadata::collection_schema::schema(tx, registry, name)` returns today's plain-JSON shape:
active fields in field order, the audit fields first, server-only fields of a system collection
left out; `None` for an unknown or inactive collection (`404 COLLECTION_NOT_FOUND`). Spec p1/11
adds what the shell's catalog blocks need in the same call (kn-protocol `collection-schema.v1`):
`readOnly` (a system collection's definition; always `false` for a user collection) and
`displayField` (a system collection's definition; a user collection's active field that
`displayFieldId` names; else `null`), and per field `displayName`, `unique` (`uniqueConstraint`),
`immutable` and the client-side checks of `constraints`, renamed and present only when set:
`minLength`, `maxLength`, `pattern`, `minValue` → `minimum`, `maxValue` → `maximum`.

The list `GET /{slug}/api/collection-definitions` has a cheap form (kn-dev spec p8/37 R6): when
`fields[collection-definitions]` names only `name`, `displayName` and `systemCollection`
(`collection_schema::INDEX_ATTRIBUTES`) and there is no `include`, the page is answered from the
active `collections` rows alone (`ActiveCollections::index`): no field, reference or related list is read and no
schema built. The document equals the same request answered the long way. Add an attribute to
`INDEX_ATTRIBUTES` only if that row alone holds it.

Both routes serve one `collection-definitions` resource (spec p2/40): `id` the collection's
`name`, attributes the schema above, relationships `collection` (the `collections` record) and
`fieldRecords` (its `fields` records, in field order; `fields` is already an attribute), `links.self`
`/{slug}/api/collection-definitions/<name>`. The `POST` answers `201` with `Location` equal to
`links.self` and `included` the collection and its fields, rendered by
`core_metadata::resource::resource` (references are relationships only, spec p2/40 D6); the `GET`
includes them on `include=collection,fieldRecords`. Errors go through `core_authz::ApiError`:
a field error's code is its constraint (spec p1/03 R10, title `Validation Error`), and
`SCHEMA_BUSY` is a `503` with `Retry-After`. The `POST` runs again on a `503` within
`api.authz-refresh-wait-ms` only before its commit: it reads the caller's `collections` and
`fields` scopes for the answer inside the transaction, because the commit closes the bundle
until its rebuild. Once the commit ran, the definition is answered `201` and never written
again (a rerun answered `400 unique` for a create that succeeded;
`a_define_whose_bundle_closes_at_the_commit_answers_once`).

## The registry

`core_storage::UserCollections` holds every tenant's user collections (`Snapshot::get(tenant,
name)`), loaded by the `settings load` startup task after the settings, over the tenants
`kn_core::collections::Scopes` lists (the tenant registry, without `DECOMMISSIONED`). It changes
only in `apply`, the `collections`/`fields` handler on the core dispatcher: a `collections`
delivery rereads that collection (or removes it), a `fields` delivery rereads its parent
(`parents.collectionId`, else the tenant), a `reloaded` delivery rereads everything. It never
runs DDL.

## Reconcile

`core_storage::reconcile` is the `reconcile-collection-tables` step (`kn_core::collections::
reconcile_step`, after `load-core-metadata-package`). Per tenant, one `TenantTx` and one DDL
session: `diff` compares the definitions with `DdlSession::catalog()` and plans the missing
objects in dependency order; `FAILED` items (an object that differs) roll the tenant back alone
and fail the step; `ORPHANED` items are reported and kept. The template keys are `pk_<t>`,
`tk_<t>` and `ck_<t>_tenant`; a check naming another tenant is `FAILED`, rows that violate a new
check fail its `ADD CONSTRAINT` (`23514`) and that tenant. Migration `0011` dropped the old
`fk_<t>_tenant` first (spec p2/12), so reconcile never sees it. `Report::lines` are the JSON lines,
each with `"step"`, then a summary with the action and tenant counts.
