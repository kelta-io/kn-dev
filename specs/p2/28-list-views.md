# P2.28 — List views and list modes

> **Status:** 🟡 Built in kn-protocol, kn-core, kn-sdk-web and kn-shell (§9). `tests/list-views.spec.ts` passed 21 of 21 on a local
> Since [p8/34](../p8/34-route-list-on-core.md) (2026-12-21) views and list modes are drawn by the shared core's
> `RecordListNode` (and by Apple); the React `RecordList` is the plain list only, and the tests of its views mode named in
> §6 are gone.
> all-in-one stack with one worker (2026-11-07), not yet on a pinned `kn` or in a gate run (§9).
> 2026-12-23: `409 DEFAULT_VIEW_EXISTS` names the other view by its wire id (`lvi_…`) in `meta.existing` and `detail`;
> it was the raw UUID, and the suite's case failed on it. A list with row selection has the role `grid`, not `table`.
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell, kn-dev · **Extractor session:** p2/22, 23, 28 extraction, 2026-11-06 · **Implementer session:** separate session required
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

## 1. Scope

Inventory rows: `core.ui-meta.list-views`; the saved-views part of
`core.ui-meta.saved-views-favorites`; `shell.list-view-modes`.

People who live in lists shape them: choose and reorder columns, sort on several fields, filter,
group, and switch to a board, calendar or gallery. They save that as their own view, in any
browser, and an admin publishes shared views and a default per collection. A link opens a list in
exactly that state. This moves `acceptance/ui-runtime/`.

Depends on 09 (catalog), 15 (picklist lanes), 22 (personal rows), 23 (user settings); 03's
`_aggregate`; p2/41 for the admin view; 24 for hidden fields on this read path.

Reference prefixes: UI = `kelta-ui/app/src`; W = `kelta-worker/src/main/java/io/kelta/worker`;
DOC = `docs/authoring/list-views.md`; ARC = `.claude/docs/specs/_archive/app-data-entry`;
SV = `.claude/docs/specs/_archive/app-surfacing/5-saved-views.md`.

### The config type `list-views`

| Field | Type | Rules |
|---|---|---|
| `collectionId` | `MASTER_DETAIL` → `collections` | required, immutable; deleting the collection deletes its views |
| `name` | `STRING` | required, ≤ 100, `^[a-z][a-z0-9-]*$`; natural key with `collectionId` |
| `displayName` | `STRING` | required, ≤ 100 |
| `ownerId` | `LOOKUP` → `users` | `personalField`: null is a shared view, a user is that user's saved view |
| `isDefault` | `BOOLEAN` | default `false`; at most one per collection and owner (R6) |
| `columns` | `JSON` | required, 1–50 unique field names, in order |
| `filters` | `JSON` | default `[]`: `{ "field", "op", "value" }`, all ANDed, at most 20 |
| `sort` | `JSON` | default `[]`: `{ "field", "direction": "asc" \| "desc" }`, at most 5 |
| `pageSize` | `INTEGER` | optional, 1 to the largest `ui.list.page-sizes` value |
| `groupBy` | `STRING` | optional, a field name |
| `mode` | `STRING` | `table` (default), `split` ([p8/36](../p8/36-workbench.md) R21, no field needed), `kanban`, `calendar`, `gallery` |
| `modeConfig` | `JSON`, schema `list-view-modes.v1` | optional; every section present is checked, only the one for `mode` is read |

```json
{ "kanban": { "laneField": "status", "cardFields": ["title", "owner"] },
  "calendar": { "dateField": "dueAt" },
  "gallery": { "imageField": "coverUrl", "titleField": "name", "cardFields": ["stage"] } }
```

Every field name above is an `x-kn-ref` to `fields` (`within: {attribute: "collectionId"}`, spec
p2/15), so an unknown name is refused (G1), and a shared view blocks deleting its field (`409
IN_USE`, G2) instead of breaking later. A personal view's references do not restrict (P5).

`columns`, `filters` and `sort` have their own schemas (`list-view-columns.v1`, `list-view-filters.v1`,
`list-view-sort.v1`), so each field name in them carries its `x-kn-ref`. A view names a user
collection only (`400` at `collectionId` otherwise).

`writePermission` is `MANAGE_LISTVIEWS` or `CUSTOMIZE_APPLICATION`. There is no `readPermission`:
the collection spec's `readThrough: "collectionId"` makes the access stage add `collectionId IN
(collections the caller may read)` to the read scope (§9).
Personal rows follow spec p2/22 → Personal rows; a personal row's `name` is unique per collection
and owner.

The write validator refuses, with a `source.pointer` per failure:

- a filter the list grammar would refuse. It runs each condition through `core_query`'s own parser
  with the field's type, so a saved view holds only what a list request can send;
- a sort or `groupBy` field the list cannot use (`isSortable`, spec p1/08);
- a `laneField` that is not `PICKLIST`, a `dateField` that is not `DATE` or `DATETIME`, an
  `imageField` that is not `URL`;
- a `mode` other than `table` without a usable field: see below.

### Reading

- `GET /api/list-views` (`filter[collectionId][eq]`): shared rows of collections the caller may
  read. The narrowing hook adds both conditions to the read scope (P1), so the realtime and get
  paths agree.
- `/api/me/list-views`, `/api/me/list-views/{id}` (P2): the caller's own views, the same filter,
  and `GET`, `POST`, `PATCH`, `DELETE`. A user's view count per collection stops at
  `ui.list-views.max-personal-per-collection`: past it, `400` at `/data/attributes/_record` (the record-level pointer, R11), code `limit`.
- A view's `filters` are config text. A constant an author typed into a shared view is readable by
  everyone who can read the collection, so a filter value is not a place for a secret.

### Settings

| Key | Schema, default | Scopes | Exposure | Notes |
|---|---|---|---|---|
| `ui.list.page-sizes` | ascending integers, 1–10 items, `[10, 25, 50, 100]` | platform, tenant | client | the pager's options |
| `ui.list-views.max-personal-per-collection` | integer 1–500, `50` | platform, tenant | admin | P6 |
| `ui.list.mode-choices` | object: view id to a mode, at most 500 members, `{}` | user | client, `userEditable` | the mode a user switched a view to |

`query.page-size.default` still gives the first page size (a user value since slice 23); a view's
`pageSize` wins, and the URL wins over both, clamped to `query.page-size.max-http`.

### `kn.record-list` (`@kn/blocks`, kn-sdk-web)

One block, minor version up, with new props: `views` (boolean, default `false`) turns on the
toolbar below; `view` names a view by `name` for a page that pins one, and nothing else (a
hierarchy presentation is the `hierarchy` prop, spec p2/22 → Hierarchy, deprecated for `kn.tree` by spec p2/42 C5). `core.app.records` sets
`views: true`; the setup lists keep today's toolbar.

- **URL state** is the source of truth for a list: `?view=<id>&filter=<json>&sort=a,-b&page=<n>&pageSize=<n>&group=<field>&mode=<mode>&cols=a,b`.
  A link opens exactly that state. A list opened on a clean URL resolves: the personal default,
  else the shared default, else the block's own defaults.
- **View selector** (`view-selector`, `view-option-<id>`): shared views, then "My views". Save as
  (`save-view-button`) creates a personal view from the current state. Update, rename, delete and
  set default show on a personal view. With `MANAGE_LISTVIEWS`, "Publish" creates a shared view from
  the current state. No control shows that the caller could not use.
- **Filter builder** (`filter-builder`, `filter-add`, `filter-row-<i>`): conditions ANDed, kept in
  the URL. Operators come from the field's type in the catalog (`isFilterOperator`). `fixedFilters`
  are always sent besides.
- **Multi-sort**: shift-click, or Shift+Enter on a header, adds a level; numbered badges show the
  order; `aria-sort` on the first level.
- **Column chooser** (`column-chooser`, `column-toggle-<field>`, `column-up-<field>`,
  `column-down-<field>`): show, hide and order by keyboard; never fewer than one column. The first
  column stays in place on horizontal scroll.
- **Grouping** (`group-by`, `group-header-<value>`): one field, prepended to the sort so a group's
  rows are together. A group header collapses. Its count and the sums of visible number fields come
  from one `_aggregate` request with the list's filters, so they are true across pages (C5). On
  `AGGREGATE_TOO_LARGE` headers show no totals, and a caption says why. Null values group under "—".
- **Mode switcher** (`mode-switcher`, `mode-<mode>`). Switching writes `mode` to the URL and
  `ui.list.mode-choices` for that view; the shared row does not change. A mode needing a field shows
  its picker. With no usable field it shows an empty state naming the type needed, never a crash.
- **Kanban** (`kanban-board`, `kanban-lane-<value>`, `kanban-card-<id>`): lanes are the
  `laneField`'s active options in order, then any value on the page outside them, then "—" for
  null. `laneField` defaults to the first readable `PICKLIST` field. Lane counts come from
  `_aggregate`; cards are the current page. A card shows its chip title (R21) and up to 3 `cardFields`,
  default the first visible columns. Drag moves a card, and `kanban-move-<id>` is a "Move to…" menu
  that does the same by keyboard or one pointer (WCAG 2.5.7). A move is a `PATCH` of the lane field
  with `If-Match`; a refusal returns the card, shows the error and refetches. Controls show only
  when the caller may edit that field.
- **Calendar** (`calendar-grid`, `calendar-day-<yyyy-mm-dd>`, `calendar-prev`, `calendar-next`,
  `calendar-today`): a month grid with no library, weekday names from `Intl`. `dateField` defaults
  to the first readable date field. The visible range is added as `gte` and `lte` conditions outside
  the URL's `filter`. A `DATETIME` falls on its day in the user's `timezone`; a `DATE` has no zone.
  A chip shows its chip title (R21). At most 3 chips show per day, then "+N more". It reads one page of `query.page-size.max-http`
  records, and a caption says when there are more. The month is not saved in a view.
- **Gallery** (`gallery-grid`, `gallery-card-<id>`, `gallery-placeholder-<id>`): a responsive card
  grid on the list's query and pager. The image is `imageField`'s value when it starts `https://`;
  anything else, or a load failure such as a CSP block, shows the title's initial. Title:
  `titleField`, then the chip title (R21). Up to 4 `cardFields`, default the visible columns.
- **Split** (`split-list`; [p8/36](../p8/36-workbench.md) R21–R30): two-line rows beside the chosen record;
  `modeConfig.split.lineFields` names up to three fields for the second line.
- **Chip title** (R21): a kanban card, calendar chip or gallery card is named by the record's
  display value; when the collection has no display field, by the record id, so each chip differs.
  A display field whose value is empty still shows the collection's label, as every other place
  that names a record does (`@kn/blocks` `displayValue`).
- **Views that cannot apply** (`view-unavailable`): a saved filter the list cannot send (a field
  now hidden or gone, in a personal view) shows a notice and reads nothing. The list never widens
  past what the view asks for, as with `fixedFilters` (spec p1/11). A hidden or missing column is
  only left out. A mode that no longer has a valid field falls back to the table, with a notice.

The renderers load on first use, so a table list pays for no board or calendar code. Each is a
state of the same query, not a page. The admin page is a view of blocks
(`specs/p2/41-admin-as-views.md`, Craig, 2026-11-06), which owns it; this slice adds
`FilterBuilder`, the column chooser and the mode picker to the catalog as blocks it can use.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A view is a saved query of one collection: columns, filters, sort, page size, renderer. | DOC |
| R2 | Shared views are authored with `MANAGE_LISTVIEWS` and are read-only for everyone else. | `W/interceptor/GatewayStaticRoutes.java:74`; SV §2 |
| R3 | A write naming an unknown column, sort field or filter field, or an operator outside the grammar, is refused with its position. | `W/service/ListViewConfigHook.java:80-90` |
| R4 | A personal view follows its owner across browsers and is private. | `ARC/1-user-preferences.md` §1; `UiSystemCollections.java:134` |
| R5 | On a clean URL the personal default wins over the shared default. Explicit URL state always wins. | SV §3; DOC → Default views |
| R6 | A second default for one collection and owner is `409 DEFAULT_VIEW_EXISTS`, `meta.existing` naming the first; nothing changes the other row. | `ListViewConfigHook.java:190-201` |
| R7 | A view's renderer is a starting point: a user's switch is stored for them alone, wins on their next visit, and leaves the shared row unchanged. | DOC → Renderer |
| R8 | A link with `view`, `filter`, `sort`, `page` and `pageSize` opens that state. | DOC → Deep-linking |
| R9 | Multi-sort, as `sort=a,-b`. | `ARC/2-list-power.md` §1 |
| R10 | The column chooser shows, hides and reorders, with never fewer than one column. | `ARC/2-list-power.md` §1 |
| R11 | Grouping: one field, collapsible headers, count and sums of number fields, "—" for empty values, kept in saved views. | `ARC/3-grouping.md` §1–3 |
| R12 | Kanban lanes are a picklist's values plus any other value in the data plus "—"; a move is a `PATCH` under `If-Match`; a failure snaps back, with an error. | `ARC/5-kanban.md` §3 |
| R13 | Kanban needs edit permission to move. | `ARC/5-kanban.md` §1 |
| R14 | Calendar: a month grid on one date field, `+N more`, previous, today, next, a caption past the read limit. | `ARC/6-calendar.md` §1, §3 |
| R15 | Gallery: card grid, image from a URL field with a placeholder fallback, title, up to 4 fields. | `ARC/7-gallery.md` §1, §3 |
| R16 | A mode without a usable field shows an inline empty state. | `ARC/5-kanban.md` §3; `ARC/6-calendar.md` §3 |
| R17 | Page sizes offered are 10, 25, 50 and 100. | `ListViewConfigHook.java:51` |
| R18 | The filter builder ANDs its conditions and keeps them in the URL. | inventory `shell.list-view-modes` |
| R19 | Deleting a collection removes its views. | `master-detail` `collectionId` |
| R20 | Views are per tenant. | RLS on `list_view` |
| R21 | A kanban card, calendar chip or gallery card is titled by the record id when the collection has no display field. | Craig, 2026-11-23 (§5 Q2) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **One collection for shared and personal views**, with an owner. No `visibility`, no `user-ui-preferences` blob. | yes | Spec p2 Q1c. Today a user's views are one JSON array per collection, with last-write-wins on the whole list. |
| C2 | **Field references are `x-kn-ref`s**: a shared view restricts deleting its field. | yes | Today a stale column is repaired at read. Here the graph shows who uses a field, and the plan orders them. |
| C3 | **`sort` is a list; `sortField`, `sortDirection` and `rowLimit` go.** `rowLimit` becomes `pageSize`. | yes | Multi-sort is the job; today two shapes coexist. |
| C4 | **A filter the list cannot send stops the list.** Today non-conforming filters are dropped and the rest applies. | yes | Reference bug: a dropped filter shows more records than the view claims (SV §8). The list never widens. |
| C5 | **Group and lane totals are whole-result**, from `_aggregate`. Today they are the current page, with a caption. | yes | Slice 03 built the aggregate, so no pretence and no caption. Rows are still the page. |
| C6 | **`DATETIME` lands on the user's local day.** Today it buckets by its first ten characters, its UTC date. | yes | Reference bug: an event at 23:00 local shows on the wrong day. |
| C7 | **Gallery images are `https://` only.** Today `http://` too. | yes | `http` is mixed content, and the CSP blocks it anyway. |
| C8 | Density is `ui.density`, per user, not per view. | yes | One setting does the job (slice 23); a view does not need its own. |
| C9 | The first column is always sticky; no per-view option. | yes | No option needed: it only matters on overflow. |
| C10 | `pageSize` allows 1 to the largest offered size. Today only the four values, and others silently render 25. | yes | `ui.list.page-sizes` is data. |
| C11 | Shared-view controls are absent for other users. Today rename and delete show, and a toast refuses them. | yes | Spec p1/11's rule: no control the caller cannot use. |
| C12 | One `view=<id>` for both kinds; no `shared:` prefix. | yes | Ids do not collide, and the shell has both lists loaded. |
| C13 | `/api/list-views` shows only views of collections the caller may read. | yes | Today any caller with the route reads every view. |
| C14 | `kn-migrate-from-kelta` maps `visibility: PUBLIC` to shared, `PRIVATE` rows and `user-ui-preferences` saved views to personal rows, `filterLogic` and `GROUP` to a report line. | Phase 7 | Data migration, not API compatibility. |

**Moves (kn-dev spec p8/31).** The board and calendar modes take one `move` action written as one `PATCH` with `If-Match`, with Undo
and a "Move…" dialog; `modeConfig.calendar` has `endDateField`, which a drop moves with the start.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `filterLogic` (custom AND/OR) | No screen reads it, and the filter builder is AND-only. The list grammar has no OR. | no use under `kelta-ui/app/src`; inventory `shell.list-view-modes` note |
| `chartConfig` | No screen reads it. | no use under `kelta-ui/app/src` |
| `visibility: GROUP` | Groups are `later`. | spec p2 → Not in Phase 2 |
| Week and day views | Reserved in the model, never rendered. | `ARC/6-calendar.md` §1 |
| Mass edit on lists | `dataops.mass-edit` is `later`. | inventory |
| Long-form operator aliases | One grammar. | DOC → Filter grammar |
| Per-view `density`, `stickyFirstColumn` | C8, C9 | |
| Swimlanes, WIP limits, lane reorder | Not delivered today either. | `ARC/5-kanban.md` §1 |

## 5. Resolved product decisions — Craig, 2026-11-06

- **Q1. A personal view is visible to its owner only**, with no admin override: not a platform
  admin, not `VIEW_ALL_DATA`, not through the config API or the audit trail. This also covers
  favorites (22) and user settings (23). A saved filter can name a person or a value. Support works
  by asking the user to share the link or publish the view. Accepted cost: an admin cannot clean up
  after a user who leaves, so the rows stay until the user is deleted or anonymized (P8).

- **Q2. A chip names its record by id when there is no display field** (Craig, 2026-11-23, after
  Phase 5 gate diagnostic 3). Since #740 a record with no display value was named by the
  collection's label, so every chip on a board, calendar or gallery read the same. The list modes'
  chips and cards now fall back to the record id (R21); record pages, form titles and reference
  labels keep the collection's label.

## 6. Test map

Black-box cases are in `acceptance/ui-runtime/tests/list-views.spec.ts` (`@p2-28`).

| Rule | Test | Where |
|---|---|---|
| R1, R19, C3 | `› a shared view round-trips and goes with its collection` | black-box |
| R2 | `› only MANAGE_LISTVIEWS writes a shared view` | black-box |
| R3, R16 | `› a bad view is refused with a pointer per field` | black-box |
| R4, C1, P1, P2, P3 | `› a personal view stays private` | black-box |
| R5 | `› a personal default wins and the URL wins over it` | black-box, browser |
| R6 | `› a second default is refused and names the first` | black-box |
| R7 | `› a switched mode is the user's alone` | black-box, browser |
| R8, C12 | `› a link opens the exact state` | black-box, browser |
| R9, R10, R18 | `› columns, multi-sort and filters reach the URL and a saved view` | black-box, browser |
| R11, C5 | `› group totals are true across pages` | black-box, browser |
| R12, R13 | `› the view switcher shows the records as a board` ; `› a move by keyboard patches and a refusal snaps back` | black-box, browser |
| R14, C6 | `› the calendar places a datetime on the user's day` | black-box, browser |
| R15, C7 | `› the gallery shows an https image and a placeholder` | black-box, browser |
| R17, C10 | `› page sizes come from the setting` | black-box, browser |
| R20 | `› another tenant's view is not found` | black-box |
| R21 | kn-sdk-web `fields.test.ts › titles a list chip by the record id…` and `RecordList.views.test.tsx › titles kanban / calendar / gallery chips by the record id…`; `› the calendar places a datetime on the user's day` | unit; black-box, browser |
| C2, P5 | `› a shared view protects its field and a personal one does not` | black-box |
| C4 | `› a view that cannot apply reads nothing` | black-box, browser |
| C8 | slice 23's `› density follows the user` | black-box |
| C9 | kn-sdk-web `RecordList.test.tsx › the first column is sticky` | unit |
| C11 | `› a member gets no controls for a shared view` | black-box, browser |
| C13 | `› a view of an unreadable collection is not listed` | black-box |
| C14 | `kn-migrate-from-kelta` spec (Phase 7) | — |
| P6 | `› personal views stop at the limit` | black-box |
| Renderers load lazily | kn-sdk-web `RecordList.test.tsx › a table list loads no board code` | unit |

`metadata-contract/` needs a `list-views` builder and the round trip when the type lands.

## 7. Contracts touched

- kn-protocol: `schemas/ui/list-view-modes.v1.schema.json` (new); `schemas/config/types/list-views.v1.schema.json`
  (generated); `openapi/core/ui.yaml` (`/api/me/list-views`, `x-kn-caller: member`).
- kn-core: `metadata/system/collections/list-views.json`, a migration for `list_view`
  (`UNIQUE NULLS NOT DISTINCT (tenant_id, collection_id, owner_id, name)`; a partial unique index for
  `is_default`, by collection and owner), the validator hook, the three settings, the error code
  `DEFAULT_VIEW_EXISTS`. The access stage's narrowing is `core_authz`: a rule-10 path. The PR body
  names it.
- kn-sdk-web: `@kn/blocks` `RecordList` and its descriptor, `FilterBuilder`, the mode renderers; the
  catalog vendored by kn-core and kn-shell (spec p2/09).
- kn-shell: `views: true` in the seeded `core.app.records` params (kn-core's record); `mfe/setup/`
  for the three controls.

## 8. Docs to update

kn-core `docs/config-types.md`, `docs/errors.md`, `docs/schema.md`; kn-dev
`acceptance/ui-runtime/README.md`, this status line, the rows `core.ui-meta.list-views`,
`core.ui-meta.saved-views-favorites` and `shell.list-view-modes`.

## 9. Built

PRs: kelta-io/kn-protocol#132, kelta-io/kn-core#147, kelta-io/kn-sdk-web#60 and #61, kelta-io/kn-shell#67
and #68, and this spec's kn-dev PR.

- **Read through the collection.** C13 is a generic collection key, `readThrough` (a
  `MASTER_DETAIL` or `LOOKUP` to `collections`), not a list-views case in authz. The Cedar read scope
  adds `id IN (collections the caller may read)`, computed with the subject's decisions; the
  non-Cedar `read_scope` adds `Nothing`, so it fails closed. The list, the get, includes and the
  socket share it.
- **The validator** is a core-authz hook (core-query depends on core-metadata, so the list grammar
  is reachable only there). An unknown field name is left to the reference guard (G1); the hook
  refuses a non-queryable filter field, an operator that does not apply, a value the grammar
  refuses, a non-sortable sort or `groupBy`, a `pageSize` over the largest `ui.list.page-sizes`
  value, a mode field of the wrong type and a non-table mode with no field of its type. Gallery
  needs no image field (it shows the title's initial).
- **One default** per collection and owner: `409 DEFAULT_VIEW_EXISTS` with `meta.existing`, under an
  advisory lock per collection and owner; the partial unique index backs it.
- **The personal limit** answers `400` at `/data/attributes/_record` (the record pointer of R11),
  code `limit`, `meta.limit`.
- **`/api/me/list-views`** accepts only `filter[collectionId][eq]` (or `filter[collectionId]`); any
  other parameter is `400 INVALID_QUERY`. Personal rows now answer references as relationships, for
  menus too.
- **`ui.list.mode-choices`** has no `maxProperties`/`propertyNames` (the settings grammar refuses
  them, Q11); `settings.value-max-bytes` bounds it and `@kn/blocks` keeps the newest 500.
- **The UI.** `kn.record-list` 1.4.0 (`views`, `view`), `kn.filter-builder`, `kn.column-chooser` and
  `kn.list-mode-picker` 1.0.0; the board, calendar and gallery are lazy chunks. List-state changes
  replace the URL; the shell no longer moves focus on a query-only replace (kn-shell#67). The kanban
  move's `If-Match` comes from the row's `updatedAt`. The setting-values routes take `filter[key]`,
  not `filter[key][eq]` (kn-sdk-web#61). The shell's `img-src` stays `'self' data:`, so a gallery
  shows the placeholder for an image on another origin.
- **The stack run** (2026-11-07) used a local `kn` image whose `kn/Cargo.toml` patched every kn-core
  crate to kn-core#147's branch, kn-shell built from #68's branch, and `acceptance/gate/fixtures.sh`
  for the accounts, with `KN_PHASE=2` and `KN_SLICES` unset (the record-access fixture needs p2/14).
  The run settled the cases: the member's collections get their own record-access grant; the
  refusal cases use a profile without `MANAGE_LISTVIEWS` (Standard User holds it, and a built-in
  profile cannot lose it), by a new user's PAT for the API and by moving the browser member for the
  shell; the refused move is refused by a validation rule (a stale `If-Match` races the realtime update that refreshes the card); the fixture has no display field, so since R21 (Craig, 2026-11-23) the calendar case
  finds its record's chip by the record id, as its link's name. With one worker it passed 21 of 21 twice in a row. On a loaded host, metadata writes need the
  30 s timeout `createCollection` uses. Once the edge's tenant policy reload failed (`obsolete or
  below-watermark tenant policy reply`), it answered `503` to every metadata write until `kn`
  restarted: a kn-edge follow-up, not this slice.
- **Accepted risks.** A member may probe field names of a collection they cannot read by writing a
  personal view (G1's messages name the field). A shared-view writer is not narrowed by
  `readThrough`: `MANAGE_LISTVIEWS` may write a view of any collection. Filter values are config
  text, readable by everyone who may read the collection.
