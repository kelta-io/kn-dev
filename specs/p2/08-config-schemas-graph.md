# P2.08 — Config type schemas and the dependency graph

> **Status:** ✅ Built 2026-11-02 (kelta-io/kn-core#54 in `v0.24.0`, kelta-io/kn-protocol#41,
> kelta-io/kn-identity `v0.5.2`, kelta-io/kn-dev#160 pins `kn`). The `acceptance/metadata-contract/`
> suite passed twice on a local test stack, and the `acceptance/api` cases of C5 and G2
> (`metadata-contract/README.md` → Run); the `VIEW_SETUP` case waits for a member token.
> **Repos:** kn-core, kn-protocol, kn-dev (`acceptance/`) · **Extractor session:** 2026-11-02 (Phase 2
> extraction) · **Implementer session:** 2026-11-02
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at
> that SHA over any doc.
>
> **Amended by kn-dev spec p5/15 C6:** for a delegated caller, a config type's read routes and the graph's `filter[type]` also need the type's read permission on the meet (`403 FORBIDDEN` otherwise), the graph leaves out unreadable types, and each `config-types` resource serves the caller's `readable` and `writable`.

Paths: `W/` = `kelta-worker/src/main/java/io/kelta/worker/`. Spec references: p1/03 (kernel
metamodel, write pipeline, provenance, natural keys R30), p1/04 (settings, definition schemas),
p1/07 (collections and fields), p1/08 (record API, error envelope), p1/11 (`ui-routes`).

## 1. Scope

Inventory rows: `core.metadata.dependency-graph`

This slice heads the "tenant config is code" chain (ROADMAP → Guiding rule 10; p2 slices 08 → 20
→ 31 → 36, 37). It makes every config type describe itself once, as **one JSON Schema generated
from its collection definition**, and every reference between config items an **edge of one
graph keyed by natural keys**. The schema is the single source for: the write validator (it and
the generic validator come from the same definition and are tested to agree), the admin editor
(slice 19), the file format of the config tree (slice 20), the MCP and CLI descriptors, the
`@kn/sdk` types (slice 10), and the dependency edges (this slice's guards and graph API; slice
31's plan order and impact analysis). Later slices consume what this one defines; none of them
adds a per-type rule for any of it.

It builds: the item form and its canonical serialization; the schema generator and the `x-kn-`
vocabulary (with its meta-schema in kn-protocol); the definition keys the vocabulary comes from;
the Phase 1 types' reference declarations; the generic reference guards (existence, delete,
rename, required cycles, natural-key uniqueness); the read API (`/api/admin/config/…`: types,
schemas, items with provenance, graph, impact); and kn-dev's top-level acceptance suite
`metadata-contract/` suite, which iterates every config type. It moves the Phase 2 gate suite
`metadata-contract/` (the round trip is slice 31's) and changes one `kn/api` case (C5).

### Terms

- **Config type.** A collection whose items are a tenant's configuration: a system collection
  (kernel or package) with `kind: "config"` and `tenancy: "tenant"`. The type's name is the
  collection's name. A user collection is never a config type (its kind is `data`); `tenants`
  (`self`) and `users` (`data`) are not config types.
- **Config item.** One row of a config type in one tenant.
- **Item form.** The JSON object that represents a config item outside the database: the same
  value in the items API, a config-tree file (slice 20), a bundle (36) and a plan (31).
- **Natural key.** p1/03 R30 (`core_metadata::natural_key`): the `naturalKey` parts joined by
  `naturalKeySeparator`; a reference part contributes its target's natural key; an array part is
  its elements sorted and joined by `,`. An item is addressed by `(type, key)` everywhere outside
  the database. Never by UUID.
- **Reference.** A property whose value names another item (or a platform resource row). An
  **edge** goes from the item that holds the reference (the **dependant**) to the item it names
  (the **dependency**).
- **Provenance.** Who made an item: `core`, `module:<id>`, `bundle:<name>` (slice 36), `tenant`,
  or `platform` (→ Tree membership).
- **Platform resource.** A platform table behind kn-core's platform-resource API
  (`kn_core::wiring::platform_resources`: `setting-definitions`, `tiers`,
  `setting-platform-values`, `platform-admins`). Not a config type; it may be the target of a
  reference (`scope: "platform"`).

### Config types in Phase 1

Generated from `crates/core-model/src/kernel.rs` and `metadata/system/collections/*.json` at
kn-core `e3d25b9`. "Writable" means the record API accepts writes (not `readOnly`).

| Type | Package | Writable | Natural key | References declared by this slice |
|---|---|---|---|---|
| `profiles` | core (kernel) | no (until slice 04) | `name` | — (04 adds its own) |
| `collections` | core (kernel) | yes (user rows; system rows `403`, p1/03 C23) | `name` | `displayFieldId` → `fields` by id, restrict |
| `fields` | core (kernel) | yes (user rows; audit and system rows `403`, p1/07 C15, C16) | `collectionId` `.` `name` | `collectionId` → `collections` by id, cascade; `referenceCollectionId` → `collections` by id, restrict; `type` → `field-types` by key, restrict |
| `field-types` | core (kernel) | no | `key` | — |
| `profile-system-permissions` | core | no (until 04) | `profileId` `:` `permissionName` | `profileId` → `profiles` by id, cascade |
| `setting-values` | core | yes | `scope` `:` `key` | `key` → `setting-definitions` (platform) by key, restrict; `value` validated by the definition's `schema` (`x-kn-schema-from`) |
| `ui-routes` | core | no (until slice 33) | `name` | `setupCategory` → `ui-setup-categories` by key, restrict; `target` validated by `ui-route-target.v1`, whose `redirect` branch's `ref` → `ui-routes` by key, restrict |
| `ui-setup-categories` | core | no (until 33) | `name` | — |

Derived attributes (`x-kn-derived`, → Definition keys): `fields.referenceTarget`,
`fields.relationshipType`, `fields.cascadeDelete`, `fields.indexed` (p1/07 C17: each is computed
from other attributes).

**Not declared in Phase 1, on purpose** (each is declared by the slice that adds its target):
`profile-system-permissions.permissionName` and `ui-routes.permissions[]` → the `permissions`
catalog (slice 04); the `component` branch of `ui-routes.target` → the `components` catalog
(slice 09; route params, 29); `collections.ownerField` (a field of the same collection by name: slice 25 checks it with a hook, not a ref; it was to declare it
with `within: "self"` when owner scope lands).

### The item form

The item form of a config item is computed from the row, read back through its collection:

- **F1.** Only attributes: no `id`, `type`, `tenantId`, `relationships` or JSON:API wrapper.
- **F2.** Left out: the four audit fields, every `systemMaintained` field (p1/03 R6; e.g.
  `collections.path`, `fields.columnName`), every `derived` field, every `serverOnly` field (a
  config type has none: package check P10).
- **F3.** A reference holds its target's **natural key** as a string (by-id references are
  translated from the stored UUID). An array of references holds an array of keys, in stored
  order.
- **F4.** An attribute whose value is `null` is left out. A `null` inside a JSON value is kept.
- **F5.** Explicit values are kept, even when equal to the field's default (what is stored is
  what is written: a later default change in a package never changes a tenant's item).
- **F6.** JSON values are kept as stored.
- **F7.** The item form validates against its type's schema (tested for every item of every
  type: `metadata-contract/tests/items.spec.ts`).
- **F8.** Serialized canonically (→ Canonical serialization).

Example: the `fields` item of a lookup from `orders` to `accounts`:

```json
{"collectionId":"orders","name":"account","type":"LOOKUP","referenceCollectionId":"accounts","required":false,"uniqueConstraint":false,"active":true,"trackHistory":false,"systemMaintained":false,"searchable":false,"immutable":false,"fieldOrder":5}
```

(key `orders.account`; shown in canonical order in a file.) A `setting-values` item:
`{"scope":"tenant","key":"ui.theme.default","value":"dark"}` (key `tenant:ui.theme.default`).

### Natural keys

R30 is kept as built (p1/03). This slice adds:

- **K1. The composed key is unique per type.** A create or update whose composed natural key
  equals another item's of the same type answers `409` `UNIQUE_VIOLATION`, `meta.fields` = the
  natural-key fields. Parts are unique in the database already; this catches the composition (a
  profile `a:b` with permission `c` and a profile `a` with permission `b:c` would both be
  `a:b:c`). Files (20) and plans (31) can then address items by key string alone.
- **K2. A key is never parsed.** Lookups compute keys from rows and compare strings; nothing
  splits a key into parts. So no part needs escaping. File names are slice 20's.

### Schema generation

`core_metadata::schema::config_type_schema(&CollectionSpec, &Registry) -> serde_json::Value`
generates one document per config type. The same function works for any collection definition
(slice 10 may use it for user collections' record types; this slice serves config types only).

Root:

| Keyword | Value |
|---|---|
| `$schema` | `https://json-schema.org/draft/2020-12/schema` |
| `$id` | `https://schemas.kelta.io/kn-protocol/schemas/config/types/<type>.v<N>.schema.json` (core); a module's types use its own base (Phase 6), the meta-schema allows any `https://schemas.kelta.io/<repo>/…/<type>.v<N>.schema.json` |
| `title`, `description` | `displayName`, `description` |
| `type` | `"object"` |
| `additionalProperties` | `false` |
| `required` | the fields with `required: true` and no `default`, not `systemMaintained`, not `derived` |
| `properties` | one per field except `serverOnly` ones (→ the table below) |
| `readOnly` | `true` when the collection is `readOnly` (the API refuses writes) |
| `x-kn-type` | the type name |
| `x-kn-package` | the package that defines the type: `core` or `module:<id>` |
| `x-kn-natural-key` | the `naturalKey` field names (the default `["name"]` written out) |
| `x-kn-natural-key-separator` | the separator (written out, `:` by default; `fields`: `.`) |
| `x-kn-display-field` | `displayField`, when set |
| `x-kn-personal` | `personalField`, when set (→ Tree membership) |

Properties, per `FieldSpec` (`x-kn-order` is the field's position, from 0, because canonical
serialization sorts keys and would lose it):

| Field | Property |
|---|---|
| `STRING` | `type: string`; `minLength`, `maxLength`, `pattern` from `validation` |
| `INTEGER` | `type: integer`, `minimum: -2147483648`, `maximum: 2147483647`, narrowed by `minValue` / `maxValue` |
| `LONG` | `type: integer`, the signed 64-bit bounds, narrowed the same way |
| `DOUBLE` | `type: number`, `minimum` / `maximum` from `minValue` / `maxValue` |
| `BOOLEAN` | `type: boolean` |
| `DATE` / `DATETIME` | `type: string`, `format: date` / `date-time` |
| `JSON` | no `type` (any JSON value), or `$ref` to the field's `schema`, or `x-kn-schema-from` |
| `LOOKUP` / `MASTER_DETAIL` | `type: string` and `x-kn-ref` with `by: "id"` |
| `STRING` with `reference` | `type: string` and `x-kn-ref` with `by: "key"` |
| every field | `title` = `displayName`; `description`; `default`; `enum`; `x-kn-order`; `x-kn-field-type` (the catalog key); `x-kn-immutable` when `immutable` or in `immutableFields`; `x-kn-unique` when `unique`; `readOnly: true` when `systemMaintained` (shown by editors; never in the item form); `x-kn-derived` when `derived`; `x-kn-env` when `environment`; `x-kn-widget` when `widget`; `contentMediaType` when `mediaType` |

A field type outside this table (slice 05's catalog entries) maps through its **storage type**
(`field-types.storageType`) and adds its catalog `validation` (05 owns that mapping; the
generator reads it from the catalog, not from a `match` on names).

**Validator agreement.** The generic validator (p1/03 stage 7) and the schema come from one
definition, and a JSON field with a `schema` or `schemaFrom` is validated against that schema
by kn-core's settings JSON Schema checker (spec p1/04's subset; p2/05 D16). For a body whose
attributes the schema knows, every schema violation at a property (type, length, pattern,
`enum`, range, a missing required property on create) is refused `400` with an error at
`/data/attributes/<property>`; a `readOnly` property is refused (p1/03 R6) and an
`x-kn-derived` one unless it equals the computed value (p1/07 C17). Cross-item rules
(references G1, uniqueness, hooks) refuse more than a schema can. No gap is left: an attribute
the type does not have is refused `400` `unknownAttribute` at `/data/attributes/<name>` for an API
caller (C16; p1/03 R17's "ignored" was kept for today's clients, and that compatibility is
dropped), as the schema's `additionalProperties: false` refuses it. The four audit fields stay
ignored on write (p1/03 R3: a client may send back what it read). Platform writers (`migrate`,
package installs, slice 31's apply) write typed package content and are not screened.

### The `x-kn-` vocabulary

Every keyword is an annotation (it never changes what validates), may appear at any depth of a
schema (including the JSON-value schemas a property `$ref`s), and is defined once in
kn-protocol's `schemas/config/README.md` with the meta-schema
`schemas/config/config-type-schema.v1.schema.json`.

| Keyword | Where | Value | Meaning | Used by |
|---|---|---|---|---|
| `x-kn-type` | root | type name | the config type | all |
| `x-kn-package` | root | `core`, `module:<id>` | who defines the type (not who made an item: that is provenance) | 19, 20 |
| `x-kn-natural-key`, `x-kn-natural-key-separator` | root | field names; string | how an item's key is composed (R30) | 20, 31 |
| `x-kn-display-field` | root | field name | the label field | 19 |
| `x-kn-personal` | root | field name | an item with a non-null value in this field belongs to one user: never in the tree | 20, 31 |
| `x-kn-order` | property | integer ≥ 0 | the definition's field order | 19, 20 |
| `x-kn-field-type` | property | field-type key | the catalog entry (renderer, formatter) | 19, 10 |
| `x-kn-ref` | any string property, or array items | `{"type", "by": "id"\|"key", "scope": "tenant"\|"platform", "onDelete": "restrict"\|"cascade"}`, all four always written (`scope: "platform"` only with `by: "key"` and `onDelete: "restrict"`), plus `"within": "self"` when present | the value is the natural key of an item of `type` (stored as its UUID when `by` is `id`). With `within: "self"` (only `by: "key"`, `scope: "tenant"`) the value is the **last part** of the target's key and the referencing item is the rest: the target type's natural key has two parts, the first a reference to the referencing type, so the target's key is `<this item's key><separator><value>` (a collection naming its own field: `uniqueConstraints[].fields[]`) | guards, graph, 19, 20, 31 |
| `x-kn-schema-from` | property | `{"ref": "<sibling reference property>", "pointer": "<JSON pointer>"}` | the value validates against the schema found at `pointer` in the item (or platform row) the sibling reference names; that schema's annotations apply to the value too | guards, 19, 20 |
| `x-kn-immutable` | property | `true` | a change after create is refused (p1/03 R7) | 19, 31 |
| `x-kn-unique` | property | `true` | unique within the type | 19 |
| `x-kn-derived` | property | `true` | computed from other attributes; a body may send it only with the computed value; never in the item form | 19, 20 |
| `x-kn-env` | any property or sub-schema | `true` | the value is environment-specific: the tree keeps it in the per-environment overlay, not in the base file (Q2) | 20, 31 |
| `x-kn-widget` | property | control key | an editor control other than the field type's renderer | 19 |
| `contentMediaType` | string property | media type | long text with a type (`text/markdown`, `text/x-cedar`, …): slice 20 may write it as a sidecar file | 19, 20 |

Standard keywords the generator uses: `$schema`, `$id`, `$ref`, `$defs`, `title`,
`description`, `type`, `properties`, `required`, `additionalProperties`, `items`, `enum`,
`default`, `minLength`, `maxLength`, `pattern`, `minimum`, `maximum`, `format`, `readOnly`,
`examples`. `x-kn-check` and `x-kn-placeholder` (spec p1/04's definition schemas) stay as they
are; the meta-schema lists them as known.

**What is deliberately not a keyword:**

- **Provenance** is a property of an item, not of a type: the items API and the graph serve it
  per item (→ Tree membership). The schema says only which package defines the type
  (`x-kn-package`).
- **Secret references** are `x-kn-ref` to the vault's `credentials` config type (Phase 3), `by:
  "key"`: a credential is a config item whose name and non-secret attributes are in the tree and
  whose secret is only in the vault. No Phase 1 or 2 schema has one (slice 07's SMTP auth waits
  for the vault). No config type has a `serverOnly` field (package check P10), so no secret is
  ever in an item, a schema or a file.
- **A discriminator.** A reference whose target depends on a sibling value (`ui-routes.target`:
  `redirect` names a route, `component` a component) is written as JSON Schema branches
  (`oneOf` / `if`-`then`) with `x-kn-ref` inside the branch; the walker follows only the branches
  the value matches (→ The walker).

### Definition keys added

`package.v1.schema.json` and `CollectionSpec` / `FieldSpec` gain (all optional; a typed parse
refuses an unknown key, as today):

| Key | On | Value | Becomes |
|---|---|---|---|
| `reference` on `STRING` | field | `{"collection": <type>}` or `{"resource": <platform resource>}`, plus `onDelete` | `x-kn-ref` `by: "key"` (`scope: "platform"` for `resource`) |
| `reference.within` | `STRING` field, or `x-kn-ref` in a field's `schema` | `"self"` | `x-kn-ref.within` (P11: the target's natural key has two parts, the first a reference to this collection) |
| `reference.onDelete` | `LOOKUP`, `MASTER_DETAIL`, `STRING` field | `restrict` or `cascade` (default: `cascade` for `MASTER_DETAIL`, else `restrict`) | `x-kn-ref.onDelete` |
| `schema` | `JSON` field | a kn-protocol schema `$id` | property `$ref` (kn-core embeds the kn-protocol schemas it names; a test checks they are current) |
| `schemaFrom` | `JSON` field | `{"field", "pointer"}` (`field` a reference field of the same collection) | `x-kn-schema-from` |
| `derived` | field | boolean | `x-kn-derived`; dropped from the item form |
| `environment` | field | boolean | `x-kn-env` |
| `widget` | field | control key | `x-kn-widget` |
| `mediaType` | `STRING` field | media type | `contentMediaType` |
| `personalField` | collection | a `LOOKUP` to `users` | `x-kn-personal` |
| `applyAfter` | collection | config type names | nothing in the schema: `Graph::order` puts every item of the type after every item of the named types (a save that reads them by a name no reference declares). Order only: no edge in the graph, no guard, no `missing`; it gives way where references need the opposite order |

**Package checks** (p1/03 "Package checks", the build and `migrate`) gain:

- **P10.** A config type has no `serverOnly` field.
- **P11.** Every `reference.collection` is a known collection; every `reference.resource` a
  declared platform resource. A `STRING` reference's target has a natural key; a by-key target
  that is a config type is in the same package or one it depends on.
- **P12.** Every `schema` names an embedded kn-protocol schema; every `schemaFrom.field` is a
  reference field of the same collection, and its `pointer` is a valid JSON pointer.
- **P13.** A `personalField` is a `LOOKUP` to `users`; `derived`, `environment` and `widget`
  appear only on fields that exist (trivially true: they are field keys).
- **P14.** The generated schema of every config type validates against the meta-schema
  `config-type-schema.v1` (embedded from kn-protocol).
- **P16.** An `applyAfter` names another config type, on a config type.
- **P15.** No cycle of required references among the package's types where every edge is
  required (a type-level cycle the required-cycle guard G5 could never let a tenant satisfy).

### Tree membership (Q2, Q3)

Craig's decision (p2 README → Decisions Q2): the tree holds every tenant-provenance row of every
config type, tenant and profile setting values, and vault credentials by name; never secrets,
users, records, history, logs, per-user items, or core, module and bundle rows the tenant did not
edit; environment-specific settings in a per-environment overlay. This slice makes that a
computed property of each item, so slice 20 exports by rule and never by type list:

- **Provenance** of an item, in this order:
  1. a `package_resource` row for `(type, key)` → its package: `core`, `module:<id>`, or
     `bundle:<name>` (slice 36 adds `bundle:` package keys; p1/03 Provenance contract);
  2. else, the row is owned by the platform → `platform`. A type declares which of its rows the
     platform owns with an **ownership check** bound in `kn_core::wiring::bind` beside its hooks:
     the same predicate its `403` already uses, so the two cannot disagree. Phase 1: `collections`
     rows with `systemCollection = true` and `fields` rows of those collections (p1/03 C23), and a
     user collection's four audit field rows (p1/07 C16). A type without a check has none;
  3. else → `tenant`.
- **`modified`** (package rows only): the recorded `content_hash` is null or differs from the
  row's current content hash (p1/03 R28's hash, unchanged). `false` for `tenant` and `platform`.
- **`personal`**: stays in the item shape and is always `false` (spec p2/22 C10): the items API and
  the graph never list a row with a non-null value in the type's `x-kn-personal` field, because a
  row's privacy must hold against `VIEW_SETUP`. G2 skips a personal dependant.
- **`inTree`** = not `personal`, of a writable type (not `readOnly`), and (provenance `tenant`,
  or a package provenance with `modified`). `platform` items are never in the tree: they follow
  the item that made them. A `readOnly` type's rows never are either (amended 2026-11-16): a tree
  names only what a plan may write (spec p2/31 R7), and a seeded catalog row reads `modified` when
  its seed changed after install, which no tenant edit caused. Before, `kn config pull` wrote such
  rows and the full plan of the pulled tree answered `422 ITEM_NOT_WRITABLE`.
- **Setting values** are `setting-values` items: tenant-scope values are in the tree, except
  `protected` and platform-exposure values, which are platform-managed (spec p2/31 C14), and
  values of a `local` definition, which are the environment's own (spec p3/15 C2); profile
  scope (when it exists) too, user scope is `personal` (its `userId` field is the type's
  `personalField` when that scope is added).
- **Environment-specific values**: every value at a location annotated `x-kn-env` (found by the
  walker, including through `x-kn-schema-from`). Slice 20 writes those values to the overlay of
  the environment and leaves them out of the base file. In Phase 1 the definition schema of the
  tenant-scope setting `edge.cors.allowed-origin-patterns` (kn-edge's package) gets `"x-kn-env":
  true` at its root; spec p1/04's definition-schema subset already allows `x-kn-` keys. A later
  setting marks its own definition the same way: data, not code.
- **Secrets**: never in an item (P10); credentials by name (above).
- **"Managed by git"** (Q3) is slice 37's tenant setting. It governs writes to the config types
  this slice lists (`GET /api/admin/config/types`); 08 adds nothing for it.

A package row the tenant deleted (p1/03 `KEEP_DELETED`) has no item; how the tree records that
deletion is slice 20's (→ Handoffs).

### The walker

`core_metadata::schema::walk(schema, value) -> Vec<Annotation>` collects, for one item, every
`x-kn-ref`, `x-kn-env` and `x-kn-schema-from` annotation with the JSON pointer of the value it
applies to. It follows JSON Schema 2020-12 annotation collection: `properties`, `items`,
`prefixItems`, `additionalProperties`, `$ref` (local `$defs` and embedded kn-protocol schemas),
`allOf`; for `anyOf`, `oneOf` and `if`/`then`/`else`, only the subschemas the value validates
against. `x-kn-schema-from` resolves the referenced item's schema (by its key, in the same
`TenantTx`, or the platform row through the platform-resource registry) and walks the value
against it. A value that fails validation yields no annotation below the failing location (the
write is refused anyway). The walker is the only way references are found: no property-name
heuristics (C3).

### Guards

All guards are generic: `core_metadata::guards::references`, bound once for every config type in
`kn_core::wiring::bind` (rule 6: explicit wiring; no per-type code). They read edges through the
walker.

- **G1. Reference existence** (validator hook, the last one bound for every config type). For
  every `x-kn-ref` in the body after coercion and the type's own hooks: the target exists (by
  key: an item with that key in the `TenantTx`, or the platform row; by id: the row exists and is
  of the target type). Else `400` `reference` at the value's pointer
  (`/data/attributes/<field>[/<json pointer>]`), detail `<type> '<key>' does not exist`,
  `meta.field`. A pointer another validator already reported is skipped, so existing codes stay:
  `setting-values` with an undefined key keeps p1/04's `enum` error, and `fields` with an unknown
  type keeps p1/07's `VALIDATION_FAILED`. A by-id reference's own `reference` check (p1/03 R16)
  is this one, generalized.
- **G2. Delete** (the first delete guard of every config type, before any
  `CONFIRMATION_REQUIRED` guard). The **cascade set** is the item plus every item that reaches it
  through `cascade` edges, transitively. If an item outside the set has a `restrict` edge into
  the set, the delete answers `409` `IN_USE` (spec p2/05 D8: one code for "other metadata
  still uses this row"), nothing is deleted, detail `<type> '<key>' is used by <type>
  '<key>'[, …]; change or delete them first` (at most five named, then `and <n> more`),
  `meta.dependants` = the first 50 `{type, key, path}` sorted by (type, key, path) (`path`: the
  JSON pointer of the reference in the dependant), `meta.dependantCount` = all of them.
  `?confirmDestructive=true` (p1/07's `force`, renamed by spec p2/40 A25) does not override it. It replaces p1/07 C13's own guard and its code
  `COLLECTION_REFERENCED` (C5). **The graph is the one source of "in use" for every config
  type, field types included:** no type keeps a delete guard of its own for a reference. Both of
  p2/05's `IN_USE` cases are G2: a tenant field type that fields have (05 step 6: `fields.type` →
  `field-types` by key, restrict) and a field a collection's `uniqueConstraints` names (05 →
  Unique constraints contract: the `uniqueConstraints` schema declares `fields[]` as `x-kn-ref`
  to `fields` by key, `within: "self"`, restrict). Whichever of 05 and 08 is built second makes
  both answer G2's detail and `meta.dependants` / `meta.dependantCount` (instead of 05's
  type-specific details and `meta.fields`) and removes 05's own checks. A `platform`-provenance
  dependant counts like any other. Records keep p1/08's `REFERENCED_RECORD`.
- **G3. Cascade.** A delete that G2 allows deletes the cascade set's other items through the
  delete pipeline (history and events for each), dependants first; p1/07's nested field deletes
  (as built point 5: no column drops, no C11 confirmation) are this rule's `collections` case and
  keep their behavior.
- **G4. Rename.** An update that changes an item's natural key while a `by: "key"` reference
  names it answers `409` `IN_USE` with the same `meta`, detail `<type> '<key>' is used by
  … by key; change them first`. By-id dependants follow the
  rename (their stored UUID is unchanged; their own keys may change, → Handoffs, 31).
- **G5. Required cycles.** A create or update that would close a cycle of **required** edges
  (an edge is required when its property is in the schema's `required` and is not under an
  optional JSON branch) answers `400` `reference` at the property that closes it, detail
  `Reference cycle: <type> '<key>' → … → <type> '<key>'`. A self-reference counts. Optional edges
  may form cycles (`collections.displayFieldId` ↔ `fields.collectionId`); the order defers them.
- **K1** (→ Natural keys) is checked in the same hook as G1.

Every guard runs on API writes, package installs and (slice 31) applies alike: they are pipeline
stages, not API checks.

### API

Every route is core's, through the edge's route table (rule 7: added to core's `routes.json`;
the route-table snapshot changes). Reads need `VIEW_SETUP` (as spec p1/04's settings reads);
`403` `FORBIDDEN` otherwise. Errors use the JSON:API envelope. An unknown type answers `404`
`NOT_FOUND`, detail `Config type '<type>' not found`; a bad query parameter `400` `INVALID_QUERY`
with `source.parameter`. The items, graph and impact answers hold the rows the caller reads
through the record API (`GET /api/<type>`), under the same read filters (p1/04: values of
`platform`-exposure settings only for a platform admin), so a type's item count is its record
count; the guards (G1–G5) see every row.

| Route | Answer |
|---|---|
| `GET /api/admin/config/types` | JSON:API list (spec p2/40), `type: "config-types"`, `id` = type name, attributes `name`, `displayName`, `description`, `package`, `readOnly`, `naturalKey`, `naturalKeySeparator`, `displayField` (or null), `personalField` (or null), `schemaId` (the `$id`), `schemaHash` (lower-case hex SHA-256 of the schema's canonical compact form). Sorted by name. Not paged |
| `GET /api/admin/config/types/{type}` | the `config-types` resource of the list, plus attribute `schema`: the schema document as a JSON value (spec p2/40 → Non-resource endpoints; was `…/{type}/schema` as `application/schema+json`, which rule 2 does not allow under `/api`). Its canonical pretty and compact forms (→ Canonical serialization) are computed from the value; `schemaHash` is unchanged |
| `GET /api/admin/config/types/{type}/items` | JSON:API list, `type: "config-items"`, `id` = `<type>/<key>`, attributes `configType` (the type: an attribute may not be named `type`, spec p2/40 rule 4), `key`, `provenance`, `modified`, `personal`, `inTree`, `content` (the item form). Sorted by key (code point). `page[number]`, `page[size]` (default 100, clamped 1–1000) and `meta.page` and links as spec p2/40 rule 10. Filters: `filter[key]=<key>` (exact), `filter[provenance]=<value>`, `filter[inTree]=true\|false` |
| `GET /api/admin/config/graph` | the `config-graphs` singleton (`id` `current`), attributes `nodes`, `edges`, `order`, `deferred`, `cycles`, `nodeCount`, `edgeCount`, `hasCycle` (→ below). Optional `filter[type]=<t>[,<t>…]`: nodes of those types and the edges between them |
| `GET /api/admin/config/types/{type}/items/{key}/dependants`, `…/dependencies` | a JSON:API list of `config-items` (spec p2/40 → Non-resource endpoints; was `GET /api/admin/config/impact?type&key&direction&depth`, whose all-lowercase parameters and typeless `data` rule 2 does not allow): the items within `maxDepth` (default unlimited, ≥ 1) of the node, excluding it, each with `meta.distance`; the items at distance 1 also carry `meta.edges` (the edges between them and the node: `path`, `onDelete`, `required`, `missing`). Top-level `meta.found` (`false`, with `data: []`, for a key no item has) and `meta.transitiveCount`. `{key}` is one percent-encoded path segment |

Graph shapes (JSON Schema: kn-protocol `schemas/config/config-graph.v1.schema.json`, this
slice's kn-protocol PR). `nodes` are sorted by (type, key), `edges` and `deferred` by
(`from.type`, `from.key`, `path`), all in code-point order:

- **node** `{"type", "key", "provenance", "modified", "personal", "inTree"}`.
- **edge** `{"from": {"type", "key"}, "to": {"type", "key", "scope"}, "path", "onDelete",
  "required", "missing"}`. `path` is the JSON pointer of the reference in `from`'s item form;
  `to.scope` is `tenant` or `platform` (platform rows are edge targets, never nodes); `missing:
  true` when no such target exists (only data written around the guards can have one).
- **order**: every node, built by repeatedly taking the smallest node in (type, key) code-point
  order whose dependencies are all taken, over the edges minus `deferred`, minus edges to
  platform targets and `missing` ones (the smallest topological order, so it is one list for one
  graph). Slice 31 creates and updates in this order and deletes in its reverse.
- **deferred**: the optional edges inside each strongly connected component of the graph (Tarjan
  over all edges); 31 writes the item without those references first and sets them after the
  pass.
- **cycles**: strongly connected components that still contain a required edge (each as its
  nodes in (type, key) order). Empty unless data was written around G5. When no node can be
  taken, the remaining nodes (the cycles and what depends on them) end `order` in (type, key)
  order.

### Canonical serialization

The item form, a schema document and every file slice 20 writes use one serialization:
`core_model::canonical` as built (p1/03 R28: keys sorted by code point at every level; strings
escaped as Jackson does; integers as digits; other numbers as Java's `Double.toString`), in two
layouts:

- **compact**: as built (the content hash);
- **pretty**: the compact text re-indented: after `{` or `[` a newline and two more spaces of
  indent, after `,` a newline at the current indent, before `}` or `]` a newline at the outer
  indent, `": "` between a key and its value, `{}` and `[]` for empty containers, LF line ends and
  one final newline. Nothing else changes (no key order, number or escape differs from compact).

`core_model::canonical::to_canonical_pretty(&Value) -> String` is the one implementation;
kn-protocol `schemas/config/canonical-vectors.json` holds the shared test vectors (`input`,
`compact`, `pretty`); kn-core's unit test and kn-protocol's `validate.mjs` (the layout and
sorting rules) both check them.

### Publishing and versioning

- kn-protocol `schemas/config/types/<type>.v<N>.schema.json` holds the generated schema of each
  core config type, as `package.v1.schema.json` holds the generated package schema: a kn-core
  test fails when a published file differs from the generated one, and kn-protocol's
  `validate.mjs` validates each against the meta-schema.
- **Self-contained.** A served or published schema embeds each kn-protocol schema its
  properties `$ref` (directly or through another embedded one) under `$defs`, keyed by the file
  name without `.schema.json` (`ui-route-target.v1`), with its own `$id`; the `$ref` keeps the
  `$id` URI, which resolves to the embedded resource (JSON Schema 2020-12 §8.2.1). So any
  2020-12 validator compiles a type's schema alone. Only the per-item schemas reached through
  `x-kn-schema-from` (setting definitions) are not embedded: they belong to the referenced row.
- `N` starts at 1 and increments on a breaking change: a property removed or renamed, a type,
  `enum`, length or range narrowed, an optional property made required, a reference's target
  type changed, the natural key changed. Additive changes keep `N`. The served schema is always
  the current one; the tree's manifest (20) records the `$id` of each type it holds.
- The hand-written record schemas `ui/ui-route.v1`, `ui/ui-setup-category.v1` and
  `settings/setting-value.v1` describe the record API's attributes (nulls, audit fields) and stay
  until slice 10 generates record types from the config schemas, which then removes them.
  `ui/ui-route-target.v1` stays: the generated `ui-routes` schema `$ref`s it, and this slice adds
  `x-kn-ref` to its `redirect` branch.

### Adding a config type (definition of done for every later slice)

A slice that adds a config type, or a field to one, is done when:

1. The collection is declared with `kind: "config"` (the default) in its package, with its
   `naturalKey`, and every reference declared: `LOOKUP`/`MASTER_DETAIL` (by id), `STRING` +
   `reference` (by key, `resource` for a platform target), or `x-kn-ref` inside the JSON schema a
   `schema` field names. `onDelete` is chosen on purpose (`cascade` only for a part-of relation).
2. No field is `serverOnly` (a secret is a vault credential referenced by key); a per-user field
   is `personalField`; an environment-specific value is `environment` (or `x-kn-env` in its
   JSON schema); a computed attribute is `derived`; long typed text has `mediaType`.
3. Its generated schema is published in kn-protocol (`schemas/config/types/`), and the kn-core
   equality test passes.
4. A writable type has a builder in `metadata-contract/support/builders.ts` (a minimal valid
   item, creating what it references); `metadata-contract/tests/config-types.spec.ts › every
   writable config type has a builder` fails otherwise.
5. `metadata-contract/` passes with no other change: it iterates `GET /api/admin/config/types`.
   From slice 31, the round trip passes for the type too.

### The `metadata-contract/` suite

kn-dev's `acceptance/metadata-contract/` (the ROADMAP's location for the metadata contract
oracle; Kelta Next only, no `@contract` case). Every case iterates the types the stack serves;
nothing lists a type by name except the Phase 1 floor (P1 below) and the builders. Gated with
p2/01's rule: built when `KN_PHASE` > 2, or `KN_PHASE` = 2 and `KN_SLICES` is unset or lists
`p2/08`; otherwise each case skips with "runs when p2/08 lands".

| File | Checks |
|---|---|
| `tests/config-types.spec.ts` | the types list (shape, sorted, `403` without `VIEW_SETUP`); every system collection with `kind: "config"` and `tenancy: "tenant"` (its `/api/collection-definitions/{name}`) is a type and no other collection is; the eight Phase 1 types are present (P1); every writable type has a builder |
| `tests/schemas.spec.ts` | each type's schema: the `schema` attribute of `GET /api/admin/config/types/{type}` (spec p2/40), its canonical pretty form equal to kn-protocol's vector, valid against the meta-schema, compiles with ajv 2020 (x-kn vocabulary registered), `$id` matches `schemaId`, `schemaHash` is its SHA-256, root annotations agree with the types list; `404` for an unknown type |
| `tests/items.spec.ts` | every item of every type: `content` validates against the schema; has no `id`, audit field, `readOnly` or `x-kn-derived` property, no null attribute; its `key` is R30 over `content`; keys unique and sorted; item count equals the type's record count; provenance values; `inTree` rule; seeded `core` rows are `modified: false`; a user collection's rows are `tenant` and its audit field rows `platform`; system definition rows are `platform`; filters |
| `tests/validator.spec.ts` | for each writable type, for each constraint of each plain property in its schema (type, `minLength`, `maxLength`, `pattern`, `enum`, `minimum`, `maximum`, required), a body that breaks only that constraint is refused `400` at that property's pointer; the builder's valid body is accepted; a `readOnly` property is refused; an unknown attribute is refused `unknownAttribute` (C16). References, `$ref` and `x-kn-schema-from` values are left to G1 and kn-core's unit test |
| `tests/graph.spec.ts` | graph shape; every reference in every item's content (found by walking its schema, in the test) is an edge and every edge is such a reference; `order` puts each dependency before its dependants, ties by (type, key); `deferred` holds the `displayFieldId` edge of a collection whose display field is its own field; impact both directions, depth, `found: false`, bad parameters |
| `tests/guards.spec.ts` | delete of a collection referenced by another collection's lookup: `409` `IN_USE`, `meta.dependants` names the field and path `/referenceCollectionId`, `force=true` does not help, nothing deleted; delete of a field that is its collection's display field: same, dependant `collections`, path `/displayFieldId`; delete of a collection cascades to its fields (graph); a setting value with an undefined key keeps `enum`; a field with an unknown type keeps `VALIDATION_FAILED` |

The validator cases send bodies through the record API (`/api/<type>`); `collections` and
`fields` use p1/07's routes, which are the same generic routes.

### Handoffs

- **Slice 04 (profiles, permissions catalog):** declares `permissionName` and
  `ui-routes.permissions[]` as references to `permissions`; profile delete cascades to its grants
  by G3 (no code); the profile editor reads the generated schema. Its hand-written record schemas
  (`kn-protocol/schemas/authz/*.v1`) are record API shapes, like `ui-route.v1` (→ Publishing):
  its types also get generated schemas under `schemas/config/types/`. The types it makes
  writable (`profiles`, `profile-system-permissions`, `profile-object-permissions`,
  `profile-field-permissions`) get builders in `metadata-contract/support/builders.ts`, whichever of 04 and 08 is
  built second (→ Adding a config type, step 4).
- **Slice 05 (field types):** each catalog entry's JSON Schema mapping by storage type and
  validation (→ Schema generation); a tenant-defined field type is a config type item; its
  delete guards (05 step 6 and the `uniqueConstraints` field delete) are G2 (`IN_USE`, D8),
  whichever is built second; the `uniqueConstraints` JSON schema (kn-protocol) carries the
  `within: "self"` reference.
- **Slice 09 (catalog):** declares the `component` branch of `ui-routes.target` → `components`.
- **Slice 10 (`@kn/sdk`):** generates types from `schemas/config/types/`, and record types from
  the same generator; removes the three hand-written record schemas.
- **Slice 19 (editors):** forms from the schema (`x-kn-order`, `title`, `readOnly`,
  `x-kn-widget`, `x-kn-field-type`, `x-kn-ref` pickers via the items API, `x-kn-schema-from`
  for values); provenance and `modified` from the items API; the data dictionary page from the
  graph.
- **Slice 20 (tree):** one file per `inTree` item under `<type>/`, named from its key (20
  escapes); the pretty canonical text; `x-kn-env` values to the overlay; `contentMediaType` text
  as sidecars; the manifest records each type's `schemaId`; how a deleted package row is
  recorded (a tombstone or nothing).
- **Slice 31 (plan/apply):** order and deferred edges from the graph; deletes in reverse order;
  by-id references resolved from keys at apply; a by-id target's rename changes its dependants'
  keys (match by key, never by id: ids differ per environment); the round trip in
  `metadata-contract/` for every type.
- **Slice 36 (bundles):** `bundle:<name>` package keys in `package_resource`; the item form is
  the bundle's content format.
- **Slice 37 (git workflow):** "managed by git" governs writes to the listed config types.
- **Slice 25 (owner scope):** `collections.ownerField` is not an `x-kn-ref` (spec p2/25 →
  Metadata): `createdBy` has no field row for G1 to find. kn-core's `owner_rules` keeps the owner
  field from being deleted, retyped or deactivated while it is one.
- **Phase 3 (vault):** the `credentials` config type; secret references are `x-kn-ref` to it.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | The graph has a node per config item and an edge per reference, from the referencing item to the referenced one; collections, fields (their collection, their reference target) and every later config type contribute. | `W/service/MetadataDependencyService.java:55-74`, `:205-229`; `W/dependency/MetadataEdge.java:23-29` |
| R2 | Impact for one item: `direction` `dependants` (default: what breaks if it changes) or `dependencies` (what it relies on); the direct edges, the transitive nodes and their count; an item that does not exist answers `found: false`, not an error. | `W/service/MetadataDependencyService.java:82-104`; `W/controller/MetadataDependencyController.java:42-72` |
| R3 | The whole graph: nodes, edges, node and edge counts, the cycles (Tarjan) and whether there is one. | `W/service/MetadataDependencyService.java:169-182`; `W/dependency/MetadataDependencyGraph.java:129` |
| R4 | A deployment order puts every dependency before its dependants, with a deterministic tie-break by (type, identifier); items in a cycle are reported, not ordered. | `W/dependency/MetadataDependencyGraph.java:146`, `:201`; `W/service/MetadataDependencyService.java:114-163` |
| R5 | An unknown type is a client error, not an empty answer. | `W/controller/MetadataDependencyController.java:57-64` |
| R6 | Outside the database, config items are named by natural keys: export strips ids, import resolves references by key. | `W/service/PackageService.java:192`, `:302`, `:605` (`stripIds`); `W/service/PackageImportService.java:404-430` (`naturalKeyFor`) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Edges come from schema annotations**, one generic walker, complete or failing. Today each type has a hand-written SQL extractor, and one that throws is logged and skipped, so the graph is silently partial (`W/service/MetadataDependencyService.java:189-196`). | yes: the graph is complete | Rule 1; a new type needs no graph code |
| C2 | **Nodes are `(type, natural key)`**, types are config type names. Today nodes are UUIDs with a `MetadataType` enum name (`W/dependency/MetadataNode.java:33-39`, `MetadataType.java`). | yes | Keys are stable across environments (31); no enum to extend |
| C3 | **No name heuristics.** Today flow references are found by property names (`collectionId`, `targetCollectionId`, `flowId`) anywhere in flow JSON (`W/service/MetadataDependencyService.java:396-430`). Here only schema-declared references are edges. | yes | A heuristic misses renamed properties and invents edges from unrelated ones |
| C4 | **Routes move** to `/api/admin/config/graph` and `/api/admin/config/types/{type}/items/{key}/dependants` and `…/dependencies` (natural keys instead of ids; shapes per spec p2/40), with `VIEW_SETUP`; the response keeps today's member names where the concept is the same (`transitiveCount`, `found`, `nodeCount`, `edgeCount`, `cycles`, `hasCycle`). Today `/api/metadata/*` (`W/controller/MetadataDependencyController.java:33`; `kelta-gateway/…/RouteConfigService.java:253`). | yes | Admin APIs may change (rule 2); one `/api/admin/config/` family |
| C5 | **References guard deletes, for every config type.** Deleting a referenced item answers `409` `IN_USE` (spec p2/05's code) with `meta.dependants` and `meta.dependantCount`. Today only database foreign keys (where they exist) refuse, and most metadata references are unguarded. This generic guard replaces spec p1/07 C13 and its code `COLLECTION_REFERENCED` (a Kelta Next code since p1/07; `acceptance/api/tests/collections.spec.ts`'s C13 case expects `IN_USE` once p2/08 is built). | yes | One mechanism instead of per-type guards; no dangling references in a tree |
| C6 | **Rename guard** (G4) for by-key references. | yes (no Phase 1 surface: every by-key target is read-only or platform) | A by-key reference must not dangle |
| C7 | **Required reference cycles are refused** (G5). | yes (no Phase 1 surface) | A plan must always have an order |
| C8 | **By-key references are checked on every write** (G1), including references inside JSON values. | yes | Today a string reference is unchecked |
| C9 | **One JSON Schema per config type**, generated, served and published. New. | yes | Single source for validator, editor, files, MCP, SDK, graph |
| C10 | **Item form and canonical pretty serialization.** New (today's package export is per-type JSON with ad-hoc field lists, `W/service/PackageService.java:192-302`). | yes | Deterministic files and diffs (20, 31) |
| C11 | **Provenance is served** per item (`provenance`, `modified`, `personal`, `inTree`), lifting spec p1/03 Q10 ("not served in Phase 1"), and gains `platform` for rows the platform owns. | yes | The tree and the editors need it (Q2) |
| C12 | The collection's definition (`GET /api/collection-definitions/{name}`, spec p2/40; was `GET /api/collections/{name}/schema`) adds `kind` and `tenancy` (additive). | yes | The suite (and editors) can tell config types from data |
| C13 | **No `serverOnly` field on a config type** (P10). | no | Secrets are vault credentials (rule 5); files can never carry one |
| C14 | **Cascade deletes of config items run through the pipeline** for every type (G3), history and events per item; p1/07's nested field deletes are its first case. | yes (history, events) | One rule for every part-of relation |
| C15 | **The composed natural key is unique per type** (K1). | yes (no Phase 1 surface without slice 04's profile editing) | Items are addressed by key string |
| C16 | **An unknown attribute is refused** on an API write (`400` `unknownAttribute` at `/data/attributes/<name>`), for every collection. Spec p1/03 R17 ignored it, kept for today's clients; that compatibility is dropped (Craig 2026-11-02). Audit fields stay ignored (R3). | yes | A dropped value is lost data, silently; the API and the schema (`additionalProperties: false`) agree |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `POST /api/metadata/deployment-plan` | Slice 31's plan is the deployment plan (inventory row `core.metadata.dependency-graph` notes; p2 README → Cut or merged). This slice serves the order it needs (`order`, `deferred`). | `W/controller/MetadataDependencyController.java:80-123`; inventory `usage.requests30d: 0` |
| The per-type SQL extractors and best-effort skipping | Replaced by the walker (C1). | `W/service/MetadataDependencyService.java:189-430` |
| `MetadataType` and `DependencyKind` enums | Type names are config type names; an edge's kind is its `path`, `onDelete` and `required`. | `W/dependency/MetadataType.java`, `DependencyKind.java` |
| `computedAt` in the plan answer | No plan endpoint here; graph answers are computed per request. | `W/service/MetadataDependencyService.java:162` |
| The `X-Tenant-ID` header | The tenant comes from the edge's assertion (spec p1/10). | `W/controller/MetadataDependencyController.java:52` |

## 5. Open questions

Design calls made (Craig reviews the spec; none needs a decision): references by natural key in
files, by id in storage; `restrict` by default and `cascade` only for `MASTER_DETAIL`; refuse
rather than rewrite on a by-key rename (G4: a rename never silently changes other items, so a
plan shows every change); p2/05's `IN_USE` for every refused config delete instead of `COLLECTION_REFERENCED`
(`REFERENCED_RECORD` stays the records' code); no
separate secret-reference keyword; provenance per item, not per type; schemas published per type
in kn-protocol with a major version in the `$id`.

**Q1. One format for packages, bundles and trees?** Today's (and Phase 1's) package format
writes a collection as one document with its fields nested (`collections/<name>.json`) and seed
records per collection (`records/<collection>.json`); this slice's item form is one item per
`(type, key)`, with a collection and each of its fields as separate items. Should slice 20 move
core's and modules' own packages to the item form, so a package, a bundle (36) and a tenant's
tree are one format with one loader? *Recommendation:* yes. One format means one parser, one
validator (the schemas), one diff and one plan engine for every source of config; the nested
document stays only as the `_define` request body (p1/07), which is an API convenience, not a
file format. Until 20 lands nothing changes: the loader keeps reading Phase 1's format.
**Decided: yes** (Craig's direction of 2026-11-02, ROADMAP Guiding rule 10: "package samples in
the same file format as a compressed bundle"). Slice 20 moves core's and modules' packages to
the item form.

**Implementation calls (implementer session, 2026-11-02).** Made while building; none changes
the external contract:

- **G1 checks by-key and platform references only.** A by-id reference's target is already
  checked by spec p1/03 R16 (`reference`, `Referenced record … does not exist`); G1 does not
  check it twice.
- **G3 cascades as `Actor::Definitions`.** The cascaded deletes run through the pipeline as the
  definitions actor, so `readOnly` and system-definition checks do not stop a cascade the
  caller's delete started.
- **The package loader bypasses the guards.** Package content is checked by P10–P15 where
  wiring builds the registry (`kn-core` `wiring.rs`); the loader writes rows without the
  pipeline's hooks, so a package that passes P10–P15 always loads.
- **G5 has a type-level prefilter.** A write runs the cycle walk only when its type sits on a
  type-level cycle of required references; every other write skips it.
- **The exposure filter lives in the config API.** Items, graph and dependants drop
  `setting-values` whose definition has `platform` exposure unless the caller is a platform
  admin (`Graph::retain`); the guards still see every row.
- **An item's `links.self` is the filtered items list** (`…/items?filter[key]=<key>`): items
  have no route of their own.
- **No `routes.json` change.** The edge's existing `/api/admin/**` route to core covers the new
  routes; the route-table snapshot changes in core only.
- **`x-kn-env` is in kn-protocol only.** kn-edge's setting definitions carry it in kn-protocol's
  copy; kn-core's vendored kn-edge package is not re-vendored by this slice.
- **`fields.fieldType` is a by-key reference** to `field-types` (`onDelete: restrict`), so
  spec p2/05's field-type delete guard is G2; a dependant's path is `/fieldType`.
- **Unique constraints are G2's.** kn-protocol `schemas/metadata/unique-constraints.v1` carries
  the `within: "self"` reference on `fields[]`; spec p2/05's own `IN_USE` check is removed.
- **The walker sorts what it finds by path.** A workspace build turns on serde_json's
  `preserve_order`, so schema keyword order varies; edges do not.
- **Found for slice 04:** `profile-system-permissions.permissionName` has no `x-kn-ref` to
  `permissions` yet (Handoffs → Slice 04).
- **Found for spec p2/40:** a missing required relationship (`fields` without `collectionId`) is
  answered `400 nullable` at `/data/attributes/collectionId`, a pointer to nothing in the
  request; it belongs at `/data/relationships/collectionId`. Fixed in kn-core v0.25.1
  (kn-core#57): every error on a reference field points at its relationship; the validator case
  takes only that pointer.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `graph.spec.ts › every declared reference is an edge, every edge a declared reference` | kn-acceptance `metadata-contract/`, Kelta Next only |
| R1 | `core_metadata::graph::tests::edges_from_annotations` (each Phase 1 reference, including `target.ref` of a redirect route and `setting-values.key` to a platform row) | kn-core unit |
| R2 | `graph.spec.ts › impact lists direct edges and transitive nodes in both directions`, `› depth limits the transitive nodes`, `› an unknown key is found: false` | `metadata-contract/` |
| R3 | `graph.spec.ts › the graph answer has nodes, edges, counts and no cycle` | `metadata-contract/` |
| R4 | `graph.spec.ts › order puts dependencies first with a (type, key) tie-break`; `core_metadata::graph::tests::order_is_deterministic`, `::required_cycle_nodes_go_last` | `metadata-contract/`; kn-core unit |
| R5 | `graph.spec.ts › an unknown type is 404 and a bad parameter 400` | `metadata-contract/` |
| R6, F1–F6 | `items.spec.ts › every item's content is its item form` | `metadata-contract/` |
| F7 | `items.spec.ts › every item validates against its type's schema` | `metadata-contract/` |
| F8, canonical | `core_model::canonical::tests::vectors` (kn-protocol `canonical-vectors.json`); kn-protocol `validate.mjs` step 8; `schemas.spec.ts › each schema is served in canonical pretty form` | kn-core unit; kn-protocol CI; `metadata-contract/` |
| K1 | `core_metadata::guards::tests::composed_key_collision_is_refused` | kn-core integration (no Phase 1 writable composite key whose parts can hold the separator) |
| K2 | `core_metadata::natural_key::tests::keys_are_compared_never_parsed` (keys with `:` and `.` inside parts) | kn-core unit |
| Config types | `config-types.spec.ts › the types are the config-kind tenant system collections`, `› the Phase 1 types are served`, `› the list needs VIEW_SETUP` | `metadata-contract/` |
| Schema generation | `core_metadata::schema::tests::every_type_is_the_published_one` (each generated schema is kn-protocol's file), `::required_excludes_defaults_and_system_maintained`; `schemas.spec.ts › each schema is valid against the meta-schema and compiles` | kn-core unit; `metadata-contract/` |
| Publishing | `kn_core::tests::published_config_schemas_are_generated` (kn-protocol `schemas/config/types/*` equal the generator's output); `validate.mjs` step 9 | kn-core; kn-protocol CI |
| Vocabulary | kn-protocol `validate.mjs` steps 8–9 (meta-schema examples; vocabulary registered); `schemas.spec.ts › root annotations agree with the types list` | kn-protocol CI; `metadata-contract/` |
| Definition keys, P10–P15 | `core_metadata::checks::tests::config_type_server_only_is_refused`, `::unknown_reference_target_is_refused`, `::schema_from_needs_a_reference_field`, `::personal_field_is_a_user_lookup`, `::published_meta_schema_accepts_every_type`, `::all_required_type_cycle_is_refused` | kn-core unit |
| Tree membership | `items.spec.ts › provenance of seeded, tenant and platform rows`, `› inTree follows provenance and modified`, `› filters by key, provenance and inTree`; `core_metadata::provenance::tests::modified_when_hash_differs_or_is_null`, `::personal_items_are_never_in_tree` | `metadata-contract/`; kn-core |
| `x-kn-env` | `core_metadata::schema::tests::env_annotation_reaches_setting_values_through_schema_from` (the overlay itself is slice 20's, tested there) | kn-core unit |
| Walker | `core_metadata::schema::tests::walker_follows_only_matching_branches` (`ui-routes.target` `component` vs `redirect`), `::walker_resolves_schema_from` | kn-core unit |
| G1, C8 | `guards.spec.ts › an undefined setting key keeps the enum error`, `› an unknown field type keeps VALIDATION_FAILED`; `core_metadata::guards::tests::missing_by_key_target_is_refused_at_its_pointer`, `::already_reported_pointer_is_skipped` | `metadata-contract/`; kn-core |
| G2, C5 | `guards.spec.ts › a referenced collection cannot be deleted`, `› confirmDestructive does not override`, `› a display field cannot be deleted`; `acceptance/api/tests/collections.spec.ts › C13` (expects `IN_USE` with p2/08 built) | `metadata-contract/`; `acceptance/api/` |
| G3, C14 | `guards.spec.ts › a collection delete takes its fields out of the graph`; `core_metadata::guards::tests::cascade_deletes_write_history_per_item` | `metadata-contract/`; kn-core integration |
| `within` | `core_metadata::graph::tests::within_self_target_key_is_the_referencing_key_plus_the_value` (a fixture collection with a `within: "self"` reference); `core_metadata::checks::tests::within_self_needs_a_two_part_key_led_by_this_type`; kn-protocol meta-schema example | kn-core unit; kn-protocol CI |
| G4, C6 | `core_metadata::guards::tests::rename_of_a_by_key_target_is_refused` (a fixture package with a writable by-key target) | kn-core integration |
| G5, C7 | `core_metadata::guards::tests::required_cycle_is_refused`, `::self_reference_is_a_cycle`, `::optional_cycle_is_deferred` | kn-core integration |
| API | `config-types.spec.ts`, `schemas.spec.ts`, `items.spec.ts`, `graph.spec.ts` (shapes, paging, `403`, `404`, `400`); core route-table snapshot | `metadata-contract/`; kn-core |
| Validator agrees | `validator.spec.ts › each schema constraint is refused at its pointer` (generated from the schema, per writable type), `› the builder's body is accepted`, `› a readOnly property is refused`, `› an unknown attribute is refused`; `acceptance/api/tests/fields.spec.ts` (p1/07 C17: a derived value that differs is refused); `core_metadata::schema::tests::validator_agrees_with_schema` (property test over generated bodies, every Phase 1 type) | `metadata-contract/`; kn-core unit |
| C2, C4 | `graph.spec.ts › nodes are type and key`, route and member names in every graph case | `metadata-contract/` |
| C9, C10, C11 | `schemas.spec.ts`, `items.spec.ts` | `metadata-contract/` |
| C12 | `config-types.spec.ts › the collection schema endpoint reports kind and tenancy` | `metadata-contract/` |
| C13 | `core_metadata::checks::tests::config_type_server_only_is_refused` | kn-core unit |
| C15 | as K1 | kn-core |
| C16 | `validator.spec.ts › an unknown attribute is refused`; `core_metadata::pipeline::tests::unknown_attribute_is_refused_for_api_callers` | `metadata-contract/`; kn-core unit |
| Definition of done | `config-types.spec.ts › every writable config type has a builder` | `metadata-contract/` |

No `@contract` test: Kelta Next keeps no compatibility suite with today's Kelta (Craig
2026-11-02); every case above runs on Kelta Next only.

## 7. Contracts touched

kn-protocol:

- **This spec's PRs** (contracts first; kelta-io/kn-protocol#24 and #25, merged):
  `schemas/config/README.md` (the conventions above: item form, vocabulary, canonical layouts,
  versioning, definition of done);
  `schemas/config/config-type-schema.v1.schema.json` (the meta-schema, with example schemas for
  `profile-system-permissions` and `setting-values`); `schemas/config/config-graph.v1.schema.json`
  (node, edge, graph and impact answers, provenance values); `schemas/config/canonical-vectors.json`;
  `scripts/validate.mjs` steps 8–9 (the `x-kn-` vocabulary registered with ajv; every
  `schemas/config/types/*.schema.json` valid against the meta-schema; the vectors' layout and
  order rules); `within: "self"` on `x-kn-ref` (#25); README contents rows.
- **The build's PR:** `schemas/config/types/<type>.v1.schema.json` for the eight Phase 1 types
  (generated); `openapi/core/config.yaml` (the five routes); `package.v1.schema.json` (the
  definition keys); `metadata/collection-schema.v1.schema.json` (`kind`, `tenancy`);
  `ui/ui-route-target.v1.schema.json` (`x-kn-ref` in the `redirect` branch); the schema of
  p2/05's `uniqueConstraints` (`fields[]` as `x-kn-ref` `within: "self"`) when 05 is built; kn-edge's
  `edge.cors.allowed-origin-patterns` definition schema (`x-kn-env`; the package copy in
  `packages/system-modules/kn-edge/`); `errors.yaml`: `IN_USE` description and detail (any config
  item; `meta.dependants`, `meta.dependantCount`), `COLLECTION_REFERENCED` moved to `notServed`
  with "replaced by `IN_USE` (spec p2/08 C5)", meta keys `dependants`, `dependantCount`; `NOT_FOUND` and `INVALID_QUERY` descriptions name the config routes.

kn-core: core's `routes.json` (the five routes), the route-table snapshot; the definitions above
in `kernel.rs` and `metadata/system/collections/*.json`.

## 8. Docs to update

- kn-core `CLAUDE.md` / `docs/`: the config type contract (vocabulary, item form, guards, API)
  in `docs/config-types.md`; `docs/ui-routes.md` (references declared).
- kn-protocol `README.md` contents (this spec's PR) and `schemas/config/README.md`.
- kn-acceptance `README.md` (`metadata-contract/` built), `metadata-contract/README.md`;
  `acceptance/api/README.md` (C13's code).
- kn-dev: this status line; p2 README row 08; `inventory/features.yaml`
  `core.metadata.dependency-graph` tests (the `metadata-contract/` cases) and status;
  regenerate `inventory/REPORT.md` with `inventory/gen/check.py`.
- Spec p1/07: C13 marked "replaced by spec p2/08 C5"; spec p1/03 Q10 marked "lifted by spec
  p2/08 C11".
