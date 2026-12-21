# P8.34 — The main record list on the shared core

> **Status:** 🟡 Built (2026-12-21); waits for Craig's security review. The four parity suites ran on a local all-in-one Phase 2 stack (§9). Q1–Q4 decided by Craig (§5). Two points the build changed: the zone a list draws in (C7, decided: the record page's) and the end-user bundle budget (R9). Prerequisite of [p8/26](26-list-selection-mass-edit-export.md) (Craig, 2026-12-21: "move the main list to the shared core first, then build selection once"). Written from a read of the code by an extractor session.
> **Security slice:** it adds a core effect and touches listed paths (§7), so the PR waits for Craig's review (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-ui-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/`, `acceptance/`. One PR · **Implementer session:** a different session.
> **Reference:** none; the behavior to keep is Kelta Next's own list. **Source checked:** kn-dev `main` at `e647f6185`.

## 0. Why

`/app/o/:collection` (route `core.app.records`, `kn-core/metadata/system/records/ui-routes.json:153`, component `kn.record-list` with `views`, `slots`, `rowActions: [edit, delete]`) is drawn on the web by the React `RecordList` (`kn-shell/src/pages/blocks.tsx:76`) with its own queries, URL state and view writes. The core has a second implementation of the same list (`kn-ui-core/…/models/record_list.rs`, `record_list_views.rs`), drawn by `RecordListNode`. Views, and the Apple app **on this same route** (`kn-apple/…/Wire/WorkspaceManifest.swift:212`, a `component` target), already use it. So only the web route page is left, and every list feature is written twice. p2/46 §7 kept the route pages standalone and planned the `{component}` target for them (R37). This slice uses it for the list only.

Precedent: the default record page moved by opening a core target from the shell (`recordPage`, `DefaultRecordView` in `kn-shell/src/pages/ViewPage.tsx:181`), with the standalone page as fallback. The list needs no new target.

## 1. Scope

Inventory rows: `core.ui-meta.list-views`, `shell.list-view-modes` (same jobs, one implementation; no status change). The shell's `kn.record-list` route pages (plain and `hierarchy: scoped`) open `{component: {key: "kn.record-list", props}, params, query}` through `CoreView`; the core gains the URL write and read it lacks and the filter chips; the standalone views mode is deleted. No selection, bulk action or export (p8/26). Detail, form and tree route pages stay as they are.

### Parity inventory

"Core" is `kn-ui-core/crates/kn-ui-core/src/models/`: RL = `record_list.rs`, RV = `record_list_views.rs`. "Yes" means read in the code, not run on this route.

| Job of the list today | Core | Evidence or gap |
|---|---|---|
| Definition, loading, error with retry, `list-misconfigured`, `$user` with nobody signed in | Yes | RL:226 `resume`; `RecordListNode` states |
| `fixedFilters` (`$route`, `$user`, org node, `$today`, `$now`), bound once per load | Yes | RL:154 `bound_fixed`; RV `BOUND_AT` |
| URL state **read** at open (`view`, `filter`, `sort`, `page`, `pageSize`, `group`, `mode`, `cols`) | Yes | RV:556 `begin`; `query.rs` `parse_url` |
| URL state **written** as the user changes it | **No** | RV:707 `set_url` keeps it in the block; `navigate` has no `query` (`core-effect.v1`) → R2 |
| URL changed outside (back, forward, a link to the same list) | **No** | `core-input.v1` has no input for it → R3 |
| Saved views: list, select, default precedence, pinned `view`, missing view reads nothing | Yes | RV:266 `effective`, RV:592 `read_views` |
| Save as, publish, rename, set default, update, delete, their permissions, `DEFAULT_VIEW_EXISTS` | Yes | RV:1982 `view_event` and the view writes |
| Filter builder (relative values, 300 ms), column chooser, multi-sort (5) | Yes | RV:951 `builder_event`, RV:2603, RV:2353 |
| Applied-filter **chips** with remove (ops/ui-ledger R25) | **No** | only `RecordListViews.tsx:929`; no model member → R5 |
| Modes table, kanban (move by drag and keyboard), calendar, gallery; mode field; fallback notice | Yes | RV:266, RV:1165 `read_month`, RV:1532 `move_card` |
| Group by with totals, "too large" notice, collapse | Yes | RV:720 `read`; collapse is the renderer's, as today |
| **Density** picker (`ui.density`) | **No** | `DensityPicker` in `RecordListViews.tsx`; `RecordListNode` draws none → R6 |
| Mode choice kept per view (`ui.list.mode-choices`, p2/28 R7) | Partly | RV:1440 writes it; a new session reads `manifest.settings` (RV:556), which the write is not seen to update → R7 |
| Search (display field, else `id`) | Yes | RL:317 `search_of`. Not in the URL today either |
| Pagination, page sizes, clamped note, page past the end | Yes | RL:1759, RV:75, `answered` |
| Plain list (`views` off): route `filters`, one sort, `title`, `columns`, `columnLayout`, `defaultSort`, related columns | Yes | RL:96, RL:179, RL:353 |
| Column heading override `tenant.record-list.<collection>.<field>` | Yes | RL:855 |
| New; row edit, delete with cascade confirm, read-only collection refusal | Yes | RL:951, RL:1543; New also carries route-bound `eq` filters (RL:885), a gain |
| Row click and first-cell link; `rowParams`; `selectState` | Yes | RL:825, RL:1308 |
| Favorite in the header | Yes | RL:874 builds it from `routes.list`; today it is the current page. Same for the seeded route |
| Live updates (p3/12 C11) | Yes | RL:1633 `changed`; `hold_collections` |
| Slot `list.toolbar` (the only `list.*` slot) | Yes, host | `RecordListNode.tsx:189,367` reads `useRecordPage().toolbar`; the page keeps its `RecordPageProvider` |
| `hierarchy: tree` / `scoped` | Host | `pages/blocks.tsx`, unchanged; scoped adds its filter to `fixedFilters` |
| `extraColumns` (code only, p2/33 R32) | No, not needed | only the setup bundle's `ConfigEditor.tsx:277`, which keeps the standalone plain list |
| Rows shown at once on return (React Query cache) | **No** | the core keeps no rows across sessions (p2/46 R41); Q2 |
| Cell tooltip with the raw value | No | display text (p2/46 §7, open gaps); C4 |

Gaps the parity run found (2026-12-21):

| Job of the list today | Core | Gap and what was done |
|---|---|---|
| A `DATETIME` falls on its calendar day, and buckets, in the **browser's** zone | Differs | The core uses the user's zone, as the record page, lists inside views and the Apple list already do. Kept, as a visible change (C7). |

**Other hosts of the standalone `RecordList`:** the setup bundle's `ConfigEditor` (plain, `extraColumns`) and `FlowDesigner` (plain, `fixedFilters`, `flows/FlowDesigner.tsx:731`). Neither passes `views`. Module UI code is retired (p4/16); no consumer of `@kn/blocks` outside this repo is known *(unverified)*. So the standalone component **stays for the plain list**, and its views mode has no user left after R1.

## 2. Behavior to keep

Kept: p2/28 (all list and view rules), p8/18 R14–R16, p3/12 C11, p2/22 hierarchy, p2/34 R19 (slots), p2/45 R38, ops/ui-ledger R25. The black-box suites that drive the route today pass **unchanged**, with the same test ids.

| # | Rule |
|---|---|
| R1 | A `kn.record-list` route page on the web opens the core's `component` target with the row's `params` as props, the route's path params and the URL's query, as Apple does. The page is keyed by the route, collection and props (scoped: the added filter), **not** the query: a query change keeps the session. Toolbar slot items, the scoped presentation and realtime behave as today. |
| R2 | When a views-mode list's URL state changes by the user's action (or when a page past the end moves back), the core emits a new effect `routeQuery {session, query}` with the whole list query as `write_url` writes it. The web replaces (never pushes) the current history entry's query, keeping parameters the list does not own. Opening with a clean URL emits nothing, so a default view does not rewrite the address. A host with no address bar (Apple, MCP view) ignores it. A list inside a view or slot emits it too, but the web writes the address only for the list's own route page: no view session is given the page's query, so a written address would not be read back. |
| R3 | A new input `routeQuery {session, query}` carries an address change the core did not cause. The list re-reads its URL state, resets the mode-field choice and builder rows, and reads again; search text stays. A query equal to the one last emitted or applied does nothing (no loop). |
| R4 | A link to another collection's list, or from tree to scoped, opens a new session; nothing of the previous list's state (search, collapsed groups, dialogs) carries over. |
| R5 | The model gains `chips: [{key, label, removeLabel}]`, one per applied condition in order, label "field operator value" with relative values in words; the event `filterRemoveApplied {key}` drops it from the URL state. Web and Apple draw them; test ids `list-filter-chips`, `filter-chip-<i>`, `filter-chip-remove-<i>`. |
| R6 | The web renderer draws the density picker (`list-density`) beside the columns from the host's existing `BlocksDensity` port, as today. It is appearance, not list logic, so the core model does not carry it; Apple has none. |
| R7 | A mode switch survives leaving the list and coming back without a reload: after `own_setting` stores it, the core's copy of the setting holds the new value for later sessions, until the host supplies newer settings. |
| R8 | If the core cannot load or the session fails, the page shows the core's error with retry, or the route error page. There is no fallback to a second list (Q1). |
| R9 | The route list's first rows do not wait for a second compile or definition read: the core is started at boot (p2/46 R57) and the reads it shares are primed into the host's cache (p2/46 R17). The end-user JavaScript budget (B5) **grows**, against the draft of this rule: the route list draws with the view runtime, whose chunk (`CoreView` and its blocks, about 125 kB) was outside the end-user walk. The graph is 1,293,566 bytes; the budget is that plus 4% (1,345,309). Loading the list page lazily inside `blocks.tsx` would only have hidden the bytes from the check. |
| R10 | The React `RecordList` keeps the plain list only. `RecordListViews`, `KanbanBoard`, `CalendarMonth`, `GalleryGrid`, the React mode-choice hook and view writes, and their tests are deleted; `RecordList` drops `view` and `views`. `state.ts` keeps what `RelatedList` (`referenceQuery`) and public types use. The `kn.record-list` descriptor keeps `views` and `view` for views and routes. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | One list for web and Apple on the route. | no | The point of the slice. |
| C2 | A new effect and input, not `navigate` with a query (p2/46 R47 said `navigate {replace}`). | no | `navigate` names no session, and Apple would treat a replace of the same route as opening it again. |
| C3 | Returning to a list shows its loading state until the read answers (Q2). | yes | p2/46 R41. |
| C4 | A cell's tooltip is its display text. | yes | As every view list today. |
| C5 | Route `params` are checked against the catalog schema; a bad entry the shell's parsers dropped silently now shows the node's `VIEW_PROPS_INVALID` (Q3). | yes, only for a bad row | p2/46 R37; Apple already does this. |
| C6 | `@kn/blocks`' `RecordList` loses `views`. | to SDK importers | Q4. |
| C7 | The route list shows datetimes, and places them on calendar days, in the zone the default record page and `detail.page` views use (p2/43 Q1: the user's profile `timezone`, seeded for a new user from `users.timezone.default`, else the device's), not always the browser's. Both are sessions of one core runtime, so they agree. The standalone form page, and the standalone record page shown when the core cannot draw one, still use the browser's. | yes | One zone for every core-drawn page. Decided 2026-12-21 (Craig: the recommended choice; the list and the record page agree). |

## 4. Not ported

| What | Why |
|---|---|
| Detail, form and tree route pages | Separate moves; the list is what p8/26 needs. |
| `extraColumns` in the core | A React callback cannot cross the boundary; its one user is a setup screen that stays standalone. |
| Moving the setup lists | No list feature is asked of them. They move if one is. |
| `list.toolbar` on Apple | Not drawn there today *(unverified)*; no change. |
| Search in the URL | Not there today. |

## 5. Decisions

Craig, 2026-12-21: Q1–Q4 are decided as recommended.

- **Q1. No fallback to the old list if the core fails (R8)**, as p2/46 Q1 decided for views. A fallback means keeping the 1,100-line views list alive, which is what this slice removes. Revert is one commit.
- **Q2. A short loading state when returning to a list is accepted (C3)**; measure it on staging. The alternative is a row cache in the core keyed by query, which p2/46 R41 rules out and p8/26 does not need. Scroll position on return must be checked before merge *(unverified either way)*.
- **Q3. Route params are strict (C5).** Before release, check each tenant's `ui-routes` rows that name `kn.record-list` against the schema.
- **Q4. `views` leaves the public React `RecordList` (R10).** Nothing in the repo uses it after this, and nothing is in production. Keeping it keeps two list implementations.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `acceptance/ui/tests/end-user/record-list.spec.ts`, `ui/tests/list-view.spec.ts`, `ui-runtime/tests/list-views.spec.ts`, `record-pages.spec.ts`, unchanged; `kn-shell` `pages/blocks.test.tsx › the list opens the component target; scoped adds its filter` | suites, unit |
| R2 | `list-views.spec.ts › columns, multi-sort and filters reach the URL` (kept); fixture `render/models/kn.record-list.route-query.json` (nothing on a clean open) | suite, conformance |
| R3, R4 | `list-views.spec.ts › back and forward restore the list`; `› a menu link to another view of the same list applies it`; fixture as above | suite, conformance |
| R5 | `list-view.spec.ts` chips case (kept); fixture `kn.record-list.views.json` | suite, conformance |
| R6 | `list-view.spec.ts` density case (kept) | suite |
| R7 | `list-views.spec.ts › a switched mode holds after leaving and returning, without a reload` | suite |
| R8 | `kn-shell` `pages/blocks.test.tsx › a core failure shows retry` | unit |
| R9 | `check-bundles` B5 | CI |
| R10 | `@kn/blocks` `RecordList.test.tsx` (plain cases kept); setup `ConfigEditor` and `FlowDesigner` tests; `catalog:versions` | unit |
| C1, C2 | `kn-apple` `RenderFixtureTests` on the new fixtures; Swift test that `routeQuery` opens nothing | conformance, unit |
| C3 | covered by R1 | |
| C4 | existing view-list fixtures | conformance |
| C5 | fixture `render/models/kn.record-list.bad-route-params.json` | conformance |
| C6 | `tsc` over the workspace | CI |

The jobs marked "Yes" in §1 had no black-box case on this path while the route was standalone; the four suites above are the parity check. Any that fails is a gap to add to §1 and fix in the same PR.

## 7. Contracts, security paths, size

**Contracts:** `kn-protocol/schemas/ui/core-effect.v1` (`routeQuery`), `core-input.v1` (`routeQuery`), `render-models/kn.record-list.v1` (`chips`), generated types, fixtures, `errors.yaml` unchanged, no server route and no data change. Whether the descriptor needs a `version` bump for the chips' test ids is `catalog:versions`' call.

**Listed security paths touched** (`.github/security-paths.yaml`): `kn-ui-core/crates/kn-ui-core/src/egress/` (where effects leave the core), `kn-sdk-web/packages/ui-core/src/host/` (executes them), `kn-shell/src/views/CoreRuntimeProvider.tsx`, `kn-apple/`. Possibly `kn-sdk-web/packages/mcp-view/` if its host must name the new effect *(unverified)*. Not touched: `ui-routes.json`, `ui_manifest.rs`, `kn-shell/src/boot/`, `src/realtime/`.

**Size:** one PR. By estimate, a few hundred lines added across core, schemas, the two renderers and the shell, and about 2,500 deleted with tests (`RecordListViews.tsx` alone is 1,146, the three mode renderers 596, `RecordList.views.test.tsx` 717). The risk is parity, not volume.

## 8. Docs to update

`specs/p2/46` (R37, R47 and the §7 "route pages stay standalone" note: the list has moved), `specs/p8/26` (the bar is built in the core, `RecordListNode` and Apple only; drop the `RecordList`/`RecordTable` work), `specs/p2/28` (which renderer), `kn-sdk-web/CLAUDE.md`, `kn-shell/CLAUDE.md`, `kn-ui-core/CLAUDE.md`, `kn-apple/CLAUDE.md`, `specs/p8/README.md`, this status line.

## 9. Verification and what is not verified

Run on 2026-12-21 on a local all-in-one Phase 2 stack (services of `main` at `a19c5e04b`, this
branch's shell): `acceptance/ui` `list-view.spec.ts` and `record-list.spec.ts` passed 8 of 8;
`ui-runtime` `list-views.spec.ts` and `record-pages.spec.ts` passed but for two cases that are
not the list's (`a second default is refused and names the first`, which fails with `main`'s shell
too, and `the same write twice changes nothing`, an export-and-plan API case). `record-pages` and
the two `ui` files needed an `idPrefix` added to their fixtures, patched in the runner only: on
`main` they fail at setup. Scroll position (Q2): the table scrolls inside its own frame and a
return starts at the top, on `main` as here.

Not verified:

- Kanban, calendar and gallery details (card fields, day popover, truncation note) were not compared line by line.
- The split topology, and the `p8/18` relative-values case.
- How long the loading state on return (C3) feels on staging.
- Whether a manifest or context change mid-session resets the list's search or builder state.
- Whether the core coalesces bursts of realtime changes as the shell's invalidator does.
- Defined-value and formula-diagnostic cells in core-drawn lists.
- A list session closed while a mode choice is being written cancels the write.
