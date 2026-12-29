# P8.15 — Line grid (security): edit a record's child rows in place, nested, with totals

> **Status:** ✅ Built ([kelta-io/kn-dev#978](https://github.com/kelta-io/kn-dev/pull/978)). §5 taken as recommended when implementation started; Craig may overrule in review.
> **Later:** [p8/32](32-nested-create.md) puts this grid in a create form as a draft grid, saved with its parent in one atomic request.
> This is a **security slice**: the Apple renderer (`kn-apple/`, whole) and the MCP view app's
> catalog (`kn-sdk-web/packages/mcp-view/`, `kn-protocol/ui/mcp-view/`) are listed security paths
> (`.github/security-paths.yaml`), so the implementing PRs wait for Craig's review.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (render models, view schema,
> conformance fixtures), `kn-core/` (`core-views` checks), `kn-ui-core/` (the related-list and
> data-table models, query sources), `kn-sdk-web/` (`@kn/blocks` descriptors and `RelatedList`,
> `DataTable`; `@kn/ui-core` WASM; `@kn/mcp-view` catalog), `kn-apple/` (`RecordViews.swift`),
> `acceptance/` · **Extractor session:** the session that adds this file · **Implementer
> session:** a different session per §9 PR.
> **Reference:** `kelta-io/kelta` at `00540fe92`: `kelta-ui/app/src/components/RelatedList/RelatedList.tsx`
> (opt-in inline CRUD: a cell commits one `PATCH`, a delete after an inline confirm, an add row
> with the parent reference pre-filled, mass edit through bulk jobs), `MassEditDialog.tsx`, and the
> plan `.claude/docs/specs/_archive/unified-record/3-record-data-grid.md`, `4-related-list-panel.md`.
> **Source checked:** kn-dev `2f9f941cb` (origin/main).

## 0. Why

A tenant agent built a quote, its lines and bundles of lines on Kelta Next, then reported the
gaps it hit. Three are this slice's (checked on `2f9f941cb`):

- **Every line edit opens a page.** `kn.related-list` is read-only. Its props are `collection`,
  `field`, `columns`, `sortField`, `sortDirection`, `limit` and `title`
  (`kn-sdk-web/packages/blocks/src/descriptors/related-list.ts`, version 1.1.0), its model
  (`kn.record-detail.v1` `$defs/relatedList`) holds display cells only, and its only events are
  `page` and `retry` (`kn-ui-core` `models/record_page.rs` `related_list_event`). Changing a
  quantity means opening the line, editing, saving and coming back.
- **Bundles cannot sit under their parent line.** A related list is flat. A `kn.tree` can nest,
  but its level filters bind only `$today`, `$now` and `$user`
  (`ui-hierarchies.v1` `$defs/filter/value`), so a tree cannot start at the page's record, and
  it edits nothing but a node's parent (p2/42 R22).
- **A table shows a product's id, not its name.** A view's `query` source has no `include`
  (`view.v1` `$defs/querySource`), its answer keeps `data` and `meta` only (kn-ui-core
  `controller.rs`, the list arm of the source answer), and `kn.data-table` cells are plain text at
  a path. A reference column shows the relationship's id.

Today's Kelta did the first job (inline edit, add, delete, mass edit) in its related list. The
related list in Kelta Next already labels references by display value: it reads the page with
`include` for each reference column whose target the caller may read, reads again without it
when the include is refused, and shows `blocks.reference.unavailable` rather than an id
(`record_page.rs` `related_read`, `related_answer`; `display.rs` `field_display`). Only
`kn.data-table` lacks that.

Nothing here knows about quotes. The grid is a mode of the generic related list (critical rule 0).

## 1. Scope

Inventory rows: `shell.related-list-editing` (new; the implementer adds it with
`decision: port`, `why` "today's RelatedList inline CRUD, as a mode of `kn.related-list`") and
`core.ui-meta.page-layouts` (its related-list job; stays `complete`).

This slice makes:

1. **An editable related list.** Authors turn on `edit`, `create` and `delete` on a
   `kn.related-list`. Cells edit in place with the same control the record form draws for that
   field, under the same field security, validation rules and conditional fields. A row saves as
   one write. Adding a row sets the reference to the page's record. Deleting asks first. With an
   `orderField` the rows reorder by drag or keyboard. `totals` adds a totals row read with
   `_aggregate`, so it counts every child row, not only the page.
2. **Nesting.** `parentField` names the child collection's self lookup. Rows whose lookup is empty
   are the list's roots, and each root's descendants are drawn indented under it.
3. **Reference labels in view tables.** A `query` source gains `include`, and a `kn.data-table`
   column gains the format `reference`, which shows the related record's display value under that
   record's own read authorization.

Drawn alike on the web, on Apple, and read-only in the MCP view app (p8/08, p8/10).

Not here: mass edit (Q4), a grid save that is all or nothing (Q1, needs
`core.query.atomic-operations`), totals over formula fields (Q2), editing in `kn.data-table` or
`kn.record-list`, labels for an `aggregate` source's reference keys.

## 2. Behavior

### Props and save checks (`kn.related-list` 1.2.0)

New optional props, all additive (a minor version: views on 1.1.0 keep working):

| Prop | Type | Meaning |
|---|---|---|
| `edit` | boolean, default false | Cells of editable fields edit in place. |
| `create` | boolean, default false | An Add row action; with `parentField`, also Add under a row. |
| `delete` | boolean, default false | A Delete row action, after a confirmation. |
| `orderField` | field name | A numeric field that holds each row's position among its siblings. The list sorts by it; a user moves rows. |
| `parentField` | field name | The child collection's self lookup. Rows nest under their parent row. |
| `maxDepth` | integer 1–5, default 3 | With `parentField`: how many levels below the roots are read. |
| `totals` | array, at most 8, of `{measure, field?}` | `measure` one of `sum`, `avg`, `min`, `max`, `count`. `field` is required except for `count`, which has none. |
| `totalsOf` | `all` (default) or `roots` | With `parentField`: whether totals count every row or the roots only. |

| # | Rule |
|---|---|
| R1 | `core-views` checks the new props on save, beside the existing `kn.related-list` reference check (`record.rs` `related`), with `VIEW_PROP_INVALID` at the prop's pointer: `orderField` must be a field of `collection` with numeric storage (`integer`, `float` or `decimal`, catalog entries over them included, p2/05), stored and writable (no formula, rollup or auto-number), not `field` and not `parentField`; with `orderField`, `sortField` must be absent or equal to it; `parentField` must be a lookup of `collection` whose target is `collection` (p2/42 R12's test) and not `field`; `maxDepth`, `totalsOf` only with `parentField`; a `totals` entry's `field` must be a field of `collection` that `_aggregate` accepts for the measure (`sum`, `avg`: numeric storage; `min`, `max`: types that admit `gt`), never a formula field (Q2); `count` takes no `field`; one entry per `(measure, field)`. A name `collection` lacks is `VIEW_FIELD_UNKNOWN`. |
| R2 | **Required fields must have a cell.** With `create`, every field the collection requires a caller to supply (`must_supply`, the set `VIEW_FORM_REQUIRED_FIELD_MISSING` checks on a form) must be in `columns`, except `field`, `parentField` and `orderField`, which the grid fills. A missing one is `VIEW_FORM_REQUIRED_FIELD_MISSING` at the node: an error on a published view, a warning on a draft, exactly as for a form (`record.rs` `block`). A conditional required field (p8/13) counts, as p8/13 R21 keeps it on forms. With `create` and no `columns`, the default columns gain every such field. |
| R3 | The props are literal. None takes a binding (`x-kn-bindable` absent), so the checks run on save and the runtime trusts them. |

### Reads

| # | Rule |
|---|---|
| R4 | Rows are read as today: `GET /api/<collection>?filter[<field>][eq]=<record id>`, with `include` for readable reference columns and the plain retry when it is refused (`related_read`, `related_answer`). With `orderField`, `sort=<orderField>,id`. With `parentField`, the page read adds `filter[<parentField>][isnull]=true`: the page is a page of roots. |
| R5 | **Descendants.** With `parentField`, once a page of roots is read, the grid reads each level below it: `filter[<field>][eq]=<record id>&filter[<parentField>][in]=<ids of the level above>`, sorted as the page, one request per level and per batch of ids (the batch size is the list's `limit`), up to `maxDepth` levels or until a level is empty. Each level reads at most `query.page-size.max-http` rows per request. A level with more rows than that marks its parents' rows `childrenTruncated`, and the model shows `blocks.related.childrenTruncated` with the list route's link. A row already drawn (a cycle in the data) is not drawn twice. |
| R6 | **Totals.** With `totals`, the grid sends one `GET /api/<collection>/_aggregate?filter[<field>][eq]=<record id>` with `sumOf`, `avgOf`, `minOf`, `maxOf` for the entries (with `totalsOf: roots`, also `filter[<parentField>][isnull]=true`). It leaves out every entry whose field the caller may not read (field visibility `HIDDEN`), so the read is never refused for field security; such an entry's cell is blank. The answer's one group gives `count` and the measures, formatted as the field's values are (p8/14's display applies). A refused or failed totals read shows `blocks.related.totalsFailed` in the totals row and leaves the rows usable. |
| R7 | The totals and every level are read again after each successful write of the grid (R12, R16, R18, R21) and when the held child collection changes (the existing realtime resume, `related_resume`). A re-read never replaces an open row draft (R10): the draft keeps its values and its `If-Match`. While levels are read again, the levels last read in full stay drawn, so rows do not vanish and come back. |

### Cells and row saves

| # | Rule |
|---|---|
| R8 | **Which cells edit.** With `edit`, a cell is editable when the caller has the collection's `edit` permission (`object_permission`), the field is editable for the caller (`fields::is_editable`: not read-only, hidden, computed or system-maintained), the field applies to the row (p8/13: its `applicableWhen` over the row's live values is not false or blank), and the field is not `field` or `parentField`. A cell that is not editable draws its display value as today. A field that does not apply to a row draws an empty, not editable cell. |
| R9 | **The control is the form's.** An editable cell in edit draws the record form's control for the field: the same `renderer`, `value`, `options`, `free`, `reference` (with its search), `decimal`, `hierarchical`, `writeOnly` and `keepsBlank` as `kn.record-form.v1` `$defs/control`, built by the same kn-ui-core code (`record_form`'s control builder, `fields::to_control_value`). A write-only field's cell is drawn masked and blank and keeps the stored value unless typed into. |
| R10 | **One row draft at a time.** The renderer sends `editCell {key, field}` to open a cell, `cellChange {key, field, value}` for each change, `cellSearch {key, field, text}` for a reference cell's search (the form's `search`), `saveRow {key}` and `cancelRow {key}`. The edits of a row collect in that row's draft. Opening a cell of another row first saves the open draft (R11); if that save fails, the other cell does not open and focus stays on the failed row. `cancelRow` drops the draft and its errors. A row with no changed field sends no write. |
| R11 | **Client checks before the write**, as the record form runs them (`record_form`): required fields that apply, each field's client rules (p2/46 R46), the collection's validation rules that `core_formula` can evaluate (p2/26), and conditional fields (p8/13 R17–R19) over the draft merged on the row as read. A field that stops applying while it holds a stored value is sent as `null`, with the form's notice `blocks.form.notApplicable` on the row. A failed check shows at its cell and sends nothing. |
| R12 | **The row write.** An existing row saves as one `PATCH /api/<collection>/<id>` of the draft's changed fields, with `If-Match` derived from the row's `updatedAt` as served (the record's `ETag` is `"` + base64url of `updatedAt` + `"`, `records.yaml` `ETag`; the kanban move already does this, `record_list_views.rs`). The answer replaces the row; the grid then re-reads per R7. |
| R13 | **Refusals.** A `400` or `403` answer's errors show at the cells their `source.pointer` names (`/data/attributes/<f>`, `/data/relationships/<f>`), and an error with no pointer, or one at a field without a cell, shows on the row. The draft stays open with its values. |
| R14 | **Conflicts.** A `409 STALE_WRITE` opens the row's conflict, with the detail page's copy and choices (`kn.record-detail.v1` `conflict`): `keepEditing` keeps the draft (a later save sends the same stale `If-Match` and fails again until the user reloads); `reloadRow` re-reads the row (`GET /api/<collection>/<id>`, which also gives its new `ETag`), drops the draft and closes the conflict. |
| R15 | Only one row write is in flight per grid. While it runs the row is `busy` and its cells do not open. |

### Add, delete and move

| # | Rule |
|---|---|
| R16 | **Add.** With `create` and the caller's `create` permission on the collection, and `field` editable for the caller on create, the model offers `add`. The renderer sends `addRow` (at the end of the roots) or, with `parentField`, `addRow {under: <key>}`. A draft row opens with each column's control, values blank except the field's own `default`. On `saveRow` the grid sends `POST /api/<collection>` with the draft's values, the relationship `field` set to the page's record, `parentField` set to `under` when given, and, with `orderField`, the position of R19's append. Field checks (R11) run first. The answer's row takes the draft's place. `cancelRow` on a draft row removes it. |
| R17 | Without `create` permission, without edit on `field`, or in a read-only session, no `add` is offered, whatever the prop says. |
| R18 | **Delete.** With `delete` and the caller's `delete` permission, each row offers `delete`. The renderer sends `delete {key}`, the model shows the list's confirmation (`kn.record-list.v1` `deleting`: `confirm`, then `cascade` with the count after `409 CONFIRMATION_REQUIRED`), and `confirmDelete` sends `DELETE /api/<collection>/<id>` with the row's `If-Match`. The server decides what happens to the row's children (its `parentField`'s delete rule); the confirmation shows the cascade count the server reports. `cancelDelete` closes it. A refusal shows in the confirmation's `error`. |
| R19 | **Positions.** With `orderField`, a new row's position is the largest position among its siblings plus 1024 (1024 when it has none). A move sets the moved row's position to a value strictly between its new neighbours: their midpoint, rounded down to the field's storage (a whole number for `integer`, for `decimal` the largest scale of the siblings' stored values, since a served definition carries no scale; as is for `float`); before the first sibling, the first's position minus 1024; after the last, the last's plus 1024. One `PATCH` of `orderField`, with `If-Match`. |
| R20 | **No room.** When no value fits strictly between the neighbours (adjacent whole numbers, or values a `float` cannot split), the grid renumbers the siblings: it writes, from the last sibling in the new order up to the first, each one's position as `M + 1024 × i` (`M` the largest current position of the siblings, `i` its 1-based place), skipping none. Each write is a `PATCH` with `If-Match`, sent after the previous one answered. Every intermediate state keeps a valid order: written rows sit after every unwritten one, in their new order. A failure stops the renumbering, re-reads the list and shows the error on the row; nothing is rolled back. |
| R21 | **Moving is among siblings only.** The renderer sends `move {key, before}` (`before` the key of the sibling it moves in front of, or null for last) by drag, or `moveUp {key}` / `moveDown {key}` from the keyboard or a row menu. A move to another parent is an edit of the `parentField` cell, when it is a column and editable; this slice draws no cross-parent drag. Moves are offered only with `orderField`, the caller's edit permission on the collection and `orderField` editable for the caller, and only when every root is on one page (`meta.page.totalPages` 1) and no level was truncated (R5). Otherwise the model says why (`blocks.related.reorderUnavailable`) and offers none. |

### The model

| # | Rule |
|---|---|
| R22 | `$defs/relatedList` (ready) gains, all optional and present only when they apply: `editable` (the R8 decision per column: `columns[].editable`), `add` (`{label, under: boolean}`), `rows[].depth` (0 for a root), `rows[].parent` (the parent row's key), `rows[].draft` (`true` for an unsaved new row), `rows[].editing` (the open draft: `{cells: {<field>: <form control>}, errors, notices, busy}`; the cell controls are `kn.record-form.v1` `$defs/control`), `rows[].conflict`, `rows[].actions` (`delete`, `addUnder`, `moveUp`, `moveDown`, each `{label}`), `rows[].childrenTruncated`, `rows[].notApplicable` (the fields that do not apply to the row, p8/13: their cells neither draw nor open), `rows[].error` (a failed move's or renumbering's error, R20), `labels` (`{save, cancel}`, the row's buttons), `reorder` (`{available, reason?}`), `totals` (`{cells: [<display> or null, one per column], count?: <display>, status: ready|loading|error, error?}`; a measure's cell sits under its field's column, a field not shown as a column is left out, and `count` is drawn in the first cell as `blocks.related.count`), `deleting` (as `kn.record-list.v1`). The renderer draws what is present and nothing else. Only a `kn.related-list` node is a grid; the default related lists of a `kn.record-detail` with no body stay read-only lists. The grid holds the child collection on realtime as the read-only list does. |
| R23 | **The read-only session draws no write affordance.** In a read-only session (p8/10 R14: `Env.read_only`), `object_permission` reports no `create`, `edit` or `delete` and `is_editable` is false, so the model has no `add`, no `editable` column, no row `actions` and no `reorder`; nesting and totals still read (their requests are `GET`s, and `_aggregate` is the `records` toolset's `aggregateRecords`, which the view app's `view_request` admits). The guard in `Io::http` refuses any other method anyway (`read_only.rs`). |

### Renderers

| # | Rule |
|---|---|
| R24 | **Web** (`@kn/blocks` `RelatedList.tsx`): with `edit`, `create` or `delete`, the list is an ARIA grid (`role="grid"`; `role="treegrid"` with `aria-level`, `aria-expanded`, `aria-setsize` and `aria-posinset` when rows nest). Arrow keys move between cells; Enter or F2 opens a cell (`editCell`); Escape cancels the cell, a second Escape the row (`cancelRow`); Tab moves to the next editable cell of the row; leaving the row by mouse, arrows or Tab sends `saveRow`; Enter on the row's last editable cell also saves. A cell draws `CoreFieldControl` with the cell's control model (the same component as `kn.record-control`). Nested rows are indented by depth and a root with children has an expand toggle (expanded by default). Moves: a drag handle per row and a row menu with Move up / Move down (keyboard users never need the drag). The totals row is a `tfoot` row. Row errors and notices are announced (`aria-live="polite"`). |
| R25 | **Apple** (`kn-apple` `RecordViews.swift` `RelatedListView`, which hands a grid model to `LineGridViews.swift`): rows nest by indentation (an `OutlineGroup`-like disclosure for a root with children). Tapping an editable row (or Add) opens a **row editor sheet**: the row's editable cells as the same native controls `kn.record-control` draws, Cancel (`cancelRow`) and Save (`saveRow`), with cell errors under their controls and the conflict as an alert. This is on every size class: a sheet over the record page, not a new page. Delete is a swipe action and a context-menu item, both through the model's confirmation; Move is the list's edit mode (`onMove`, sent as `move`) and context-menu Move up / Move down. Totals are the list's footer. Both renderers send only the model's events; neither decides permissions. |
| R26 | **MCP view app** (`@kn/mcp-view`, a read-only session): draws R23's model with the web renderer: nested rows, totals, reference labels, no edit, add, delete or move. Its catalog regenerates with the new props (`kn-protocol/ui/mcp-view/catalog.json`), and `kn.related-list` stays kept. |
| R27 | Every renderer draws every new prop (`ui.portability.required-renderers` stays satisfied): the descriptor keeps `renderers: ["web", "apple"]`, and the render fixtures run on WASM and native alike. |

### Reference labels in view tables

| # | Rule |
|---|---|
| R28 | `view.v1` `$defs/querySource` gains `include`: an array of 1–5 distinct field names, each a reference field of the source's `collection` (one level, no dots). With a non-empty `select`, each must also be in `select`. `core-views` refuses another name with `VIEW_SOURCE_UNRESOLVED` (not a field of the collection) or `VIEW_SOURCE_INVALID` (not a reference, or not selected) at `/…/include/<i>`. The prop is literal, like `select`. |
| R29 | The runtime sends `include=<names>` on the source's list read, leaving out each field the caller may not read (field visibility `HIDDEN`), so field security never fails the read. Each included resource is served only under its own collection's read scope (`records.yaml` `include`: an unreadable target is left out with no `403`). When the read answers `400` or `403` with `source.parameter` `include`, or `413`, the runtime reads once more without `include` (the record blocks' `include_refused` rule), and no label is set. |
| R30 | **The label.** In the source's normalized result, for each row and each included field, the runtime sets `relationships.<field>.meta.label` (the member `records.yaml` `to-one-relationship` already defines) to the included resource's `meta.displayLabel`, else to its display value with the target's definition when the session has it, else the generic `Record` (no extra definition read: kn-core serves `displayLabel` whenever the target has a display field). A target that was not served gets no `label`. Nothing else in the row changes, and `included` stays out of the result. |
| R31 | `kn.data-table` columns accept `format: "reference"`: the string enum (`text`, `number`, `duration`, `datetime`, `bytes`, `status`) gains it, and stays a shorthand beside p8/14's value-format object. Its `path` names a relationship (`["relationships", "<field>"]`). The cell shows `meta.label`, or `blocks.reference.unavailable` when the relationship has an id but no label, or empty for `data: null`. It never shows the id. A `rowActions` `navigate` can still take the id from `["relationships", "<field>", "data", "id"]`. |
| R32 | A `kn.data-table` column's `path` (`definition::table_columns`) under `relationships.<f>` (a `reference` column, or `relationships.<f>.meta.label`) is admitted only when `<f>` is in the source's `include`, else `VIEW_SOURCE_PATH_INVALID`. The check sits on the column paths, not p8/11's `$source` path check (`binding::result_shape`), which admits a reference's id only, never its label ([p8/20](20-reference-id-bindings.md) R1, R3). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A row saves as one write when the user leaves it, not one `PATCH` per cell (the reference's `commitCell`). | yes | Validation rules (p2/26) and conditional fields (p8/13) judge fields together; a cell-by-cell save is refused half-way (quantity changed, discount not yet), and a new row needs several fields before it can be created at all. One write per row also gives one version and one record event per user action. |
| C2 | Editing is a mode of `kn.related-list`, not a new block. | catalog | It is the same job on the same data, with the same placement rules (p8/11 `VIEW_COMPONENT_PLACEMENT`); a second block would split columns, sort, paging and labels. |
| C3 | Nesting is the related list's `parentField`, not a `kn.tree` that starts at a record. | yes | The job is editing lines with their bundles; a tree is navigation with selection and reparenting only (p2/42 R21, R22), so it would still need every cell, add, delete and totals rule of this slice. A route binding in `ui-hierarchies` filters stays unbuilt (§4). |
| C4 | Totals come from `_aggregate`, never from summing the loaded rows. | yes | A page of 5 rows must not show a partial sum as the total. |
| C5 | Positions use gaps (1024) and midpoints, renumbering only when no gap is left, from the last sibling up. | no | A move is usually one write, and a renumbering that fails part way never leaves rows out of order (R20). |
| C6 | References in view tables show labels through `include`, under each target's own read scope. | yes | The id is meaningless to a user; a label read any other way would be a second authorization path. |

## 4. Not ported / not in this slice

| What | Why | Evidence |
|---|---|---|
| Mass edit of selected rows (the reference's `MassEditDialog` through bulk jobs, `MANAGE_DATA`) | A job to keep, but it belongs to lists too (`kn.record-list`), and Kelta Next's bulk jobs (p6/09) take a file and their own permission `BULK_RECORD_JOBS`. Q4. | `RelatedList.tsx:19-22, 482-512` |
| All-or-nothing save of several rows | Needs `POST /api/operations` (`core.query.atomic-operations`, `later`, p2/40 D9). Q1. | inventory |
| Totals over formula fields | `_aggregate` refuses a formula field (p2/03, p2 README design call 4); rollups need stored fields too (p2/27). Q2. | `specs/p2/03-query-breadth.md` |
| A `$route` or record binding in `ui-hierarchies` level filters | Not needed for this job (C3). A tree scoped to a record can be its own slice if a tenant needs one. | `ui-hierarchies.v1` `$defs/filter` |
| Cross-parent drag | An edit of the `parentField` cell does it; a drag target per level is a second interaction model for a rare move. | — |
| Labels of an `aggregate` source's reference keys | Its own gap (kn-ui-core `normalize`: "an aggregate's picklist, reference, boolean and null keys get no label yet"); not reported here. | `kn-ui-core/CLAUDE.md` |

## 5. Open questions (for Craig)

Taken as recommended when implementation started (2026-12-05): per row (Q1), stored fields only
(Q2), 200 roots and five levels (Q3), mass edit a later slice (Q4). Craig may overrule in review.

- **Q1. Save per row, or all rows at once?** Recommendation: **per row** (R10–R15, C1): a row
  saves when the user leaves it, one row write at a time, conflicts and refusals shown on that
  row. A grid-level Save that commits every changed row or none needs atomic operations, which are
  `later`; until then a "Save all" would be a loop that can fail half-way. Choose per row now, and
  revisit with `core.query.atomic-operations`?
- **Q2. Totals over computed amounts.** A line amount is often a formula (`quantity × unitPrice`),
  and `_aggregate` refuses formula fields, so this spec's totals cover stored numeric fields only
  (R1). Recommendation: keep that here, and schedule a core slice for **stored formulas** (a
  formula field whose value is written on each write, so `_aggregate`, rollups and sorting can use
  it). The alternative, a client sum when every row is on one page, gives a total that disappears
  when the list grows. Agree?
- **Q3. Reorder and nesting limits.** Recommendation: moves only when every root is on one page
  (`limit` up to 200, R21), and nesting reads up to `maxDepth` levels (default 3, at most 5),
  each level up to `query.page-size.max-http` rows (R5). Larger line sets would need a moving
  window of positions across pages. Are 200 lines and five levels enough?
- **Q4. Mass edit.** Today's related list lets a `MANAGE_DATA` holder set one field on selected
  rows. Recommendation: a follow-up slice that adds selection and "Set field…" to both
  `kn.related-list` and `kn.record-list`, through p6/09's bulk jobs. Keep it out of this slice?

**Design calls made here:**

| Call | Choice | Why not the alternative |
|---|---|---|
| Nesting | `parentField` on the related list (C3) | A record-bound tree filter still edits nothing. |
| Where descendants come from | one read per level with `parentField` `in` the level above (R5) | `descendantOf` takes one id, so a page of roots would cost one read per root. |
| A required field with no column | refused on save (R2) | A grid that cannot create would show Add and fail every time. |
| Apple editing | a row sheet on every size class (R25) | SwiftUI tables edit only text in place; a sheet draws every control kind the form has. |
| Hidden totals fields | left out of the read (R6) | One hidden field must not fail every total. |
| Include of a hidden reference | left out of the read (R29) | Same reason: the source would fail for that caller. |

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `core_views::tests::related_list_edit_props_are_checked` (each refusal); `acceptance/api/tests/views/related-list-grid.spec.ts › a related list's order field must be numeric and stored` | kn-core unit; black-box |
| R2 | `core_views::tests::grid_create_needs_required_columns` (error published, warning draft, conditional required counts) | kn-core unit |
| R3 | `core_views::tests::grid_props_take_no_binding` | kn-core unit |
| R4 | `kn-protocol/ui/conformance/render/models/kn.related-list.edit.json` (the reads: sort by order field, roots filter) | conformance (WASM and native) |
| R5 | `kn.related-list.nested.json` (levels, batches, truncation, a cycle drawn once); `kn_ui_core::models::record_page::tests::descendants_stop_at_max_depth` | conformance; kn-ui-core unit |
| R6 | `kn.related-list.totals.json` (one `_aggregate`, `roots`, a hidden field left out, a failed read keeps rows); `acceptance/ui/tests/end-user/related-list-grid.spec.ts › totals count rows beyond the page` | conformance; black-box |
| R7 | `kn.related-list.edit.json` (re-read after save keeps another row's draft; realtime change keeps the open draft) | conformance |
| R8 | `kn_ui_core::models::record_page::tests::cell_editability` (permission, read-only field, not applying, reference field) | kn-ui-core unit |
| R9 | `kn.related-list.edit.json` (a picklist cell and a reference cell carry the form's control); `kn_ui_core::models::record_page::tests::cell_control_is_the_forms` | conformance; kn-ui-core unit |
| R10 | `kn.related-list.edit.json` (opening another row saves the open one; a failed save keeps focus; cancel; no change sends nothing) | conformance |
| R11 | `kn_ui_core::models::record_page::tests::row_checks_run_before_write` (required, client rule, validation rule, a field that stops applying sent as null with the notice) | kn-ui-core unit |
| R12 | `acceptance/ui/tests/end-user/related-list-grid.spec.ts › a line edits in place and saves as one write` | black-box |
| R13 | `kn.related-list.edit.json` (pointer errors at cells, others on the row) | conformance |
| R14 | `acceptance/ui/tests/end-user/related-list-grid.spec.ts › a stale line shows a conflict and reloads` | black-box |
| R15 | `kn.related-list.edit.json` (busy row) | conformance |
| R16 | `acceptance/ui/tests/end-user/related-list-grid.spec.ts › a new line is added under the record` and `› a line is added under a bundle` | black-box |
| R17 | `kn_ui_core::models::record_page::tests::add_follows_permissions` | kn-ui-core unit |
| R18 | `acceptance/ui/tests/end-user/related-list-grid.spec.ts › a line is deleted after a confirmation` | black-box |
| R19 | `kn_ui_core::models::record_page::tests::positions` (append, midpoint per type, ends) | kn-ui-core unit |
| R20 | `kn_ui_core::models::record_page::tests::renumbering_keeps_order_at_every_step`; `kn.related-list.reorder.json` (a failure part way re-reads) | kn-ui-core unit; conformance |
| R21 | `acceptance/ui/tests/end-user/related-list-grid.spec.ts › lines reorder by keyboard`; `kn_ui_core::models::record_page::tests::reorder_unavailable_past_one_page` | black-box; kn-ui-core unit |
| R22 | the render-model schema validates every fixture above (`kn-protocol` conformance schema check) | conformance |
| R23 | `kn_ui_core::models::tests::read_only_record_detail_has_no_write_controls` (extended: an editable, nested, totalled related list); `kn-sdk-web/packages/mcp-view` `host.test.ts › a related list draws totals and no write control` | kn-ui-core unit; vitest |
| R24 | `@kn/blocks` `RelatedList.test.tsx › grid keyboard: open, move, cancel, save on leave` and `› treegrid levels`; `acceptance/ui/tests/shell/a11y.spec.ts › the line grid has no violations` | vitest; black-box |
| R25 | `kn-apple` `Tests/…/Render/RelatedListTests.swift` (new) `› a row opens its editor sheet and saves`, `› swipe delete confirms`, `› edit mode moves a row` | XCTest |
| R26 | `kn-sdk-web/packages/mcp-view` `catalog.test.ts` (the regenerated catalog equals kn-protocol's) | vitest |
| R27 | `kn_ui_core` `tests/render_fixtures.rs` and `@kn/ui-core` `conformance.test.ts` replay every new fixture; the portability check `core_views::portability` passes with both renderers | conformance |
| R28 | `core_views::tests::query_source_include_is_checked`; `kn-protocol/schemas/ui/view-corpus.v1.json` (new valid and invalid cases) | kn-core unit; corpus (core and ui-core admission) |
| R29 | `kn-protocol/ui/conformance/render/models/kn.data-table.include.json` (hidden field left out, refused include read again plain) | conformance |
| R30 | `kn.data-table.include.json` (label from `displayLabel`, from the display value, absent for an unreadable target) | conformance |
| R31 | `acceptance/ui/tests/end-user/data-table-references.spec.ts › a reference column shows the product's name, not its id` and `› an unreadable target shows unavailable` | black-box |
| R32 | `core_views::tests::label_path_needs_include` | kn-core unit |
| C1–C6 | covered by the rules above | — |

## 7. Contracts touched

- `kn-sdk-web/packages/blocks/src/descriptors/related-list.ts` (1.2.0, the props of §2) and the
  generated `catalog.json`; `descriptors/data-table.ts` (`format` gains `reference`).
- `kn-protocol/schemas/ui/render-models/kn.record-detail.v1.schema.json` `$defs/relatedList`
  (R22), which `kn.related-list.v1` references; `kn.data-table.v1` (the `reference` cell).
- `kn-protocol/schemas/ui/view.v1.schema.json` `$defs/querySource` (`include`).
- `kn-protocol/schemas/ui/view-corpus.v1.json` (R1, R2, R28, R32 cases).
- `kn-protocol/ui/conformance/render/models/kn.related-list.{edit,nested,totals,reorder}.json`,
  `kn.data-table.include.json`.
- `kn-protocol/ui/mcp-view/catalog.json` and `kn-sdk-web/packages/mcp-view/built/catalog.json`
  (regenerated).
- UI messages (`kn-sdk-web/packages/blocks/src/view-runtime/messages.json`, beside
  `blocks.related.all` and `.empty`): `blocks.related.add`, `.addUnder`, `.delete`, `.moveUp`, `.moveDown`, `.count`,
  `.totalsFailed`, `.childrenTruncated`, `.reorderUnavailable`, `.save`, `.cancel`.
- The generated TS types (`@kn/protocol`) from the schemas.
- No OpenAPI change: every read and write is an existing record route.

## 8. Docs to update

- `kn-ui-core/CLAUDE.md` (the grid's locals and events beside the conditional-fields note),
  `kn-core/CLAUDE.md` (`core-views` row: the new checks), `kn-sdk-web` blocks docs, `kn-apple`'s
  guide (the row sheet).
- `inventory/features.yaml`: `shell.related-list-editing` (new); a note on
  `core.ui-meta.page-layouts`.
- This status line; `specs/p8/README.md` row 15.

## 9. PRs

1. **Contracts and core** (kn-protocol schemas, descriptors, `core-views` checks R1–R3, R28, R32,
   corpus): no runtime change.
2. **kn-ui-core and web** (R4–R24, R29–R31; fixtures; `@kn/blocks`; the committed WASM; the MCP
   view app's catalog, R26): security review for `kn-sdk-web/packages/mcp-view/` and
   `kn-protocol/ui/mcp-view/`.
3. **Apple** (R25, R27 native replay): security review (`kn-apple/`).
4. **Acceptance** (the black-box cases of §6) may land with PR 2, per the repo's fewer-bigger-PRs
   practice; PR 1 and PR 2 may also be one PR.
