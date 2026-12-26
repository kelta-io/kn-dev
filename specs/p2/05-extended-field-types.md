# P2.05 — Extended field types and unique constraints

> **Note (2026-12-16):** `CURRENCY` is replaced by `MONEY` and `RATE` ([P10/03](../p10/03-money.md)); that slice defines the current field catalog, typed MONEY members and filters, and rejection of the retired type.
> **Status:** ✅ Built 2026-11-02 (kelta-io/kn-dev#137, kelta-io/kn-sdk-rust `v0.12.0`,
> kelta-io/kn-protocol#30 and #38, kelta-io/kn-core#40 `v0.20.0` and #45 (D9's exact decimals),
> kelta-io/kn-edge#10 `v0.1.7`, kelta-io/kn-sdk-web#6 and #8 `v0.2.0`, kelta-io/kn-shell#15). The
> `acceptance/api` p2/05 cases passed on a local stack (`acceptance/api/README.md` → slice p2/05);
> the member case waits for a member token. §5's product question Q1 is decided (Craig,
> 2026-11-02): `VECTOR` waits for semantic search.
> **Repos:** kn-core; kn-sdk-rust `kn-db` (two DDL operations and the `numeric` column, D6); kn-protocol;
> kn-sdk-web `@kn/blocks`; kn-edge (the setting `edge.image-origins` and the `shell` profile's `{imageOrigins}` placeholder, D11;
> a security path) · **Extractor session:** subagent of the kn-dev orchestrator session, 2026-11-02 ·
> **Implementer session:** kn-dev session, 2026-11-02 (the map provider made data first, D11)
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths are relative to that checkout. Abbreviations, as spec p1/07:
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `ST/` = `RC/storage/`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`,
`WEB/` = `kelta-web/packages/components/src/`. "Spec 03", "spec 04", "spec 07" and "spec 08" are
[`../p1/03-kernel-metadata.md`](../p1/03-kernel-metadata.md), [`../p1/04-settings.md`](../p1/04-settings.md),
[`../p1/07-collections-fields.md`](../p1/07-collections-fields.md) and
[`../p1/08-record-crud.md`](../p1/08-record-crud.md); their terms (the field-type catalog, storage
type, the write pipeline, the DDL session, reconcile, `ConfigChanged`, provenance) are used as
defined there.

## 1. Scope

Inventory rows: `core.metadata.extended-field-types` (the plain entries; picklist, formula, rollup
and auto-number join with slices 15, 16 and 27), `core.metadata.unique-constraints`.

This slice adds the field types that need no engine of their own to the `field-types` catalog:
`CURRENCY`, `PERCENT`, `PHONE`, `EMAIL`, `URL`, `RICH_TEXT`, `EXTERNAL_ID`, `ARRAY` and `GEOLOCATION`.
Each is data over a storage type (spec 03 C7); the catalog gains three generic entry attributes
that make that possible: **companions** (extra columns a type stores beside its value), an
entry-level **unique** index, and a JSON **schema** for `json` values. An entry's `validation`
becomes the type's own rules. Tenants can then define **their own field types** the same way
(`field-types` becomes writable for tenant rows). **Composite unique constraints** become an
attribute of the collection, `uniqueConstraints`, reconciled by DDL; today's three endpoints are
not ported. `@kn/blocks` gets a control and a display for each new type, and the `ui.map.*` client
settings are seeded (spec 04 C18) for the geolocation display.

It moves: the Kelta Next suites `acceptance/api/` (field types, unique constraints, and the record
cases of `field-type-records.spec.ts`, kn-acceptance's former `@contract` cases), the lifted Phase 1 case `acceptance/platform/tests/settings-api.spec.ts › map
settings are client settings`, and kn-sdk-web's unit suites.

Production usage (read-only aggregates on 2026-11-02; active fields of tenant collections):

| Type | Fields | Tenants | Values |
|---|---|---|---|
| `CURRENCY` | 69 | 19 | 1,803 amounts; 376 currency codes in 28 fields, every one `USD` or `EUR` |
| `PHONE` | 34 | 16 | |
| `EMAIL` | 33 (+1 stored as `email`) | 18 | |
| `URL` | 32 | 18 | |
| `RICH_TEXT` | 17 | 5 | |
| `EXTERNAL_ID` | 15 | 3 | |
| `PERCENT` | 2 | 2 | 5 values in one field |
| `ARRAY` | 1 | 1 | 13 values |
| `VECTOR` | 1 | 1 | dimension 1536; no value in 45,926 rows |
| `GEOLOCATION`, `ENCRYPTED` | 0 | 0 | |
| Composite unique constraints (`uniq_*` indexes) | 35 on 21 tables | 16 | 22 name one column, 12 two, 1 three; 161 endpoint requests in 30 days |

Out of scope: `PICKLIST`, `MULTI_PICKLIST` (slice 15), `FORMULA` (16), `ROLLUP_SUMMARY` and
`AUTO_NUMBER` (27), `ENCRYPTED` (cut: encryption is a field attribute, slice 21), `VECTOR` (Q1),
masking defaults (`later`, Phase 2 decisions Q1a), search itself (slice 32 reads this slice's
`search` values).

### Terms

| Term | Meaning |
|---|---|
| type rules | An entry's `validation` (and `schema`): rules every value of the type must meet, whatever the field says (C1). A field's own `validation` adds rules on top. |
| companion | A value a field type stores in its own column beside the field's value and serves as its own attribute (`amount_currency_code` beside `amount`). Declared by the entry. |
| tenant field type | A `field-types` row the tenant made (provenance `tenant`, spec 03 → Provenance contract). Its key starts with `CUSTOM_`. |
| unique constraint | One item of a collection's `uniqueConstraints`: a list of its fields whose values together must be unique. |

### Catalog entry contract (additions to spec 03's Field-type catalog contract)

The `field-types` record (`kn-protocol/schemas/metadata/field-type.v1.schema.json`) gains three
optional attributes, and `validation` changes meaning:

| Attribute | Type | Meaning |
|---|---|---|
| `validation` | object (unchanged shape: `minLength`, `maxLength`, `minValue`, `maxValue`, `pattern`) | **Type rules** (C1): checked on every value of every field of the type, before and independently of the field's own rules. A value that fails one answers `400` `type`, detail `Invalid type, expected <KEY>`, at the field's pointer. Phase 1's "defaults under the field's rules" (`ValidationRules::over`) is removed: no Phase 1 entry sets `validation`, so nothing else changes. |
| `companions` | array of `{suffix, displayName, storageType, storageConfig?, validation?}`, at most 4 | Each is one more column and one more served attribute per field of the type (Companion contract). `suffix` matches `^[a-z][a-z0-9_]{0,19}$`, unique within the entry; `storageType` is one of `string`, `text`, `integer`, `float`, `decimal`, `boolean`, `date`, `datetime`, `uuid`; `validation` is the companion's type rules. |
| `unique` | boolean, default `false` | Every field of the type gets the unique index `uq_<t>_<c>` (spec 07 item 8), whatever its own `uniqueConstraint`. A duplicate the index finds answers `409` `UNIQUE_VIOLATION` (spec 08 R26); the validator's `400` `unique` pre-check stays tied to the field's `uniqueConstraint` (D4). |
| `schema` | object, a JSON Schema of spec 04's definition-contract subset | Only on a `json` entry (`400` `VALIDATION_FAILED` on `/data/attributes/schema` otherwise). A type rule: a value that fails it answers `400` `type` as above, one entry for the field, whatever member failed. kn-core checks it with core-settings' validator (D16). |

Rules on every entry, core and tenant alike, are checked when the catalog is built (package check,
spec 03 check 8) and on a `field-types` write: `storageConfig` keys fit the storage type
(`maxLength` and `many` on `string`; `bits` 32 or 64 on `integer`; `precision` 1–38 and `scale`
0–`precision` on `decimal`; `dimension` on `vector`); `validation` rules fit it (lengths and
`pattern` on `string` and `text`, values on `integer`, `float` and `decimal`; a pattern compiles,
spec 03 C9); `schema` compiles against the subset; the same holds for each companion.

**The entries of this slice** (core package `metadata/system/records/field-types.json`; every one
`active: true`, `masking` absent):

| Key | Storage | Companions | Type rules | Unique | Aliases | Renderer | Search |
|---|---|---|---|---|---|---|---|
| `CURRENCY` | `decimal` (`precision: 18`, `scale: 2`) | `{"suffix": "currency_code", "displayName": "Currency Code", "storageType": "string", "validation": {"pattern": "^([A-Z]{3})?$"}}` (D15) | — | no | `currency` | `currency` | `none` |
| `PERCENT` | `decimal` (`precision: 8`, `scale: 4`) | — | — | no | `percent` | `percent` | `none` |
| `PHONE` | `string` | — | `maxLength: 40`, pattern `^([+]?[0-9() \-.ext]+)?$` | no | `phone` | `phone` | `exact` |
| `EMAIL` | `string` | — | `maxLength: 320`, pattern `^([^@\s]+@[^@\s]+\.[^@\s]+)?$` | no | `email` | `email` | `exact` |
| `URL` | `string` | — | `maxLength: 2048`, pattern `^((https?\|ftp)://.*)?$` | no | `url` | `url` | `exact` |
| `RICH_TEXT` | `text` | — | — | no | `rich_text` | `rich_text` | `fulltext` |
| `EXTERNAL_ID` | `string` | — | `maxLength: 255` | **yes** | `external_id` | `text` | `exact` |
| `ARRAY` | `json` | — | `schema: {"type": "array"}` | no | — (lowercase `array` stays `JSON`, spec 03 R24) | `json` | `none` |
| `GEOLOCATION` | `json` | — | `schema`: an object with exactly `latitude` (number, −90 to 90) and `longitude` (number, −180 to 180), both required, `additionalProperties: false` | no | `geolocation` | `geolocation` | `none` |

The patterns are today's (`RC/validation/DefaultValidationEngine.java:174-176`) with the empty
string, which today accepts before matching, written into the pattern. The lengths are today's
column sizes (`ST/CollectionTableDdl.java:438-448`). The Phase 1 entries gain `search` only:
`STRING` and `TEXT` `fulltext`, every other `none` (D13).

### Value contract (record API, the external contract)

Java compatibility is dropped (Craig, 2026-11-02): this table is Kelta Next's own record contract,
kept close to today's shapes because they are sound; its error codes are spec p1/08's, and their
envelope is spec p2/40's.

How each new type's value is written, read and refused on `/api/<collection>` (spec 08). Pointers
are `/data/attributes/<field>`; "type" means `400` `type`, title `Validation Error`, detail
`Invalid type, expected <KEY>`.

| Type | Accepted | Coerced | Stored and served | Refused (type) |
|---|---|---|---|---|
| `CURRENCY` | a number, or a numeric string | numeric string → number | `numeric(18,2)`: rounded to 2 decimals, half away from zero (PostgreSQL's rule); served as a JSON number (`1234.567` → `1234.57`, `"99.999"` → `100`); a value a double cannot hold exactly (more than 15 significant digits) is served as its exact decimal string (`"9999999999999999.99"`, D9) | a non-numeric string, a boolean, an object; a value of 17 or more integer digits (C2) |
| `PERCENT` | same | same | `numeric(8,4)`: 4 decimals (`12.34567` → `12.3457`) | same; 5 or more integer digits (C2) |
| `PHONE`, `EMAIL`, `URL` | a string matching the entry's pattern, or `""` | — | as sent | a non-matching string, a non-string; longer than 40, 320 or 2048 characters (C2) |
| `RICH_TEXT` | a `rich-text.v1` document, or a string (HTML, imported) | — | the canonical document (ops/ui-portability R26–R28; D10 superseded) | not a document, at its pointer |
| `EXTERNAL_ID` | a string of at most 255 characters | — | as sent; unique per collection (`409` `UNIQUE_VIOLATION`) | a non-string; longer than 255 (C2) |
| `ARRAY` | any JSON array, items of any kind | — | `jsonb`, as sent | an object, a string, a number, a boolean |
| `GEOLOCATION` | `{"latitude": <number>, "longitude": <number>}` in range | — | `jsonb`; served as the same object | anything else, out-of-range numbers and extra or missing members included (C6) |

`null` clears any of them; `required` is checked first, as for every type (spec 03 R9). Decimals
are read with `rust_decimal` from the number's decimal text or from the string (D9), so a value
with up to 15 significant digits is stored exactly.

### Companion contract

For a field `f` with column `c` (spec 07 item 4) of an entry with companion suffix `s`:

1. **Column** `c_s`, of the companion's storage type (spec 03 table), nullable, no default, no
   `CHECK` (spec 07 item 6). It is added in the same DDL plan as `c` when the field is created and
   dropped with it when the field is deleted (spec 07 C11: the confirmation counts the records
   where `c` or `c_s` is not null). An inactive field keeps it (spec 07 R22).
2. **Attribute** `f_s`, served on every read of the record beside `f`, `null` when unset
   (`amount_currency_code`; today's name, `ST/PhysicalTableStorageAdapter.java:1020-1045`).
3. **Writes.** `f_s` is written whenever the request body names it, with or without `f`, on create,
   `PATCH` and `PUT` (C3). It is coerced and checked by its storage type and its type rules; a
   failure answers `400` `type` at `/data/attributes/f_s`, detail `Invalid type, expected
   <KEY>.<s>` (`Invalid type, expected CURRENCY.currency_code`). `required`, `default`,
   `immutable`, `uniqueConstraint` and the field's own `validation` apply to `f` only.
4. **Query.** `f_s` filters (spec 08 R14a by its storage type), sorts and appears in sparse
   fieldsets like a field: `fields[<c>]=f` keeps `f` and its companions, `fields[<c>]=f_s` keeps
   `f_s` alone (C5).
5. **Names.** `c_s` takes part in spec 07 C7's clash check both ways: a new field whose column
   equals an existing `c_s`, or a new field whose `c_s` equals an existing column, answers `400`
   `COLUMN_NAME_CONFLICT`, and the detail names the field that owns the column (`Field
   'amountCurrencyCode' would use column 'amount_currency_code', which field 'amount' already uses;
   choose another name`); `c_s` must fit 63 bytes (spec 07 C8). `f_s` is not a field name: it
   cannot be named in `displayField`, a unique constraint or a reference.
6. **Elsewhere** a companion is an attribute of the record: record versions, `ConfigChanged` and
   record events, CSV-like exports and the shell's forms carry it like any attribute.

### Tenant field types contract

`field-types` stops being read-only (spec 03 Q5's Phase 1 limit). Through the generic record API
(`/api/field-types`, `writePermission` `CUSTOMIZE_APPLICATION`, the write pipeline, history and
`ConfigChanged`):

1. **Core and module rows are read-only.** A `PATCH`, `PUT` or `DELETE` of a row with a provenance
   row (`core` or `module:<id>`) answers `403` `FORBIDDEN`, detail `Field type '<key>' comes from
   <core | module '<id>'> and cannot be changed`. So a package upgrade always updates its own
   entries (spec 03 apply rule: never `KEEP_MODIFIED`).
2. **Create.** `key` matches `^CUSTOM_[A-Z0-9_]+$` (at most 50), else `400` `VALIDATION_FAILED` on
   `/data/attributes/key`, detail `A tenant field type's key starts with CUSTOM_`; a key another
   entry has answers the kernel field's `400` `unique` (spec 03 R15). Aliases are lower case, so a
   tenant key never equals one. Core and module keys never start with `CUSTOM_`, so a later core
   entry cannot collide with a tenant's (D7).
3. **What a tenant entry may hold.** `storageType` one of `string`, `text`, `integer`, `float`,
   `decimal`, `boolean`, `date`, `datetime`, `json`, `uuid` (not `reference`, `bytes` or
   `vector`); no `relationship`, no `aliases`, no `masking`; `companions`, `unique`, `schema`,
   `validation`, `renderer`, `formatter` and `search` as for any entry. Anything else answers
   `400` `VALIDATION_FAILED` on its pointer, detail `'<attribute>' cannot be set on a tenant field
   type`.
4. **Immutable after create:** `key`, `storageType`, `storageConfig`, `companions` and `unique`
   (`400` `immutable`, spec 03 R7): they define columns and indexes of fields that already exist.
   `validation`, `schema`, `displayName`, `description`, `renderer`, `formatter`, `search` and
   `active` may change; a changed type rule applies to the next write of each record, as a field's
   own rule change does today.
5. **Inactive** (`active: false`): no new field takes the type (`400` `VALIDATION_FAILED` on
   `/data/attributes/type`, detail `Field type '<key>' is inactive`); existing fields keep working.
6. **Delete.** A type that any field (active or not) has answers `409` `IN_USE`, detail `Field type
   '<key>' is used by <collection>.<field>[, …]; change or delete those fields first`,
   `meta.fields` the field ids (D8). An unused one is deleted.
7. **Registry.** A `field-types` `ConfigChanged` rebuilds, on every pod, the catalog and every
   collection whose fields use that key (agent guide rule 3).
8. **Unknown renderer keys** are not checked by the server; the shell shows a field whose renderer
   it does not know with the `text` control (spec p1/11).
9. **Config as code.** Tenant rows are config: they are in the tenant's config tree (Phase 2
   decisions Q2) with `field-type.v1` as their JSON Schema; the round trip is checked when slice 31
   lands (Phase 2 README → Definition of done).

### Unique constraints contract

The kernel `collections` gains one attribute:

```json
"uniqueConstraints": [ {"fields": ["region", "qty"]}, {"fields": ["externalRef"]} ]
```

- **Shape.** An array (served `[]` when there is none; `null` on a write means `[]`) of objects
  with exactly one member, `fields`: 1 to 31 distinct names of fields of this collection
  (PostgreSQL's 32 index columns, one taken by `tenant_id`). Names, never ids, so the item is the
  same in every environment's config tree. The order is the index column order. One-field items
  are allowed (D5).
- **Checks** (all errors at once, `400` `VALIDATION_FAILED`): a name that is not a field of the
  collection, or a field without a column (an audit field is allowed, it has one) or of storage type
  `vector` or `bytes`, on `/data/attributes/uniqueConstraints/<i>/fields/<j>`, detail `Field
  '<name>' cannot be part of a unique constraint of '<collection>'`; a name twice in one item, same
  pointer, detail `Field '<name>' is listed twice`; two items with the same set of fields in any
  order, on `/data/attributes/uniqueConstraints/<i>`, detail `Unique constraint <i> repeats
  constraint <k>`. Only user collections take a value; on a system collection any non-empty value
  answers `403` `FORBIDDEN` (spec 07 C15's reason: its storage comes from its package).
- **DDL.** In the write's `TenantTx` and DDL session (spec 07 → DDL engine contract), the
  difference between the old and new sets becomes `CREATE UNIQUE INDEX uc_<t>_<h> ON <table>
  (tenant_id, <c1>, …)` for an added item and `DROP INDEX` for a removed one, where `<h>` is the
  first 12 hex digits of the SHA-256 of the item's columns joined by `,` and the whole name is
  bounded to 63 bytes by spec 07 item 9 (D6). `NULLS DISTINCT` (PostgreSQL's default), as today:
  rows with a null in a constrained column never conflict. Rows that already repeat a key make the
  index build fail with `23505`: `400` `unique` on `/data/attributes/uniqueConstraints/<i>`, detail
  `Fields '<a>', '<b>' have duplicate values; remove them before making them unique`, and nothing is
  written.
- **Record writes.** A duplicate answers spec 08 R26: `409` `UNIQUE_VIOLATION`, one error per field
  of the item in item order, pointer `/data/attributes/<f>`, detail `Unique constraint violation:
  field '<f>' in collection '<c>' already has value '<v>'` plus, when the item has more than one
  field, ` in combination with '<o1>', '<o2>'` (the item's other fields in item order) and
  `meta.fields` = the item's field names. A one-field item has no `meta.fields`, as a one-field
  unique index has none (`RC/router/GlobalExceptionHandler.java:196-230`). `<v>` is the value the
  record would have had in that field. spec 08 C23 maps `uc_<t>_<h>` to its item by computing every
  item's name from the definition, never by parsing it.
- **Field delete.** Deleting a field that an item names answers `409` `IN_USE`, detail `Field
  '<name>' is part of unique constraint (<a>, <b>); remove it from uniqueConstraints first`. A
  field made inactive keeps its column, so its constraints stay.
- **Wizard and config.** `_define` takes `uniqueConstraints` among the collection keys (spec 07 →
  Wizard API contract), checked after the fields are written; the config tree carries it with the
  collection (slice 20).
- **Schema endpoint.** Unchanged, except a field's `unique` is `true` when its `uniqueConstraint`
  or its entry's `unique` is (an `EXTERNAL_ID` field).

### Storage contract additions (spec 07)

- **Column types.** `decimal` → `numeric(p,s)` (kn-db `ColumnType::Numeric {precision, scale}`),
  `json` → `jsonb` as in Phase 1. Companion columns per the Companion contract.
- **Indexes.** Spec 07 item 8 adds: one unique index `uq_<t>_<c>` per field whose
  `uniqueConstraint` **or entry `unique`** is true, and one `uc_<t>_<h>` per unique-constraint item.
  `fields.indexed` is derived as `uniqueConstraint`, entry `unique`, or reference. Turning a field's
  `uniqueConstraint` off keeps `uq_` while the entry is `unique`.
- **kn-db DDL operations** (kn-sdk-rust, the closed `DdlOp` set, spec p1/02 Q4 and spec 07 Q4):
  `CreateUniqueKey {table, columns}` and `DropUniqueKey {table, columns}`, which name the index
  themselves (`uc_…`, the same `names::bounded` rule); `AddColumn` takes `ColumnType::Numeric`.
- **Reconcile** (`reconcile-collection-tables`, spec 07): desired state now includes companion
  columns, `numeric(p,s)` types (a different precision or scale is `FAILED`), entry-unique `uq_`
  indexes and every `uc_` index; missing ones are `CREATE`d, an index `uc_<t>_…` that no item
  names is `ORPHANED` and kept.

### UI contract (`@kn/blocks`, kn-sdk-web)

- **Controls** (`FieldControl`, by `renderer`) and **displays** (`FieldValue`, by `formatter ??
  renderer`), new keys:

  | Key | Control | Display |
  |---|---|---|
  | `currency` | a decimal input (step 0.01) and a 3-letter code input bound to the companion attribute | the amount with 2 decimals; with a code, the locale's currency format for it (`1.234,57 €`) |
  | `percent` | a decimal input | the value with 2 decimals and `%` |
  | `phone` | a `tel` input | a `tel:` link |
  | `email` | an `email` input | a `mailto:` link |
  | `url` | a `url` input | a link opening in a new tab, `rel="noopener noreferrer"` |
  | `rich_text` | a rich-text editor that reads and writes HTML (Lexical, as today) | the text without markup (as today); never inserted as HTML |
  | `geolocation` | two number inputs, latitude and longitude, checked in range | `lat, lng` with a pin icon; on a record's detail, a static map image when `ui.map.access-token` has a value (D11) |

  `RENDERERS` lists them; an unknown key still falls back to `text`. A control finds its
  companions' attribute names from the entry's `companions` (`<field>_<suffix>`), never from the
  type key.
- **Pickers.** The field-type pickers (the wizard, the field editor) list the active catalog
  entries, so a tenant field type shows without a shell change. (spec p2/09a, 2026-11-02) The
  pickers are setup code: from slice 09a they live in the `setup` bundle (kn-shell
  `mfe/setup/`) with the wizard and the field dialog. The controls and renderers above stay in
  `@kn/blocks`, shared with end users.
- **Map settings** (spec 04 C18, Q9; rule 1: the provider is data, D11): the core package
  defines, all category `ui.map`, scopes `platform` and `tenant`, exposure `client`, **no
  defaults** (no provider until an operator picks one):

  | Key | Schema | Meaning |
  |---|---|---|
  | `ui.map.image-url` | string, `maxLength` 2048, an `https://` URL template | The static map image. Placeholders `{lat}`, `{lng}`, `{zoom}`, `{width}`, `{height}`, `{style}`, `{token}`, each filled URL-encoded; any other `{…}` is refused (`x-kn-check` `map-image-url`). |
  | `ui.map.style` | string, `maxLength` 200 | The provider's style id, for `{style}`. |
  | `ui.map.access-token` | string, `maxLength` 2048 | The provider's browser token, for `{token}` (a public token, spec 04 Q9; never a secret key). |
  | `ui.map.zoom` | integer 0–22 | For `{zoom}`; absent → 14. |

  The geolocation display reads them from `/api/me/settings` and shows the image only when
  `ui.map.image-url` has a value and every placeholder it names has one (`{zoom}` aside); else
  coordinates only, and also when the image fails to load (the CSP refused its origin). The
  shell sizes it 600×300. A value is a provider's static-image URL with the placeholders in its
  path and query (`https://<provider>/…/{style}/…/{lng},{lat},{zoom}/{width}x{height}?token={token}`).
- **Image origins** (kn-edge, D11): the edge setting `edge.image-origins` (array of origins,
  `scheme://host[:port]`, `https` only, `uniqueItems`, at most 50, default `[]`, scope
  `platform`, exposure `platform`) lists the origins the shell may load images from. kn-edge
  fills the third response-header placeholder `{imageOrigins}` with them, space-separated
  (empty for `[]`), per settings snapshot like `{issuerOrigin}`. The seeded `shell` profile's CSP
  becomes `img-src 'self' data: {imageOrigins}`. An operator who sets `ui.map.image-url` adds its
  origin here; a tenant value on an unlisted origin is refused by the browser, and the display
  falls back to coordinates.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A `CURRENCY` value is a number stored with 2 decimals: `1234.567` reads back as `1234.57`, `"99.999"` as `100`; a numeric string is coerced; negatives are accepted. | `RC/validation/TypeCoercionService.java:95`; `ST/CollectionTableDdl.java:438`; probe on the reference stack |
| R2 | A `CURRENCY` field `f` serves `f_currency_code` beside it, `null` when unset, and stores the code sent with the amount. | `ST/CollectionTableDdl.java:138-145`; `ST/PhysicalTableStorageAdapter.java:466-470`, `:1020-1030`; `RC/router/jsonapi/JsonApiRecordSerializer.java:43-49` |
| R3 | A `PERCENT` value is a number stored with 4 decimals; a numeric string is coerced. | `ST/CollectionTableDdl.java:439`; `RC/validation/TypeCoercionService.java:95` |
| R4 | `PHONE`, `EMAIL` and `URL` accept a string matching today's pattern, or the empty string; any other value answers `400` `type`, detail `Invalid type, expected <KEY>`, at the field. | `RC/validation/DefaultValidationEngine.java:174-176` |
| R5 | `RICH_TEXT` accepts any string and returns it unchanged (HTML included); a non-string answers `400` `type`. | `RC/validation/DefaultValidationEngine.java:172` |
| R6 | `EXTERNAL_ID` accepts a string; a value another record of the collection holds answers `409` `UNIQUE_VIOLATION`, one error at the field, detail `Unique constraint violation: field '<f>' in collection '<c>' already has value '<v>'`, no `meta.fields`. No validator pre-check. | `ST/CollectionTableDdl.java:147-152`; `RC/router/GlobalExceptionHandler.java:196-230` |
| R7 | `ARRAY` accepts any JSON array, items of any kind, and returns it unchanged; a non-array answers `400` `type`. | `RC/validation/DefaultValidationEngine.java:191` |
| R8 | A `GEOLOCATION` value is written and served as `{"latitude": <n>, "longitude": <n>}`; a string answers `400` `type`. | `ST/PhysicalTableStorageAdapter.java:471-476`, `:1033-1045` |
| R9 | The lowercase names `currency`, `percent`, `phone`, `email`, `url`, `rich_text`, `external_id` and `geolocation` create a field of the key and are stored as the key; `array` stays `JSON`. | spec 03 R24 and Appendix B; `kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/FieldLifecycleHook.java:27-58` |
| R10 | A composite unique constraint refuses a record (create or update) that repeats its key: `409` `UNIQUE_VIOLATION`, one error per field in constraint order, detail `… in combination with '<other>'[, '<other>']`, `meta.fields` the constraint's fields. | `RC/storage/UniqueConstraintViolationException.java:124-160`; `RC/router/GlobalExceptionHandler.java:196-230` |
| R11 | Rows with a null in a constrained column never conflict (`NULLS DISTINCT`). | `RC/storage/CompositeUniqueConstraintService.java:75` (plain `CREATE UNIQUE INDEX`) |
| R12 | A constraint cannot be added while rows repeat its key, and nothing changes. | `W/controller/CompositeUniqueConstraintController.java:84-90` |
| R13 | A constraint names fields of its collection; an unknown name is refused. | `W/controller/CompositeUniqueConstraintController.java:72-85`; `RC/storage/CompositeUniqueConstraintService.java:60-70` |
| R14 | A one-field constraint is a unique index only: its duplicates answer `409` `UNIQUE_VIOLATION`, not the validator's `400` `unique` (22 of the 35 production constraints). | `W/controller/CompositeUniqueConstraintController.java:72-76` (accepts one name) |
| R15 | Changing constraints needs `CUSTOMIZE_APPLICATION`. | `W/controller/CompositeUniqueConstraintController.java:45` |
| R16 | Constraints travel with the collection's configuration (today as package items `UNIQUE_CONSTRAINT`). | `W/service/PackageService.java:560`, `:682` |
| R17 | Displays: currency with 2 decimals, percent with 2 decimals and `%`, email as `mailto:`, phone as `tel:`, URL as a link, rich text as its text without markup, geolocation as `lat, lng` with a pin; the geolocation control checks the ranges; rich text is edited in a rich-text editor. | `UI/components/FieldRenderer/FieldRenderer.tsx:104-124`, `:295-340`, `:414-430`, `:474-492`; `UI/components/fieldControl/controls.tsx:192-200`, `:242-260`, `:453-465` |
| R18 | A field's type cannot change after create (spec 07 C9): so a type's storage never changes under a field. | spec 07 C9 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Entry `validation` is type rules.** They always apply, a field's own rules apply on top (both must pass), and a failure answers `type`, not the rule's code. Phase 1 merged them as defaults under the field's rules; no Phase 1 entry has any. | no (no Phase 1 entry has rules); yes for the new types, where the code stays today's `type` | A type is what its values must be; a field cannot make an `EMAIL` accept a non-email. Today's per-type checks are code (`DefaultValidationEngine.java:170-191`); here they are data. |
| C2 | **Values that do not fit answer `400` `type`.** A decimal with too many integer digits, a `PHONE`, `EMAIL`, `URL` or `EXTERNAL_ID` longer than its length, a currency code longer than 3: today `400` `INVALID_QUERY` with the PostgreSQL message and `meta.sqlState` (`22003`, `22001`). | yes: code and detail | No database internals in answers (spec 08 C12, C23); the type rule says what fits. |
| C3 | **A companion is written whenever it is sent:** a create with only `f_currency_code`, and a `PATCH` that changes only the code, store it. Today both are dropped silently (`ST/PhysicalTableStorageAdapter.java:466-470`). | yes | A silently dropped write is a bug. |
| C4 | **The currency code is checked:** three capital letters or `""`; a number or a longer string answers `400` `type` at `/data/attributes/f_currency_code`. Today any string of up to 3 characters is stored, and a number is stored as its text. Every one of the 376 codes in production is `USD` or `EUR`. | yes | ISO 4217's form; D15. |
| C5 | **Companions query like fields:** filter, sort and sparse fieldsets accept `f_currency_code`, and `fields[c]=f` keeps it. Today the first three answer `400` `INVALID_QUERY` (`Filter field does not exist…`, `Sort field…`, `Requested field…`) and the fieldset drops the code. | yes (additive) | A served attribute is queryable. |
| C6 | **`GEOLOCATION` is one `jsonb` value with a schema.** Latitude −90 to 90 and longitude −180 to 180 are checked (today only the UI checks them, `UI/components/fieldControl/controls.tsx:453-465`); a malformed object (`{lat, lng}`, one member, an array) answers `400` `type` instead of `500`; no `f_longitude` attribute is served; a sparse fieldset keeps the whole object (today the latitude number only); filters and sorts follow spec 08 R14a for `JSON` (today `eq` compares the latitude and leaks SQL). | yes | 0 fields in production; two columns plus type-specific code bought nothing a schema does not (D3). |
| C7 | **`ARRAY` filters follow `JSON`'s operators** (spec 08 R14a) instead of reaching PostgreSQL (`contains` answers `400` with SQL text today). | yes | Same rule for every `json` type. |
| C8 | **Companions are catalog data.** Their columns are added, dropped and reconciled with their field, and count in spec 07 C7's clash check (`COLUMN_NAME_CONFLICT`). Today two type checks hard-code `_currency_code` and `_longitude` (`ST/CollectionTableDdl.java:138-145`; `ST/SchemaMigrationEngine.java:638-645`). | yes (the clash refusal) | Rule 1: a type is data; a tenant type may have companions too. |
| C9 | **Tenant field types** (Tenant field types contract). Today the type list is a Java enum. | yes (new) | ROADMAP `field-types` row; spec 03 C7. |
| C10 | **Unique constraints are the collection attribute `uniqueConstraints`**, written through the collection's write pipeline (history, `ConfigChanged`, the config tree, `_define`), stored in the definition and built by DDL. Today they exist only as indexes, listed from `pg_indexes`, behind three endpoints (§4). | yes | Phase 2 decisions Q1c; one source of truth for the definition. |
| C11 | **Constraint errors use the envelope:** existing duplicates answer `400` `unique` on the item's pointer (today `409 {"error", "detail"}`), an unknown field `400` `VALIDATION_FAILED` on its pointer (today `400 {"error"}`); a repeated item is refused (today a second identical create answers `201`). | yes (admin API) | One error envelope; spec 07 C23's code for the same failure on one field. |
| C12 | **A field a constraint names cannot be deleted** (`409` `IN_USE`). Today dropping the column drops the index without a word. | yes | A constraint never disappears as a side effect. |
| C13 | **Index names and keys:** `uc_<t>_<h>` on `(tenant_id, …)`, created in the definition's transaction. Today `uniq_<t>_<c1>_<c2>` without `tenant_id`, outside any definition. | no | Spec 02 and spec 07's naming; the converter (Phase 7) maps today's indexes to items. |
| C14 | **`search` on every entry** (D13). Today search reads only the per-field `searchable` flag (`W/service/CollectionLifecycleManager.java:1259-1275`), which stays. | no | Data for slice 32. |
| C15 | **Displays:** the currency display shows the record's code in the locale's currency format when it has one (today the code is never shown); the rich-text display keeps today's plain text; the geolocation display shows a static map when a map token is set (spec 04 C18: today the map component `WEB/detail/AddressMap.tsx` is used by no page and the `map.*` values are never read). | yes (UI) | The code is part of the amount; spec 04 C18. |
| C16 | **`ui.map.image-url`, `ui.map.style`, `ui.map.access-token` and `ui.map.zoom`** are seeded client settings without defaults (spec 04 C18, R12, Q9); the CSP's image origins are the edge setting `edge.image-origins` (D11). | yes (settings API) | Lifted by the Phase 2 gate; the provider is data (rule 1). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET`, `POST /api/admin/collections/{name}/unique-constraints`, `DELETE …/{indexName}` | Merged into `collections.uniqueConstraints` (C10); Phase 2 decisions Q1c. The admin API is outside the external contract. | `W/controller/CompositeUniqueConstraintController.java:42-126`; 161 requests in 30 days |
| Package items `UNIQUE_CONSTRAINT` | The collection's config file carries the attribute (slice 20). | `W/service/PackageService.java:560` |
| `ENCRYPTED` | Cut: encryption is a field attribute over any type (slice 21). 0 fields. | Phase 2 README → Cut or merged |
| `VECTOR` | Q1: joins the catalog with semantic search (`ai.semantic-search`, `later`). The `vector` storage type stays. | 1 field, no value |
| The `f_longitude` (and `f_latitude`) attributes | C6. | `RC/router/jsonapi/JsonApiRecordSerializer.java:43-49` |
| `fieldTypeConfig.currencyCode`, `.defaultCurrencyCode`, `.precision` as behavior | Read by neither the server nor the record display today; the field keeps `fieldTypeConfig` as stored JSON (spec 07), and nothing reads it. A default currency per field is one rule when a tenant asks. | `UI/components/FieldEditor/FieldEditor.tsx:314`, `:765`; `FieldRenderer.tsx:104-114` (ignores it); 20 fields set it |
| The interactive map component (`AddressMap`, Mapbox GL JS) | Used by no page; a static image does the display job without a script or worker source (D11). | `WEB/detail/AddressMap.tsx:106-133` |
| A separate `external_id` control | An external id is a string; the `text` control and display do the job. | `UI/components/FieldRenderer/FieldRenderer.tsx:234` |
| Masking defaults on entries | `later` (Phase 2 decisions Q1a); `masking` stays absent. | 3 masked fields in production |

## 5. Open questions

### Product decision for Craig

- **Q1. `VECTOR` in Phase 2?** One production field has the type and none of its 45,926 rows has a
  value; semantic search (`ai.semantic-search`) is `later`. A `vector(n)` column needs the pgvector
  extension in every PostgreSQL that Kelta Next runs on (dev, CI, the gate stacks, staging) and an
  extension step that `kn_platform` may not run. *Recommendation:* leave `VECTOR` out of the catalog
  until semantic search is scheduled (design call 3 of the Phase 2 README: an entry joins with its
  engine); keep the `vector` storage type, so adding the entry later is data plus the extension. The
  converter (Phase 7) reports a `VECTOR` field it cannot carry; the one field today is empty.
  **Decided (Craig, 2026-11-02): defer `VECTOR` until semantic search (`ai.semantic-search`) is
  built.** The inventory's `field-type:VECTOR` moves to that row.

### Design calls (recommended; the slice is built with them)

- **D1. Type rules, not defaults** (C1). An entry's rules hold for every value of the type; a field
  adds rules. The failure answers spec p1/08's code `type`: the value is not of the type. `ValidationRules::over` goes; `Field::rules` holds the field's rules and
  `Field::type_rules` the entry's (and the companion's).
- **D2. Companions are entry data** (C8). One generic mechanism replaces today's two `if`s and lets
  a tenant type store a unit or a code beside its value. A companion is a full attribute (C3, C5):
  anything less repeats today's silent drops. At most 4 per entry keeps tables narrow.
- **D3. `GEOLOCATION` is `json` with a schema** (C6), not `float` plus a `longitude` companion: the
  wire shape is an object, which one `jsonb` value is; two columns would need code to fold them into
  the object. 0 production fields, so the conversion is free. A spatial index waits for a tenant who
  queries by distance.
- **D4. `EXTERNAL_ID`'s uniqueness is the entry's `unique` index only.** Its duplicate answers spec p1/08
  R26's `409` (R6), the code every database-held key answers. A field of the type may also set
  `uniqueConstraint`, which adds the validator's `400` `unique` pre-check as for any field.
- **D5. One-field items are allowed in `uniqueConstraints`** (R14). Mapping today's 22 one-column
  constraints to the field's `uniqueConstraint` is refusing an arbitrary length: an item is the general
  database-held key, of any length. The two remain distinct: `uniqueConstraint` is the
  field's checked rule, an item is a key the database holds.
- **D6. `uc_<t>_<h>` names.** A hash of the column list, because joined column names collide
  (`(a_b, c)` and `(a, b_c)`) and long lists overflow 63 bytes; reconcile and the 409 mapping
  compute names from the definition, so no one reads them. kn-db names them (its `names` module)
  and gains `CreateUniqueKey`, `DropUniqueKey` and `ColumnType::Numeric`: the DDL set stays closed.
- **D7. Tenant keys start with `CUSTOM_`.** Natural keys are what a config tree and a package apply
  match on (spec 03 apply rule): without a namespace, a tenant's `PICKLIST` made before slice 15
  would be adopted as core's entry and core's would never install. Module keys get their own
  namespace in Phase 6.
- **D8. `409` `IN_USE` for a refused delete** (a field type with fields, a field in a constraint).
  Slice 08's dependency graph refuses deletes of referenced rows in general; whichever of 05 and 08
  is built second makes the two use one code (this one, unless 08's spec names another), since both
  answer the same question. Admin APIs, outside the contract.
- **D9. Decimals with `rust_decimal`** (ROADMAP library pick for money): parse the JSON number's
  decimal text (or the string), round half away from zero to `scale` (PostgreSQL's `numeric` rule,
  so the stored value equals what the database would have made), refuse more than `precision −
  scale` integer digits, bind as `numeric`, serve as a JSON number. Today the value passes through a
  `double` first (`TypeCoercionService.java:95`): equal for every value of up to 15 significant
  digits, exact beyond. A value a double cannot hold exactly stays its exact decimal text from
  coercion to the column and back (records read a `decimal` column as text): it is accepted and
  served as that string, since a JSON number would reach most clients as a double and lose digits
  (found by `field-types.spec.ts › values that do not fit answer 400 type`, built 2026-11-02).
- **D10. (Superseded 2026-11-27 by kn-dev spec ops/ui-portability C3, C4, R25–R32: `RICH_TEXT` is
  stored and served as a `rich-text.v1` document, HTML is imported on write, and `kn-rich-text`'s
  `to_html` is the one HTML producer.) Rich text is stored as sent and never rendered as HTML by the shell.** Today's display
  strips the markup (R17), so no sanitizer is needed: the display extracts text with an inert parser
  under the shell's Trusted Types policy (spec p1/11), and the editor's HTML import goes through the
  same policy. A later surface that renders HTML (email templates, Phase 3) sanitizes there.
- **D11. The map is a static image from a provider that is data.** The geolocation display on a
  record's detail fills the URL template `ui.map.image-url` (UI contract → Map settings); no
  provider, host or style is in code or seeded (rule 0 and 1: an operator picks the provider, a
  tenant may pick its style and token). The CSP's image origins are the edge setting
  `edge.image-origins`, filled into the `shell` profile as `{imageOrigins}`: one generic list,
  not map-specific, so a later image source (avatars, logos) adds an origin, never a code
  change. Its default `[]` keeps today's `img-src 'self' data:`. Deriving the origin from
  `ui.map.image-url` was rejected: that value has a tenant scope, and a tenant must never widen
  the platform's CSP. No `script-src`, `worker-src` or `connect-src` change, which the interactive
  map would need.
- **D12. Renderer keys are today's control keys** where one exists (`currency`, `percent`, `phone`,
  `email`, `url`, `rich_text`, `geolocation`); `EXTERNAL_ID` uses `text` and `ARRAY` `json`.
  `formatter` stays absent on core entries: `FieldValue` displays by `formatter ?? renderer`, so a
  formatter is set only where display and control differ (a tenant type over `string` showing as
  `email`).
- **D13. `search` values:** `fulltext` for prose (`STRING`, `TEXT`, `RICH_TEXT`), `exact` for
  identifiers (`PHONE`, `EMAIL`, `URL`, `EXTERNAL_ID`), `none` for the rest. Slice 32 defines what
  each does with a `searchable` field; this slice only fills the catalog.
- **D14. `uniqueConstraints` is on user collections only;** package collection documents
  (`package.v1`) do not get it: a system collection's keys come from its migration. Slice 20
  generalizes the format from the kernel definitions, so the attribute reaches the config tree with
  the `collections` type.
- **D15. The currency code pattern `^([A-Z]{3})?$`** fits every production value and today's UI
  (`FieldEditor.tsx:314`, at most 3 characters or empty); checking it against the ISO 4217 list
  would make a code list to maintain for no case anyone has.
- **D16. One JSON Schema checker.** kn-core's settings validator (`crates/core-settings/src/schema.rs`,
  spec 04's subset and its formats) checks an entry's `schema`; the record answer folds its
  violations into one `type` error (the field's value is of the wrong type).

## 6. Test map

Every case is a Kelta Next case in kn-dev `acceptance/` (no `@contract`: Java compatibility is
dropped, Craig 2026-11-02). Each takes `forSlice('p2/05')` (`acceptance/api/support/slices.ts`)
and skips until the stack has built the slice. The record cases were kn-acceptance's
`extended-field-types.spec.ts` and are now `field-type-records.spec.ts`.

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `field-type-records.spec.ts › CURRENCY stores 2 decimals and serves its currency code beside the amount` | `acceptance/api/` |
| R3 | `field-type-records.spec.ts › PERCENT stores 4 decimals` | `acceptance/api/` |
| R4, R5, R6 | `field-type-records.spec.ts › PHONE, EMAIL, URL, RICH_TEXT and EXTERNAL_ID round-trip as strings` | `acceptance/api/` |
| R4 | `field-type-records.spec.ts › empty PHONE, EMAIL and URL values are accepted`, `› an invalid PHONE, EMAIL or URL answers one 400 type entry per field` | `acceptance/api/` |
| R7 | `field-type-records.spec.ts › ARRAY keeps any array and refuses an object` | `acceptance/api/` |
| R8 | `field-type-records.spec.ts › GEOLOCATION round-trips its latitude and longitude`, `› a string for GEOLOCATION answers 400 type` | `acceptance/api/` |
| R6 | `field-type-records.spec.ts › a duplicate EXTERNAL_ID answers 409 UNIQUE_VIOLATION at the field` | `acceptance/api/` |
| R10, R11 | `field-type-records.spec.ts › a record repeating a composite unique key answers 409 with one entry per field`, `› nulls never conflict under a composite unique key` | `acceptance/api/` |
| §1 entries, Q1 | `field-types.spec.ts › the catalog serves the new entries with their storage, companions and type rules` (and no `ENCRYPTED` or `VECTOR`); `core_catalogs::field_types::tests::phase_2_entries_build_a_catalog` | `acceptance/api/`; kn-core unit |
| R9 | `field-types.spec.ts › the lowercase names create fields of the new keys` | `acceptance/api/` |
| R9 | `fields.spec.ts › a Phase 2 type is refused` (spec 07 R11): once p2/05 is built it refuses only `ENCRYPTED`, `encrypted` and an unknown key | `acceptance/api/` (Phase 1 case, narrowed) |
| R12, C11 | `unique-constraints.spec.ts › existing duplicates refuse a constraint and change nothing` | `acceptance/api/` |
| R13, C11 | `unique-constraints.spec.ts › an unknown field, a repeated field or a repeated set is refused with every pointer` | `acceptance/api/` |
| R14, D5 | `unique-constraints.spec.ts › a one-field constraint answers 409 without meta.fields` | `acceptance/api/` |
| R15 | `unique-constraints.spec.ts › a member without CUSTOMIZE_APPLICATION cannot change constraints` (skips without `MEMBER_TOKEN`) | `acceptance/api/` |
| R16, C10 | `unique-constraints.spec.ts › uniqueConstraints is an attribute of the collection, [] by default`, `› adding and removing a constraint changes what a record write accepts`; `kn_core::collections::it::p2_05::unique_constraints_are_versioned_and_broadcast` | `acceptance/api/`; kn-core integration |
| R17, C15 | `FieldControl.test.tsx › currency edits amount and code`, `› geolocation checks the ranges`, `› rich_text edits HTML`; `FieldValue.test.tsx › currency shows the code`, `› percent`, `› phone, email and url are links`, `› rich_text shows text, never HTML`, `› geolocation shows a map only with a token` | kn-sdk-web unit |
| R18 | covered by spec 07 C9's `fields.spec.ts › name, type and reference target cannot change` | `acceptance/api/` (Phase 1) |
| C1, D1 | `field-types.spec.ts › type rules apply under the field's own rules`; `core_catalogs::field_types::tests::type_rules_are_not_overridden` | `acceptance/api/`; kn-core unit |
| C2 | `field-types.spec.ts › values that do not fit answer 400 type, never the database's error` | `acceptance/api/` |
| C3 | `field-types.spec.ts › the currency code is written when sent alone, on create and on PATCH` | `acceptance/api/` |
| C4 | `field-types.spec.ts › the currency code is three capital letters or empty` | `acceptance/api/` |
| C5 | `field-types.spec.ts › the currency code filters, sorts and travels with its field in sparse fieldsets` | `acceptance/api/` |
| C6 | `field-types.spec.ts › GEOLOCATION checks its range and members`, `› a GEOLOCATION record serves no longitude attribute` | `acceptance/api/` |
| C7 | `field-types.spec.ts › ARRAY filters use the JSON operators` | `acceptance/api/` |
| C8 | `field-types.spec.ts › a column that clashes with a companion column is refused`; `kn_core::collections::it::p2_05::companion_columns_follow_their_field` (add, drop, `force` count, reconcile `CREATE` and `FAILED`) | `acceptance/api/`; kn-core integration |
| C9 | `field-types.spec.ts › core entries are read-only`, `› a tenant field type works end to end`, `› a tenant key starts with CUSTOM_ and is not taken`, `› a tenant entry refuses aliases, relationships and server-only storage`, `› storage attributes of a tenant entry cannot change`, `› a field type in use cannot be deleted`, `› an inactive field type takes no new field`; `kn_core::collections::it::p2_05::field_types_change_rebuilds_dependent_collections` (two registries, rule 3) | `acceptance/api/`; kn-core integration |
| C10, C12 | `unique-constraints.spec.ts › a field a constraint names cannot be deleted`, `› _define takes uniqueConstraints`, `› a system collection takes no unique constraint` | `acceptance/api/` |
| C13, D6 | `kn_db::ddl::tests::unique_key_names_hash_the_columns`; `kn_core::collections::it::p2_05::unique_constraints_reconcile`, `core_storage::reconcile::tests::unique_keys_are_created_and_orphans_reported` (create missing, report orphaned); `kn_core::records_it::unique_key_violation_maps_to_its_item` | kn-sdk-rust unit; kn-core integration |
| C14, D13 | `core_catalogs::field_types::tests::every_entry_has_search` | kn-core unit |
| C16 | `settings-api.spec.ts › map settings are client settings` (Phase 1 case, lifted at `KN_PHASE` 2) | `acceptance/platform/` |
| D9 | `core_catalogs::storage::tests::decimals_round_half_away_from_zero_and_refuse_overflow`, `core_catalogs::storage::tests::decimal_coercion_is_rounding` (`proptest`: rounding to the scale half away from zero, PostgreSQL's `numeric` rule, idempotent) | kn-core unit |
| D11 | `kn_edge_core::headers::tests::image_origins_placeholder_is_filled_from_the_setting`, `kn_edge_core::settings::tests::seeded_shell_profile_takes_the_image_origins`; `FieldValue.test.tsx › geolocation fills the map template and falls back on error` | kn-edge unit; kn-sdk-web unit |
| D16 | `core_catalogs::field_types::tests::schema_rules_use_the_settings_subset` | kn-core unit |

## 7. Contracts touched

kn-protocol (its own PR before kn-core: kelta-io/kn-protocol#23, merged):

- `schemas/metadata/field-type.v1.schema.json`: `companions`, `unique`, `schema`; `validation`
  described as type rules; the nine new entries as examples. kn-core's `core-catalogs` generates the
  file (`schemars`); the build copies its output back and the two must match.
- `schemas/metadata/collection-definition.v1.schema.json`: `uniqueConstraints` among the collection
  keys.
- `schemas/metadata/collection-schema.v1.schema.json`: a field's `unique` includes its entry's.
- `errors.yaml`: new code `IN_USE` (409); `type` also covers type rules and companions; `unique`
  also on `/data/attributes/uniqueConstraints/<i>`; `UNIQUE_VIOLATION` without `meta.fields` for a
  one-field key; meta key `fields` for `IN_USE`.
- `packages/system-modules/kn-edge/platform/setting-definitions.json`: the setting
  `edge.image-origins` (default `[]`), `{imageOrigins}` in `edge.response-headers`' pattern and
  description, and the seeded `shell` CSP `img-src 'self' data: {imageOrigins}` (D11). Not in
  #23: it lands with the map, in its own PR (a security change). With the default `[]` the policy
  is unchanged until an operator lists an origin.

No change to the record API's shapes beyond the new attributes the catalog defines. No event
schema changes: record events carry attributes generically.

## 8. Docs to update

- kn-core: `CLAUDE.md` and `docs/field-types.md` (generated: the new entries, companions, type
  rules), `docs/schema.md` (companion columns, `uc_` indexes, reconcile's new items).
- kn-sdk-rust: `kn-db`'s DDL operation list.
- kn-sdk-web: `@kn/blocks` README (renderer keys, `formatter ?? renderer`).
- kn-dev: this status line; `specs/p2/README.md` slice 05's Spec column; the inventory rows
  `core.metadata.extended-field-types` (its `planned:` note narrowed to this slice's entries) and
  `core.metadata.unique-constraints` turned green when §6's cases pass; spec 04's C18 row points
  here.
- kn-dev `acceptance/` (with the tests): `acceptance/api/README.md` (the two suites, `KN_SLICES=p2-05`),
  `acceptance/api/tests/fields.spec.ts › a Phase 2 type is refused`
  narrowed once p2/05 is built.
