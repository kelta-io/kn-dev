# P2.09 — Component catalog v1: descriptors, the `components` catalog, the catalog page

> **Status:** ✅ Built. Every case of §6's black-box map ran and passed in the Phase 2 gate
> (`reports/p2-gate.json`, 2026-11-11, both topologies twice, tag `phase-2`; `acceptance/gate/p2.yaml`
> runs with `KN_PHASE=2`, excludes no `@p2-09` case, and a skip fails the gate). Every internal
> check of §6 has its test on `main` (audit of 2026-12-11, §10). Where the build moved on from the text
> (the skew check, the copied catalog, the detail page), §10 says how. Was: partially implemented
> (2026-11-02; kn-sdk-web#12, kn-shell#20/#21, kn-dev#174, kn-protocol#49/#50, kn-core#63).
> **Repos:** kn-sdk-web (descriptors for `@kn/ui` and `@kn/blocks`, their generated catalog files,
> the checks, the Ladle reference); kn-shell (descriptors for its own pages and the `setup`
> bundle's, the merged `catalog/components.json`, the catalog page); kn-protocol (`component.v1`,
> the copied catalog); kn-core (the `components` collection, its records, the package checks, the
> `ui-routes` reference); kn-dev (`distribution.py check`, `acceptance/api`, `acceptance/ui`) ·
> **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-02 · **Implementer
> session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to that checkout: `UI/` = `kelta-ui/app/src/`, `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `PB/` = `UI/pages/PageBuilderPage/`. "Spec p1/11"
is the catalog v0 and shell spec, "spec p2/09a" the setup MFE, "spec p2/08" the config type
schemas and graph, "spec p2/40" JSON:API conformance; their terms are used as defined there.

## 1. Scope

Inventory rows: none of its own. The jobs come from three rows that other slices own:
`core.ui-meta.page-builder` (slice 35: its widget catalogue, `GET /api/pages/widgets`, is this
slice's catalog), `core.modules.ui-bundles` (Phase 4: "plugins page becomes the component catalog
page") and `sdk.components` (Phase 1, complete: "`@kn/ui` primitives + `@kn/blocks` data blocks
with component descriptors"; spec p1/11 Q16 deferred the descriptors to this slice).

Today's Kelta describes 33 page-builder widgets in a TypeScript registry
(`PB/widgets/registry.tsx`, `PB/widgets/types.ts`), generates `page-widgets.json` from it into the
worker (`UI/../scripts/generate-page-widgets.ts`, freshness test
`PB/widgets/registry.freshness.test.ts`), serves it at `GET /api/pages/widgets`
(`W/controller/PageWidgetsController.java:34`) so that API, MCP and CLI authors stop guessing, and
refuses an unknown widget type on a page save (`W/service/UiPageConfigValidator.java:252`). Plugin
components get a synthetic descriptor with no props (`PB/widgets/registry.tsx:61-80`), and the
plugins page lists each plugin's registered components (`UI/pages/PluginsPage/PluginsPage.tsx:247-290`).

This slice makes that job general. Every component that metadata may name or that code may import
gets one **descriptor**: its props as JSON Schema, its events, slots, test ids, accessibility notes
and version. The descriptors live next to their components, a build step gathers them, and core
serves them as the **`components` catalog**, a read-only config collection. Core checks every route
target against it, and an admin browses it on the **component catalog page** in setup.

What reads the catalog after this slice: the view validator and the view runtime's placements
(29), the route validator (33), the record-page slots (34), the view builder's palette and
inspector (35), module catalogs (Phase 4) and MCP and CLI authoring (Phase 5).

Gate suites moved: none of Phase 1's. New cases: `acceptance/api/tests/components.spec.ts` and
`acceptance/ui/tests/admin/component-catalog.spec.ts`, all `forSlice('p2/09')`.

### What this slice builds

1. **The descriptor format**, `component.v1` in kn-protocol (→ The descriptor).
2. **Descriptors for every exported component** of `@kn/ui` and `@kn/blocks`, in kn-sdk-web, under
   the subpath exports `@kn/ui/descriptors` and `@kn/blocks/descriptors`, with the checks K1–K8
   and a generated reference panel per component in Ladle (→ kn-sdk-web).
3. **Descriptors for kn-shell's pages and record actions**: the shell's own (`shell.*`,
   among them slice 01's `shell.api-tokens`) and the `setup` bundle's (`core.*`), and the merged, committed
   `catalog/components.json`, checked by S1–S4 (→ kn-shell).
4. **The `components` collection** in core's package, its records installed from that file
   (copied into kn-protocol, vendored by kn-core), and the package checks P1–P3 (→ kn-core).
5. **The `ui-routes` reference**: the `component` branch of `target.ref` → `components` by key
   (spec p2/08's vocabulary), checked for placement `route` (→ kn-core).
6. **The component catalog page**: a setup route over `kn.record-list` and a detail page
   `core.component-detail` in the `setup` bundle (→ The catalog page).
7. **The skew check**: `distribution.py check` compares the catalog kn-core installs with the one
   the pinned kn-shell generates (→ Releases and skew).
8. **Tests** (§6).

### Not in this slice

- **A catalog member in `GET /api/ui/manifest`** (D1). The shell needs nothing from the server to
  render a first-party component, and descriptors are admin-tool data that a member's browser
  must not download. Phase 4 adds what module code needs (bundle locations), to the same response.
- **The `view` placement** and view nodes, view validation of props, binding kinds, default
  props at render and the `data-testid` derivation inside a view: slice 29. The catalog is ready
  for them (→ What other slices get).
- **Validating route `target.params` against `propsSchema`**: slice 29 does it with bindings
  resolved (spec p2/08 already assigns route params to 29). This slice's acceptance test only
  checks that core's seeded routes name declared props.
- **A runtime registry** of components in core (a `ConfigChanged` handler): the first runtime
  reader builds it (33's route validator or 29's view validator). This slice's checks run on the
  package, at build and in `migrate`.
- **Field renderers as catalog entries.** Renderer keys stay `field-types` data, unchecked by the
  server (spec p2/05 rule 8); `FieldControl` and `FieldValue` are the catalogued components.
- **Chromes** (`app`, `setup`, `none`): the `ui-route.v1` enum, as today.
- **Live previews on the catalog page** (Q2) and side-by-side majors with view upgraders (29).
- **Tenant-defined components.** A tenant composes views (29); code comes from modules (Phase 4).

### Assumptions

- Spec p2/09a is built first or alongside: the catalog page is `setup` bundle code, and the
  bundle manifest's `exposes` keys are what S1 checks.
- Spec p2/08's `x-kn-ref` vocabulary and graph exist for the `ui-routes` reference and the "Used
  by" section; without 08 the reference is still checked by P2.

## Architecture

### The descriptor (`component.v1`)

One record of the `components` catalog. kn-protocol `schemas/ui/component.v1.schema.json` is the
contract; its `examples` are `kn.button`, `core.users.sign-in-link` and `kn.record-list`.

| Attribute | Type | Rules |
|---|---|---|
| `key` | string | required, unique, immutable, at most 100, `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$` (the `ui-routes` name grammar). The first segment names the owner: `kn.` kn-sdk-web, `shell.` the shell, `core.` core's pages, `<module id>.` a module (Phase 4). Where its code lives is the build's business (spec p2/09a D11) |
| `displayName` | string | required, at most 100: the catalog page's and palette's label |
| `description` | string | at most 1000 |
| `category` | string | required, `^[a-z][a-z0-9-]*$`, at most 50: `primitives`, `layout`, `data`, `pages`, `actions`, `providers` for core's entries |
| `icon` | string | at most 50: an icon name of `@kn/ui`'s set; unknown names show the default icon (spec p1/11) |
| `version` | string | required, `MAJOR.MINOR.PATCH`: the component's own contract version (→ Versions) |
| `placements` | array | required, distinct values of `route` (a `ui-routes` component target: a page) and `record-action` (a key of `kn.record-detail`'s `actions`). Empty: **code only**, documented and importable, never named by metadata. Slice 29 adds `view` |
| `codeExport` | object or null | `{module, name}`: how code imports it (`{"module": "@kn/ui", "name": "Button"}`); null for a page or action that only the shell or a bundle loads by key |
| `propsSchema` | object | required: the serializable props, in the props dialect (below) |
| `events` | array | required, by `name`: `{name, description, payloadSchema}`; the callback prop is `on` + `Name` (`click` → `onClick`); `payloadSchema` in the props dialect, or null |
| `slots` | array | required, by `name`: `{name, description, multiple}`; `children` or the name of a node prop |
| `testIds` | object | required: `{root, parts}`. `root`: the root's `data-testid` when no `testId` prop is given, or null. `parts`: `{id, description}` by `id`, an `id` fixed or with one placeholder `{index}`, `{field}` or `{name}` (`row-{index}`) |
| `a11y` | object | required: `{pattern, keyboard: [{keys, action}], notes}`; `pattern` is the ARIA pattern or role (`button`, `table`, `dialog`, `none` for a pure layout) |

**The props dialect.** `propsSchema` is one object schema: `type: "object"`, `properties`,
`required`, `additionalProperties: false`. A prop is a JSON Schema 2020-12 subset, recursive:
`type` (one or a list), `title`, `description`, `default`, `examples`, `enum`, `const`,
`minLength`, `maxLength`, `pattern`, `minimum`, `maximum`, `format` (`date`, `date-time`, `uri`,
`email`), `items`, `minItems`, `maxItems`, `uniqueItems`, `properties`, `required`,
`additionalProperties` (false or a prop), `anyOf`; and the annotations `x-kn-ref` (spec p2/08:
`collection` → `collections` by key), `x-kn-widget` (the inspector control, spec p2/08 and slice
19), `x-kn-order` (the inspector order), `x-kn-bindable` (a view or route may bind the value;
spec p1/11's `{"$route": …}`, slice 29's kinds), `x-kn-writes` (the collection or config type
the component writes, spec p2/41 R16) and `x-kn-state` (the prop names a view state entry the
block writes, spec p6/06 C17). No `$ref`, `if`/`then`, `allOf`, `oneOf` or
`patternProperties`: every schema stands alone and slice 19's form generator renders it. Every
`x-kn-` keyword is an annotation and never changes what validates (spec p2/08).

- **What is a prop.** `propsSchema` holds what a route's `target.params` (and from slice 29 a view
  node) may set: JSON values only. Callbacks are `events`, React nodes are `slots`. `testId` is
  described once by `testIds`; `className`, `style` and DOM pass-through attributes are not
  props: views style with tokens only (ROADMAP UI §1).
- **Prop names** are camelCase (`^[a-z][a-zA-Z0-9]*$`) and never `links` or `relationships`, at
  any depth: a descriptor is served inside a JSON:API attribute, and JSON:API 1.1 forbids those two
  members anywhere inside a complex attribute value (spec p2/40 rule 4, D7). `type` and `id` are
  forbidden only as top-level attribute names; props always sit inside a complex value (a route's
  `params`, a view node), so `id` is a valid prop name (`kn.record-detail`'s record id, which
  core's routes pass).
- **Keys of maps** (`routes`, `fieldControls`) are prop names too, or `additionalProperties`
  describes them.

### Seeded entries

Every exported component of `@kn/ui` and `@kn/blocks` and every page and record action key of
kn-shell has a descriptor (C3). Placements in this slice (C5): only where an engine places the
component today, `route` and `record-action`; everything else is code only until slice 29.

| Source | Keys (one per export or key) | Category | Placements |
|---|---|---|---|
| `@kn/ui` | `kn.button`, `kn.checkbox`, `kn.switch`, `kn.combobox`, `kn.select`, `kn.native-select`, `kn.input`, `kn.textarea`, `kn.label`, `kn.field` | `primitives` | — |
| `@kn/ui` | `kn.avatar`, `kn.badge`, `kn.empty-state`, `kn.error-message`, `kn.icon`, `kn.live-region`, `kn.skeleton`, `kn.tooltip`, `kn.visually-hidden`, `kn.toaster` | `primitives` | — |
| `@kn/ui` | `kn.dialog`, `kn.alert-dialog`, `kn.popover`, `kn.menu`, `kn.menu-label`, `kn.menu-radio-group`, `kn.menu-separator` | `primitives` | — |
| `@kn/ui` | `kn.table`, `kn.table-head`, `kn.table-body`, `kn.table-row`, `kn.table-cell`, `kn.table-header-cell`, `kn.sort-header` | `primitives` | — |
| `@kn/ui` | `kn.page`, `kn.page-header`, `kn.section`, `kn.stack`, `kn.grid`, `kn.toolbar`, `kn.card`, `kn.tabs`, `kn.tabs-panel`, `kn.stepper`, `kn.breadcrumb` | `layout` | — |
| `@kn/ui` | `kn.i18n-provider` | `providers` | — |
| `@kn/blocks` | `kn.record-list`, `kn.record-detail`, `kn.record-form` | `data` | `route` |
| `@kn/blocks` | `kn.field-value`, `kn.field-control`, `kn.search-box`, `kn.route-link`, `kn.confirm-dialog`, `kn.record-conflict-dialog` | `data` | — |
| `@kn/blocks` | `kn.blocks-provider` | `providers` | — |
| kn-shell (shell) | `shell.app-home`, `shell.access-denied`, `shell.change-password`, `shell.api-tokens` | `pages` | `route` |
| kn-shell (`setup` bundle) | `core.setup-hub`, `core.collection-wizard`, `core.collection-detail`, `core.resource-browser`, `core.component-detail` | `pages` | `route` |
| kn-shell (`setup` bundle) | `core.users.sign-in-link`, `core.users.api-tokens` | `actions` | `record-action` |

The key is `kn.` plus the export's name in kebab case (`RecordList` → `kn.record-list`, matching
spec p1/11's registry keys). Every descriptor starts at `1.0.0`. A later slice's page or action
(04's `core.profile-editor`, 17's actions, 19, 22, 23, 33, 35, 36, 37) adds its descriptor in its
own PR: S1 fails the build otherwise. A key built after this table (`shell.api-tokens` and
`core.users.api-tokens` are slice 01's) gets its descriptor in whichever of the two slices lands
second.

The page and block descriptors describe the params core's routes pass today (spec p1/11 → Page
components): `kn.record-list` takes `collection` (bindable, `x-kn-ref` → `collections`),
`routes` (`list` required; `detail`, `new`, `edit`; each `x-kn-ref` → `ui-routes` by key),
`columns`, `filters`, `rowActions`; `kn.record-detail` takes `collection`, `id` (bindable),
`routes` and `actions` (items `x-kn-ref` → `components` by key); `kn.record-form` takes
`collection`, `id`, `routes` and `fieldControls`; `core.setup-hub` takes `stats`;
`core.collection-detail` and `core.component-detail` take `id`.

### kn-sdk-web: where descriptors live

- One file per component under `packages/{ui,blocks}/src/descriptors/`, typed as `@kn/protocol`'s
  `ComponentDescriptor` (vendored `protocol.ts`), collected in `src/descriptors/index.ts` and
  exported as the subpath `@kn/ui/descriptors` / `@kn/blocks/descriptors` (`package.json`
  `exports`). The runtime entry `src/index.ts` never imports them, so they add no byte to any
  page (K7).
- `pnpm run catalog` writes `packages/ui/catalog.json` and `packages/blocks/catalog.json`: the
  descriptors as a JSON array sorted by `key`, in spec p2/08's canonical pretty form. Both files
  are committed and ship in the git dependency the shell installs.
- **Ladle** shows each component's descriptor (props table, events, slots, test ids, a11y)
  through one dev-only panel, `.ladle/DescriptorDoc.tsx`, beside its stories. The keyboard and
  ARIA notes that stories carry in doc comments today move into `a11y`; stories read them from the
  descriptor, so there is one copy (K6).

**Checks** (Vitest, `pnpm run test`, and `pnpm run build`):

| # | Check |
|---|---|
| K1 | Every exported component (a PascalCase export of `src/index.ts` that is a function or a React exotic component) has exactly one descriptor whose `codeExport` names it, and every descriptor's `codeExport` names an export. Types, hooks, helpers and constants are not components |
| K2 | Every descriptor validates against `component.v1` (the schema vendored with `protocol.ts`); keys are unique; the key is `kn.` plus the kebab-case export name |
| K3 | Descriptor and TypeScript agree: every prop in `propsSchema` exists on the component's props type with a compatible type; every prop the component's props interface declares itself (not inherited DOM attributes, not `testId` or `className`) is in `propsSchema`, or is `on<Event>` of an `events` entry, or is a slot. The recommended mechanism derives the data props' type from the schema (`FromSchema` of `json-schema-to-ts`, a type-only dependency) so the two cannot disagree; a type test (`expectTypeOf`) is the fallback |
| K4 | Rendering each component's default story without `testId` gives a root `data-testid` equal to `testIds.root` (or none when null); every `data-testid` its stories render inside it matches `root` or a `parts` template |
| K5 | `catalog.json` equals a fresh generation |
| K6 | Every story's a11y notes come from its descriptor's `a11y` (no hand-written keyboard notes) |
| K7 | No runtime source imports `src/descriptors/**` (Biome `noRestrictedImports`); the built harness contains no descriptor (no chunk holds the string `"propsSchema"`) |
| K8 | Versions: against `catalog.json` at the latest `v*` tag, a descriptor whose `propsSchema`, `events`, `slots`, `placements` or `testIds` changed has a higher `version`; removing a prop, event, slot or test-id part, adding a required prop, or narrowing a prop's `type` or `enum` needs a higher major. A new descriptor starts at `1.0.0` |

### kn-shell: the catalog of one build

- The shell's own descriptors sit beside their pages (`src/**/descriptors/`), the `setup`
  bundle's under `mfe/setup/src/descriptors/`; neither is imported by runtime code.
- `pnpm run catalog` (part of `pnpm run build`, before `check-bundles.mjs`) merges
  `@kn/ui/catalog.json`, `@kn/blocks/catalog.json` and its own descriptors into
  `catalog/components.json`: every entry the image can render, sorted by `key`, canonical pretty
  form. It is committed.

| # | Check |
|---|---|
| S1 | Every key of the shell's component registry (`kn.*` blocks, `shell.*` pages) and every `exposes` key of the `setup` bundle's `ui-manifest.json` of kind `page` or `action` has a descriptor with the placement `route` or `record-action` respectively; every descriptor with one of those placements and a null `codeExport` is such a key. A key in two sources fails |
| S2 | `catalog/components.json` equals a fresh merge, and every entry validates against `component.v1` |
| S3 | No chunk of the shell or of the `setup` bundle contains a descriptor: none holds the string `"propsSchema"` (a new B-check of spec p2/09a's `check-bundles.mjs`). The end-user budget (spec p2/09a D9) does not change |
| S4 | Every `ui-routes` example of the vendored `@kn/protocol` (core's seeded routes) whose target is a component names a catalog entry with placement `route` (the same rule as P2, run where the shell is built) |

### kn-protocol and kn-core: the `components` collection

- kn-protocol: `schemas/ui/component.v1.schema.json` (this spec's PR) and
  `packages/system-modules/kn-shell/components.json`, a copy of kn-shell's
  `catalog/components.json` at a kn-shell tag (the slice's PR, then one PR per shell release that
  changes it). `npm run check` validates each entry against `component.v1`, the order by `key` and
  the canonical form.
- kn-core: a package collection of the core package (`metadata/system/collections/components.json`),
  kind `config`, table `component`, `readOnly: true`, natural key `["key"]`, display field
  `displayName`, no `readPermission`: every caller past the edge reads it, like the
  `permissions` catalog (spec p2/04). Fields: the table of → The descriptor; the JSON ones
  (`placements`, `codeExport`, `propsSchema`, `events`, `slots`, `testIds`, `a11y`) with their
  `component.v1` `$defs` as `schema`. Only packages write it (trusted writes, spec p1/08).
- **Records.** Core's package ships the vendored `components.json` as its `components` records
  (`metadata/system/records/components.json`), so they install into every tenant with provenance
  `core` and core's own routes reference them without a package dependency (D3). A module's
  package (Phase 4) ships its own.
- **Package checks** (`core_model` package build, spec p1/08's numbering continued):

| # | Check |
|---|---|
| P1 | Every `components` record validates against `component.v1` |
| P2 | Every `ui-routes` record whose `target.kind` is `component`, in the package and in the packages it depends on, names a `components` record whose `placements` hold `route`. Replaces spec p2/09a's test fixture of known keys (its C6 check) |
| P3 | Every string in a `kn.record-detail` target's `params.actions` names a `components` record with placement `record-action` (the descriptor's `x-kn-ref`; generic for any prop with `x-kn-ref` → `components` once slice 29 validates params) |

- **The reference.** `ui-routes.target` declares, in its `component` branch, `ref` as `x-kn-ref`
  `{"type": "components", "by": "key", "scope": "tenant", "onDelete": "restrict"}` (spec p2/08 →
  Not declared in Phase 1). The graph then has an edge from each route to its component, the
  config items API lists a component's dependants, and a package upgrade that drops a component
  still targeted by a route is refused by spec p2/08's guard (G2) with the dependants listed. A
  component leaves the catalog only after no core route targets it.
- **API.** The generic record API (spec p1/08, rule 2 by spec p2/40): `GET /api/components`
  (filters, sort, pages), `GET /api/components/{id}`. Writes answer `403 READ_ONLY_COLLECTION`. No
  new route, so the route table snapshot gains nothing; the core package's collection snapshot
  gains `components`.
- **Config as code.** `components` is a config type; its rows are package rows a tenant cannot
  edit, so none is in a tenant's config tree (Phase 2 decision Q2). Spec p2/08's generator
  publishes its schema under kn-protocol `schemas/config/types/`.

### Releases and skew

> **Superseded (§10 N1).** In the monorepo there is one catalog file, kn-shell's, and every other
> copy is a symlink to it, so the copies cannot skew and `distribution.py check` has no catalog
> check. The text below records the multi-repo design.

During Phase 2, snapshots use exact source commits and tags/releases are held until phase
completion (user instruction, 2026-11-02). The generated catalog source is kn-shell
`d01982299e23de997bd005e179336066ac8827dd`; kn-protocol#49 contains the validated snapshot.
The sequence below describes the final coordinated release, not a requirement to tag each slice.

One catalog file travels kn-sdk-web → kn-shell → kn-protocol → kn-core. A component change:

1. kn-sdk-web: change the component and its descriptor (K3, K8), release.
2. kn-shell: bump the git dependencies; `pnpm run catalog` regenerates `catalog/components.json`
   (S2 fails until it does); release.
3. kn-protocol: copy the file (a PR naming the kn-shell tag).
4. kn-core: vendor kn-protocol; the package's content hash changes, so `kn migrate` updates every
   tenant's rows.

`distribution.yaml` pins kn-shell and kn-core separately, so they could disagree. **`python3
scripts/distribution.py check` fails unless `catalog/components.json` at the pinned kn-shell
commit equals, byte for byte, the copy kn-core's pinned tag vendors**
(`metadata/system/records/components.json`), read through git at the pinned commits like the
tool's other reads. A mismatch names the keys that differ; a catalog on one side only fails, and
neither side having one (pins from before this slice) passes. The black-box guard is §6's
"the setup bundle exposes only catalogued keys".

### The catalog page

Two seeded routes and one setup category, in core's package (`ui-routes`, `ui-setup-categories`):

| Row | Values |
|---|---|
| category `userInterface` | `displayName` "User interface", `description` "Routes, menus, themes and components", `icon` `layout-template`, `group` `core`, `sortOrder` 30 |
| route `core.components` | path `/components`, area `setup`, chrome `setup`, target `kn.record-list` with `collection: "components"`, `routes: {list: "core.components", detail: "core.components.detail"}`, `columns: ["displayName", "key", "category", "version"]`, `filters: [{field: "category", control: "text", op: "eq", label: "Category"}]`, no `rowActions`; title "Components", description "Every component a page or record action can use, with its props, events and test ids", icon `blocks`, permissions `["VIEW_SETUP"]`, setupCategory `userInterface`, sortOrder 40 |
| route `core.components.detail` | path `/components/:id`, area `setup`, chrome `setup`, target `core.component-detail` with `id: {"$route": "id"}`; title "Component", permissions `["VIEW_SETUP"]` |

- **The list** is `kn.record-list` (D4): search by display name, the category filter, sort by
  column, paging. "New" and row actions are hidden: the collection is `readOnly` (spec p1/11).
  Slices 22, 23 and 33 put their pages in the same category (sortOrder 10–30).
- **`core.component-detail`** (`setup` bundle, `pages`, placement `route`) reads
  `GET /api/components/{id}` and renders, under an `h1` of the display name:
  - `component-summary`: key, version, category, placements (or "Code only"), description, and
    the import line (`import { RecordList } from '@kn/blocks'`) when `codeExport` is set;
  - `component-props`: a table, one row per prop (`prop-<path>`, nested props as dotted paths:
    `prop-routes.list`), with name, type (from the schema: `string`, `string[]`, the `enum`
    values, `object`), required, default, bindable and description;
  - `component-events` (`event-<name>`: name, callback prop, payload, description),
    `component-slots` (`slot-<name>`), `component-test-ids` (`root` and each part with its
    description), `component-a11y` (pattern, keyboard table, notes); an empty list shows "None";
  - `component-used-by`: the config items that depend on it, from spec p2/08's
    `GET /api/admin/config/types/components/items/{key}/dependants`, each a link to the item's
    record page in the resource browser; "Nothing uses this component." when empty. (D5)
  - An unknown id renders the shell's not-found fallback in place (spec p1/11).
- Strings are the bundle's messages (`setup.components.*`). Every section is a `Section` with an
  `h2`; the tables are `Table` with header cells; axe has no serious or critical violation.

### What other slices get from this one

- **29 (view runtime):** the `view` placement on the components a view may hold (each a minor
  version bump), view-node validation against `propsSchema` with bindings, `x-kn-bindable` and
  binding kinds, view `data-testid` derivation from `testIds`, side-by-side majors and upgraders,
  the runtime registry of components (a `ConfigChanged` handler, rule 3).
- **33 (routes):** the route validator's "target exists" is P2 at write time, through the
  registry; params validation is 29's.
- **34 (record pages and slots):** `slots` of `kn.record-detail` (`detail.tab`, …) as descriptor
  slots; slot assignments name components by key.
- **35 (view builder):** palette by `category` from `GET /api/components`, inspector from
  `propsSchema` through slice 19's form generator (`x-kn-widget`, `x-kn-ref` pickers,
  `x-kn-order`), events for actions.
- **Phase 4:** module packages ship `components` records (module protocol v2 `catalogs.components[]`);
  `GET /api/ui/manifest` gains the module bundle locations; `registerComponent(descriptor, impl)`
  takes a `component.v1` descriptor.
- **Phase 5:** MCP and CLI authors read `GET /api/components` and the props dialect.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A non-browser author (API, MCP, CLI, agent) can list every component type with its props schema without reading UI source. | `W/controller/PageWidgetsController.java:11-18`, `:34-37` |
| R2 | The vocabulary the server knows is generated from the UI code, and a build fails when the two differ. | `W/service/PageWidgetCatalog.java:19-24`; `PB/widgets/registry.freshness.test.ts:11-24` |
| R3 | Each component describes its label, category, icon, props with defaults and options, whether it takes children, and the events it exposes. | `PB/widgets/types.ts` (`WidgetDescriptor`, `PropFieldSchema`); `W/../resources/page-widgets.json` |
| R4 | The catalog describes the platform, not the tenant: it holds no tenant data, and any caller with API access reads it. | `W/controller/PageWidgetsController.java:16-18` |
| R5 | Metadata that names an unknown component is refused where it is saved, with a message that names the type; at render, an unknown key still shows a visible placeholder, never a blank page. | `W/service/UiPageConfigValidator.java:250-253`; `PB/widgets/registry.tsx:84-99`; spec p1/11 (unknown-component placeholder) |
| R6 | An admin can see which components exist and where each comes from. | `UI/pages/PluginsPage/PluginsPage.tsx:247-290` |
| R7 | Each component's test ids are stable and documented; parts derive from documented defaults. | spec p1/11 → Catalog v0 |
| R8 | Each component documents its keyboard behavior and ARIA pattern. | spec p1/11 → Catalog v0 ("the a11y notes of the Phase 2 descriptor") |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The vocabulary is the `components` config collection, read through the generic record API (`GET /api/components`, JSON:API, filters, paging), not `GET /api/pages/widgets` (one JSON file) and `GET /api/pages/config-schema`. Writes answer `403 READ_ONLY_COLLECTION`. | yes | One read path for every catalog (`field-types`, `permissions`); per-tenant rows let Phase 4 modules add theirs; the view schema is slice 29's config type schema (spec p2/08). |
| C2 | A descriptor is JSON Schema props (a dialect with spec p2/08's `x-kn-` annotations), events with payload schemas, slots, test ids, a11y, placements, a code export and a semver, instead of a list of inspector fields (`kind: text \| select \| collection-picker \| field-picker \| expression …`). | yes | One schema drives validation (29), the inspector (slice 19's form generator), MCP and CLI; inspector hints are annotations, not a second vocabulary. |
| C3 | Every exported component of `@kn/ui` and `@kn/blocks` and every page and record action key has a descriptor, enforced by K1 and S1; today only page-builder widgets have one and plugin components get an empty synthetic one. | yes: the catalog's size | The catalog is the one place an author learns the UI vocabulary (ROADMAP UI §1). |
| C4 | Every route whose target is a component names a catalog entry with placement `route`, and every record action key one with `record-action` (P2, P3; at write time from slice 33). Today only page configs are checked, and a route's component key is not checked at all. | yes: `migrate` refuses such a package | Rule R5 for every place metadata names a component. |
| C5 | Placements say where metadata may name a component; in this slice only pages (`route`) and record actions (`record-action`), every other entry is code only until slice 29 adds `view`. | yes | ROADMAP design call 3, "catalog entries join with their engines": no entry claims a placement no engine renders. |
| C6 | The plugins page becomes the component catalog page: a setup route over `kn.record-list` and a detail page with props, events, slots, test ids, a11y and dependants. It lists components, not plugins, and has no enable toggle. | yes | Phase 1 has no plugins; a module's components are its catalog rows (Phase 4), and enabling is installing. |
| C7 | Descriptors never reach a browser's runtime code: they are not in any shell or bundle chunk, and the catalog page reads them from the API. | yes: bytes | Craig's rule for the setup MFE (spec p2/09a): what members do not use, their browsers do not load. |
| C8 | Each component has its own semver, checked by K8. | yes | ROADMAP UI §1: views keep rendering across component changes. |
| C9 | `GET /api/ui/manifest` gets no catalog member in Phase 2 (D1). | no | Nothing in the shell reads one before Phase 4. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET /api/pages/widgets`, `GET /api/pages/config-schema` | replaced: `GET /api/components` (C1); the view schema is slice 29's config type schema | `W/controller/PageWidgetsController.java` |
| The page builder's 33 widget types as such (`appointment-scheduler`, `chat-panel`, `video-visit`, `metric`, `chart`, `repeater`, …) | their jobs return with the components that do them: views and their blocks in 29, telehealth's in Phase 6. Only components that exist get descriptors | `W/../resources/page-widgets.json` |
| Synthetic descriptors for plugin page components | modules ship real descriptors in their packages (Phase 4) | `PB/widgets/registry.tsx:61-80` |
| `PropFieldKind` (the inspector vocabulary) | replaced by JSON Schema plus `x-kn-widget` and `x-kn-ref` (C2) | `PB/widgets/types.ts` |
| The plugins page's enable and disable toggles | client state only, never persisted; enabling is a module install (Phase 4) | `UI/pages/PluginsPage/PluginsPage.tsx:304-310` |
| `componentRegistry`'s field renderers and quick actions | field renderers are `field-types` data (spec p2/05); quick actions are slot assignments (slice 34) | `UI/services/componentRegistry.ts` |

## 5. Open questions

### Product decisions for Craig

- **Q1. Who opens the catalog page?** *Recommendation:* `VIEW_SETUP`, like the resource browser:
  it is read-only documentation, and `GET /api/components` is readable by any caller anyway.
  *Alternative:* `CUSTOMIZE_APPLICATION`, since only customizers use the vocabulary.
- **Q2. Live previews on the catalog page?** *Recommendation:* not in Phase 2. Developers have
  Ladle; an admin sees components rendered in the view builder's canvas (slice 35), which needs
  the same preview machinery with real data. A preview here would need sample props for every
  data block and would load the components into the setup page for no other use.
- **Q3. Show code-only entries to admins?** *Recommendation:* yes, with "Code only" as their
  placement. The page is the one reference for the whole catalog (module authors in Phase 4 use
  it too), and slice 29 turns many of them into `view` entries.

### Design calls (recommended; the reviewer may overturn)

- **D1. No catalog member in `GET /api/ui/manifest` in Phase 2.** The Phase 2 plan (design call
  10) and spec p2/09a reserve one for this slice. Nothing reads it before Phase 4: the shell
  resolves first-party keys from its build-time bundle map (spec p2/09a D5), the unknown-key
  placeholder needs no list, and the admin tools read `GET /api/components` on demand. Every
  member would pay for it on every boot (about 70 entries; descriptors several kB each), against
  spec p2/09a's rule. Phase 4 adds the part module code needs, the locations and pins of the
  module bundles a caller's routes and views use, to the same response.
- **D2. Descriptors are code-adjacent data generated into one file per shell build**, not a
  hand-kept server list and not served by the shell. A descriptor describes code (rule 1's test:
  no two tenants want a component's props different), so it lives with the code and the build
  proves they agree (K3); the server copy is generated, as today's `page-widgets.json` is, and the
  skew check guards the copy.
- **D3. Core's package installs the shell's catalog.** Core's own routes target the shell's
  components; records in kn-shell's system-module package would install after core's and make
  core's routes depend on a module. Provenance `core` is honest about who installs them; the key
  prefix tells the owner.
- **D4. The list page is `kn.record-list` over `components`.** The catalog is a collection; the
  generic block searches, filters, sorts and pages it. Only the detail needs a page of its own.
- **D5. "Used by" is the config graph's dependants** (spec p2/08), not a client-side scan of
  `ui-routes`: views (29), slot assignments (34) and menus join it with no change here.
- **D6. One version per component, not per package.** A view names a component; the component's
  own version tells an upgrader (29) what changed. Package versions move for unrelated reasons.
- **D7. Code-only entries are catalogued.** One rule (every exported component) is checkable
  (K1); "only the ones views use" is a judgment the build cannot check, and slice 29 would have to
  add descriptors anyway.
- **D8. `propsSchema` holds data props only.** Callbacks and nodes are events and slots, so the
  schema validates JSON that metadata can hold, and slice 29 can bind events to actions and slots
  to child nodes without parsing TypeScript.

### Contradictions with other specs

| # | Spec | Says | Now |
|---|---|---|---|
| X1 | p2/README design call 10; p2/09a → `GET /api/ui/manifest` ("Later members: Slice 09 adds `catalog`"); kn-protocol `ui-manifest.v1` description | slice 09 adds the catalog member | none in Phase 2 (D1); Phase 4 adds the module bundle part |
| X2 | p2/09a §6 C6 (`core-model::ui_routes` package check with "a key the setup bundle exposes, listed in a test fixture") | known keys from a fixture | from the `components` records (P2); the fixture goes |
| X3 | p1/11 → Page components ("a key in the shell's component registry") | the registry is the vocabulary | the registry renders; the catalog is the vocabulary, and S1 keeps them equal |
| X4 | ROADMAP UI §1 descriptor `{type, …, bindings, …}` | `type` and a `bindings` member | `key` (a view node's `type` names it, 29) and `x-kn-bindable` per prop |
| X5 | ROADMAP Repos, kn-sdk-web ("component descriptors + generated catalog docs (Ladle)") | — | as built here: descriptors under `@kn/*/descriptors`, the reference panel in Ladle |

## 6. Test map

### Black-box (Kelta Next only)

`acceptance/api/tests/components.spec.ts` and `acceptance/ui/tests/admin/component-catalog.spec.ts`;
every case is `forSlice('p2/09')`.

| Rule | Test | What it checks |
|---|---|---|
| R1, C1 | `api › P2.09 component catalog › the catalog lists the shell's pages and blocks` | `GET /api/components` (every page): JSON:API resources of type `components`, the seeded page, block and action keys with their placements |
| C2, R3, R7, R8 | `… › every entry is a well-formed descriptor` | each entry's attributes: key grammar, semver, placements, `propsSchema` (object, closed), prop names never `links`/`relationships` at any depth, events, slots, `testIds`, `a11y`; keys unique |
| C3 | `… › every exported component is code-importable or placed` | `codeExport` set on every `kn.*` entry but setup blocks (`bundle: setup`, spec p2/41), null only on placed pages, actions and setup blocks, or on an entry a placed component names by prop (an enum, or a seeded view's prop that refers to `components`, as `kn.config-editor`'s `fieldEditors` names `core.fields.display`, spec p8/14 R27); `kn.*` keys match their export names |
| C5 | `… › only pages and record actions are placed` | placements are `route` or `record-action`; `kn.record-list`, `kn.record-detail`, `kn.record-form` are `route`; primitives and layout are code only. Slices p2/29 and p2/41 widen it: `view` and `slot` placements, primitives and layout placeable in views but never as a route or record action, providers code only, `bundle: setup` entries placed only in views or as record actions |
| C1 | `… › the catalog is read-only` | `POST`, `PATCH`, `DELETE` answer `403 READ_ONLY_COLLECTION` |
| R4 | `… › a member reads the catalog; an anonymous caller does not` | member `200`; no token `401` |
| R5, C4 | `… › every component route target names a route component` | every `ui-routes` row with a `component` target names an entry with `route` |
| C4 | `… › every record action a route offers is a record-action component` | each `kn.record-detail` route's `params.actions` |
| R2 | `… › seeded route params name only declared props` | each component route's `params` keys are properties of its target's `propsSchema`, and its required props are present |
| R2, C3 | `… › the setup bundle exposes only catalogued keys` | `/ui/setup/ui-manifest.json`'s `page` and `action` exposes are entries with `route` and `record-action` |
| R6, C6 | `ui › P2.09 component catalog page › an admin finds Components under User interface` | setup hub item `setup-item-core.components` in `setup-category-userInterface`; the list's `record-list`, search finds "Record list"; no `new-button` |
| R3, R7, R8, C6 | `… › the detail page documents a component` | `kn.record-list`: summary with key, version, import line; `prop-collection`, `prop-routes.list`; test ids `record-list` and `row-{index}`; a11y pattern |
| C5, C6 | `… › a code-only component says so` | `kn.button`: "Code only", its import line, `event-click` with `onClick`, `slot-children` |
| D5 | `… › the detail page lists what uses a component` | `kn.record-list`'s `component-used-by` lists `core.app.records` (needs spec p2/08's graph) |
| C7 | `… › no page's code carries a descriptor` | an admin's walk through the catalog pages and a member's walk: no JavaScript body holds the `kn.record-list` descriptor's description |
| Q1 | `… › a member gets not-found for the catalog` | `/components` shows `not-found-page` and requests nothing under `/ui/setup/` |
| R8 | `… › the catalog pages have no serious axe violation` | `/components` and a detail page |

### Internal (unit tests)

| Rule | Test | Repo |
|---|---|---|
| K1 | `packages/{ui,blocks}/src/descriptors/descriptors.test.ts › every exported component has one descriptor` | kn-sdk-web |
| K2 | `… › descriptors validate against component.v1`, `… › keys follow export names` | kn-sdk-web |
| K3 | `… › props agree with the TypeScript props` (type test; plus the schema-derived props type) | kn-sdk-web |
| K4 | `… › default test ids match testIds` | kn-sdk-web |
| K5, R2 | `catalog.test.ts › catalog.json is fresh` | kn-sdk-web |
| K6 | `… › stories read a11y from the descriptor` | kn-sdk-web |
| K7, C7 | Biome restriction; `tests/browser/harness.spec.ts › no chunk holds a descriptor` | kn-sdk-web |
| K8, C8 | `scripts/catalog-versions.test.ts`: changed contract without a bump; a removed prop, event, slot, part or a new required prop without a major; a new entry at `1.0.0` | kn-sdk-web |
| S1 | `scripts/check-catalog.test.ts › every registry and exposed key has a descriptor`, `… › no orphan page or action descriptor`, `… › a key in two sources fails` | kn-shell |
| S2, R2 | `… › catalog/components.json is fresh and valid` | kn-shell |
| S3, C7 | `scripts/check-bundles.test.mjs › no chunk holds a descriptor` | kn-shell |
| S4 | `… › every seeded component route names a route entry` | kn-shell |
| C6 | `mfe/setup/src/blocks/pages/components/ComponentSpec.test.tsx` (`kn.component-spec` and `kn.dependants-list`, §10 N3): sections, nested prop rows, code only, used-by listed, unknown id | kn-shell |
| P1 | `core_model::packages::components_validate_against_component_v1` | kn-core |
| P2, R5 | `core_model::packages::component_targets_name_route_components` (a target naming an unknown key, and one naming a code-only key, are refused) | kn-core |
| P3 | `core_model::packages::record_actions_name_record_action_components` | kn-core |
| C1 | `core_model::packages::components_is_a_readonly_config_collection` (kind, natural key, no read permission); the core package collection snapshot | kn-core |
| C4, D5 | `core_config::graph::route_targets_are_edges_to_components` (spec p2/08's graph; a dropped component with a route dependant is refused) | kn-core |
| R2 | ~~`distribution_test.py › catalog skew fails check`~~: retired, no copy can skew (§10 N1) | kn-dev |
| C2 | `npm run check`: `component.v1` compiles, its examples validate; `packages/system-modules/kn-shell/components.json` entries validate, are sorted and canonical | kn-protocol |

## 7. Contracts touched

- kn-protocol `schemas/ui/component.v1.schema.json` (new; kelta-io/kn-protocol#31) and the generated
  `ComponentDescriptor` types in `@kn/protocol`.
- kn-protocol `packages/system-modules/kn-shell/components.json` (new; when built), with its
  checks in `scripts/validate.mjs`.
- kn-protocol `schemas/ui/ui-route-target.v1.schema.json`: the `component` branch's `ref` carries
  `x-kn-ref` → `components` (with spec p2/08's restructuring into branches), and its description
  names the catalog.
- kn-protocol `schemas/ui/ui-route.v1.schema.json` and `ui-setup-category.v1.schema.json`
  `examples`: the two new routes and the `userInterface` category.
- kn-protocol `schemas/config/types/components.v1.schema.json` (spec p2/08's generator).
- No OpenAPI change: the generic record API serves the collection. No new error code.

## 8. Docs to update

- kn-sdk-web `CLAUDE.md` (package map: `src/descriptors/`, `catalog.json`; idioms: "every
  exported component has a descriptor"), `.claude/docs/architecture.md`, `playbooks.md` (add a
  component: descriptor, versions, catalog release chain).
- kn-shell `CLAUDE.md` and `.claude/docs/` (the catalog merge, S1–S4, the catalog page).
- kn-core `CLAUDE.md` and `docs/schema.md` (`components`, P1–P3).
- kn-protocol `README.md` (`component.v1`, the copied catalog).
- kn-dev: `scripts/distribution.py` docs in the agent guide (→ `distribution.yaml`: the catalog
  skew), `acceptance/api/README.md`, `acceptance/ui/README.md`, this status line, the Phase 2
  README row; the inventory rows `core.ui-meta.page-builder`, `core.modules.ui-bundles` and
  `sdk.components` get a note naming this slice.

## 10. Implementation notes

Audit of `main` at `e2450d22c` (2026-12-11): every rule of §6 has its test. Departures from the
text above:

- **N1. No catalog skew check.** Spec ops/monorepo D6 made kn-shell's `catalog/components.json`
  the one file. kn-core's `metadata/system/records/components.json` and kn-protocol's
  `packages/core/records/components.json` are symlinks to it (`monorepo/symlinks.txt`), and a
  platform version is one kn-dev commit. `distribution.py check` dropped its catalog skew check, and
  the `distribution_test.py` case went with it. The black-box guard, "the setup bundle exposes only
  catalogued keys", stays.
- **N2. kn-protocol's copy** is `packages/core/records/components.json` (a symlink, above), not
  `packages/system-modules/kn-shell/components.json` (§7): core's package installs the catalog (D3).
- **N3. The detail page is a view.** Slice p2/41 (admin as views, kelta-io/kn-shell#71) turned the
  setup pages into view blocks. Route `core.components.detail` now targets the view
  `core.components.detail` (`kn-core/metadata/system/records/ui-views.json`). That view draws the
  blocks `kn.component-spec` and `kn.dependants-list`, tested in kn-shell
  `mfe/setup/src/blocks/pages/components/ComponentSpec.test.tsx`. The `component-*` test ids and
  the acceptance cases are unchanged.
- **N4. Later slices widened the catalog** as §1 foresaw: the `view` and `slot` placements and
  `bundle: setup` (p2/29, p2/41), renderers and surfaces (ops/ui-portability R5), compat vectors
  (`kn-sdk-web/scripts/catalog-versions.test.ts`), and no module UI code (p4/16). §6's C5 row
  already states the widened rule.
