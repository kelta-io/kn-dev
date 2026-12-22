# P8.26 — List selection, bulk record actions, mass edit and export

> **Status:** 🟡 Built (2026-12-21, security PR awaiting Craig). Decided by Craig 2026-12-21 (§5). Core, web and server are built and unit-tested; the black-box suites (`export`, `bulk-jobs` P8.26, `ui-record-actions`, `list-selection`) and the `authz_it` selection tests are written but not yet run on a stack; Apple is syntax-checked only and has no `files.save`. Build fourth (p8/23 §10), **after [p8/34](34-route-list-on-core.md)**. Default grants: the bar and Export are invisible to every profile but System Administrator until an admin grants `RUN_BULK_ACTIONS` and `EXPORT_RECORDS`. Built-in profiles cannot be granted anything, so staff on one move to a copy of it.
> **Security slice:** it adds a permission, a way to start `bulk-jobs` from a list instead of a file, bulk flow launches and a CSV export of many rows. The code PR touches `kn-core/crates/kn-core/src/bulk_jobs/`, `core-api/src/records.rs`, `core-authz/` and `kn-ui-core`'s `egress`, listed paths, so it waits for Craig's review (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (`bulk-jobs` create body, export route, `ui-record-action` scope, `kn.record-list` render model), `kn-core/` (`bulk_jobs/`, flow launch, a new export route, settings), `kn-ui-core/` (`models/record_list.rs`, the selection, the action runner of p8/23), `kn-sdk-web/` (the core list's renderer), `kn-apple/` (draws the core's model), `acceptance/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta had a mass-edit page and a data-export screen (inventory `dataops.mass-edit`, `dataops.data-export`, both `later`) and this slice does not copy them (CLAUDE.md rule 2, "same jobs, best design"). **Source checked:** kn-dev `main` at `b4af91a6f`, re-read 2026-12-21, and staging on 2026-12-20 as p8/23 §0 records it.
> **Depends on:** p8/34 (the main list is the core's), p8/23 (R11–R21: `ui-record-actions`, its gates and runner; this slice adds `scope: selection`), p6/09 (bulk jobs, built), p8/19 (flow launch), p10/02 (atomic operations), p2/28 (list views), p3/12 (approval lock).

"Spec pN/NN" names another slice and its terms are used as defined there.

## 0. Why

p8/23 §0 O8 and §9 row F: the staging list has saved views, group by, density, modes and filters, but **no row selection**, so a user cannot act on many rows. In a business app that is the daily job: move forty shifts to Published, reassign a day's visits, hand a filtered list to a finance colleague as a spreadsheet. The two inventory rows that did this were cut as `later` for "no usage signal" (`dataops.mass-edit`, `dataops.data-export`, `inventory/features.yaml`). The product goal changed: the list is a work surface (Craig, 2026-12-20), so they come back, built on what exists.

| # | Finding | Evidence | Verdict |
|---|---|---|---|
| F1 | The table has no selection column. | Since p8/34 the main list is drawn by `list/RecordListNode.tsx` from the core's model; `list/RecordTable.tsx` draws sort headers and rows; the only checkbox in `list/` is the column chooser's and the filter's boolean control. | The gap. |
| F2 | The only "selection" is a single row: `selectState` writes one id to a view-state entry and marks `aria-selected`. | `kn-ui-core/crates/kn-ui-core/src/models/record_list.rs:1308` `with_selection`; p2/45 R38. | Kept as is (the master-detail case). A multi-row selection is a different prop. |
| F3 | The engine for acting on many rows exists: bulk jobs (p6/09, built, `kn-core/crates/kn-core/src/bulk_jobs/`). It takes rows only from an uploaded file (`create.rs`: "the file decoded and parsed"), writes each row as the job's owner through the record entry (`Origin::Bulk`, C3) and keeps per-row results. p6/09 §4 already names the seam: an `update` job "whose rows come from a list view's selection or filter and one set of values instead of a file". | `specs/p6/09-bulk-jobs.md` §4, C3, C9. | Reuse, do not build a second engine. |
| F4 | JSON:API Atomic Operations exist (`POST /api/operations`, p10/02 R1: `ext="https://jsonapi.org/ext/atomic"`, at most `atomic.max-operations`, seeded 100, one transaction, all or nothing). | `specs/p10/02-atomic-writes.md` R2, R12. | The wrong shape for mass edit (§5 Q1): one invalid row among 300 would reject all 300. p10/02 R28 says the same of bulk jobs the other way round. |
| F5 | The list API answers `meta.totalCount` and clamps `page[size]` to `query.page-size.max-http` (default 200; `query.page-size.max-internal` default 1000). | `specs/p1/08-record-crud.md` R8–R10; `kn-core/metadata/system/platform/setting-definitions.json`. | "Select all N matching" needs no new count read. |
| F6 | `POST /api/bulk-jobs` needs `BULK_RECORD_JOBS` (which also opens CSV import, upsert and bulk delete), granted to System Administrator only; "not delegable" means a delegated caller such as an agent cannot use it (p6/09 C4), not that a profile cannot be granted it; the collection's agent tag is `write: never`. | `kn-core/metadata/system/collections/bulk-jobs.json`; `profile-system-permissions.json:19`; p6/09 C4. | So a coordinator who should only press a defined button needs a narrower permission (R9). An agent never starts a job, which keeps the MCP view read-only (R30). |
| F7 | A manual flow launch is capped per user: `flows.launch.max-active-per-user`, default 10, over it `429 FLOW_LAUNCH_LIMIT`. | `specs/p8/19-member-flow-launch.md` R12. | A bulk "run flow on 40 rows" would hit it at row 11. R19 resolves it. |
| F8 | Results CSV precedent: a file representation of a JSON:API list chosen by `Accept`, formula cells neutralized, streamed in keyset pages, per-reader view. | p6/09 C12, C22; `kn-protocol/openapi/core/bulk-jobs.yaml`. | The export reuses its writer. |
| F9 | The main list route is drawn by a standalone React list, not the core's model, and the p8/23 action runner is tied to the record page (`models/record_actions.rs`). | `kn-shell/src/pages/blocks.tsx`; p8/34 §0. | p8/34 first (built 2026-12-21); selection is then built once, in the core, drawn by `RecordListNode` and Apple only. No `RecordList` or `RecordTable` work. |

## 1. Scope

Inventory rows: `dataops.mass-edit`, `dataops.data-export` (both from `later`; the second is rewritten, see C5), `core.ui-meta.quick-actions` (p8/23's, extended). `dataops.csv-import` stays as p6/09 left it (merged into bulk jobs, §4).

Four parts, one PR:

- **A. Selection** in the core's `kn.record-list`: page-local multi-select, "select all N matching", a cap.
- **B. The bulk bar**: the selection's actions are `ui-record-actions` rows with `scope: selection` (kinds `update`, `flow`), one confirmation, one live per-row result list.
- **C. The engine**: a bulk job that runs one action over the selection (`source`) instead of a file: a field update or a flow per row.
- **D. Export**: CSV or JSON of the list as shown, a direct download up to a cap.

The React `RecordList` and `RecordTable` that remain after p8/34 (setup screens) get no selection. Gate suites moved: `ui-runtime` `list-selection`, `api` `bulk-jobs` (new cases), `api` `export`.

## 2. Behavior to keep

Kept: p6/09 R1–R13 and C2–C4, C9–C11, C14 (a job writes as its owner, row by row, checked as the owner, cancelled by `PATCH`), p2/28 (list state in the URL), p2/45 R38 (`selectState`), p8/23 R11–R19.

### A. Selection (a list is a work surface)

| # | Rule |
|---|---|
| R1 | `kn.record-list` gains `selectable` (boolean, default `false` in a view; `true` on the route list, p8/34, when the collection has at least one `scope: selection` action for the caller or an export the caller may run). When true, mode `table` draws a leading selection column: a header checkbox and a checkbox per row. Other modes (kanban, calendar, gallery) have no selection (§4). It is independent of `selectState`; a node with both is refused by the view check (`selectableWithSelectState`). |
| R2 | The selection is a core state entry of the list, not browser storage: `{mode: "ids" \| "filter", ids?, total?}`. `ids` holds the chosen row ids, at most `list.selection.max` (R28); it survives paging, sorting and column changes of the same list, and is cleared by a filter, search, view, collection or group-by change, by an address change (p8/34 R3), by a successful action and by **Clear**. It is never written to the URL or a setting. |
| R3 | The header checkbox selects the rows on the page (state `checked`, `mixed` when some are, `unchecked`). When the whole page is selected and `meta.totalCount` is greater than the page, a bar offers "Select all N". Choosing it sets `mode: "filter"`, `total: N`, and the list's current query (filters, the saved view's fixed filters with their tokens resolved, and the search text) becomes the selection's source. |
| R4 | A `filter` selection above `list.selection.max` is refused in the bar before any request: "N matching rows is more than the limit of M; narrow the filter." The count shown is the live `meta.totalCount`; the job reads the rows again when it is created (R15). |
| R5 | Rows the caller opens, edits or deletes elsewhere (realtime change events, p2/02) update the list as today. A selected id whose row disappears from the list stays in the selection's count until the action runs, then is skipped or fails that row (R15); it is not silently dropped from the count before then. |
| R6 | The selection column is a WAI-ARIA multi-select grid pattern: the table is `role="grid"` with `aria-multiselectable="true"`, rows carry `aria-selected`, the checkbox column is the first cell with the accessible name "Select row" plus the row's title. Space toggles the focused row, Shift+Space or Shift+arrow extends the range, Ctrl/Cmd+A selects the page, Escape clears. The bar is a labelled `region` that announces "N selected" in a polite live region. A table without `selectable` is unchanged. |
| R7 | The render model of `kn.record-list` carries `selection: {mode, count, total?, allOnPage}` and per row `selected`; the events are `select {key}`, `selectRange {from, to}`, `selectPage`, `selectAllMatching`, `clearSelection`. The core owns them; no renderer has selection code beyond drawing and key mapping (spec ops/ui-portability). |

### B. The bulk bar

| # | Rule |
|---|---|
| R8 | `ui-record-actions` (p8/23 R11) gains `scope`: `record` (default, today's) or `selection`. A `selection` action's `kind` is `update` or `flow` only (other kinds are `400` at `/data/attributes/kind`, `recordActionScopeKind`). Its `visibleWhen` is not allowed (it is per record and the selection has none; `400 recordActionScopeWhen`); eligibility is per row at run time (R12). `placement` is ignored: the bar is its one place. A record page never draws a `selection` row (`record_actions::items` filters by scope, and older clients must not receive them). |
| R9 | **Permission.** A new system permission `RUN_BULK_ACTIONS` ("Run actions on selected records", category `Data & Reporting`, `setupGrade: false`, `delegationGrantable: false`, System Administrator only by default). It does **not** open the Bulk jobs pages, imports or bulk delete, which stay with `BULK_RECORD_JOBS`. A selection action shows when p8/23 R15's gates hold (`active`, collection, `profile`, the kind's gate) **and** the caller holds `RUN_BULK_ACTIONS`. The bar lists them by `sortOrder`, then `name`, first three as buttons, the rest in a menu. A confirmation is always shown, once: `confirm.title/message` or the default "Apply {label} to N records?", with the count, the first three record titles and "and N−3 more". |
| R10 | Running a selection action sends **one** `POST /{slug}/api/bulk-jobs` (C1) naming the **action** and the `source`: `{ids: [...]}` or `{query: <the list's query string>}`. The request carries no values and no flow name. The request answers `201`; the bar then shows the job live (R11). The action's `{"$record": …}` tokens (p8/23 R13) are refused for a selection action at save (`recordActionScopeBinding`): a value that differs per row is a flow's job. Its relative tokens (today, the caller) are resolved by core once, at create. |
| R11 | **Result list.** The bar becomes a progress panel fed by the job's realtime event (one per batch, p6/09 C9, C17): "120 of 300 · 118 done · 2 failed", a bar, **Cancel** (p6/09 C14's `PATCH status`) and, when final, the failures as a list of row title, the code's message and the field, with **Download results (CSV)** (p6/09 C12's route). The list pages `GET /api/bulk-jobs/{id}/results?filter[outcome]=failed` and reads the titles itself. **A failed result keeps its record id** (today `bulk_jobs/batch.rs` stores none for a failure). Partial failure is normal: the job ends `COMPLETED` with counts; successful rows stay written. On completion the list and any open related lists are read again (p8/23 R18) and the selection clears except the failed ids, which stay selected so the user can fix and retry (**Retry failed**). |
| R12 | Each row is checked as the owner, per row, by the record entry (p6/09 C3), nothing weaker: object grants and Cedar record authorization (p2/14) and owner scope, field security, validation rules (p2/26), seal rules, the approval lock (`RECORD_LOCKED`, p3/12 C3) and a stale record. A refused row is a result with the single write's own code (`FORBIDDEN`, `NOT_FOUND`, `RECORD_LOCKED`, `STALE_WRITE`, `VALIDATION_FAILED`, …) and pointer. A locked row never fails the job. |

### C. The engine

| # | Rule |
|---|---|
| R13 | `bulk-jobs.create` accepts `source` with `action` **instead of** `file` (exactly one of `file` or `source`; both or neither is `400 bulkSourceOrFile`; `action` without `source`, or `source` without `action`, is `400`). `source` is input-only and one of `{ids: [<id>, …]}` (1–`bulk.max-rows` unique ids of the action's collection) or `{query: "<the list grammar's query string>"}` (p1/08; the server has no other filter grammar). The server takes the collection, the `operation` (`update` or `flow`) and the values or flow **from the action row**, after checking R9's gates, and freezes them on the job. A client cannot send `set` or `flow`, so `RUN_BULK_ACTIONS` grants only what an admin defined. `source` with `insert`, `upsert` or `delete` does not exist. |
| R14 | An `update` action's `set` is 1–50 fields. Every field must be one the caller may see and write, as C8's columns are (`bulkColumnUnknown`, `bulkColumnNotWritable`, `bulkColumnProtected`; an `immutable` field is refused), at a pointer under `/data/attributes/action`. `matchField` is not given; rows are found by id. Values are coerced by the pipeline as a `PATCH` is, per row. |
| R15 | **The rows are frozen at create**, which is when the user confirms. In the create's last `TenantTx` (p6/09 C6 step order unchanged: checks first, then the write) the engine resolves the source to ids as the caller with read scope applied, reading in keyset pages of `query.page-size.max-internal` until done or `bulk.max-rows` is passed (then `422 BULK_TOO_MANY_ROWS`, `meta.limit`, `meta.count`, nothing written), and stores them as `bulk_job_row` rows with `cells {id}` and the row's version in its own column (p6/09 C9). Ids the caller cannot read are not in the job and are not counted: the job's `rowsTotal` is authoritative and the bar says so ("300 → 297 records you can edit"). An empty result is `400 bulkSourceEmpty`. |
| R16 | **Stale rows fail.** Each row runs the record entry as for a file row (`Origin::Bulk`), and an `update` also sends `If-Match` with the version read at create, so a row changed **since the confirmation** answers `409 STALE_WRITE` instead of being overwritten. Edits made while the user was still looking are overwritten (§5 Q4). A caller who cannot read `updatedAt` may not send `If-Match` (`core-api/src/field_gate.rs`), so for them it is left off and the last write wins. `BulkCall` gains the `If-Match` member it lacks. A `flow` row sends none. |
| R17 | Everything else of p6/09 applies to a selection job: active-job limits (`bulk.max-active-jobs`, default 2 **per tenant** and per user, imports included), pacing (`bulk.rows-per-second`, default 100), batch timeout and retry, cancel, credential check, results and CSV, audit events `bulk-job.created/cancelled/finished` (with `details.source: "ids" \| "query"` and the action's name; never the ids or the values), retention, history `changeSource: BULK` and the `bulkJob` relationship (p6/09 C19), one record event per changed row, and per-reader results (C22). The batch runner's owner check asks `RUN_BULK_ACTIONS` for a selection job. **The owner of a selection job may read it, its results and cancel it** with `RUN_BULK_ACTIONS` alone; other jobs stay with `BULK_RECORD_JOBS` (the collection's read and write permissions are that today). |
| R18 | `dryRun: true` (p6/09 C21) is offered by the confirmation of an `update` as **Check first** when the selection is more than 25 rows: the job runs every row's checks, rolls each back and reports the results; the user then runs it for real. A `flow` action has no dry run. |
| R19 | **A flow per row.** For each row the batch launches the action's flow with `record` set to the row's id, as the owner, with p8/19's checks (R7 launchability, R9 input check, `actorSource: CALLER`). That launch logic lives in the `flow-runs` route today (`kn-core/src/flow_runs.rs`, input-only values included); it is extracted so the batch can call it. A flow the owner may not launch at all fails the **create** (`403`); a `recordAccess` refusal for one row is that row's result. Runs launched by a bulk job are marked on `flow_run` and **do not count** toward `flows.launch.max-active-per-user` (p8/19 R12), neither for the job nor for the user's own later launches; the job's limits (R17) bound them. A row's result is `launched` with the run id, or the launch refusal: `bulk_job_result` gains a run id column and admits the action `launched` (migration). `SUCCEEDED` means the run started, not that it finished. |

### D. Export

| # | Rule |
|---|---|
| R20 | `GET /{slug}/api/{collection}/_export` (a static segment beside `_aggregate`, p2/03; route-table snapshot changes, rule 7) takes the list grammar's `filter`, `sort`, search, plus `exportColumns` (field names in order, at most `bulk.max-columns`, each readable by the caller; unknown or hidden is `400 INVALID_QUERY` at that parameter), `fileFormat` (`csv` or `json`, default `csv`), `headerLabels` (`true` default: header = field display names), `includeIds` (R22) and `addBom`. (All-lowercase names are reserved by JSON:API and refused by `kn-jsonapi`.) With an `Accept` that names `text/csv` or `application/json` it answers the file; any other is `406`. It is a file representation like p6/09 C12, not a JSON:API document (rule 2). `Content-Disposition: attachment; filename="<collection>-<date>.csv"` (RFC 6266 encoded), `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`. |
| R21 | **Who may export.** The caller must be allowed to read the collection and hold the new permission `EXPORT_RECORDS` ("Download the records of a list as a file", category `Data & Reporting`, `setupGrade: false`, `delegationGrantable: false`, System Administrator only by default). The agent tag is `never`. Every row and field is as the caller reads it: owner scope, tree scope, Cedar, field security; a field hidden from the caller is not a valid column and is never an empty column. |
| R22 | **Columns as shown, values as formatted.** Each cell is the field's **export value**: numbers and decimals as plain numerals with `.` and no grouping, booleans `true`/`false`, dates and date-times ISO 8601 / RFC 3339 (UTC), picklists the **label** for CSV with `headerLabels` true (the stored value when false), multi-picklists `;`-joined, references the target's title with the id in an extra column `<field>.id` when `includeIds` is true, currency as the amount and its `<field>_currency_code` column (p2/05), rich text as plain text, `encrypted` and `secret` fields refused as columns, files and signatures as their file name. These rules are one table in kn-protocol (`ui/export-values.v1.json`) read by core; the UI does not format. CSV is RFC 4180 UTF-8; every cell starting with `=`, `+`, `-`, `@`, tab or carriage return is prefixed with `'` (p6/09 C12's rule). |
| R23 | **Streamed, with a cap.** The route reads in keyset pages (`query.page-size.max-internal`) and streams each page as read; memory is one page. The cap is `data-export.max-rows` (platform/tier/tenant, `at-most-inherited`, 1–1 000 000, default 50 000) and the time limit `data-export.deadline-seconds` (default 60). More rows than the cap at the first read (`meta.totalCount`) is `422 DATA_EXPORT_TOO_LARGE` with `meta.count` and `meta.limit`: narrow the filter. A later page that fails cuts the stream off, never a clean short file (p6/09 §10). A background export for larger lists is later (§4). |
| R24 | *(Removed: the background export job; §4.)* |
| R25 | An export is audited: `data-export.created` (collection, format, rows streamed, column names, whether a filter was set; never a value or a filter value) in kn-protocol's event catalog, through the outbox. |
| R26 | The list gains an **Export** menu item in its toolbar when the caller holds `EXPORT_RECORDS`, whether or not it is `selectable`: "Current view" (the query and columns shown) and, with a selection, "Selected rows", format CSV or JSON. The core builds the request from the list's own query, so the file equals what the user sees. "Selected rows" uses `filter[id][in]`, which takes at most 200 values (`query.filter.in-max-values`): above that the bar says so and offers the current view. A "select all" selection exports the current view. The download needs a new `files.save` case in the core's `egress` (today it saves module route files only): the host saves, no file byte enters the core. |

### E. Cross-cutting

| # | Rule |
|---|---|
| R27 | **Tenant isolation.** A job's rows and results are tenant rows (RLS); a selection of another tenant's ids resolves to nothing (R15). An export is one `TenantTx` per page under the caller's scope. |
| R28 | **Limits are settings.** `bulk.*` as p6/09 C13; new `data-export.max-rows`, `data-export.deadline-seconds` (the `export.*` prefix is config export's) and `list.selection.max` (ids or matches in a selection; default and ceiling `bulk.max-rows`; readable by members, since the bar applies it). All read live (rule 3). |
| R29 | **Parity.** The selection, the bar, the confirmation and the result list are the core's models, drawn alike on web and Apple (iPad and Mac with a pointer: a checkbox column; iPhone at compact: an **Edit** button on the toolbar enters a selection mode with leading circles and a bottom bar, the same events). The watch has no selection. Fixtures under `kn-protocol/ui/conformance/render/` cover the model. |
| R30 | **Read-only sessions.** In the MCP view app's read-only session (p8/10 R14) `selectable` draws no column, the bar and Export draw inert, and no job is sent. |
| R31 | **Errors name rows and codes, never values.** A result carries row number, record id, outcome, codes, pointers and run id (p6/09 C8, §4): no cell, no `set` value, no match text. The export's refusals quote no filter value. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | A bulk job's rows can come from a list's selection, running one admin-defined action. This is the seam p6/09 §4 named. The file path is unchanged. | yes | One engine for many-row work: permissions, pacing, cancel, results, audit and history are built once. |
| C2 | Mass edit is **partial-failure** per row, not all-or-nothing. | yes | Apply to everything that can take it, report the rest. `POST /api/operations` stays the tool for "these rows commit together" (p10/02 R28). |
| C3 | The selection's actions are data (`ui-record-actions`, `scope: selection`), with their own permission; no built-in "mass update" dialog and no bulk delete. | yes | CLAUDE.md rule 1: two tenants want different bulk buttons, and pressing one must not bring import or delete with it. |
| C4 | A selection `flow` action launches the flow once per row, outside the per-user launch cap (R19). | yes | A cap of 10 active runs makes "run on 40 rows" impossible; the job's rate and active-job limits bound it. |
| C5 | `dataops.data-export` is rewritten: one streamed download with `EXPORT_RECORDS` as its permission, no `/api/data-exports` collection, no `kelta.data.export.completed` event and, for now, no background job. | yes | Today's inventory had five routes for a feature with 0 exports. |
| C6 | Export is an opt-in permission, not part of read. | yes | Reading a screen of rows is different from taking 50 000 away. |
| C7 | `dataops.csv-import` stays merged into bulk jobs (p6/09 C5–C8). This slice adds no import UI. | no | §4. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A free-form "pick any field and value" dialog, and bulk delete from a list | An admin defines the verbs (C3, Q5). | decided |
| A background export job and its stored file | Core has no way to put a file into kn-files for a job, kn-files would not check `EXPORT_RECORDS` on the download, its size and type limits are below what was proposed, and an export freezes no rows, so it is a second job handler. A later slice with its own file storage. | code read, 2026-12-21 |
| Selection in kanban, calendar and gallery modes | Their cards are dragged and moved (p8/23 §9 G). A later `selectable` per mode is additive. | design |
| Selection in the React `RecordList` (setup screens) | p8/34 R10 keeps it plain. | p8/34 |
| Cross-collection selection | One list is one collection. | design |
| `/api/data-exports` and `kelta.data.export.completed` | Replaced by R20. | inventory `dataops.data-export`: 0 requests, 0 exports, no in-repo subscriber |
| An in-list CSV **import** button | The engine is built (p6/09, page `core.bulk-jobs.new`); a user with `BULK_RECORD_JOBS` reaches it from the menu. A list button waits for a usage signal. | p6/09 C17 |
| Atomic mass edit | Q1. | p10/02 R12 |
| Saving a selection | A saved view saves the filter. | design |

## 5. Decisions

Craig, 2026-12-21.

- **Q1. The engine is the bulk job**, not atomic operations (R10, R13).
- **Q2. Export needs a new permission**, `EXPORT_RECORDS` (R21).
- **Q3. Bulk actions need a new, narrow permission**, `RUN_BULK_ACTIONS`, not `BULK_RECORD_JOBS` (R9).
- **Q4. "Stale" means changed since the confirmation** (R15, R16).
- **Q5. No free-form edit dialog and no bulk delete.**
- **Q6. Export is a direct download only**; the background job is later (§4).
- **Q7. Field updates and flow-per-row both ship** in the first version (R19).
- **Q8. The main list moves to the core first** (p8/34), then selection is built once.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R6, R7 | `@kn/blocks` `RecordListNode` test `› selectable draws a grid with aria-multiselectable, row checkboxes and keys`; `acceptance/ui-runtime/tests/list-selection.spec.ts › select page, select all matching, keyboard range, announce` | unit, suite |
| R2–R5, R7 | `kn-ui-core models::record_list::tests::{page_select_survives_paging, filter_selection_uses_total_and_search, over_cap_is_refused, cleared_by_filter_change}`; fixture `render/models/kn.record-list.selection.json` | unit, conformance |
| R8 | `acceptance/api/tests/config/ui-record-actions.spec.ts › scope selection admits update and flow only; no visibleWhen; no $record`; `list-selection.spec.ts › a record page never shows a selection action` | suite |
| R9 | `list-selection.spec.ts › the bar shows only to RUN_BULK_ACTIONS holders; one confirmation with the count`; `bulk-jobs.spec.ts › RUN_BULK_ACTIONS opens no import, delete or other job` | suite |
| R11 | `list-selection.spec.ts › progress follows the job's events for a member; partial failure lists rows by title; retry failed` | suite |
| R12 | `acceptance/automation/tests/bulk-jobs.spec.ts › a selection update checks every row as the owner: forbidden, locked, validation, stale` | suite |
| R10, R13, R14 | `bulk-jobs.spec.ts › source or file, not both; values come from the action, a client set is refused; action gates at create` | suite |
| R15 | `bulk-jobs.spec.ts › a query source freezes ids at create, skips unreadable rows, over the limit is 422`; `core::bulk_jobs::source::tests::keyset_resolution_is_stable_while_rows_change` | suite; unit |
| R16 | `bulk-jobs.spec.ts › a row changed after create fails STALE_WRITE; a caller without updatedAt is not refused` | suite |
| R17 | `bulk-jobs.spec.ts › selection jobs pace, cancel, audit and write history BULK as file jobs do; the owner reads and cancels` | suite |
| R18 | `bulk-jobs.spec.ts › dry run of a selection writes nothing` | suite |
| R19 | `authz_it::bulk_jobs::{selection_flow_launches_each_row_as_owner, bulk_runs_do_not_count_toward_the_member_cap, record_access_refusal_is_per_row}` | kn-core integration |
| R20, R21 | `acceptance/api/tests/export.spec.ts › csv and json, Accept, 406, parameters validated, EXPORT_RECORDS required, hidden field is not a column` | suite |
| R22 | `core_api::export::tests::export_values_table` (shared vectors `ui/export-values.v1.json`); `export.spec.ts › formula cells are neutralized` | unit; suite |
| R23 | `export.spec.ts › streams pages with no Content-Length; over the cap is 422`; `core_api::export::tests::a_failed_page_cuts_the_stream` | suite; unit |
| R25 | `export.spec.ts › audit events carry no value`; `event-types` catalog check | suite; protocol |
| R26 | `list-selection.spec.ts › Export builds the list's own query; selected rows over 200 are refused in the bar` | suite |
| R27 | `export.spec.ts › another tenant's ids resolve to nothing` | suite |
| R28 | `kn-core core_settings::seed::tests::export_and_list_settings` | unit |
| R29 | `kn-apple` selection model snapshot over the same fixture | unit |
| R30 | `kn-ui-core read_only::tests::selection_and_export_are_inert` | unit |
| R31 | `bulk-jobs.spec.ts › results hold codes and ids, never values` | suite |
| C1–C7 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: `openapi/core/bulk-jobs.yaml` (`source`, `action`, `operation` enum gains `flow`, result run id), a new path in `openapi/core/records.yaml` for `GET /{collection}/_export` with `x-kn-file-representations`, `ui-record-action.v1` (`scope`), `ui/render-models/kn.record-list.v1` (`selection`, row `selected`, events), `kn.record-list` descriptor (next minor: `selectable`), `ui/export-values.v1.json`, the `files.save` effect, `schemas/events/event-types.v1.yaml` (`data-export.created`), permissions `RUN_BULK_ACTIONS` and `EXPORT_RECORDS`, settings `data-export.*` and `list.selection.max`, errors `DATA_EXPORT_TOO_LARGE`, conformance fixtures. kn-core: `metadata/system/collections/bulk-jobs.json` and its read and write rule, a migration (`bulk_job` operation, source and action columns; `bulk_job_row` version; `bulk_job_result` run id and `launched`; `flow_run` bulk marker), `routes.json` (route-table snapshot, rule 7).

## 8. Docs to update

`kn-core/CLAUDE.md` (bulk jobs: sources; export), `kn-ui-core/CLAUDE.md` (list selection and the bar), `kn-sdk-web/CLAUDE.md` (the list renderer's grid), `specs/p6/09` (§4 rows for mass edit and export point here), `specs/p8/19` (R12: bulk runs not counted), `specs/p8/23` (§9 row F, `scope`), `specs/p8/README.md` (row 26), `.github/security-paths.yaml` only if a new file falls outside listed paths, `inventory/features.yaml` (`dataops.mass-edit`, `dataops.data-export` decision, notes, tests), this status line.

## Unverified

- That the edge's read timeout allows a 60 s export.
- That a member who is not an administrator receives the job's realtime event: the code path admits it, and no test covers it.
- That a member's client can read `list.selection.max` as seeded.
- Staging behavior beyond p8/23 §0's observations was not re-walked; F1 rests on the code.
- The 25-row threshold of R18 and the setting defaults are proposals.
- p10/02 R7 and the OpenAPI text say `412` for a stale `If-Match`; the code answers `409 STALE_WRITE`. This spec follows the code; correcting p10/02 is not part of it.
