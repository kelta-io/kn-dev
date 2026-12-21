# P8.26 — List selection, bulk record actions, mass edit and export

> **Status:** ⚪ Draft (2026-12-20). Build fourth (p8/23 §10). Default grants: the bar and Export are invisible to every profile but System Administrator until an admin grants `BULK_RECORD_JOBS` and `EXPORT_RECORDS`; that is intended (Q2, Q3), and the walkthrough of a staffing desk needs the grants made first. Written by an extractor session from a staging walkthrough and a read of the code (§0). Not yet reviewed.
> **Security slice (expected):** it adds a way to start `bulk-jobs` from a list instead of a file and a CSV export of many rows, both of which read or write as the caller. The code PR touches `kn-core/crates/kn-core/src/bulk_jobs/` and `core-api/src/records.rs`, listed paths of spec p6/09 §7, so it waits for Craig's review (CLAUDE.md rule 10). The reviewer bot reviews this spec.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (`bulk-jobs` create body, export route, `ui-record-action` scope, `kn.record-list` render model), `kn-core/` (`bulk_jobs/`, a new export route, settings), `kn-ui-core/` (`models/record_list.rs`, the selection and the action runner of p8/23), `kn-sdk-web/` (`RecordList`, `RecordTable`), `kn-apple/` (draws the core's model), `acceptance/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta had a mass-edit page and a data-export screen (inventory `dataops.mass-edit`, `dataops.data-export`, both `later`) and this slice does not copy them (CLAUDE.md rule 2, "same jobs, best design"). **Source checked:** kn-dev `main` at `b4af91a6f` (worktree), and staging on 2026-12-20 as p8/23 §0 records it.
> **Depends on:** p8/23 (R11–R21: `ui-record-actions`, its gates and runner; this slice adds `scope: selection`), p6/09 (bulk jobs, built), p10/02 (atomic operations, built 🟡), p2/28 (list views), p3/12 (approval lock).

"Spec pN/NN" names another slice and its terms are used as defined there.

## 0. Why

p8/23 §0 O8 and §9 row F: the staging list has saved views, group by, density, modes and filters, but **no row selection**, so a user cannot act on many rows. In a business app that is the daily job: move forty shifts to Published, reassign a day's visits, hand a filtered list to a finance colleague as a spreadsheet. The two inventory rows that did this were cut as `later` for "no usage signal" (`dataops.mass-edit`, `dataops.data-export`, `inventory/features.yaml`). The product goal changed: the list is a work surface (Craig, 2026-12-20), so they come back, built on what exists.

| # | Finding | Evidence | Verdict |
|---|---|---|---|
| F1 | The table has no selection column. | `kn-sdk-web/packages/blocks/src/list/RecordTable.tsx` draws sort headers and rows; the only checkbox in `list/` is the column chooser's and the filter's boolean control. | The gap. |
| F2 | The only "selection" is a single row: `selectState` writes one id to a view-state entry and marks `aria-selected`. | `kn-ui-core/crates/kn-ui-core/src/models/record_list.rs:1308` `with_selection`; p2/45 R38. | Kept as is (the master-detail case). A multi-row selection is a different prop. |
| F3 | The engine for acting on many rows exists: bulk jobs (p6/09, built, `kn-core/crates/kn-core/src/bulk_jobs/`). It takes rows only from an uploaded file (`create.rs`: "the file decoded and parsed"), writes each row as the job's owner through the record entry (`Origin::Bulk`, C3) and keeps per-row results. p6/09 §4 already names the seam: an `update` job "whose rows come from a list view's selection or filter and one set of values instead of a file". | `specs/p6/09-bulk-jobs.md` §4, C3, C9. | Reuse, do not build a second engine. |
| F4 | JSON:API Atomic Operations exist (`POST /api/operations`, p10/02 R1: `ext="https://jsonapi.org/ext/atomic"`, at most `atomic.max-operations`, seeded 100, one transaction, all or nothing). | `specs/p10/02-atomic-writes.md` R2, R12. | The wrong shape for mass edit (§5 Q1): one invalid row among 300 would reject all 300. p10/02 R28 says the same of bulk jobs the other way round. |
| F5 | The list API answers `meta.totalCount` and clamps `page[size]` to `query.page-size.max-http` (default 200; `query.page-size.max-internal` default 1000). | `specs/p1/08-record-crud.md` R8–R10; `kn-core/metadata/system/platform/setting-definitions.json`. | "Select all N matching" needs no new count read. |
| F6 | `POST /api/bulk-jobs` needs `BULK_RECORD_JOBS`, granted to System Administrator only; "not delegable" means a delegated caller such as an agent cannot use it (p6/09 C4), not that a profile cannot be granted it; the collection's agent tag is `write: never`. | `kn-core/metadata/system/collections/bulk-jobs.json`; `profile-system-permissions.json:19`; p6/09 C4. | A member with a role that should mass-edit gets it by an admin granting the permission to that profile (§5 Q3). An agent never starts one, which keeps the MCP view read-only (R30). |
| F7 | A manual flow launch is capped per user: `flows.launch.max-active-per-user`, default 10, over it `429 FLOW_LAUNCH_LIMIT`. | `specs/p8/19-member-flow-launch.md` R12. | A bulk "run flow on 40 rows" would hit it at row 11. R19 resolves it. |
| F8 | Results CSV precedent: a file representation of a JSON:API list chosen by `Accept`, formula cells neutralized, streamed in keyset pages, per-reader view. | p6/09 C12, C22; `kn-protocol/openapi/core/bulk-jobs.yaml`. | The export reuses its writer. |

## 1. Scope

Inventory rows: `dataops.mass-edit`, `dataops.data-export` (both from `later`; the second is rewritten, see C5), `core.ui-meta.quick-actions` (p8/23's, extended). `dataops.csv-import` stays as p6/09 left it (merged into bulk jobs, §4).

Four parts, one PR (CLAUDE.md memory: land a slice as one PR):

- **A. Selection** in `kn.record-list`: page-local multi-select, "select all N matching", a cap.
- **B. The bulk bar**: the selection's actions are `ui-record-actions` rows with `scope: selection` (kinds `update`, `flow`), one confirmation, one live per-row result list.
- **C. Mass edit**: one set of field values applied to the selection, by a bulk job whose rows come from the selection (`source`) instead of a file.
- **D. Export**: CSV or JSON of the list as shown, streamed up to a cap, an asynchronous job above it, delivered as a file.

Gate suites moved: `ui-runtime` `list-selection`, `api` `bulk-jobs` (new cases), `api` `export`.

## 2. Behavior to keep

Kept: p6/09 R1–R13 and C2–C4, C9–C11, C14 (a job writes as its owner, row by row, checked as the owner, cancelled by `PATCH`), p2/28 (list state in the URL), p2/45 R38 (`selectState`), p8/23 R11–R19.

### A. Selection (a list is a work surface)

| # | Rule |
|---|---|
| R1 | `kn.record-list` gains `selectable` (boolean, default `false` in a view; `true` on the default list of a collection that has at least one active `scope: selection` action for the caller or an export the caller may run). When true, mode `table` draws a leading selection column: a header checkbox and a checkbox per row. Other modes (kanban, calendar, gallery) have no selection in this slice (§4). It is independent of `selectState`; a node with both is refused by the view check (`selectableWithSelectState`). |
| R2 | The selection is a core state entry of the list, not browser storage: `{mode: "ids" \| "filter", ids?, total?}`. `ids` holds the chosen row ids, at most `bulk.max-rows` (p6/09 C13, default 10 000); it survives paging, sorting and column changes of the same list, and is cleared by a filter, view, collection or group-by change, by a successful action and by **Clear**. It is never written to the URL or a setting. |
| R3 | The header checkbox selects the rows on the page (state `checked`, `mixed` when some are, `unchecked`). When the whole page is selected and `meta.totalCount` is greater than the page, a bar offers "Select all N". Choosing it sets `mode: "filter"`, `total: N`, and the list's current criteria (`filter`, the saved view's fixed filters with their tokens resolved, p2/28) become the selection's source. |
| R4 | A `filter` selection above `bulk.max-rows` is refused in the bar before any request: "N matching rows is more than the limit of M; narrow the filter." The count shown is the live `meta.totalCount`; it is read again when the action runs and the run uses that read (R9). |
| R5 | Rows the caller opens, edits or deletes elsewhere (realtime change events, p2/02) update the list as today. A selected id whose row disappears from the list stays in the selection's count until the action runs, then fails that row `NOT_FOUND` (R12); it is not silently dropped. |
| R6 | The selection column is a WAI-ARIA multi-select grid pattern: the table is `role="grid"` with `aria-multiselectable="true"`, rows carry `aria-selected`, the checkbox column is the first cell with the accessible name "Select row" plus the row's title. Space toggles the focused row, Shift+Space or Shift+arrow extends the range, Ctrl/Cmd+A selects the page, Escape clears. The bar is a labelled `region` that announces "N selected" in a polite live region. A plain table without `selectable` is unchanged. |
| R7 | The render model of `kn.record-list` carries `selection: {mode, count, total?, allOnPage}` and per row `selected`; the events are `select {key}`, `selectRange {from, to}`, `selectPage`, `selectAllMatching`, `clearSelection`. The core owns them, so web and Apple draw one model and no renderer has selection code beyond drawing and key mapping (spec ops/ui-portability). |

### B. The bulk bar

| # | Rule |
|---|---|
| R8 | `ui-record-actions` (p8/23 R11) gains `scope`: `record` (default, today's) or `selection`. A `selection` action's `kind` is `update` or `flow` only (other kinds are `400` at `/data/attributes/kind`, `recordActionScopeKind`). Its `visibleWhen` is not allowed (it is per record and the selection has none; `400 recordActionScopeWhen`); eligibility is per row at run time (R12). `placement` is ignored: the bar is its one place. |
| R9 | A selection action shows when p8/23 R15's gates hold (`active`, collection, `profile`, the kind's gate) **and** the caller holds `BULK_RECORD_JOBS` (the job's permission, p6/09 C4). The bar lists them by `sortOrder`, then `name`, first three as buttons, the rest in a menu. A confirmation is always shown, once: `confirm.title/message` or the default "Apply {label} to N records?", with the count, the first three record titles and "and N−3 more". |
| R10 | Running a selection action sends **one** `POST /{slug}/api/bulk-jobs` (C1): `operation` `update` with the action's `set`, or `flow` with the action's `flow`. `source` is `{ids: [...]}` or `{filter: <criteria>}` from the selection. The request answers `201`; the bar then shows the job live (R11). The action's `{"$record": …}` tokens (p8/23 R13) are refused for a selection action at save (`recordActionScopeBinding`): a value that differs per row is a flow's job. |
| R11 | **Result list.** The bar becomes a progress panel fed by the job's realtime event (one per batch, p6/09 C9, C17): "120 of 300 · 118 done · 2 failed", a bar, **Cancel** (p6/09 C14's `PATCH status`) and, when final, the failures as a list of row title, the code's message and the field, with **Download results (CSV)** (p6/09 C12's route). The list pages `GET /api/bulk-jobs/{id}/results?filter[outcome]=failed`. Partial failure is normal: the job ends `COMPLETED` with counts; successful rows stay written. On completion the list and any open related lists are read again (p8/23 R18) and the selection clears except the failed ids, which stay selected so the user can fix and retry (**Retry failed**). |
| R12 | Each row is checked as the owner, per row, by the record entry (p6/09 C3), nothing weaker: object grants and Cedar record authorization (p2/14) and owner scope, field security, validation rules (p2/26), seal rules, the approval lock (`RECORD_LOCKED`, p3/12 C3) and a stale record (`ETag`, below). A refused row is a result with the single write's own code (`FORBIDDEN`, `NOT_FOUND`, `RECORD_LOCKED`, `VALIDATION_FAILED`, …) and pointer. A locked row never fails the job. |

### C. Mass edit

| # | Rule |
|---|---|
| R13 | `bulk-jobs.create` accepts `source` **instead of** `file` (exactly one; both or neither is `400 bulkSourceOrFile` at `/data/attributes`). `source` is input-only and one of `{ids: [<id>, …]}` (1–`bulk.max-rows` unique ids of the job's collection) or `{filter: {…}, sort?}` (the list grammar's `filter` object, p1/08, the same criteria grammar the list sent). Allowed operations: `update`, `delete`, and the new `flow` (R19). `insert` and `upsert` with `source` are `400 bulkSourceOperation`. |
| R14 | `update` with `source` takes `set`: an object of field name to a JSON value (null clears), 1–50 members, input-only, stored on the job. Every field must be one the caller may see and write, as C8's columns are (`bulkColumnUnknown`, `bulkColumnNotWritable`, `bulkColumnProtected`; an `immutable` field is refused). `matchField` is not given; rows are found by id. `set` values are coerced by the pipeline as a `PATCH` is, per row. |
| R15 | **The rows are frozen at create.** In the create's last `TenantTx` (p6/09 C6 step order unchanged: checks first, then the write) the engine resolves the source to ids as the caller with read scope applied, reading the list in keyset pages of `query.page-size.max-internal` until done or `bulk.max-rows` is passed (then `422 BULK_TOO_MANY_ROWS`, `meta.limit`, `meta.count`, nothing written), and stores them as `bulk_job_row` rows with `cells {id}` (p6/09 C9). Ids the caller cannot read are not in the job and are not counted: the count in the confirmation (R9) and the job's `rowsTotal` can differ from a stale `total`; the job's is authoritative and the bar says so ("300 → 297 records you can edit"). A `filter` source whose result is empty is `400 bulkFileEmpty`-class `bulkSourceEmpty`. |
| R16 | **One write path, per row, with `If-Match`.** Each row runs the record entry as for a file row (`Origin::Bulk`). For a selection job the entry also sends the row's `ETag` read at create (stored in `cells.etag`); a row changed since then fails with the single write's stale-version refusal instead of being overwritten (§5 Q4; the code is the record API's, see Unverified). The bar reports stale rows and **Retry failed** re-reads them. |
| R17 | Everything else of p6/09 applies unchanged to a selection job: the permission check, active-job limits (`bulk.max-active-jobs` default 2 per tenant and per user), pacing (`bulk.rows-per-second`, default 100, so 10 000 rows take about 100 s), batch timeout and retry, cancel, credential check, results and CSV, audit events `bulk-job.created/cancelled/finished` (with `details.source: "ids" \| "filter"`; never the ids or the values), retention, history `changeSource: BULK` and the `bulkJob` relationship (p6/09 C19), one record event per changed row (so triggers, search and realtime see each row), and per-reader results (C22). |
| R18 | `dryRun: true` (p6/09 C21) is offered by the bar's confirmation as **Check first** when the selection is more than 25 rows: the job runs every row's checks, rolls each back and reports the results; the user then runs it for real. |
| R19 | `operation: flow` with `source`: for each row the batch launches the named flow with `record` set to the row's id, as the owner, through the launch path of p8/19 (R7 launchability, R9 input check, `actorSource: CALLER`). `source.flow` and the flow's name are in the job (immutable `flow`). Launches by a bulk job do not count against `flows.launch.max-active-per-user` (p8/19 R12): the job's own limits (R17) bound them. A flow the owner may not launch fails the **create** (`403`), not each row. Each row's result is the run id or the launch refusal. |

### D. Export

| # | Rule |
|---|---|
| R20 | `GET /{slug}/api/{collection}/_export` (a static segment beside `_aggregate`, p2/03; route-table snapshot changes, rule 7) takes the list grammar's `filter`, `sort`, plus `columns` (the shown field names in order, at most `bulk.max-columns`, each readable by the caller; unknown or hidden is `400 INVALID_QUERY` at `source.parameter` `columns`), `format` (`csv` or `json`, default `csv`) and `labels` (`true` default: header = field display names; `false` = API names). With an `Accept` that names `text/csv` or `application/json` (not the JSON:API type) it answers the file; any other `Accept` is `406`. It is a file representation like p6/09 C12, not a JSON:API document (rule 2). `Content-Disposition: attachment; filename="<collection>-<date>.csv"` (RFC 6266 encoded), `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`. |
| R21 | **Who may export.** The caller must be allowed to read the collection (the list's own gate) and hold the permission `EXPORT_RECORDS` (new: "Download the records of a list as a file", category `Data & Reporting`, `setupGrade: false`, `delegationGrantable: false` (no delegated caller exports), granted to System Administrator only by default, an admin grants it to other profiles, §5 Q2). The agent tag is `{expose: none}` (a delegated request never exports). Every row and field is as the caller reads it: owner scope, tree scope, Cedar, field security; a field hidden from the caller is not a valid column and is never an empty column. |
| R22 | **Columns as shown, values as formatted.** The request names the list's visible columns in order; each cell is the field's **export value**, not the display string: numbers and decimals as plain numerals with `.` and no grouping, booleans `true`/`false`, dates and date-times ISO 8601 / RFC 3339 (UTC), picklists the **label** for CSV with `labels` true (the stored value when false), multi-picklists `;`-joined, references the target's display value (its title field) with the id in the extra column `<field>.id` only when `ids: true`, currency as the amount and its `<field>_currency_code` column (p2/05), rich text as plain text, `encrypted` and `secret` fields refused as columns (`bulkColumnProtected`'s rule), files and signatures as their file name. These rules are one table in kn-protocol (`ui/export-values.v1.json`) read by core; the UI does not format. CSV is RFC 4180 UTF-8 with a leading BOM only when `bom=true`; every cell starting with `=`, `+`, `-`, `@`, tab or carriage return is prefixed with `'` (p6/09 C12's rule). |
| R23 | **Streamed up to a cap.** The route reads the list in keyset pages (`query.page-size.max-internal`) and streams each page as read; memory is one page. Up to `export.max-rows` (setting, platform/tier/tenant, `at-most-inherited`, 1–1 000 000, default 50 000) rows and `export.deadline-seconds` (default 60) it answers `200` inline. Past the row count at the first read (`meta.totalCount`) it is `422 EXPORT_TOO_LARGE_FOR_REQUEST` with `meta.count` and `meta.limit` and a `links.job` hint: use the job (R24). A later page that fails cuts the stream off (an error on the body), never a clean short file (p6/09 §10). |
| R24 | **A job above the cap.** `POST /{slug}/api/bulk-jobs` with `operation: export` and `source: {filter, sort}`, `columns`, `format`: a bulk job whose batches read keyset pages as the owner (the same read as R23) and append them to one object; at the end the file is stored and the job `COMPLETED` with `result: {fileName, bytes, rows}`. At most `export.max-job-rows` (default 1 000 000) rows and `export.max-file-bytes` (default 104 857 600; at most `files.max-upload-bytes-ceiling`, kn-files C4). The file is delivered through kn-files as an attachment of the job record, downloaded by a short-lived link (kn-files R9, C4: `files.download-url-ttl-seconds`); the owner reads it as any caller who may read the job (readThrough, p6/09 C22) and holds `EXPORT_RECORDS`; the link request checks both. The file is deleted with the job by retention (p6/09 C15), and `export.file-retention-days` (default 7, 1–90) sooner. `export` does not count against `bulk.max-rows`; it counts against the active-job limits. | **kn-files dependency:** a job of `operation: export` needs the module `kn-files` installed and `KN_FILES__USE`; otherwise the create is refused `424 EXPORT_FILES_UNAVAILABLE` and the inline route (R23) still works. Core never links kn-files; it calls its module route as the attachments view does.
| R25 | An export is audited: `data-export.created` and `data-export.downloaded` (collection, format, row count, `columns` field names, whether `filter` was set; never a value or a filter value) in kn-protocol's event catalog, through the outbox, for the inline route and the job alike. An inline answer's count is the rows streamed. |
| R26 | The list gains an **Export** button (menu item in the list's toolbar) when the caller holds `EXPORT_RECORDS`, whether or not the list is `selectable`: choices "Current view" (the filter and columns shown) and, with a selection, "Selected rows" (`filter[id][in]`, at most `bulk.max-rows` ids; more is refused in the bar), format CSV or JSON. The core builds the request from the list's own query (p2/28 `query.ts`: the same criteria the table read) so the file equals what the user sees. A response with `422 EXPORT_TOO_LARGE_FOR_REQUEST` offers "Export in the background" and creates R24's job; the bar then shows the job and, when done, **Download**. The download goes through the `files.save` effect (kn-sdk-web CLAUDE.md `DataTable`'s `moduleRoute` `save: true`): the host saves, no file byte enters the core. |

### E. Cross-cutting

| # | Rule |
|---|---|
| R27 | **Tenant isolation.** A job's rows, results and files are tenant rows (RLS, `bulk_job_row` forced); a selection of another tenant's ids resolves to nothing (R15: not readable, not counted). An export is one `TenantTx` per page under the caller's scope; the file's object key holds ids only (kn-files C5). |
| R28 | **Limits are settings.** `bulk.*` as p6/09 C13; new `export.max-rows`, `export.deadline-seconds`, `export.max-job-rows`, `export.max-file-bytes`, `export.file-retention-days`, `list.selection.max` (UI cap of ids in a selection, default = `bulk.max-rows`, at most it; the bar uses the effective value from the settings binding of p2/29). All read live, per request or per batch (rule 3). |
| R29 | **Parity.** The selection, the bar, the confirmation and the result list are the core's models, drawn alike on web and Apple (iPad and Mac with a pointer: a checkbox column; iPhone at compact: an **Edit** button on the toolbar enters a selection mode with leading circles and a bottom bar, the same events). The watch has no selection. Fixtures under `kn-protocol/ui/conformance/render/` cover the model. |
| R30 | **Read-only sessions.** In the MCP view app's read-only session (p8/10 R14) `selectable` draws no column, the bar and Export draw inert, and `source` jobs are never sent (the collection's agent write is `never`, p6/09 C4; `EXPORT_RECORDS` is `{expose: none}`). |
| R31 | **Errors name rows and codes, never values.** A result carries row number, record id, outcome, codes and pointers (p6/09 C8, §4): no cell, no `set` value, no match text. The export's refusals quote no filter value. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | A bulk job's rows can come from a list's selection or filter, with one `set` of values. This is the seam p6/09 §4 named. The file path is unchanged. | yes | One engine for many-row writes: permissions, pacing, cancel, results, audit and history are built and tested once. |
| C2 | Mass edit is **partial-failure** per row, not all-or-nothing. | yes | The user's job: apply to everything that can take it, report the rest. `POST /api/operations` stays the tool for "these rows commit together" (p10/02 R28). |
| C3 | The selection's actions are data (`ui-record-actions`, `scope: selection`), not a built-in "mass update" dialog. | yes | CLAUDE.md rule 1: two tenants want different bulk buttons. Today's `later` mass-edit asked the user to pick any field and value; here an admin defines the verbs ("Publish", "Mark paid") and a free-form field editor is not offered (§5 Q5). |
| C4 | A selection `flow` action launches the flow once per row and is exempt from the per-user launch cap (R19). | yes | A cap of 10 active runs makes "run on 40 rows" impossible; the job's rate and active-job limits bound it. |
| C5 | `dataops.data-export` is rewritten: an inline streamed file for ordinary lists, a job for large ones, `EXPORT_RECORDS` as its permission, no `/api/data-exports` collection and no `kelta.data.export.completed` event. | yes | Today's inventory had five routes for a feature with 0 exports. The inline route is one route; the job reuses bulk jobs. |
| C6 | Export is an opt-in permission, not part of read. | yes | Reading a screen of rows is different from taking 50 000 away. Granted, like `BULK_RECORD_JOBS`, by an admin to the profiles that need it. |
| C7 | `dataops.csv-import` stays merged into bulk jobs (p6/09 C5–C8): the CSV file path of `bulk-jobs` is the import. This slice adds no import UI. | no | §4. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A free-form "pick any field and value" mass-edit dialog | An admin defines the verbs (C3, Q5). | design |
| Selection in kanban, calendar and gallery modes | Their cards are dragged and moved (p8/23 §9 G); selection is a table idea. A later `selectable` per mode is additive. | design |
| Cross-collection selection | One list is one collection. | design |
| `/api/data-exports` (list, get, download, cancel) and `kelta.data.export.completed` | Replaced by R20 and R24; the job is a `bulk-jobs` row. | inventory `dataops.data-export`: 0 requests, 0 exports, no in-repo subscriber |
| An in-list CSV **import** button | **Recommendation: stays later as a UI.** The engine is built (an `insert` or `upsert` job from a CSV or `.xlsx`, p6/09, page `core.bulk-jobs.new`, C17); a user with `BULK_RECORD_JOBS` reaches it from the menu. A list-level "Import" button is one `ui-record-actions`-like entry away and waits for a usage signal. | p6/09 C17; inventory `dataops.csv-import` |
| Atomic mass edit | Q1. | p10/02 R12 |
| Saving a selection | A selection is a moment, not a saved list; a saved view saves the filter. | design |

## 5. Decisions needed

For Craig, with the extractor's recommendation. The rules above follow the recommendations.

- **Q1. Engine for mass edit: bulk job vs atomic operations.** Atomic (`POST /api/operations`, p10/02) is JSON:API 1.1 exact, runs in one transaction, caps at `atomic.max-operations` (100) and rejects the whole request if one row fails. A bulk job is per-row, paced, cancellable, up to 10 000 rows, with a result list. *Recommendation:* bulk job for everything (R10, R13), one code path. Use atomic only where a user needs "all or none" (a flow's `record.transaction`). Cost accepted: a 5-row edit goes through a queue (seconds). If that proves slow, a later `sync: true` for at most 100 rows can run one batch inside the request; not in this slice.
- **Q2. Who may export.** New permission `EXPORT_RECORDS`, System Administrator only by default (R21, C6). *Alternative:* tie it to read. *Recommendation:* the new permission; a staffing office's coordinators get it by an admin granting their profile, and one list of who can take data away exists.
- **Q3. Who may mass-edit.** `BULK_RECORD_JOBS` (p6/09 C4), not a new permission, so one switch bounds "many records at once" and every row is checked anyway. An admin must grant it to a coordinator profile for the bar to show. *Alternative:* a per-collection opt-in. *Recommendation:* keep the one permission; revisit if a tenant wants it per collection (the action's `profile` already narrows who sees a verb).
- **Q4. Stale rows.** R16 makes a selection job fail a row that changed after the selection was made (`If-Match`). *Alternative:* last write wins. *Recommendation:* fail by default (lost updates are the usual mass-edit incident); no `overwrite` switch in this slice. Today's file jobs carry no `If-Match`; this is stricter.
- **Q5. Free-form mass edit.** Offer an admin-only "Edit field…" bar item that lets the user choose one field and a value (a `prompt` member of `update`, deferred in p8/23 Q5)? *Recommendation:* not now; ship defined verbs, add the prompt with p8/23's later `prompt` member so one grammar serves both.
- **Q6. Export file store for the job.** R24 needs core (not a module) to put bytes into kn-files and attach them to a `bulk-jobs` record. kn-files' routes check the parent through core's record-access (p6/04 C6), and its callers today are users and modules. *Recommendation:* the job stores the file through the same presigned upload any caller uses, with the job's owner as the principal. **Unverified**: whether kn-files admits a system collection as the parent and a core-originated create (§Unverified). If not, fall back to storing the finished file in a table of the job with `export.max-file-bytes` ≤ 10 MiB and say so, rather than widening kn-files.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R6 | `kn-sdk-web RecordTable.test.tsx › selectable draws a grid with aria-multiselectable, row checkboxes and keys` | unit |
| R2, R3, R4, R5, R7 | `kn-ui-core models::record_list::tests::{page_select_survives_paging, filter_selection_uses_total, over_cap_is_refused, cleared_by_filter_change}`; fixture `render/models/kn.record-list.selection.json` | unit, conformance |
| R1, R6, R7 | `acceptance/ui-runtime/tests/list-selection.spec.ts › select page, select all matching, keyboard range, announce` | Kelta Next suite |
| R8, R10 | `acceptance/api/tests/config/ui-record-actions.spec.ts › scope selection admits update and flow only; no visibleWhen; no $record` | Kelta Next suite |
| R9 | `acceptance/ui-runtime/tests/list-selection.spec.ts › the bar shows only to BULK_RECORD_JOBS holders; one confirmation with the count` | Kelta Next suite |
| R11 | `list-selection.spec.ts › progress follows the job's events; partial failure lists rows; retry failed` | Kelta Next suite |
| R12 | `acceptance/automation/tests/bulk-jobs.spec.ts › a selection update checks every row as the owner: forbidden, locked, validation, stale` | Kelta Next suite |
| R13, R14 | `bulk-jobs.spec.ts › source or file, not both; set fields checked like columns` | Kelta Next suite |
| R15 | `bulk-jobs.spec.ts › a filter source freezes ids at create, skips unreadable rows, over the limit is 422`; `core::bulk_jobs::source::tests::keyset_resolution_is_stable_while_rows_change` | suite; unit |
| R16 | `bulk-jobs.spec.ts › a row changed after selection fails as a stale write` | Kelta Next suite |
| R17 | `bulk-jobs.spec.ts › selection jobs pace, cancel, audit and write history BULK as file jobs do` | Kelta Next suite |
| R18 | `bulk-jobs.spec.ts › dry run of a selection writes nothing` | Kelta Next suite |
| R19 | `authz_it::bulk_jobs::selection_flow_launches_each_row_as_owner_and_ignores_the_member_cap` | kn-core integration |
| R20, R21 | `acceptance/api/tests/export.spec.ts › csv and json, Accept, 406, columns validated, EXPORT_RECORDS required, hidden field is not a column` | Kelta Next suite |
| R22 | `core_api::export::tests::export_values_table` (shared vectors `ui/export-values.v1.json`); `export.spec.ts › formula cells are neutralized` | unit; suite |
| R23 | `export.spec.ts › streams pages with no Content-Length; over the cap is 422 with a job link`; `core_api::export::tests::a_failed_page_cuts_the_stream` | suite; unit |
| R24 | `export.spec.ts › a large export job completes and the owner downloads it through a link; another user cannot` | Kelta Next suite |
| R25 | `export.spec.ts › audit events carry no value`; `event-types` catalog check | suite; protocol |
| R26 | `list-selection.spec.ts › Export builds the list's own query; 422 offers the background job` | Kelta Next suite |
| R27 | `export.spec.ts › another tenant's ids and files resolve to nothing` | Kelta Next suite |
| R28 | `kn-core core_settings::seed::tests::export_and_list_settings` | unit |
| R29 | `kn-apple` selection model snapshot over the same fixture; `RecordList.node.test.tsx` | unit |
| R30 | `kn-ui-core read_only::tests::selection_and_export_are_inert` | unit |
| R31 | `bulk-jobs.spec.ts › results hold codes, never set values` | Kelta Next suite |
| C1–C7 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: `openapi/core/bulk-jobs.yaml` (`source`, `set`, `flow`, `operation` enum gains `flow` and `export`, `columns`, `format`, `result`), a new path in `openapi/core/records.yaml` for `GET /{collection}/_export` with `x-kn-file-representations`, `ui-record-action.v1` (p8/23: `scope`), `ui/render-models/kn.record-list.v1` (`selection`, row `selected`, events), `kn.record-list` descriptor (next minor: `selectable`), `ui/export-values.v1.json`, `schemas/events/event-types.v1.yaml` (`data-export.created`, `data-export.downloaded`), permission `EXPORT_RECORDS` and the `export.*`, `list.selection.max` settings in kn-core's system metadata, conformance fixtures. kn-core: `metadata/system/collections/bulk-jobs.json` (`source`, `set`, `flow`, `columns`, `format`, `result`; `operation` enum), migration for `bulk_job` columns, `routes.json` entry (route-table snapshot, rule 7).

## 8. Docs to update

`kn-core/CLAUDE.md` (bulk jobs: sources; export), `kn-ui-core/CLAUDE.md` (list selection and the bar), `kn-sdk-web/CLAUDE.md` (`RecordList` selection, `RecordTable` grid), `specs/p6/09` (§4 rows for mass edit and export now point here), `specs/p8/23` (§9 row F, `scope`), `specs/p8/README.md` (row 26), `.github/security-paths.yaml` only if a new file is created outside p6/09's listed paths, `inventory/features.yaml` (`dataops.mass-edit`, `dataops.data-export` decision, notes, tests), this status line.

## Unverified

- Whether kn-files admits `bulk-jobs` (a system collection) as an attachment parent and a create originated by a core job (Q6). I read kn-files' routes and port (p6/04 C2, C6, C9), not its code.
- That `POST /api/bulk-jobs`' create path can take a body with no `file` without the `RouteBodyCap` derivation (p6/09 C5) misreading a small body: the route and cap are in `create.rs` and `routes.json`, which I read only in part.
- The exact error code name for a stale row in the record entry (p8/23 R18 says `409 STALE_WRITE`; p10/02 R7 says `412` for a stale `If-Match`; the test names in §6 use neither): the implementer confirms the code from the record API.
- Staging behavior beyond p8/23 §0's observations (no list selection column on staging) was not re-walked; F1 rests on the code.
- The 25-row threshold of R18 and the defaults of the `export.*` settings are proposals, not read from any existing setting.
