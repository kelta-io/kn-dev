# ops — Database query load on staging

> **Status:** ✅ Built (implementer, 2026-12-10): Parts A, B and C in one PR. §5 Q1 answered: Part C is in.
> **Repos:** kn-dev (`kn-core/`, `kn-sdk-rust/crates/kn-db`, `acceptance/`) · **Extractor
> session:** none (a measurement, not a port) · **Implementer session:** a later session, after
> review.
> **Reference:** none. Parts A and B change no response. Part C adds an opt-in cursor page to
> record lists (§5 Q1, answered: yes).

## 1. Scope

Inventory rows: none. This is the performance of existing rows: search coverage (spec p2/32
§9.8) and record lists (spec p1/08 R11, C9; spec p2/03).

The measurements come from `pg_stat_statements` on the staging cluster's primary (`postgres-1`,
database `kelta_next`), collected from 2026-10-07 to 2026-12-10, with plans from
`EXPLAIN (GENERIC_PLAN)`. kn-core's three most expensive statements by total time:

| Statement | Calls | Mean | Max | Total | Cause |
|---|---|---|---|---|---|
| Coverage's `OTHER_CONFIG` (`core-search/src/jobs.rs`) | 197 654 | 236 ms | — | 46 703 s | ~447 000 shared blocks (3.4 GiB of buffer reads) per call. The highest buffer use in the database. |
| A list of `invoice_lines`, default order, `page[size]=200` | 6 029 | 8.5 s | 26.8 s | 51 468 s | `OFFSET` deep into 630 000 rows. |
| A list of `invoices` / `agreements`, default order | 2 634 / 1 619 | 919 / 535 ms | 6.6 / 2.5 s | 3 286 s | A full scan and sort of the table for every page. |

**`OTHER_CONFIG`.**

- The statement is
  `EXISTS (… WHERE tenant_id = $1 AND collection_id = $2 AND field_id = ANY($3) AND config <> $4)`.
  The only index it can use is the unique key `(tenant_id, collection_id, record_id, field_id)`.
  `field_id` comes after `record_id` there, so the scan walks every row of the collection and
  filters on `config`, which has 2 distinct values.
- When nothing differs (the normal case), `EXISTS` is false only after it has read every row.
- The walk runs it once per batch, in `check`, so one coverage pass reads the whole collection
  once for every batch of it. The cost grows with the square of the collection's size.

**Default-order lists.** A user table has no index that holds `created_at` (spec p1/07 Storage
contract item 8: "No other index"). So spec p1/08 R11's default order (`createdAt`, then `id`)
scans and sorts the whole table for every page, whatever `page[size]` is. None of the 28 tables
in the largest staging tenant has one.

**Deep pages.** The `invoice_lines` list sorts by `id` (an explicit `sort=id`), which
`(tenant_id, id)` serves. The plan is the right one, but `OFFSET n` still reads and drops `n`
rows, so a client that pages through every row reads n²/2 rows. This is a client reading a whole
collection, which offset paging cannot do cheaply with any index.

**Out of scope** (found in the same review, owned elsewhere):

- Indexes in other applications' databases on the same cluster.
- The Postgres exporter's scrape cost (`pg_database_size` every scrape across 37 databases).
- An 87 ms `COUNT(*)` on the 57-row `field_type` table. Not an index problem; the cause is
  unconfirmed (row-level security likely).

## 2. Behavior to keep

| # | Behavior | Source |
|---|---|---|
| K1 | A coverage pass that finds a `fulltext` row of another configuration enqueues one reindex of the collection. | spec p2/32 §9.5, §9.8 |
| K2 | Without `sort`, records come in `createdAt` order, then `id`. | spec p1/08 R11 |
| K3 | An explicit `sort` gets a final `id` key, so ties keep a stable order across pages. | spec p1/08 C9 |
| K4 | `page[number]` / `page[size]` offset pages, `links`, `meta.total` as today. | spec p1/08, p2/03 |
| K5 | A user table's objects have deterministic names that reconcile finds by name. | spec p1/07 Storage contract item 9 |

## 3. Deliberate changes

### Part A — the coverage check reads an index, once per pass

| # | Change | Visible? | Why |
|---|---|---|---|
| A1 | **Index.** Migration `0127_search_config_index.sql` adds `ix_search_document_config ON kn_data.search_document (tenant_id, collection_id, field_id, config)`. `ix_search_document_field (tenant_id, field_id)` stays: the search query walks it across collections (spec p2/32 §9.6). | no | Lets the check seek to the field's rows. |
| A2 | **Seekable predicate.** `OTHER_CONFIG` becomes `… AND field_id = ANY($3) AND (config < $4 OR config > $4)`. With A1 the plan is two index range scans per field; when nothing differs, each is empty after one descent. | no | `<>` is not an index condition. The two ranges are. |
| A3 | **Once per pass.** The walk runs `OTHER_CONFIG` once, in the transaction that publishes the pass (`PUBLISH_WALK`), not once per batch. A reindex job's own pass (`PASS_COVERAGE`) does not run it: the pass rewrote every row in the current `config`, and a check there could enqueue the job again for a record that failed alone. | no: a pass enqueues the reindex at its end instead of its first batch. The reindex is still within one interval (§9.5). | One check per pass is all K1 needs; the per-batch call multiplies the cost by the number of batches. |

### Part B — default order reads an index

| # | Change | Visible? | Why |
|---|---|---|---|
| B1 | **A creation-order index on every user table**: `CREATE INDEX co_<t> ON <table> (tenant_id, created_at, id)`. It amends spec p1/07 Storage contract item 8 (one more system index) and item 9 (the name `co_<t>`, bounded like the others). kn-db's `names` gains `creation_order(table)`. | no | K2 is the order of every list without `sort`, so every table needs it. `tenant_id` first matches `tk_<t>` and the list's predicate. |
| B2 | **Create and reconcile.** The DDL engine creates `co_<t>` with the table, in the same `CreateTable` operation. Reconcile (spec p2/12) adds it to a table that lacks it: a new `DdlOp::CreateCreationOrderIndex`, in the tenant's DDL session, like a missing `ix_<t>_<c>`. | no | Existing tables get it on the first reconcile after the deploy, one `TenantTx` each (rule 4). |
| B3 | **Tie direction follows the last key.** C9's added `id` takes the direction of the last explicit sort key, not always ascending. So `sort=-createdAt` is `created_at DESC, id DESC` and reads `co_<t>` backwards. Without `sort`, R11 is unchanged (`created_at ASC, id ASC`). | yes: the order of rows with equal `-createdAt` (or any descending last key) reverses. | A mixed-direction order cannot use the index. The order of ties is not a contract beyond "stable" (spec p1/08 C9's own note). |
| B4 | No other sort gets an index here. A sort by a field uses that field's index when it has one (references and unique fields, item 8); any other sort scans, as today. | no | Rule 1: which fields a tenant sorts by is the tenant's data. An index per sortable field is a separate, metadata-driven feature (§5 Q2). |

`CREATE INDEX` inside the DDL session takes a `SHARE` lock: writes to that table wait while it
builds. On staging the largest table (630 000 rows) builds in seconds. No production tenant exists
yet, so B2 needs no `CONCURRENTLY` path: nothing runs in production yet. Once something does,
the reconcile step must build concurrently outside the session; that is a Phase 7 question, not
this slice's.

### Part C — cursor pages for reading a whole collection

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | **`page[after]`** on `GET /{slug}/api/{collection}`: an opaque cursor from the previous page's `links.next`. It is accepted with no `sort`, or with a `sort` whose keys are `createdAt` and/or `id` (each `±`). Any other `sort` with `page[after]` is `400 INVALID_QUERY` at `page[after]`. `page[after]` with `page[number]` is `400` at `page[after]`. | yes (additive) | The shape kn-dev already uses for keyset lists (spec p5/08 C4 and C20, spec p5/09 C11). |
| C2 | The cursor encodes the last row's sort values and the definition version; the next page is `WHERE (created_at, id) > ($a, $b)` (or `<` for a descending order) with `LIMIT page[size]`. Every page costs one index descent plus `page[size]` rows, from B1's index or `tk_<t>`. | — | O(page) per page, so a whole-collection read is O(n). |
| C3 | A cursor page answers `links.next` while a next row may exist, and no `links.last`, `links.prev` or `meta.total`. A cursor from another collection, another sort or an older definition version is `400 INVALID_QUERY` at `page[after]`. | yes (additive) | Counting the collection is the cost C exists to avoid. |
| C4 | The first cursor page is `page[after]=` (empty). Offset pages and their `links` are unchanged (K4). | — | Offset pages stay the default; a client opts in. |

## 4. Not ported

Nothing. No behavior of today's Kelta is dropped.

## 5. Open questions

- **Q1 (product, Craig) — answered 2026-12-10: add Part C.** Record lists get the opt-in
  `page[after]` cursor page; whole-collection readers use it instead of deep offsets.
- **Q2 (design, recorded).** An index on a field a tenant sorts by often (a field attribute,
  `sortIndexed`, through the DDL engine) is a separate slice. This one adds only the index every
  table needs.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| A1, A2 | `kn_core::records_it::search::other_config_uses_the_config_index`: on a 20 000-document collection, `EXPLAIN (FORMAT JSON)` of `OTHER_CONFIG` names `ix_search_document_config` with an index condition on `config`, and no `Filter` on `config` | kn-core integration |
| A3 | `kn_core::records_it::search::other_config_runs_once_per_pass`: a pass over 3 batches with one row of another configuration enqueues exactly one reindex, from the publishing transaction; with none, none | kn-core integration |
| K1 | the existing `::exact_rows_are_not_stale_against_the_text_config` and §9.5's `every_definition_change_keeps_or_purges` still pass | kn-core integration |
| B1, B2 | `kn_core::collections::it::a_new_table_has_a_creation_order_index`; `::reconcile_adds_a_missing_creation_order_index` (drop `co_<t>`, reconcile, it is back with the same name) | kn-core integration |
| B1 | `kn_db::tests::creation_order_name_is_bounded` (a 63-byte collection name) | kn-db unit |
| B1, K2 | `kn_core::records_it::list::default_order_reads_the_index`: `EXPLAIN` of a default-order page on 20 000 rows uses `co_<t>` and has no `Sort` node | kn-core integration |
| B3 | `core_query::sql::tests::tie_key_follows_the_last_direction`; `list-query.spec.ts › ties keep a stable order across pages` (existing, still green) and `› a descending sort breaks ties descending` (new) | core-query unit; `acceptance/api/` |
| C1–C4 | `list-query.spec.ts › cursor pages read every row once` (1 000 rows in 5 pages of 200, for no sort, `-createdAt` and `id`: no repeat, no gap, the offset list's order, `links.next` absent on the last; kn-core's `records_it::list::cursor_pages_read_every_row_once` too); `› a cursor with another sort is refused`; `› page[after] with page[number] is refused`; `› a cursor page has no total` | `acceptance/api/` |

## 7. Contracts touched

- `kn-protocol/openapi/` record list: the `page[after]` parameter and its error (Part C only).

## 8. Docs to update

- spec p1/07 Storage contract items 8 and 9 (B1); spec p1/08 C9 (B3) and its paging section (C);
  spec p2/32 §9.8 (A3), each with a line pointing here.
- `kn-core/CLAUDE.md` or its `.claude/docs/` page on the DDL engine: the new system index and
  reconcile op.
- `specs/README.md`: this spec's row and status.
