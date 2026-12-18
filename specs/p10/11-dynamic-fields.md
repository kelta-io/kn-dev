# P10.11 — Schema-driven dynamic fields: fields defined as data, validated and rendered from a definition

> **Status:** 🟡 Partly built (2026-12-16). Built: the pure rules, the type and `behavior`, migration 0330, the two collections with the seal and publish (R1-R7), the write stage and per-key gates (R11-R26), reads omitting unreadable keys (R25, R32), the `_publish` and `_defined-fields` routes (R6, R35), the six audit events (R29), search text (R33), filter and sort on declared keys with the kn-db expression-index op (R34), pin dependants and the field delete guard (R16, R41), the `defined-fields.*` settings, the re-validation run with its stored failures (`defined-value-revalidation-results`, migration 0390, the `REVALIDATION` history source) and `onPublish` (R39, R40, simplified: see Implementation outcomes), the `kn.defined-values` control in its editable and read-only state modes (R36: kn-ui-core, `@kn/blocks`, the view app) and `kelta config seed pull` (R8, the export half). Not built: the control's form-field mode, the seed install of published sets (R38) and the queued job form of the re-validation. Draft of 2026-12-15 otherwise. Security slice: it adds a per-key read and write gate to
> record values and a validator in the write pipeline (`kn-core/crates/core-authz/`,
> `core-query/src/{grammar,engine}.rs`, `core-metadata/src/store.rs`) and a DDL operation in
> `kn-sdk-rust/crates/kn-db/src/ddl.rs` (`.github/security-paths.yaml`). Craig reviews the spec;
> the reviewer bot reviews it too.
> **Repos:** kn-protocol, kn-core (`core-model`, `core-catalogs`, `core-metadata`, `core-authz`,
> `core-query`, `core-search`, `core-jobs`, `core-config`), kn-sdk-rust (`kn-db`), kn-sdk-web
> (`@kn/blocks`, generated types), kn-ui-core, kn-shell (setup pages), kn-cli (seed pull), kn-dev
> (acceptance, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has the `JSON` field type and nothing that
> reads a definition from another collection. This spec reads Kelta Next's own field types,
> validation, field security and history (specs p2/05, p2/08, p2/16, p2/24, p2/26, p2/30, p2/32,
> p2/36, p2/44–45; code at `origin/main` `2112f4cbd`: `core-model/src/kernel.rs` `fieldTypeConfig`,
> `core-catalogs` field types, `core-metadata/src/validate.rs`).

"Spec pN/NN" names another slice and its terms are used as defined there: p2/05 (field types, the
`schema` type rule, companions, D16 one JSON Schema checker), p2/24 (field-level security),
p2/21 (field protection: `classification`, `encrypted`), p2/26 (validation rules), p2/30 (record
history), p2/32 (search), p2/36 (bundles, seed records), p2/47 and p2/48 (seal rules and range
keys), p10/09 (wire ids) and p9/03 (tree scope).

## 1. Scope

Inventory rows: new `core.metadata.defined-fields`, `core.ui.defined-values-control`.

**The job.** Some records carry values whose *shape is itself data*. A worker record has different
required details in each country; a product has attributes by category; a supplier has tax
identifiers that differ by jurisdiction. The set of fields, their types, which are required, their
patterns and options, and who may see them are defined per *selector* (a country, a category) and
per *period* (they change on a date), by people who are not releasing code: they author definitions
as records. A collection should hold the values in one typed column, validate every write against
the right definition, render the right form, and remember **which definition version** a record's
values were checked against.

Today the choices are `JSON` with one fixed schema (spec p2/05: a type rule on the whole field), a
module validator that reads another collection (a code release for a generic job, unversioned and
not rendered), or one wide collection with a column per country's field (a schema change per
country). None validates against a definition chosen by the record, and none pins the version.

**What this slice makes work.**

1. **A field type `DEFINED_VALUES`** (storage `json`). Its value is `{"set": <id>, "values":
   {<key>: <value>}}`. `set` is the definition set the values were checked against, **pinned** on
   the record and maintained by the server. `values` is the data.
2. **Two system collections**, `field-definition-sets` and `field-definitions`: a **set** names the
   field it serves, a **selector** (`{"country": "DE"}`), an effective period and a version; its
   **items** are the definitions of one key each (type, required, pattern, options, who may read
   and write it, conditions). Sets are versioned, and a published set never changes (except to end
   its period).
3. **Validation, security, history, search and rendering from the definition.** A write resolves the
   set from the record's own fields, validates each value as a field of the item's type would be,
   applies per-key security and stores the pin. The record page draws the form from the set
   (`kn.defined-values`). A re-validation job moves records to a newer set on request.

**Not in this slice.** Versioning of *collection* schema (spec p2/07 and p2/30 own that); a visual
form designer (the editors are the generated ones, spec p2/19); a per-key encrypted value (R37
shows the one-field-per-protection-class answer); computing a set from a formula; inheritance
between *selectors* (a country set inheriting a region's) beyond the tenant default (R12).

**Gate suites moved:** none. Black-box cases in `acceptance/automation/tests/defined-fields.spec.ts` and
`acceptance/ui/tests/defined-values.spec.ts`.

## 2. Behavior

### The definition collections

| # | Rule |
|---|---|
| R1 | **`field-definition-sets`** is a system collection (`kind: data`, table `field_definition_set`, `idPrefix` `fds`, spec p10/09; `treeScope: node`, `treeReads: down`; not in the config tree, but exportable as seed records, R38). Attributes: `field` (`LOOKUP` to `fields`, required, immutable: the `DEFINED_VALUES` field it serves; `onDelete: restrict`), `selector` (JSON object, string values only, default `{}`, immutable), `effectiveFrom` (DATE, required, immutable once published), `effectiveTo` (DATE, optional), `version` (integer, platform-assigned, R6), `status` (`draft`, `published`, `retired`, default `draft`), `description`, `publishedAt`, `publishedBy` (audit). Write with `CUSTOMIZE_APPLICATION` (the permission that edits fields); read as R28. A system-collection hook, not a seal rule, applies R5 (spec p2/47 R2: a system collection takes no seal rule). |
| R2 | **`field-definitions`** is a system collection (`kind: data`, table `field_definition`, `idPrefix` `fdf`; a `MASTER_DETAIL` child of `field-definition-sets` through `set`, so it sits at its set's node, spec p9/03 R29). Attributes: `set` (required, immutable), `key` (`^[a-z][A-Za-z0-9_]{0,63}$`, unique in the set, immutable), `label` (string ≤ 200, or a `$message` key resolved by `ui-messages`, spec p2/44), `type` (a **field type key** of the catalog: R3), `required` (boolean, default false), `order` (integer), `group` (string ≤ 100, optional: a heading on the form), `helpText`, `defaultValue`, the **type rules** of the type's own entry (`minLength`, `maxLength`, `minValue`, `maxValue`, `pattern` as the `fields` collection spells them, spec p2/05), `options` (for a picklist type: 1–200 `{value, label, active}`, or `picklist` naming a `global-picklists` row, spec p2/15), `visibleWhen` and `requiredWhen` (R10), `readPermission` and `writePermission` (R27), `searchable` (boolean, R33), `filterable` (boolean, R34). Read as its set. |
| R3 | **Which types an item may take.** A scalar stored type with a value shape the JSON object can carry: `STRING`, `TEXT`, `INTEGER`, `LONG`, `DOUBLE`, `RATE`, `BOOLEAN`, `DATE`, `DATETIME`, `PICKLIST`, `MULTI_PICKLIST`, and the catalog entries over them (`EMAIL`, `PHONE`, `URL`, `PERCENT`, `EXTERNAL_ID`, tenant types over those). Refused with `400 definedItemType` at `/data/attributes/type`: a reference or master-detail (a value is not a record id), `UUID`, `vector`, `bytes`, `FORMULA`, `AUTO_NUMBER`, a rollup, a file or signature type, `MONEY` and `GEOLOCATION` (companions and nested objects, §4), and any type whose entry has `encrypted` or `classification: secret` (R37). The item stores no column: the type only decides coercion, type rules and the control. |
| R4 | **Limits.** At most `defined-fields.max-items-per-set` items per set (a setting, seeded default 200), `defined-fields.max-sets-per-field` sets per field (seeded 5000), `defined-fields.max-value-bytes` serialized `values` per record (seeded 65 536: `400 definedValuesTooLarge`). |
| R5 | **Publishing seals.** `draft` is freely editable, with its items. `draft → published` (the publish action, R6) makes the set, its selector and all its items **immutable**: any later write or delete of the set or an item answers `409 RECORD_SEALED` (the code spec p2/47 gives a sealed record) except the two allowed changes `effectiveTo` (set once, from empty to a date on or after `effectiveFrom`) and `status` `published → retired` (never back). A published set is never deleted (`409 IN_USE` while any record pins it, R16; `409 RECORD_SEALED` otherwise). A change of definition is a **new set** (R7), so a record's pin is always a set that still says exactly what it said when the record was written. |
| R6 | **Publish and version.** `POST /api/field-definition-sets/{id}/_publish` (a JSON:API action resource, as other `_` actions) checks the set, then in one transaction sets `status`, assigns `version` = 1 + the highest version of any set with the same `(field, selector)` (monotonic, gapless per key, never reused after a retire), stamps `publishedAt` and `publishedBy`, and emits one record event and one audit event `field-definition-set.published`. Checks, each a `409` with the set's pointer and a stable code, nothing written on failure: it has at least one item (`definedSetEmpty`); every item is valid (R3, a pattern compiles, an option list fits); no other published set of the same `(field, selector)` overlaps its period (R7); each item's `key` that is in the field's `filterKeys` has that key's declared type (R34, `definedKeyTypeConflict`); and every `visibleWhen`, `requiredWhen` names a key of the set (`400 reference`). |
| R7 | **One definition per period.** For one `(field, selector)`, published sets do not overlap in time: a range key (spec p2/48) on `(field, selector-hash)` over `[effectiveFrom, effectiveTo]` is installed on `field_definition_set` by the core package (`DATE` closed range: a set ending 2026-12-31 and one starting 2027-01-01 do not overlap). `409 RANGE_OVERLAP` answers a second set with an overlapping period. A draft that overlaps is allowed; its publish is refused (R6). A new version of the same rules for the same period is made by ending the old set first (the one allowed change of R5), then publishing the new one. Range keys are built (spec p2/48; p10/03 C6 lets a package declare `rangeKeys`), so there is no advisory-lock fallback. |
| R8 | **Config-as-code form.** The two collections are data, not config, but travel as **seed records** in a bundle (spec p2/36 R13: `seed/field-definition-sets/<key>.json` with relationships by seed key), one file per published set and its items; seed records are insert-only, which matches R5 (a new version is a new file). `kn config seed pull <collection> [--filter …]` (kn-cli, new, read-only) writes published sets as seed files from a live tenant, so a definitions repository and a tenant's data are one round trip. The seed key of a set is `<field>/<selector-hash>/<version>`; the id is derived (spec p2/36 R17). |

### The field type and the pin

| # | Rule |
|---|---|
| R9 | **The field.** A field of type `DEFINED_VALUES` is a catalog entry in the core package (`field-types.json`, storage `json`, `behavior: defined-values`; the `field-types` record gains the closed-enum attribute `behavior`, default `none`, the one place code recognises it, spec p2/05). Its `fieldTypeConfig` (spec p1/07) is `{"select": {<selector key>: <field name>}, "asOf": <field name>?, "fallback": "default"\|"none", "nodeInheritance": "nearest"\|"none", "filterKeys": [{key, type}], "revalidate": "manual"\|"onPublish"}`. `select` maps each selector key to a field of the same collection (a string, picklist, lookup display or code field, not protected); `asOf` is a `DATE` or `DATETIME` field of the collection (absent: the write's date in the tenant's zone, spec p2/16 C5); `fallback` default `default`, `nodeInheritance` default `none`, `revalidate` default `manual`. Checked on save (`400` at the attribute): the names exist, `select` has 1–4 keys, `filterKeys` ≤ 8 (R34), and a field a config names cannot be deleted (`409 IN_USE`). A collection may hold several `DEFINED_VALUES` fields (R37). |
| R10 | **A type rule.** Whatever the set, the value is an object with exactly `values` (an object whose members are the item keys) and optionally `set` (a wire id of `field-definition-sets`); anything else is `400 type` at the field (`{"type":"object","required":["values"],"additionalProperties":false}` as the entry's `schema`, spec p2/05, checked by the one JSON Schema checker, D16). `null` is allowed unless the field is `required`. |
| R11 | **Resolution.** On create, and on update when the **selector inputs changed** (any `select` field or the `asOf` field), the server resolves one published set: the `(field, selector)` with `selector` equal to `{<key>: <string value of the record's field>}` for every `select` key (a null input means no value: no exact match), with `effectiveFrom ≤ asOf` and (`effectiveTo` empty or `≥ asOf`). If none and `fallback: default`, the same with selector `{}`. If more than one **node** holds a candidate (`nodeInheritance: nearest`, spec p9/03: the candidate sets sit at nodes), the one at the **nearest ancestor-or-self of the record's node** wins (closure depth), read as the platform; with `none` only the root's sets (`orgNode` = the tenant's root) count. No set at all: `400 definedNoSet` at the field when `values` is non-empty or the field is required; an empty `values` with no set is stored as `null`. |
| R12 | **Why no selector inheritance.** A tenant default (`{}`) is the only fallback between selectors. A country set that should include a regional set's items is authored as a copy (a bundle seed does it), so the set a record pinned is complete and self-describing. |
| R13 | **The pin is the server's.** A client may send `set`; it must equal the set the server resolved (or, on an update that did not change the selector inputs, the record's current pin), else `400 definedSetMismatch` at `/data/attributes/<f>/set`. A client that omits it gets the resolved one echoed. A client cannot choose an older set to write against: backdating is `asOf`, an ordinary field. |
| R14 | **An update that changes no selector input** keeps the pin and validates the new `values` against the pinned set, **even if the set has since been retired or a newer one published** (R5: the pinned set still says what it said). A write is never refused because a newer set exists. |
| R15 | **An update that changes a selector input** (the country changes) re-resolves, re-pins and validates **every** value against the new set: a key the new set lacks is `400 definedKeyUnknown` (the client must send the whole `values`), so a value never survives into a set that does not define it. |
| R16 | **A set cannot be deleted while a record pins it.** `409 IN_USE`, `meta.dependants` `{type: <collection>, key: <id>, path: "/<field>/set"}`, found by the field's expression index on `set` (R34's DDL op also creates `(<f>->>'set')`). Records of a **sealed** collection (spec p2/47) pin as any other. |

### Validation

| # | Rule |
|---|---|
| R17 | **Every value is validated as a field of its item's type**, in the write pipeline's validation stage, after the field's own type rule (R10) and before the validation rules (spec p2/26): coercion (a numeric string for an `INTEGER` item), the type's entry rules (`EMAIL`'s pattern), the item's own rules (`required`, `minLength`, `maxLength`, `minValue`, `maxValue`, `pattern`, options), through the same code a column field uses (`core_metadata::validate`), so there is one definition of `INTEGER`. The stored value is the coerced one. |
| R18 | **Errors are per key**, in the standard error array, each with `source.pointer` `/data/attributes/<f>/values/<key>` and the code a column field of that type gives for that failure (`required`, `type`, `pattern`, `minLength`, `maxLength`, `minValue`, `maxValue`, `picklist`): one entry per failing key, never stopping at the first (spec p1/08 R-validation). New codes: `definedKeyUnknown` (a key the set does not define), `definedNoSet`, `definedSetMismatch`, `definedValuesTooLarge` (all `400`). |
| R19 | **Required and conditions.** A key is **required** when its item has `required: true`, or its `requiredWhen` holds. `requiredWhen` and `visibleWhen` are the same structured condition, data not a formula: `{"key": <another item's key>, "op": "eq"\|"neq"\|"in"\|"notNull", "value": …}` (or an `all`/`any` list of up to 5), evaluated on the submitted `values` with the item's own type. A key whose `visibleWhen` is false **may not be sent** (`400 definedKeyUnknown`, detail "not applicable") and is dropped from the stored object on a change that makes it false. The same evaluation runs in kn-ui-core (R36); the server is the authority. |
| R20 | **Defaults.** On create, a missing key whose item has a `defaultValue` takes it (coerced); an update never applies a default. |
| R21 | **Validation rules, formulas and derived values.** A validation rule (spec p2/26) and a formula (spec p2/16) read a defined value as `<field>.values.<key>` through the opaque-JSON accessor those languages have for `JSON`; they never see a key the caller may not read (R27). To confirm: the accessor's exact spelling in `core-formula` (the spec p2/16 language treats JSON as opaque and offers no member access today; if none is added, R21 reduces to "rules see the whole object"). A rollup or a derived field over a defined value is out of this slice. |
| R22 | **Bulk, import and flows** write the field through the same pipeline: a bulk row, a flow record tool and a module write validate and pin as a request does, and a row's failure carries R18's pointers (spec p6/09 row failures). |

### Security

| # | Rule |
|---|---|
| R23 | **The field's own grants apply first.** The profile's field permission on the `DEFINED_VALUES` field (spec p2/24) gates the whole value: no read grant, the field is absent from the response and refused in a filter, sort or sparse fieldset as any hidden field; no write grant, a write of it is refused as any field write is (`403`, atomic, spec p2/24). Per-key gates below only **narrow** that. |
| R24 | **Per-key permissions are catalog permission names.** An item's `readPermission` and `writePermission` name entries of the `permissions` catalog (spec p2/04; `x-kn-ref` to `permissions`, `onDelete: restrict`); absent: the field's own grant is the gate. A caller whose profile does not hold the named system permission cannot read (resp. write) that key. This is data: a tenant adds a permission to the catalog and names it, with no code. |
| R25 | **Reads omit, they never null.** A response, an include, a list, `_history`, `_diff`, a search hit, an export, a realtime frame, a flow's record tool result and an MCP result carry only the keys the caller may read; the object keeps `set`. A key the caller may not read is absent as if the set did not define it. The unreadable key is **not** consulted by `ETag` computation differently: the ETag is over the stored value (a caller who cannot read a key can still tell the record changed, as for any hidden field today). |
| R26 | **Writes refuse, atomically.** A write that sends a key the caller may not write answers `403 FORBIDDEN` (the code `FORBIDDEN` spec p2/24 uses for a refused field write: errors.yaml has no `FIELD_FORBIDDEN`), `source.pointer` at the key, and writes nothing, whether the value is changed or not (spec p2/24: a refused field is refused even when equal). An update that **omits** an unwritable key keeps it as stored: a caller's `PATCH` carries the whole `values` object they may write, and the server merges the keys they cannot read back from the stored value before validating (so a caller cannot erase a key by being unable to see it). |
| R27 | **Filter, sort, search and aggregate** see only keys the caller may read (R25): `filter[<f>.<key>]` on a key the caller may not read answers `400 INVALID_QUERY` as an unknown field does, never "no match". |
| R28 | **The sets are readable by those who need them.** `field-definition-sets` and `field-definitions` are read through a **typed scope** (as spec p3/11 C13): a caller who may read the `DEFINED_VALUES` field reads the sets of that field (the item rows filtered by R25's per-key read, and by `status: published`; a draft only by `CUSTOMIZE_APPLICATION`); `VIEW_SETUP` reads everything. Nobody reads a set of a field they cannot read. |
| R29 | **Authoring is setup-grade.** `CUSTOMIZE_APPLICATION` writes sets and items; `MODIFY_ALL_DATA` does not. Each write is audited (spec p2/11: `field-definition-set.created`, `.published`, `.retired`, `field-definition.created`, `.updated`, `.deleted`), naming the field, selector and version. A set's items are not editable after publish (R5), so the audit trail of a definition is its sets. |
| R30 | **Tenant isolation and tree.** Both collections are tenant tables with the usual policies and `org_node_reach` (spec p9/03 R7). Resolution (R11) reads candidate sets **as the platform** inside the writer's `TenantTx` (a root-labelled read listed in the scan test with its reason: "resolve a definition set by selector"), and only ever returns a set of the writer's tenant; the set's node is not a reach check on the writer (a worker at node A pins a set authored at an ancestor). A node admin (spec p9/07) writes sets only within reach. |
| R31 | **Sealed and approved records.** A record locked by a pending approval or sealed by a seal rule refuses a `values` change as it refuses any field change (spec p3/11, p2/47). |
| R37 | **No per-key encryption.** An item cannot be encrypted, protected or classified secret (R3). A collection that needs protected and unprotected dynamic values holds **two** `DEFINED_VALUES` fields, one `encrypted` (spec p2/21: the whole value is encrypted at rest, omitted from events, not filterable or searchable) and one plain; their sets are separate. |

### History, search, filter, rendering

| # | Rule |
|---|---|
| R32 | **History.** With `trackHistory`, a version's `snapshot` holds the whole field value, pin included (spec p2/30: `{field key: value}`), and `changedFields` lists the field. `_diff` and the history UI expand the object per key: `meta.keys` names the keys whose value or presence changed, and a key the reader may not read is omitted from the diff (R25). `_revert` to a version restores its `values` **and its pin**, revalidated against that pinned set (R14), so a revert to a record written under a retired set succeeds. |
| R33 | **Search.** An item with `searchable: true` adds its value's text to the record's search document (spec p2/32 R5: indexed when searchable), under the field; a retired or newer set changes nothing about already indexed values; a reindex (spec p2/32 R10) rebuilds from stored values with each record's pinned set. A key the indexer's reader could not read is never indexed (the index is built as the platform and each hit is filtered by the caller's read before the label is served, as for any field). To confirm: that the indexer can take a computed text per record; if not, `searchable` items are indexed by a record-event consumer. |
| R34 | **Filter and sort.** The field's `filterKeys` (R9) name up to 8 keys with a declared type; for each, `filter[<f>.<key>][<op>]` and `sort=<f>.<key>` work with the operators of that type (spec p1/08 R14a), compiled to `(<f> #>> '{values,<key>}')` cast to the type, and a DDL operation `CreateExpressionIndex` / `DropExpressionIndex` in kn-db's DDL session creates the expression index with the field (and always the index on `(<f> ->> 'set')` for R16). A key outside `filterKeys` is `400 INVALID_QUERY`. Every item of that key in every set must have the declared type (R6 checks it), because the cast must hold for any stored value. Existing records whose value fails the cast cannot exist (R17). |
| R35 | **Resolution API.** `GET /api/<collection>/_defined-fields/<field>` with `select[<key>]=<value>` (one per selector key), `asOf=<date>` and `orgNode` (a relationship id, default the caller's node) answers the resolved set as a JSON:API `field-definition-sets` resource with its `field-definitions` included, filtered by R25/R28 for the caller, `404` when no set resolves (`definedNoSet` in `meta.code`). It is the only way a client learns which keys a **new** record takes; for an existing record the client reads its pinned set (`GET /api/field-definition-sets/<pin>?include=items`). Same resolution code as R11; `x-kn-tree: {scope: reach}`. |
| R36 | **Rendering.** `kn-ui-core` gains the control `kn.defined-values` (spec p2/44–45, in the render tree the web, the Apple and any renderer share): given the field, it asks R35 (or reads the pin), draws each visible item as the control its type uses elsewhere (a `DATE` item is the date control, a picklist item the select), in `group` and `order`, with required markers, `helpText` and the item's `label`, and re-evaluates `visibleWhen` and `requiredWhen` on each change. It sends the whole `values`, never the pin. The record page puts it where the layout places the field (spec p2/34); a read-only display shows labels and formatted values. Client checks are the same rules as R17 and R19 (one Rust implementation in kn-ui-core, as p2/46 R48 requires), advisory: the server decides. |
| R38 | **Seeds.** See R8. A bundle install creates the sets in `published` state only through the seed path (a seed record may carry `status: published`; the publish checks of R6 run on install, and a failure fails the seed as spec p2/36 R16 describes). |

### Re-validation

| # | Rule |
|---|---|
| R39 | **Publishing a new set moves no record** (R14). Records move by a **re-validation**: `POST /api/defined-value-revalidations` (a JSON:API job resource, spec p3/01 jobs) with `field` (the `DEFINED_VALUES` field), optional `selector` (limit to records with it) and `dryRun` (default `true`). The job selects records of the field whose pin is not the set R11 would resolve **now**, re-resolves, validates every stored value against that set (R17), and: **passes** are re-pinned in a write through the pipeline (changeSource `revalidation`, history and events as any write, `If-Match` not required because the job is the writer); **failures** are not written and are recorded as rows of the log collection `defined-value-revalidation-results` (`idPrefix` `dvr`: `run`, `record` (polymorphic), `fromSet`, `toSet`, `errors` JSON in R18's shape). With `dryRun`, nothing is written and counts are reported (`meta.pass`, `meta.fail`). It runs in each record's `TenantTx` at the record's own node, batched, bounded (`defined-fields.revalidate.batch`, seeded 500; timeouts as any job). Needs `CUSTOMIZE_APPLICATION` and the field's write grant. |
| R40 | **`revalidate: onPublish`** (R9, default `manual`) starts a real (non-dry) re-validation for the field's affected records when a set is published, from the publish transaction's outbox event. Off by default: a silent mass write on publish is a product choice (§5 Q3). |
| R41 | **Set deletion and field changes.** A set that no record pins and that is `draft` is deletable. A `DEFINED_VALUES` field cannot change its type or be deleted while any set or record uses it (`409 IN_USE`; spec p2/07 C9). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A new field type with a pinned definition version.** | yes | The job (§1): the version a record was checked against is data on the record. |
| C2 | **Definitions are system data collections, not config types.** | yes | Thousands of per-selector, per-period, versioned sets would bloat the config tree and every plan (spec p2/20 exports every item); data scales and seeds ship them (R8). §5 Q1. |
| C3 | **The field-types catalog gains the closed attribute `behavior`.** | no | Code recognises one named behaviour; everything a tenant chooses stays in data (rule 1). |
| C4 | **A published set is immutable; changing it is a new version.** | yes | R5: a pin must keep its meaning. |
| C5 | **Per-key permissions use catalog permission names.** | yes | R24: data, extensible without code. |
| C6 | **A kn-db DDL operation for expression indexes** (`CreateExpressionIndex`, `DropExpressionIndex`). | no | R34: a typed filter on a key needs an index the unique/range ops cannot make. |
| C7 | **One validator for column fields and defined values.** | no | R17: `core_metadata::validate` is called per item. |
| C8 | **New error codes** `definedKeyUnknown`, `definedNoSet`, `definedSetMismatch`, `definedValuesTooLarge`, `definedItemType`, `definedSetEmpty`, `definedKeyTypeConflict`. New settings `defined-fields.*` (R4, R39). | yes | One code per refusal a client can act on. |

## 4. Not ported

Nothing. There is no reference behavior. Three jobs this does *not* take on: values that are
themselves records (a reference item: use a real collection), nested or repeating groups of values
(an item is a scalar; a repeating group is a child collection), and money and geolocation items,
which carry companions (spec p2/05) and wait for a later slice (p10/03 built `MONEY`).

## 5. Open questions

For Craig. Each has my recommendation.

1. **Definitions as data or as config types?** C2 makes them data with seed export. A config type
   (`field-definition-sets` in the tree) would give git review, plan and apply, and history for
   free, at the cost of the tree's size and a slower authoring loop for a knowledge-base process
   that writes many sets. *Recommend data* with the seed round trip (R8). If the sets are few and
   reviewed by people, make the sets config in a later slice: the field type does not change.
2. **Selector shape.** R11 matches one set by **exact** selector with a tenant default. A tenant
   with a two-level rule (a country, and a state within it) uses a two-key selector. *Recommend
   as written*; selector inheritance (R12) makes a set's content depend on other sets, which
   breaks "the pinned set says what it said".
3. **Re-validate on publish?** R40 makes it opt-in. *Recommend manual*: a new rule that makes
   existing records invalid should be visible (a dry run's counts) before anything writes.
4. **Per-key encryption.** R37 offers one encrypted field and one plain one. *Recommend that*:
   per-key encryption would put keys in a second column with its own key rotation, for a case
   two fields cover.
5. **Item types beyond scalars.** R3 refuses `MONEY`, `GEOLOCATION` and references.
   *Recommend refusing* in v1; add `MONEY` items later.
6. **`filterKeys` declared on the field.** R34 needs the filtered keys known in advance so an index
   exists. *Recommend as written*: an unindexed filter over a tenant's largest collection is an
   outage, and a declared key is one line of config.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3, R4 | `defined-fields.spec.ts › a set and its items are checked on save: types, keys, limits`; `core_catalogs::defined::tests::allowed_item_types` | black-box; unit |
| R5 | `defined-fields.spec.ts › a published set is sealed except its end date and retire`; `› a pinned set cannot be deleted` | black-box |
| R6 | `defined-fields.spec.ts › publish assigns the next version and refuses an empty or inconsistent set`; `core_metadata::defined::tests::versions_are_monotonic_per_key` | black-box; unit |
| R7 | `defined-fields.spec.ts › two published sets of one key cannot overlap in time`; `records_it::defined_fields::overlap_race_one_publishes` | black-box; DB test |
| R8, R38 | `acceptance/config › a bundle installs published sets from seed; a second apply plans empty`; `kn-cli config seed pull` golden test | black-box; unit |
| R9, R10 | `defined-fields.spec.ts › the field's config is checked; a collection holds two such fields`; `core_catalogs::field_types::tests::behavior_is_a_closed_enum` | black-box; unit |
| R11 | `defined-fields.spec.ts › the set is resolved by selector and date; the default set is the fallback; none is 400 definedNoSet`; `core_metadata::defined::tests::resolution_order` | black-box; unit |
| R11 | `defined-fields.spec.ts › the nearest ancestor's set wins under nodeInheritance` (needs an org tree) | black-box |
| R13 | `defined-fields.spec.ts › the client cannot choose the pin (400 definedSetMismatch)` | black-box |
| R14 | `defined-fields.spec.ts › an update validates against the pinned set after a newer one is published` | black-box |
| R15 | `defined-fields.spec.ts › changing the country re-pins and refuses keys the new set lacks` | black-box |
| R16 | `defined-fields.spec.ts › a pinned set reports its dependants on delete` | black-box |
| R17, R18 | `defined-fields.spec.ts › each value is validated as its type; one entry per failing key with its pointer`; `core_metadata::validate::tests::defined_item_uses_the_column_validator` | black-box; unit |
| R19 | `defined-fields.spec.ts › requiredWhen and visibleWhen; a hidden key is refused`; `kn_ui_core::defined::tests::conditions_match_the_server_vectors` (shared vectors) | black-box; unit |
| R20 | `defined-fields.spec.ts › defaults apply on create only` | black-box |
| R21 | `core_formula::tests::json_member_access_on_defined_values` (to confirm) | unit |
| R22 | `acceptance/automation › bulk-jobs.spec.ts › a bulk row validates defined values`; `flows.spec.ts › the record tool pins` | black-box |
| R23 | `defined-fields.spec.ts › field grants gate the whole value` | black-box (member token) |
| R24, R25, R26 | `defined-fields.spec.ts › a key's read and write permissions omit and refuse`; `› an update by a caller who cannot see a key keeps it`; `core_authz::defined::tests::merge_back_unreadable_keys` | black-box (member token); unit |
| R27 | `defined-fields.spec.ts › an unreadable key is not filterable` | black-box |
| R28 | `defined-fields.spec.ts › sets are read by readers of the field; a draft only by an author` | black-box |
| R29 | `core_authz::audit::tests::definition_writes_emit_security_events` | unit |
| R30 | `defined-fields.spec.ts › another tenant's set is never resolved`; `scans::root_bindings` lists the resolution read | black-box; scan |
| R31 | `defined-fields.spec.ts › a record locked by an approval refuses a values change` | black-box |
| R32 | `record-history.spec.ts › defined values: snapshot, per-key diff, revert to a retired set` | black-box |
| R33 | `search.spec.ts › a searchable defined key is found; an unreadable one is not` | black-box |
| R34 | `defined-fields.spec.ts › filter and sort on a declared key; an undeclared key is 400`; `kn_db::ddl::tests::expression_index_names_and_golden_sql` | black-box; kn-sdk-rust unit |
| R35 | `defined-fields.spec.ts › the resolution route answers the set an author sees`; `› none resolves is 404` | black-box |
| R36 | `kn_ui_core::defined::tests::render_tree_per_type_group_order`; `acceptance/ui › defined-values.spec.ts › the form follows the country` | unit; browser |
| R37 | `defined-fields.spec.ts › an encrypted defined field is not filterable`; `› an item cannot be encrypted` | black-box |
| R39 | `defined-fields.spec.ts › a dry run counts; a real run re-pins passes and logs failures`; `core_jobs::revalidate::tests::batches_and_resumes` | black-box; unit |
| R40 | `defined-fields.spec.ts › revalidate onPublish runs after publish` | black-box |
| R41 | `defined-fields.spec.ts › a defined field cannot be deleted while used` | black-box |
| C8 | `errors.yaml` entries; settings seed test | protocol job; unit |

Every rule and change above has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/metadata/defined-values.v1.schema.json` (the value, the field config, the item
conditions), `schemas/metadata/field-type.v1.schema.json` (`behavior`), `field-definition-set.v1`
and `field-definition.v1`, `defined-value-revalidation.v1`; OpenAPI for the two collections, the
publish action, the resolution route and the job resource (`x-kn-tree` tags per spec p9/04);
`errors.yaml` (C8); `schemas/ui` (the control's props); generated types (`pnpm generate`,
`kn-sdk-web/packages/sdk/src/generated/core.ts`). kn-core: a migration for the three tables and
their policies and the range key (R7), the core package collections and the `DEFINED_VALUES` entry,
`core-metadata` (`validate.rs`, a `defined.rs` module), `core-authz` (field access, per-key gate),
`core-query` (the path filter, the typed scope of R28), `core-search` (R33), `core-jobs` (R39), the
settings seed, `.github/security-paths.yaml` (the two collection files, `defined.rs`, the DDL op).
kn-sdk-rust: `kn-db` (`ddl.rs`). kn-ui-core and `@kn/blocks`: the control and its shared rule
vectors. kn-cli: `config seed pull`.

## 8. Docs to update

`kn-core/docs/field-types.md` (the new entry and `behavior`), `schema.md`, `system-collections.md`
(generated), `authorization.md` (per-key gates), `query.md` (`filter[<f>.<key>]`), `errors.md`,
`events.md`; `kn-core/CLAUDE.md` package map; `kn-protocol/README.md`; `docs/config-repo.md` (the
seed round trip, a worked country example); the UI controls catalog (spec p2/44–45 tables) and
`kn-ui-core/CLAUDE.md`; `inventory/features.yaml` (the two rows); `specs/p10/README.md` index; this
status line. A **security PR** (per-key gate, the DDL op), so it waits for Craig's review.

## Implementation outcomes

Resolved "to confirm" items and decisions taken (open questions follow the recommendations: definitions
as data, exact-selector matching, no revalidate on publish, no per-key encryption, scalar item types
only, declared filter keys):

- **R21 (formula access).** `core-formula` has no member access on a JSON value and none is added: a
  validation rule or formula sees the whole `values` object as opaque JSON, as for any `JSON` field.
- **R26 (refusal code).** `403 FORBIDDEN` (spec p2/24), pointer at the key; there is no
  `FIELD_FORBIDDEN`.
- **R33 (search).** `core-search`'s indexer reads one column per field (`indexer::columns`,
  `rows_of`) and cannot take a per-record text. `searchable` keys are served by
  `core_metadata::defined::search_text`, which the indexer's row builder calls for a
  `DEFINED_VALUES` column once the pinned set is loaded.
- **R7 (range key).** p2/48 range keys are built; the advisory-lock fallback is dropped.
- **R3 / R18.** The types are `RATE` (not `DECIMAL`, which does not exist) and `MONEY` (replaced
  `CURRENCY`). A missing required key answers the column validator's `nullable`, not `required`.
- **`AUTO_NUMBER`** is refused as an item type by name (`defined::PLATFORM_ASSIGNED`): its value is
  platform-assigned.
- **R2 attribute name.** An item's type attribute is `itemType`: `type` is a reserved attribute name.
  Set `selectorHash` is a platform-maintained attribute; the natural key of a set is
  `(field, selectorHash, version)`.
- **R7 (deviation).** The period constraint is a partial exclusion constraint
  `field_definition_set_period WHERE status <> 'draft'` in migration 0330, not a package range key:
  a range key would refuse overlapping drafts, which R7 allows. Mapping its `23P01` to
  `409 RANGE_OVERLAP` is not built.
- **R6.** Publishing is a write of `status: published` (the validator runs the checks, a pre-store
  hook takes the version and stamps); the `_publish` route is a thin caller, not built.
- **Write stage (R11, R13-R15).** `core_metadata::defined_write::stage` runs as stage 7b, after the column
  checks, for every writer (it is the pipeline's). The set is the exact `(field, selector-hash)`, then the
  tenant default; the nearest node under `nodeInheritance: nearest`, else only the root's sets; `asOf` is the
  field named by the config, else the write's date in UTC (the tenant zone of p2/16 C5 is not read here).
  The candidates are read in the writer's own `TenantTx`: `treeReads: down` already lets a record at a node
  read the sets of its ancestors, so no root-labelled read was needed. A client `set` that is not the resolved
  one is `400 definedSetMismatch` at `/<f>/set`. A write that changes no selector input keeps the pin; one that
  changes an input judges the stored `values` when the body has none.
- **R26 refusal.** A key the caller may not write is `403 FORBIDDEN` with `meta.pointer` at the key (the
  `WriteError::Denied` shape), atomic; an update merges the unreadable stored keys back before judging.
- **R25 (read omission).** The access stage (`core_authz::defined_read::with_denials`) adds to the caller's
  `ReadScope` the keys any definition of the field gates by a read permission the caller lacks (an upper
  bound across the field's sets: a key a set gates is never served; a same-named key of another set is
  hidden from a caller who lacks the permission there). `Projection::resource_with_formula_scope` and the
  engine's `history`, `version`, `diff` apply it. Realtime frames carry no record data (p2/02 C2) and a
  defined field is not a search-hit label, so there is nothing to omit there; search never indexes a key
  with a `readPermission` (R33).
- **R4 (limits).** `defined-fields.max-items-per-set`, `max-sets-per-field`, `max-value-bytes` and
  `revalidate.batch` are seeded settings (namespace `defined-fields`); the constants in `defined_sets.rs` are
  the fallback when no settings are wired.
- **R5 (deletes).** A published or retired set, and the items of one, are refused `409 RECORD_SEALED` on
  delete (`DeleteGuard`); when a record pins the set the answer is `409 IN_USE` with `meta.dependants`
  (`{type: <collection>, key: <id>, path: /<f>/set}`, up to 50) from a scan of the user table by
  `(<f> ->> 'set')` (R16). R41: a `DEFINED_VALUES` field with any set is `409 IN_USE` on delete
  (`defined_sets::FieldGuard`).
- **R7 (error).** `23P01` of `field_definition_set_period` maps to `409 RANGE_OVERLAP` at `effectiveFrom`
  (and `effectiveTo` when sent), in `core_query::engine`.
- **R6 / R35 (routes).** `POST /{slug}/api/field-definition-sets/{id}/_publish` calls the generic update of
  `status: published` as the caller (`kn-core::defined_fields`); `GET /{slug}/api/{collection}/_defined-fields/{field}`
  resolves with `select[<name>]` (a new `select` query family in kn-jsonapi), `asOf`, `orgNode`; a draft is served
  to a holder of `CUSTOMIZE_APPLICATION` only. The collection `field-definition-sets` is a reserved segment.
- **R29 (audit).** `defined_sets::Audit` (effect and delete guard) enqueues the six events in the write's
  transaction; the catalog, yaml, JSON seed and kn-audit typed details carry them.
- **R34 (filter and sort).** `filterKeys` in the field config gives `filter[<f>.<key>]` and `sort=<f>.<key>`,
  compiled to `(<f> #>> '{values,<key>}')` with the type's cast; `DATE` and `DATETIME` keys are compared as ISO
  text because a cast to `date` is not immutable and an expression index cannot hold it. The expression index is
  `kn_db::DdlOp::CreateExpressionIndex` (names `ex_<table>_<column>_<hash>`), planned with the field and found
  by reconcile; adding a `filterKeys` entry to an existing field relies on reconcile to create the index.
  Cursor pages stay `createdAt`/`id` only, so a sort on a key takes number pages.
- **R37 (encrypted pins).** The defined-values write stage resolves and validates the pin before
  sealing a protected field. Updates open the previous encrypted value inside that stage to
  preserve the pin and unreadable keys. Response projection applies the key permissions after
  opening the field. The hook and formula paths receive only their admitted inputs.
- **R39 / R40 (re-validation, simplified).** `POST /{slug}/api/defined-value-revalidations`
  (`kn-core::defined_fields::revalidate`) is one bounded synchronous run, not a queued job: attributes
  `collection`, `field`, `dryRun` (default `true`), `after`; up to `defined-fields.revalidate.batch`
  records in id order, each in a savepoint of the call's transaction as the caller, with
  `Request::revalidating()` making the write stage re-resolve and re-pin. A record already on its resolved
  set is rolled back (`meta.unchanged`); a pass is kept; a failure is rolled back and listed in
  `meta.failures` (50 at most); `meta.next` is the cursor. A dry run rolls everything back. Not built: the
  `defined-value-revalidation-results` log collection (failures are returned, not stored), the job-queue
  resource and resume, the `revalidation` history source, and the per-record node transaction (the run uses the
  caller's bound node). `onPublish` runs one real bounded run after the publish route's write has committed
  (`revalidate::after_publish`), not from the outbox event; a failure there is logged.
- **R39 (stored failures, built 2026-12-16).** A real run writes one row of `defined-value-revalidation-results`
  (migration 0390: `run` is the request id, `recordCollection`, `record`, `field`, `fromSet`, `errors` in the
  write's error shape; `toSet` is not filled, the stage's refusal names no set) per failed record, after the
  record's savepoint rolled back, in the call's transaction at the record's own node (`org_node_id` read with the
  id). A dry run stores nothing. The collection is a read-only log (`readOnly`, `403 READ_ONLY_COLLECTION`),
  node-scoped like its records. A re-pin is `ChangeSource::Revalidation` (`REVALIDATION` in `changeSource`, the
  caller's bindings and rules still run), set by `Request::revalidating`. Still not built: the job-queue resource
  and its resume, and the per-record `TenantTx` at each record's node (the run uses the caller's bound node).
- **R40.** `onPublish` is tested end to end (`records_it::defined_fields::on_publish_revalidates_the_records`).
- **R34 (index on an existing field).** Adding a `filterKeys` entry to an existing field creates its expression
  index by reconcile: `core_storage::reconcile::tests::a_filter_key_added_to_an_existing_field_creates_its_index`.
- **R35 (`select[<key>]`).** The family is tested in kn-jsonapi
  (`negotiate::tests::select_is_a_family_one_parameter_per_key`).
- **R36 (control, state mode, built 2026-12-16).** `kn.defined-values` (kn-ui-core `models/defined_values.rs`,
  descriptor and `DefinedValues` in `@kn/blocks`, drawn by the view app too) takes the resolved set as its
  `definition` prop (the `_defined-fields` document, from a view source; null: "no set applies") and writes the
  whole `values` to the object state entry its `state` prop names, never the pin. It draws each visible item as
  the control its type uses (`text`, `textarea`, `integer`, `number`, `toggle`, `date`, `datetime`, `select`,
  `multiselect`) in `group`, `order`, `key`; evaluates `visibleWhen` and `requiredWhen` on every change and drops
  a key that stops applying; with `showErrors` it shows the client's copy of R17's checks (required, type,
  length, pattern, range, options), advisory. The client rules are a small Rust copy in kn-ui-core: core-metadata
  is not a dependency of the wasm core (p2/46 R48 keeps the rules in one core, which for this control means one
  copy in kn-ui-core, tested against the same cases as the server's). Tests:
  `defined_values::tests::{render_tree_per_type_group_order, conditions_hide_drop_and_require,
  rules_are_checked_per_type}`, `DefinedValues.test.tsx`. Not built: the form-field mode (a `field` prop inside
  `kn.record-form`, which asks the resolution route by the record's selector fields and re-asks on a change) and
  the read-only display of a record page; both need a read the form owns.
- **R8 (`kelta config seed pull`, built 2026-12-16).** `kelta config seed pull <collection> [--filter n=v]
  [--out dir]` (kn-cli, read-only, never overwrites) writes the published and retired rows of
  `field-definition-sets` and their items as `seed/<collection>/<key>.json` (`{key, attributes, relationships}`).
  A seed key is `[a-z0-9][a-z0-9_-]*` (p2/36 R13), so the spec's `<field>/<selector-hash>/<version>` is
  `<collection>-<field>-<selector-hash>-v<version>` with an upper-case letter written `_x` and `_` written `__`;
  an item's key is `<set key>-<item key>`. The set's `field` relationship names the `fields` row as
  `<collection>.<field>`. Test: `kn-cli/src/commands/config/seed.test.ts`.
- **R38 (not built).** Installing such a seed needs the seed path to create a set as a draft, its items, then
  publish it (the set's own hook refuses a set created as `published`, R6), and a seed key for a `fields` row.
  Open: the bundle's seed record has no way to say "publish after the items"; the recommendation is a seed
  attribute `meta.after: {status: published}` for a collection that declares a publish step, which needs p2/36's
  agreement. Until then a pulled seed documents the definitions but does not install them.
