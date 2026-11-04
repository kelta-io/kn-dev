# Config type schemas

Conventions for the JSON Schema of every config type (kn-dev spec
[p2/08](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/08-config-schemas-graph.md)). A
config type is a system collection with `kind: "config"` and `tenancy: "tenant"`; a config item
is one of its rows in one tenant. kn-core generates one schema per type from its collection
definition. That schema is the one source for the write validator, the admin editor, the config
tree's file format, the MCP and CLI descriptors, the `@kn/sdk` types and the dependency graph.

| File | What |
|---|---|
| `config-type-schema.v1.schema.json` | The meta-schema: what a generated config type schema may contain. Its `examples` are two generated schemas |
| `config-graph.v1.schema.json` | The config read API's JSON:API documents (spec p2/40 S4–S6, S9): the `config-graphs` singleton (root), the dependants and dependencies collections, the `config-types` and `config-items` resources, provenance, node, edge |
| `config-record.v1.schema.json` | P2/19 stable type-qualified current record projections and create/replace-editable-domain documents; schema validity does not establish authorization |
| `config-field-change.v1.schema.json` | P2/19 current-authorized historical difference with closed explicit presence; absent and present-null differ. Wire shape only; editor/history runtime and current projection are still pending |
| `canonical-vectors.json` | Test vectors of the canonical serialization (compact and pretty) |
| `types/<type>.v<N>.schema.json` | The generated schema of each core config type (added when kn-core builds slice p2/08; kn-core's test fails when one differs from the generator's output) |

## The item form

An item outside the database (the items API, a config-tree file, a bundle, a plan) is its
**item form**:

1. Attributes only: no `id`, `type`, `tenantId`, `relationships` or JSON:API wrapper.
2. Left out: the four audit fields, every system-maintained (`readOnly`) and derived
   (`x-kn-derived`) value. A config type has no server-only field, so no secret is ever in an
   item.
3. A reference holds its target's **natural key**, never a UUID.
4. A `null` attribute is left out; a `null` inside a JSON value is kept.
5. Explicit values are kept, even when equal to the default.
6. It validates against its type's schema.

An item is addressed by `(type, natural key)`. The natural key is the `x-kn-natural-key` parts
joined by `x-kn-natural-key-separator`; a reference part contributes its target's key; an array
part is its elements sorted and joined by `,` (spec p1/03 R30). Keys are compared, never parsed.

## Schema shape

`$schema` 2020-12; `$id` `https://schemas.kelta.io/<repo>/…/<type>.v<N>.schema.json` (core:
`…/kn-protocol/schemas/config/types/<type>.v<N>.schema.json`); `title` and `description` from
the definition; `type: object`; `additionalProperties: false`; `required`; one property per
field; `readOnly: true` at the root when the API refuses writes. Field types map to JSON Schema
types (`STRING` → `string`, `INTEGER` / `LONG` → `integer` with their bounds, `DOUBLE` →
`number`, `BOOLEAN` → `boolean`, `DATE` / `DATETIME` → `string` with `format`, `JSON` → any
value or a `$ref`, `LOOKUP` / `MASTER_DETAIL` → `string` with `x-kn-ref`). Later field types map
through their storage type.

**Self-contained.** A schema embeds every kn-protocol schema its properties `$ref` under
`$defs`, keyed by file name without `.schema.json`, with its own `$id`; the `$ref` keeps the
`$id` URI. Any 2020-12 validator compiles a type's schema alone. Schemas reached through
`x-kn-schema-from` belong to the referenced row and are not embedded.

## The `x-kn-` vocabulary

Annotations only: none changes what validates. Any of them may appear at any depth, including
inside the embedded schemas. `validate.mjs` registers them with ajv.

| Keyword | Where | Value | Meaning |
|---|---|---|---|
| `x-kn-type` | root | type name | the config type |
| `x-kn-package` | root | `core`, `module:<id>` | the package that defines the type |
| `x-kn-natural-key` | root | field names | the natural key's parts |
| `x-kn-natural-key-separator` | root | string | joins the parts (always written) |
| `x-kn-display-field` | root | field name | the label field |
| `x-kn-personal` | root | field name | an item with a non-null value here is one user's: never in a config tree |
| `x-kn-order` | property | integer | the field's position in its definition (canonical serialization sorts keys) |
| `x-kn-field-type` | property | field-type key | the field-types catalog entry |
| `x-kn-ref` | string property or array items | `{type, by, scope, onDelete}`, optionally `within: "self"` | a reference: the natural key of an item of `type` (`scope: platform`: a platform row); `by: id` stored as its UUID, `by: key` stored as the key; `onDelete` `restrict` (a delete of the target answers `409 IN_USE`) or `cascade`. `within: "self"`: the value is only the last part of the target's key, the referencing item being the rest (a collection naming its own field, `<collection>.<value>`) |
| `x-kn-schema-from` | property | `{ref, pointer}` | the value validates against the schema at `pointer` in the row the sibling reference `ref` names |
| `x-kn-immutable` | property | `true` | refused if changed after create |
| `x-kn-unique` | property | `true` | unique within the type |
| `x-kn-derived` | property | `true` | computed from other attributes; never in the item form |
| `x-kn-env` | any property or subschema | `true` | environment-specific: the tree keeps it in the per-environment overlay |
| `x-kn-widget` | property | control key | an editor control other than the field type's renderer |
| `x-kn-check`, `x-kn-placeholder` | setting definition schemas | — | spec p1/04 (unchanged) |

Not keywords, on purpose:

- **Provenance** (`core`, `module:<id>`, `bundle:<name>`, `tenant`, `platform`) belongs to an
  item, not to a type: the items API and the graph serve it per item, with `modified`,
  `personal` and `inTree`.
- **Secret references** are `x-kn-ref` to the vault's `credentials` config type (Phase 3), `by:
  key`: the tree holds credentials by name, the secret stays in the vault.
- **Discriminators**: a reference whose target depends on a sibling value sits inside a
  `oneOf` / `if`-`then` branch; only the branches the value matches count.

## Canonical serialization

Keys sorted by Unicode code point at every level (not by UTF-16 unit), arrays in order, strings
escaped as Jackson does (`\"`, `\\`, `\b`, `\t`, `\n`, `\f`, `\r`, other control characters as
upper-case `\u00XX`, everything else as is, UTF-8), integers as digits, other numbers as Java's
`Double.toString` (`100.0`, `0.5`, `1.0E7`, `1.0E-4`). This is kn-core's `core_model::canonical`
(the provenance content hash). Two layouts:

- **compact**: no whitespace (the hash input);
- **pretty**: compact re-indented: a newline and two more spaces after `{` and `[`, a newline
  after `,`, a newline before `}` and `]`, `": "` between key and value, `{}` and `[]` when
  empty, LF line ends and one final newline. Nothing else differs from compact.

Schemas are served and published in pretty form; config-tree files use it. `canonical-vectors.json`
holds the shared vectors.

## Versioning

`N` in `$id` starts at 1 and increments on a breaking change: a property removed or renamed; a
type, `enum`, length or range narrowed; an optional property made required; a reference's
target changed; the natural key changed. Additive changes keep `N`. A server serves the current
schema of each type; a config tree's manifest records the `$id` of each type it holds.

## Adding a config type

1. Declare the collection with `kind: "config"`, its natural key and every reference
   (`LOOKUP` / `MASTER_DETAIL` by id, `STRING` with `reference` by key, `x-kn-ref` inside a JSON
   field's schema).
2. No server-only field (a secret is a vault credential, referenced by key); a per-user field is
   the collection's `personalField`; environment-specific values are marked; computed values
   are `derived`.
3. Publish the generated schema here under `types/`.
4. A writable type adds its builder to kn-dev's `acceptance/metadata-contract/`.

### Picklists (p2/15)

`fields.picklist` embeds `metadata/picklist-options.v1`: either ordered local `values`
with optional `restricted`, or a tenant natural-key `global` reference to `global-picklists`.
Global sources allow no local overrides. Labels default to machine values, `active` and
`restricted` default true. Option machine values are exact, case-sensitive and unique;
config validation enforces uniqueness and source/dependency membership. Config edits do
not rewrite records. Record updates may retain their own inactive selections but cannot
newly select inactive values. Dependency checks use the merged record and reject a
controller-only change atomically if dependent selections would become invalid.

`x-kn-ref.within` also accepts `{ "attribute": "collectionId" }`: resolve that reference
attribute of the owning item to the first natural-key part of the target, then combine
with the supplied final part using the target's key composer. Never split composed keys.
Only tenant references by key allow `within`; package validation verifies the named
attribute references the first key part's type. Existing `within: "self"` is unchanged.

`PICKLIST` uses string storage (`picklist` alias/renderer, exact search).
`MULTI_PICKLIST` uses string storage with `storageConfig.many: true`
(`multi_picklist` alias/renderer, exact search), retaining array order and rejecting
nonstring or duplicate record items. Its operator/operand matrix is published on field
descriptors and documented in `openapi/core/records.yaml`.
