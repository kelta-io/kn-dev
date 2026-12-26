# 2.42 — Trees: hierarchies as config, lazy server-side levels, `kn.tree` and `kn.tree-select`

> **Current contract:** For the current wire contract, [P10/09 R23](../p10/09-wire-ids.md) requires the collection’s typed wire ID as the start of `ancestorsOf` and `descendantOf`. A malformed, bare or wrong-prefix ID is `400 INVALID_QUERY`; a valid missing record yields an empty walk. R11’s root-first ordering remains required.

> **Status:** 🟡 In progress (2026-11-27). §5 answered by Craig (2026-11-27). Part 1, the server and
> the contracts (R11–R16, C1–C4, C7, C8), is built. Part 2, `kn.tree`, `kn.tree-select` and the
> shell (R1–R10, R17–R25, C5, C6, C9, C10), is built; its `acceptance/ui/tests/tree/` cases wait
> for their first gate run (§8 → Part 2).
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell, acceptance · **Extractor session:** this
> PR's · **Implementer session:** p2-42-tree
> **Reference:** `kelta-io/kelta` at `0e1bb42b`. It has no record tree. Its only trees are the
> menu builder's `MenuTreeView` (`kelta-ui/app/src/pages/MenuBuilderPage/MenuBuilderPage.tsx`) and
> `parentId` nesting of `ui-menu-items` (`kelta-ui/app/src/utils/bootstrapCache.ts`). The job comes
> from Kelta Next's own hierarchy page (#741, #807; spec p2/22 → Shell → Hierarchy) and from a
> design review of a lab tenant. That tenant's model nests three ways:
> - template → stage → task;
> - process → task;
> - an agreement whose `parent_agreement` is another agreement.

## 1. Scope

**Inventory rows**
- New: `shell.tree` (the `kn.tree` block), `shell.tree-select` (the reference field control) and
  `core.query.hierarchy` (the tree filter operators).
- Changed: none. #741's hierarchy page has no inventory row; it is rebuilt on `kn.tree` under
  `shell.tree`.

**What this slice makes work.** A tenant defines a tree in configuration, places it on any view,
and it stays fast at any size. It has three parts:

1. **A config type, `ui-hierarchies`.** It replaces the `hierarchy-definition` data row. A tree is
   a list of levels, each level a collection and the lookup that ties it to its parent level. A
   level can also recurse on its own lookup.
2. **Server-side levels.** The client asks for one level of one parent at a time. Three things
   come back from the server:
   - child counts, from the existing `_aggregate`;
   - the ancestor path of a search hit, from a new `ancestorsOf` operator on recursive levels;
   - a refusal when a write would make a cycle.
3. **The `kn.tree` block and the `tree` renderer for reference fields** (`kn.tree-select`).
   - They load lazily and page each level.
   - They draw a flat, virtualized row list.
   - The row-list model is pure, so the native renderers can reuse it (plan W3).

The hierarchy page (#741) is rebuilt on the block. Its `fetchAllPages`-everything read model is
deleted. No gate suite moves: this slice adds new suites.

## 2. Behavior to keep

Rules that #741's hierarchy page has today (kn-shell `src/pages/HierarchyPage.tsx`,
`directoryRecords.ts`, `HierarchyBreadcrumbs.tsx`, `hierarchySelection.ts`) and the new slice
keeps.

| # | Rule | Reference |
|---|---|---|
| R1 | A node shows its label; a node with children shows an expander with `aria-expanded`. Expanding shows its children, collapsing hides them. | `HierarchyPage.tsx` |
| R2 | Children are sorted by label (locale compare) unless the level names a `sort`. | `directoryRecords.ts` (sort by `record_label`) |
| R3 | Search matches a node's label or its search key, case-insensitively. Every hit is shown with its ancestor path expanded, and nodes that are neither hits nor ancestors of hits are hidden. | `HierarchyPage.tsx` (visible/matches loop) |
| R4 | Selecting a node shows its record (or scopes a list to it). The selection survives a reload per user, workspace and tree. | `HierarchyPage.tsx` (`sessionStorage` key `hierarchy-selection:…`) |
| R5 | Breadcrumbs show the selected node's ancestor path; choosing one selects that ancestor. | `HierarchyBreadcrumbs.tsx` (`ancestorPath`) |
| R6 | A level whose collection the caller may not read (`403`) is empty, and the tree still renders. | `directoryRecords.ts` (catch `403` → `[]`) |
| R7 | Only fields the caller may read are fetched and shown (sparse fieldsets, the caller's read scope). | `directoryRecords.ts` header comment, `fields[…]` |
| R8 | Presets filter nodes by kind and status. | `directoryRecords.ts` `presets` |
| R9 | `listScopes`: a scoped list shows the records of the branch selected in the tree, by a per-route field. | spec p2/22 → Hierarchy, `scoped` |
| R10 | On `core.app.home`, a tree route keeps the tree beside every app page. | `hierarchyMode.ts` `homeHierarchy` |

New rules (this slice):

| # | Rule |
|---|---|
| R11 | `GET /{slug}/api/{collection}?filter[<ref>][ancestorsOf]=<id>` answers the records on the path from the root to `<id>`'s parent, root first, through the self-referencing lookup `<ref>`. It runs as one recursive query in the caller's `TenantTx`, so RLS and the caller's read scope apply to every step. A step the caller cannot read ends the path there. |
| R12 | `ancestorsOf` and `descendantOf` are allowed only on a lookup whose `referenceCollectionId` is its own collection. Any other field answers `400` `INVALID_QUERY` with the existing detail form `operator '<op>' does not apply to field '<f>' of type <T>`, and the operators join the detail's accepted list. |
| R13 | `filter[<ref>][descendantOf]=<id>` matches every record below `<id>`, at any depth up to `query.hierarchy.max-depth`. It is the scope a list gets from a selected branch. |
| R14 | Recursion stops at `query.hierarchy.max-depth`, a setting with a seeded default of 32. Deeper rows are left out: no error, and `meta.truncated: true` on the answer. A cycle already in the data ends the walk (the SQL `CYCLE` clause) and never loops. |
| R15 | A write that would make a cycle is refused with `422` and the code `HIERARCHY_CYCLE`, pointing at the lookup field. That means a lookup marked `hierarchical: true` set to the record itself or to one of its descendants. The check runs in the write's transaction. |
| R16 | Child counts come from the existing `GET /{slug}/api/{child}/_aggregate?groupBy=<ref>&filter[<ref>][in]=<ids>`: one request per loaded page of nodes and child level. The read scope applies, so a count never reveals rows the caller cannot read. |
| R17 | `kn.tree` loads the root level, then each node's children only when it is expanded (or prefetched on focus or hover). Each level is paged: `pageSize`, default 50, clamped to the list maximum. A "Show more" row loads the next page. No request ever reads a whole collection. |
| R18 | `kn.tree` renders only the rows in view plus an overscan, from a flat list of visible rows (depth, expanded, `hasChildren`, `loading`, `more`). So the DOM row count stays bounded with 10,000 loaded nodes. |
| R19 | Keyboard and ARIA follow the WAI-ARIA tree pattern: `role="tree"`/`treeitem`, `aria-level`, `aria-setsize`, `aria-posinset`, `aria-expanded`, `aria-selected`; arrows, Home, End, `*`, and type-ahead. Virtualization keeps `aria-setsize` and `aria-posinset` correct. |
| R20 | Search (R3) runs on the server. For each level it runs `filter[<label or searchFields>][icontains]=<term>` with page size `searchLimit` (default 50). For a hit on a recursive level, `ancestorsOf` fetches its path; on a non-recursive level, its parent lookups do. The tree shows the merged paths. A truncated search says so ("Showing the first N matches"). |
| R21 | `selection` is `none`, `single`, `multi` or `checkbox`. The `select` event's payload is `{level, id, ids}`, for `setState` or `navigate`. With `checkbox`, checking a parent checks its loaded descendants only, and the payload says `partial: true` when unloaded ones exist. |
| R22 | With `reparent: true`, dragging a node onto another node of the parent level (or of its own level, when recursive) writes the node's parent lookup with one `PATCH`. The record's update permission and the field's edit permission apply. The server refuses a cycle (R15). A refused write puts the node back and shows the error. Keyboard users have a "Move to…" action with the same effect. |
| R23 | A realtime record change on a level's collection updates only the cached child lists that hold the record, plus the new parent's, when the event carries the lookup. Otherwise it refetches only the levels of that collection that are loaded. It never refetches the whole tree. |
| R24 | A reference field with renderer option `tree` (`kn.tree-select`), on a field marked `hierarchical: true` or naming a `ui-hierarchies` entry, opens a picker that is a `kn.tree` with `selection: single`. It shows the current value's path. The picker never offers the record itself or its descendants. |
| R25 | Expanded nodes, the selection (R4) and the scroll position persist per user, tree and view through the user-preferences setting (spec p2/23), never through browser storage directly. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The tree definition is a config type, `ui-hierarchies`** (`kn-protocol/schemas/config/types/ui-hierarchies.v1.schema.json`), not a data row with `entry_key: hierarchy-definition` inside the route's collection. It is a config row: validated, part of plan/apply, exported, and broadcast on change (rule 3). | yes (config) | Today's definition is unvalidated JSON in tenant data, with no contract (rule 9) and not in `kn config pull`. |
| C2 | **A level is declared, not coded.** `levels[]: {key, collection, parent?: {level, field}, recursive?: <self lookup>, label, searchFields?, sort?, filter?, icon?, badge?, status?, open?: route}`. `filter` is the list grammar's fixed filters. Join chains and the read-model fields `record_label`, `node_kind`, `search_key` and `parent_node` go away. | yes | Rule 1: the old code hardcodes the attribute names `starts`, `ends`, `effective_at`, `aggregate_version`, `stage` and `event` (`directoryRecords.ts`), a tenant's model written into the shell. |
| C3 | **Effective dating and status history are not tree features.** A level that should show only current rows uses `filter` with `$today`-relative operators, and status is a field or a formula field. The token grammar (`{"$today": "<duration>"}`, `{"$now": …}`, `{"$user": "id"}`; a string is a literal) is kn-dev spec p8/18's. | yes | Same reason as C2. Formula fields (p2/27) already express "latest status". |
| C4 | **`hierarchical: true` on a self-referencing lookup field** turns on R12–R15 and the `tree` renderer for that field. | yes | It is metadata, and the cycle check costs a recursive read, so only fields that are trees pay for it. |
| C5 | **The tree is a placeable view block (`kn.tree`)**, not a shell page mode. A route's `hierarchy: tree` becomes a seeded view: `kn.split-view` (built in p2/45 R37–R40; its primary writes the selection, the detail binds it), or until that exists a `kn.grid`, of `kn.tree` plus `kn.record-detail`. `hierarchy: scoped` becomes a `kn.record-list` whose `fixedFilters` binds `$state.selected` with `descendantOf` or `eq`. `kn.record-list`'s `hierarchy` prop is deprecated (1.8.0) and removed one minor later, once the route rows are migrated by the seeded data migration. | yes | Rule 7, and the plan's portability contract: only view blocks reach the native renderers. The shell stops special-casing a list route. |
| C6 | **Search runs on the server** (R20), not by filtering every loaded node in memory. | yes | That needs every node loaded, the cost this slice removes. |
| C7 | **Child counts reuse `_aggregate`** (R16). No new `meta[childCount]` member. | no | The existing endpoint already does one grouped query under the read scope. |
| C8 | **No materialized path, closure table or `ltree` column.** Recursive levels use a recursive CTE on the indexed lookup column; core-storage already indexes every reference (`core-storage/src/plan.rs:161`). | no | The simplest sound design. Revisit only with a measured deep-tree case beyond R27's budget. |
| C9 | **Selection and expansion persist through user preferences** (R25), not `sessionStorage`. | yes (survives devices) | The portability contract: no browser storage in blocks. |
| C10 | **The row-list model is pure TS for now** (`@kn/blocks/src/tree/model.ts`: no React, no DOM), with conformance fixtures in `kn-protocol/ui/conformance/tree/`. It moves into `kn-ui-core` with the rest of the view runtime (plan W3). | no | The native renderers reuse it unchanged. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `directoryRecords.ts`'s join engine (`joins`, `from` with `+`, `target`/`fallback`) | It replaced relationships with a client-side join; levels plus lookups and `include` cover the same job (C2). | `kn-shell/src/pages/directoryRecords.ts` |
| `history` (latest-event status per subject) | It is tenant-shaped (C3); a formula or rollup field gives the same answer on the server. | same file |
| `fetchAllPages` over every source | The cost this slice removes (R17). | same file |

## 5. Open questions

All three were answered by Craig on 2026-11-27, each as recommended:

1. **Drag to reparent (R22) is in this slice.** It is one `PATCH` plus the server cycle check, and
   template → stage → task trees are edited that way.
2. **`checkbox` selection covers loaded nodes only (R21)**, and says `partial: true` when unloaded
   descendants exist. Selecting a whole subtree on the server (a `descendantOf` bulk action) is
   its own later slice.
3. **`query.hierarchy.max-depth` defaults to 32 (R14).** It is a setting, so a tenant with deeper
   data raises it without a deploy.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R19 | `acceptance/ui/tests/tree/render.spec.ts › expands, sorts, keyboard and aria` | Kelta Next suite (black-box) |
| R3, R20 | `acceptance/ui/tests/tree/search.spec.ts › server search shows hits with their paths` | Kelta Next suite |
| R4, R25, C9 | `acceptance/ui/tests/tree/persist.spec.ts › selection and expansion survive reload and a second browser` | Kelta Next suite |
| R5 | `acceptance/ui/tests/tree/render.spec.ts › breadcrumbs select an ancestor` | Kelta Next suite |
| R6, R7 | `acceptance/ui/tests/tree/access.spec.ts › unreadable level is empty; hidden field never requested` | Kelta Next suite |
| R8, R9, R10, C5 | `acceptance/ui/tests/tree/hierarchy-views.spec.ts › seeded hierarchy view: presets, scoped list, home tree` | Kelta Next suite |
| R11 | `acceptance/api/tests/hierarchy.spec.ts › ancestorsOf returns root-first path` | Kelta Next suite |
| R11 (RLS) | `acceptance/api/tests/hierarchy.spec.ts › ancestorsOf stops at an unreadable step and never crosses tenants` (tenants); kn-core `records_it::hierarchy::scope_applies_to_every_step` and `core-query::hierarchy::scope_ends_the_walk` (each step's read scope) | Kelta Next suite + kn-core DB |
| R12 | `acceptance/api/tests/hierarchy.spec.ts › operator refused on a non-self lookup` | Kelta Next suite |
| R13 | `acceptance/api/tests/hierarchy.spec.ts › descendantOf scopes a list` | Kelta Next suite |
| R14 | `core-query::hierarchy::depth_cap_truncates` and `::cycle_in_data_terminates`; `records_it::hierarchy::depth_cap_sets_truncated`; `acceptance/api/tests/hierarchy.spec.ts › past max-depth the walk is truncated` | kn-core DB + suite |
| R15, C4 | `acceptance/api/tests/hierarchy.spec.ts › cycle write answers 422 HIERARCHY_CYCLE` | Kelta Next suite |
| R16, C7 | `acceptance/api/tests/hierarchy.spec.ts › child counts by parent respect read scope`; kn-core `records_it::hierarchy::child_counts_respect_read_scope` | Kelta Next suite + kn-core DB |
| R17, R18 | `acceptance/ui/tests/tree/scale.spec.ts › 10k nodes: one level per request, bounded DOM rows` | Kelta Next suite (seed: one bulk job, spec p6/09; skips until p6/09 lands) |
| R18, C10 | `kn-sdk-web blocks/src/tree/model.test.ts` against `kn-protocol/ui/conformance/tree/*.json` | kn-sdk-web unit |
| R21 | `kn-sdk-web blocks/src/tree/model.test.ts › checkbox partial` and `acceptance/ui/tests/tree/select.spec.ts › checkbox checks loaded descendants and marks partial` | unit + suite |
| R22 | `acceptance/ui/tests/tree/reparent.spec.ts › drag and Move to… write the lookup; refused cycle reverts` | Kelta Next suite |
| R23 | `kn-sdk-web blocks/src/tree/cache.test.ts › change invalidates only the affected parents` | kn-sdk-web unit |
| R24 | `acceptance/ui/tests/tree/tree-select.spec.ts › picker excludes self and descendants` | Kelta Next suite |
| C1 | `acceptance/config/tests/ui-hierarchies.spec.ts › plan/apply/export round trip; invalid level refused` | Kelta Next suite |
| C1 (rule 3) | `core-metadata::config::tests::phase1_types` (a config type: every write is a version and a `ConfigChanged`) | kn-core unit |
| C2, C3 | `acceptance/config/tests/ui-hierarchies.spec.ts › schema has no join or history members` | Kelta Next suite |
| C5 | `kn-shell src/pages/hierarchyMode.test.ts › deprecated prop maps to the tree block (kn-dev spec p2/42 C5)` (deleted with the prop) | kn-shell unit |
| C6, C8 | covered by R20 and R11/R13 | — |

**Performance budget (R27, recorded in `reports/`).** Seed: three levels, 10,000 nodes, plus a
recursive level 12 deep.
- The root level paints within 300 ms of the view's data on the dev stack.
- Each expand makes at most two requests: the child page and its counts.
- Search makes at most one request per level, plus one `ancestorsOf` per hit level batch.

## 7. Contracts touched

**New**
- `kn-protocol/schemas/config/types/ui-hierarchies.v1.schema.json`
- `kn-protocol/ui/conformance/tree/` (row-list fixtures)

**Changed**
- `kn-protocol/openapi/…` records list: the filter operators `ancestorsOf` and `descendantOf`, the `meta.truncated` member, and the `HIERARCHY_CYCLE` error in `errors.yaml`.
- Field definitions: `hierarchical` on lookups.
- `kn.tree` and the `tree` renderer option for reference fields, in the catalog
  (`kn-shell/catalog/components.json`, `view-runtime/compiled.json`, and the descriptors in
  `kn-sdk-web/packages/blocks/src/descriptors/`).
- `kn.record-list` 1.8.0: `hierarchy` deprecated, and its `tree` param (which `ui-hierarchies` row a
  `hierarchy: tree` route shows).
- `kn.tree` 1.0.0 and `kn.tree-select` 1.0.0 (code only), `kn.field-control` 1.3.0 (`recordId`).
- The settings catalog: `ui.tree.state` (a user setting, R25).
- The operator matrix (`kn-core/crates/core-catalogs/src/filter.rs`): two operators in a new
  `Hierarchy` family, allowed only on self lookups.
- The settings catalog: `query.hierarchy.max-depth`.

## 8. Docs to update

**Specs and inventory**
- p2/22 → Shell → Hierarchy now points here.
- p2/28's hierarchy note.
- `inventory/features.yaml` rows `shell.tree`, `shell.tree-select` and `core.query.hierarchy`
  (there is no `shell.hierarchy` row).
- This spec's status line.

**Directory docs**
- `kn-shell/CLAUDE.md`: the hierarchy page is gone.
- `kn-sdk-web/CLAUDE.md`: the `blocks/src/tree/` model.
- `kn-core/CLAUDE.md`: the query operators.

**Phase index**: `specs/p2/README.md` slice table, row 42.

**Part 2 as built (2026-11-27).** Where the build reads the rules above more narrowly, or
differently, and why:
- **C5: the route prop maps onto the block in the shell, not onto a seeded view.** No seeded route
  uses `hierarchy` (`core.app.home` is `shell.app-home`), so no seeded data migration exists to
  run. kn-shell's `HierarchyFrame` renders `kn.tree` directly from a `hierarchy: tree` home route
  (the route's `tree`, else the first `ui-hierarchies` row whose root level reads `collection`)
  and keeps it beside every app page (R10), with its state under `<tree>:app` (R25). A
  `hierarchy: scoped` list takes its filter from the tree's own levels (`scopeFilter`: `eq` on a
  later level's tie, `descendantOf` on the selected recursive level), so `listScopes` is gone. A
  tenant's route rows move to views at its Phase 7 move; the prop goes one minor after 1.8.0.
- **R21: the selection reaches a view through its state, not an event.** `kn.tree` writes the
  selected id (comma-joined for `multi` and `checkbox`), level and collection to the state entries
  `state`, `levelState` and `collectionState`; `onSelect` (with `partial`) is code only. A view
  action reads the state, as every view input does (spec p6/06 C17).
- **R24: `hierarchical: true` alone opens the tree picker.** `FieldControl` gives every
  `hierarchical` lookup `kn.tree-select`; a renderer option `tree` naming a `ui-hierarchies` entry
  for a non-self lookup is not built (no lookup needs it yet).
- **Bundle budget.** `kn.tree` and `kn.tree-select` load lazily (the view registry and
  `FieldControl`), so the shell's end-user graph stays inside B5.
- **Not run yet:** `acceptance/ui/tests/tree/` needs a stack built from this branch; it runs in the
  next gate. The performance budget's numbers come from that run (`reports/p2-42-tree-performance.md`).
