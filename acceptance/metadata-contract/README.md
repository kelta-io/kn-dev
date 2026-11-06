# metadata-contract/ — config type schemas, items, the validator, the dependency graph

Playwright `request` specs for kn-dev slice p2/08:
[`kn-dev/specs/p2/08-config-schemas-graph.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/08-config-schemas-graph.md)
(built, 2026-11-02). Kelta Next only (its admin and metadata APIs may change, kn-dev
rule 2).

This is the metadata contract oracle the ROADMAP names. Every case iterates the config types the
stack serves (`GET /api/admin/config/types`), so a slice that adds a config type is checked here
without editing a test. Nothing lists a type by name except the Phase 1 floor
(`config-types.spec.ts`) and the builders (`support/builders.ts`).

**Run (2026-11-02, slice p2/08 built):** the suite with `KN_PHASE=2 KN_SLICES=p2/08`, one worker,
twice in a row, against a local test stack (`compose.yaml` + `compose.test.yaml`, kn-core v0.24.0,
kn-identity v0.5.2) as its bootstrap admin: 36 passed, 11 skipped (the 10 p2/10 cases, and
`› the config read API needs VIEW_SETUP` without `MEMBER_TOKEN`). The validator cases send a
by-id reference as a relationship, as the type's schema says (spec p2/40 D6).

Every describe takes `forSlice('p2/08')`
(`support/slices.ts`, acceptance/api's file: `../gate/test/slices.test.mjs` checks the copy), which
tags its cases `@p2-08` and skips them with "runs when p2/08 lands" until the stack has the slice:
`KN_PHASE` 3 or later, `KN_PHASE` 2 with `KN_SLICES` unset (the Phase 2 gate), or `KN_SLICES`
listing `p2/08`. The tag keeps them out of the Phase 1 gate by rule
(`../gate/README.md` → Later-phase cases).

## Files

| File | Checks | Spec rows (§6) |
|---|---|---|
| `tests/config-types.spec.ts` | the types list (shape, sorted, `403` without `VIEW_SETUP` on every config read route); the types are exactly the system collections with `kind: "config"` and `tenancy: "tenant"`; the eight Phase 1 types; every writable type has a builder | P1, C12, API |
| `tests/schemas.spec.ts` | each type's schema, served as the value `attributes.schema` of `GET /api/admin/config/types/{type}` (the list leaves it out): `schemaHash` is the SHA-256 of its canonical compact form, valid against the meta-schema, compiles alone (self-contained), root annotations agree with the types list, the generation rules; `404` for an unknown type | Schema generation, vocabulary, Publishing, Canonical serialization |
| `tests/items.spec.ts` | every item of every type: the item form (F1–F8), validates against its schema, `key` is R30 over `content` (K1, K2), unique and sorted, one item per record; provenance, `modified`, `personal`, `inTree` (Q2, Q3); a user collection's rows and its audit field rows; system definition rows; seeded catalog rows; filters; paging | F1–F8, K1, K2, Tree membership, API |
| `tests/validator.spec.ts` | for each writable type and each constraint of each plain property (type, `minLength`, `maxLength`, `pattern`, `enum`, `minimum`, `maximum`, required), a body breaking only that constraint is refused `400` at `/data/attributes/<property>`; the builder's body is accepted and becomes one more `tenant` item; a `readOnly` property is refused `systemMaintained`; an unknown attribute is refused `400 unknownAttribute` (C16) | Validator agreement |
| `tests/graph.spec.ts` | nodes are every item, sorted, with the items' tree attributes; every reference the test finds by walking each item with its schema is an edge and every edge is one (with `onDelete`, `scope`, `missing`); `order` is the smallest topological order, recomputed; a collection's own display field is a `deferred` edge; `filter[type]`; `…/items/{key}/dependants` and `…/dependencies` (`meta.distance`, `meta.edges` at distance 1, `found`, `transitiveCount`, `maxDepth`), `404`, `400 INVALID_QUERY` on a bad `maxDepth` or an unknown filter | The walker, API, Graph shapes |
| `tests/guards.spec.ts` | G2: a looked-up collection and a display field are `409 IN_USE` with `meta.dependants` and `meta.dependantCount`, `?confirmDestructive=true` included, nothing deleted; G3: a delete cascades to the collection's fields and frees what it referenced; G1 keeps the codes other validators report first (`enum` on an undefined setting key, `VALIDATION_FAILED` on an unknown field type) | G1, G2, G3, C5 |
| `tests/collection-schemas.spec.ts` | (spec p2/10, `forSlice('p2/10')`) every collection's JSON Schema on its `collection-definitions` resource: the definitions list (sorted, `filter[name]`, paging), a config type's equals its config type schema, each is a `collection-type-schema.v1` and compiles alone, a tenant's own collection has no `$id`, package or natural key, `schemaHash` (canonical SHA-256, changes with a field); the record API agrees with the schema (attributes, references as relationships, nullability, values) for the suite's collections and for every collection's first page; a create built from the schema alone succeeds | p2/10 R19–R24 |
| `support/api.ts` | environment, the HTTP call and error helpers | — |
| `support/slices.ts` | `forSlice('p2/08')` (the tag and the skip), `sliceBuilt`: acceptance/api's file, unchanged | — |
| `support/config.ts` | the read API, the vendored schemas compiled with ajv 2020 and the `x-kn-` vocabulary, the canonical layout check, R30, the walker | — |
| `support/collection-schemas.ts` | (spec p2/10) the definitions read, canonical compact and `schemaHash`, the record form a schema implies and its comparison with a served record, a schema-only sample value, the suite's two `acc_p210_…` collections (references written as relationships, spec p2/40) | — |
| `support/builders.ts` | one builder per writable config type, and the two-collection fixture of the graph and guard cases | — |
| `schemas/` | kn-protocol's `schemas/config/config-type-schema.v1.schema.json` and `config-graph.v1.schema.json` (config-type-schema at kn-protocol `c33993e`, config-graph at `1833a4b`, kn-protocol#41), `schemas/jsonapi/document.schema.json` and `error-document.schema.json` (as `jsonapi-*.schema.json`, at `1833a4b`) and `schemas/metadata/collection-type-schema.v1.schema.json` (at `2b78014`) | — |

The suite checks the canonical layout and key order of each schema, not its number formatting:
kn-core's unit test reproduces the exact bytes (kn-protocol `schemas/config/canonical-vectors.json`).
The walker here does not resolve `x-kn-schema-from` schemas, so an edge under such a value (for
example a reference inside a setting value) is left to kn-core's unit test.

G4 (rename of a by-key target) and G5 (required cycles) have no black-box case in Phase 2: no
tenant-writable type is a by-key target yet, and no writable Phase 1 type can close a required
cycle. kn-core's unit tests check both (spec §6).

## Adding a config type

A slice that makes a type writable adds a builder to `support/builders.ts`: `prepare` creates what
a valid create needs and returns a fresh valid `POST /api/<type>` body on each call, and `cleanup`
deletes what it made. `config-types.spec.ts › every writable config type has a builder` fails until
it does. A type whose writes are read-only needs nothing here.

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `metadata-contract/`; kn-dev's `extract_acceptance.py` reads
this table as `kn-acc:metadata-contract/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/config-types.spec.ts` | `core.metadata.dependency-graph` |
| `tests/schemas.spec.ts` | `core.metadata.dependency-graph` |
| `tests/items.spec.ts` | `core.metadata.dependency-graph` |
| `tests/validator.spec.ts` | `core.metadata.dependency-graph` |
| `tests/graph.spec.ts` | `core.metadata.dependency-graph` |
| `tests/guards.spec.ts` | `core.metadata.dependency-graph`, `core.metadata.collections` |
| `tests/collection-schemas.spec.ts` | `sdk.client` |
| `tests/editor-projection.spec.ts` | `core.audit.setup-audit-trail` | @p2-19 |
| `tests/export.spec.ts` | `core.tenancy.packages` |
| `tests/export-cli.spec.ts` | `core.tenancy.packages` |

## Environment

| Variable | Value | Needed by |
|---|---|---|
| `API_BASE_URL` | a tenant's base URL through the edge (`<edge>/<tenant slug>`) | every case |
| `API_TOKEN` | a user of that tenant on the System Administrator profile | every case |
| `MEMBER_TOKEN` | a user of that tenant on the Standard User profile (no `VIEW_SETUP`) | `config-types.spec.ts › the config read API needs VIEW_SETUP` (skips without it) |
| `KN_PHASE`, `KN_SLICES` | what the stack has built (above) | gating |

Every collection a case makes is a new `acc_p208_…` (p2/08) or `acc_p210_…` (p2/10) user collection, deleted after its case or describe. The
`setting-values` builder takes a tenant-scope setting the tenant has no value for and deletes the
value it wrote; when every candidate has a value, the validator cases skip that type. One worker:
the graph cases compare whole-tenant answers, so run the suite alone against its tenant.

## Running

From this folder, against a stack with p2/08:

```bash
npm ci
export API_BASE_URL=http://<kn edge>/<tenant slug> API_TOKEN=<tenant admin token>
export MEMBER_TOKEN=<tenant Standard User token>
export KN_SLICES=p2/08          # on a stack with the slice; unset at the Phase 2 gate (KN_PHASE=2)
npx playwright test
npm run typecheck
```

## Draft P2/20 config tree export cases

[Spec20](../../specs/p2/20-config-tree-export.md) is an unapproved extraction, not an implemented
export contract. `tests/export.spec.ts` proposes whole/selected/empty deterministic file-set
exports, hashes, read protection, malformed selection, actual message-template sidecars and
schema-from environment overlays. `tests/export-cli.spec.ts` invokes the actual candidate
`kn` API-client binary, compares every file byte with the real API response, and refuses existing
or symlink destinations without changing their files. No fake export server or credential fixture.

CLI cases require `KN_CONFIG_EXPORT_BIN` (an executable path, never a shell command), plus
existing `API_BASE_URL` and `API_TOKEN`; only the PAT/bearer is passed privately in `KN_API_TOKEN`,
not a command argument. The child deliberately receives no DB/NATS/service bootstrap secrets.
`MEMBER_TOKEN` is required for the selected P2/20 denial case; missing fixture fails, not skips.
A full candidate gate must provide it. Cases carry `forSlice('p2/20')` and are always discoverable.

Validation in extraction: strict suite typecheck and discovery only. No live API/CLI/export or
roundtrip was run. The [technical annex](../../specs/p2/20-snapshot-format-contract.md) pins proposed snapshot/format/
publication contracts. Independent SPEC security review closed at `d7e84fd`; Craig approved
Q1/Q2 on2026-11-03. All runtime/OS/dependency proof remains pending; status is Not Built. Two additional
draft cases cover maximum Unicode keys and real CLI publication contenders (17 total).
`npm run test:helpers` includes conservative key-domain arithmetic, not an exporter;
`node support/export-key-domain-audit.mjs <actual generated Protocol schemas/config/types>`
checks every supplied registered domain and refuses unbounded/cyclic/oversized future keys.31 owns apply/roundtrip,
36 bundles/download UI,37 managed-checkout/Git workflow. Do not map all packages inventory jobs
to complete because these draft cases exist.
Positive metadata builders and collection-schema fixture setup use a five-second owned-definition
GET barrier between collection/field writes, matching exact UUIDs and names. Transient
fail-closed 403/404/503 may be polled only here; writes and assertion reads are never retried.
The exported collection-schema `createField` remains immediate for schemaHash assertions.


Draft19 `editor-projection.spec.ts` adds10 real-HTTP contracts (unrun); no mocked store or
current FLS implementation is claimed. See [19](../../specs/p2/19-generated-admin-editors.md)
for required history/member/foreign/disposable-setting fixtures; missing selected fixtures
fail, not skip. Stable type-qualified UUID identity does not change08 natural-key identities.
Frozen implemented milestone identities remain unchanged. SPEC product approval (history A)
and exact263bef independent technical/security closure are recorded2026-11-04; real runtime proof remains pending.
