# P11.01 — The report engine: one definition, checked and run as the reader

> **Status:** 🟡 Approved by Craig for building, 2026-12-30. Built (§9 says what ran where) and merged. The reviewer bot has not read it. §5 Q1 is built as recommended, in one place (`Checker::undeclared_dimensions`), so it can become a refusal. Amended the same day, after the approval, to keep the MCP tools small (R46, R47, R47a).
> **Plan:** [`README.md`](README.md), slice R1. Its seven decisions were accepted by Craig on 2026-12-30. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** p1/08 (list grammar), p2/02 (read scope), p2/03 (`_aggregate`), p2/16 (formulas), p2/24 (field security), p2/43 (time buckets, date ranges), p8/09 (metrics), p8/40 (field paths), p9/03 and p9/05 (org tree), p10/03 (money), p10/11 (defined values). All built.
> **Security slice:** the engine joins records of related collections and counts them. The build touches listed paths (`core-query/src/{sql,grammar,scope,engine,aggregate}.rs`, `core-authz/`) and adds new ones (§3 R46). Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/` (new crate `core-reporting`; `core-query`, `core-authz`, `core-settings`, `kn-core`), `kn-mcp/` (one toolset, one agent doc), `kn-ui-core/` and `kn-sdk-web/` (two date presets only), `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta`'s reports, for the job only. They had 0 requests in 30 days (p8/09 §4), and their sharing was never enforced (`inventory/features.yaml` `analytics.reports`).
> **Source checked:** kn-dev `main` at `e49a5b55f`, by reading. Nothing was run.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there.

## 0. Why

`_aggregate` answers one question about one collection: count and measure its rows by up to three of its own fields. People ask
more than that. "Bookings by the account's region, month by month, beside last year, top ten, with each region's share" needs a
related field, a comparison, a limit, totals and a calculation. Today someone exports two lists and builds it in a spreadsheet.

This slice adds the engine behind reports. A caller sends a definition and gets typed tables back. There is no saved report, no
sharing and no screen yet; those are [`02-reports-and-sharing.md`](02-reports-and-sharing.md).

### What exists and is reused

| Need | Already there |
|---|---|
| The rows a caller may count | `ReadScope`, made only by core-authz (`core-query/src/scope.rs`, `core-authz/src/read_scope.rs`) |
| A related record read under its own scope, inside one statement | `related_sort` (`core-query/src/sql.rs`): the target is a subselect with its own conditions, joined on `id` |
| Which paths through references are legal | `core-metadata/src/related.rs` (`Paths`) |
| Groups, measures, currency rules, time buckets | `core-query/src/aggregate.rs`, `aggregate/buckets.rs` |
| Ranges, comparison and pairing of buckets | `core-query/src/metrics.rs`, `metrics/range.rs` |
| Governed measures | the `metrics` rows (p8/09) |
| Arithmetic | `core-formula`, pure, exact decimals |
| One snapshot, one decision per collection, a deadline | `kn-core/src/metric_definitions.rs` |

### Terms

- **Definition**: a `report.v1` document. **Dataset**: one table it asks for. **Root**: the dataset's collection.
- **Path**: `account.region`, a field reached through one or two to-one references. **Target**: a collection a path reads.
- **Key**: a row or column field of a dataset. **Group**: one combination of key values. **Value**: one number per group.
- **Caller**: the person the report runs as. This slice has no other kind.

## 1. Scope

Inventory rows: `analytics.reports` (decision changes from `drop` to `change`, target `kn-core`, phase 11; it stays open until
R2). A new row `core.query.reports` holds the engine.

This slice delivers the definition format, a checker, the query planner and SQL, the shaping and calculation stages, two routes
(check and preview), two MCP tools, a conformance set and a benchmark.

Black-box suites: `acceptance/api/tests/reports/engine.spec.ts` and `…/engine-access.spec.ts` (`forSlice('p11/01')`), new cases in
`acceptance/platform-modules/tests/mcp-operations.spec.ts`, and `acceptance/org-tree/tests/reports.spec.ts`: only that suite can
sign a person in at a node, or on a profile without the permission. No earlier suite moves. `acceptance/gate/` gains `p11.yaml`.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | `_aggregate` and the metric routes answer exactly as today, except for the defect R44 fixes. A field hidden from the caller stays a `403` there. | `core-query/src/aggregate.rs`; p2/03; p2/24 |
| K2 | A caller counts only rows they could list, in every collection the question touches. | `core-authz/src/read_scope.rs`; p2/03 |
| K3 | Amounts of different currencies are never added. A measure over a money field with no fixed currency needs a currency group or a currency filter, else `moneyCurrencyOpen`. | p10/03 R25, R28 |
| K4 | A time bucket is decided by the calendar in Rust, in a named time zone, with `calendar.week-start`; empty buckets inside the range are filled. | p2/43 R1–R8 |
| K5 | A comparison pairs the i-th bucket of one range with the i-th of the other. | p8/09 R11 |
| K6 | Decimals travel as text and money as `{amount, currency}`. Nothing passes through a binary float. | p2/05 D9; p10/03 |
| K7 | Below the org tree's root, a caller counts only rows in their binding's reach; a `root` collection is not readable there. | p9/03 R20; p9/05 R2 |

## 3. Deliberate changes

### A. The definition

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`report.v1`** (`kn-protocol/schemas/reporting/report.v1.schema.json`): `{schemaVersion: 1, parameters?, datasets}`. The schema is closed: an unknown member is a problem. `layout` arrives with R2, `summary` with R4 and `paper` with R5, each in the slice that reads it. | yes | A member nothing reads is a promise nobody keeps |
| R2 | **Datasets**: 1 to 8, each with a `key` (`^[a-z][A-Za-z0-9_]{0,39}$`, unique) and optional `title`. `kind` is `groups` (default), `records` (R14) or `blend` (R15). | yes | |
| R3 | **A `groups` dataset** has `collection`, `filter?`, `rows` (0–4 keys), `columns` (0–2 keys), `values` (1–20), `compare?`, `sort?`, `limit?` and `totals?`. Keys and values each have a `key`, unique in the dataset, and an optional `label` (text or `{"$message": key}`). With no rows and no columns it answers one total. | yes | |
| R4 | **Fields and paths.** Anywhere a field is named, a path through at most `reports.max-path-depth` to-one references may stand. Each step is a reference with one fixed target; the end is a stored field. `core_metadata::related::link`, the step of `Paths` (p8/40), decides what is legal, so a polymorphic reference is not. A path to a child collection is refused, with the hint to start from the child. | yes | Following only to-one references makes double counting impossible |
| R5 | **What may be a key**: what `_aggregate` admits in `groupBy`, on the root or at the end of a path. A date key may take `bucket`, one of p2/43's units or `auto`. A number key may take `bucket: {"edges": [0, 1000, 5000]}`, 1–50 rising numbers, which gives one group below the first edge (`{value: null, to}`), one between each pair and one from the last up. An empty number is the empty group, `{value: null}`. | yes | |
| R6 | **Values.** One of: `{fn, field?, filter?}`, `{metric}`, or `{calc}` (R12). `fn` is `count`, `countDistinct`, `sum`, `avg`, `min`, `max`, `median` or `percentile` (with `p`, 1–99). Types are as `_aggregate`'s; `median` and `percentile` take what `sum` takes; `min` and `max` of a text take it as `_aggregate` does; `countDistinct` takes what a key takes. `filter` narrows that value alone. `format` is p8/14's value format. | yes | "Won value beside all value" is one table, not two reports |
| R7 | **Median and percentile are exact.** The median is the middle value, or the mean of the two middle values (money rounds half to even at the currency's decimals). A percentile is the nearest-rank value, always one that occurs in the data. | yes | Postgres's interpolating function answers a binary float (K6) |
| R8 | **Metric values.** `{metric: name}` takes the metric's measure and filter. Its collection must be the dataset's root. It follows the dataset's keys and range. If the metric has a `timeField` and the dataset's range is on another field, the check gives the warning `METRIC_TIME_FIELD_DIFFERS`. A key that is not one of the metric's declared dimensions gives the notice `METRIC_DIMENSION_NOT_DECLARED` (§5 Q1). | yes | One meaning of "bookings" in every report |
| R9 | **Filters.** `{"all": […]}` or `{"any": […]}`, nested at most 3 deep, at most 50 conditions `{field, op, value}`. `op` is the list grammar's operator for the field's type, plus `within` (a date range). `value` is a literal, a `relative-value.v1` token (`{"$user": "id"}`, `{"$user": "orgNode"}`, `{"$today": …}`, `{"$now": …}`) or `{"param": key}`. `ancestorsOf` and `descendantOf` work on the root's own field only. | yes | The list grammar has no OR; people need one |
| R10 | **Parameters**: 0–20 `{key, type, label, required?, multiple?, default?}`. `type` is `dateRange`, `date`, `number`, `text`, `boolean`, `choice` (`options`, or `field` for a picklist's own options) or `reference` (`collection`). A date range is `{preset}`, a key of `date-range-presets.json`, or `{from, to}` with `to` exclusive. A condition whose parameter has no value is left out ("All"). A required parameter with no value and no default is `400 REPORT_PARAMETER_REQUIRED` at `/data/attributes/parameters/<key>`. | yes | A reader's choice never changes the definition |
| R11 | **Comparison.** `compare` is `previous` or `previous-year`. The dataset then needs exactly one `within` condition, at the top level of its `all`; that range moves. Every value gets a `previous`, left out where the earlier range has nothing (a count has 0); `change` and `changeRatio` have none. A group only the earlier range has is listed too. A blend's member may not use the bucket `auto`: its size would differ between members. | yes | With two ranges, "previous" has no single meaning |
| R12 | **Calculations.** `{"calc": {"expression": "won / decided"}}` is a core-formula expression whose only names are the keys of earlier values. `{"calc": {"fn", "value", …}}` is one of `shareOf` (`of`: `row`, `column` or `total`), `runningTotal`, `change`, `changeRatio` (both need `compare`), `rank` and `movingAverage` (`window`, 2–24). A calculation may use another; a cycle is a problem. | yes | Structured, so a checker can point at the member that is wrong and a model can write it |
| R13 | **Empty, not wrong.** A division by zero, a missing operand, or a calculation that mixes currencies gives an empty cell. A wrong name or type is a problem at check time; an error that depends on the values (a number out of range) gives an empty cell. A moving average starts with the buckets there are and an empty bucket counts for nothing; a running total passes over one; `rank` restarts in each outer group and ranks the rows shown. | yes | One quiet month must not break a report |
| R14 | **`records` datasets** list rows: `collection`, `filter?`, `fields` (1–30 fields or paths), `sort?` and `limit?`. Each row has its record's wire id. | yes | The detail behind the totals |
| R15 | **`blend` datasets** put 2–4 `groups` datasets side by side: `{of: [keys], on: [[a, b], …], values, join}`. Each must have rows and no columns, and the matched keys must have one type (a reference: one target). `join` is `all` (default) or `first`. Blending happens after each dataset is totalled. A `calc` over the blended values is allowed. | yes | Budget beside actuals, with no join between their records |
| R16 | **Sort and limit.** `sort` is a list of `{by: <row key or value>, dir}`. Default: a bucket by time, a picklist by option order, else the first value, largest first. `limit: {rows: 1–1000, other?}` keeps the first n groups **of the outermost row key**, chosen by the sort; `other: true` adds one row for the rest. "Other" is always last, and "No access" and empty come just before it. A reference key sorts by its id, so that the database can pick the first n; sort by a value for a useful order. A sort by a calculation that depends on the order (`runningTotal`, `movingAverage`, or one that reads them) is `REPORT_CALC_INVALID`; `rank` does not depend on it. A `records` dataset sorts by the keys of its `fields`. | yes | |
| R17 | **Totals.** `totals` holds any of `rows`, `columns` and `subtotals` (one per prefix of the row keys, the innermost left out). A total is computed from the records, never by adding displayed cells, so averages, medians and distinct counts are right. Under a `limit` without `other`, a total covers every group, and the result says so (`totalsCoverAll: true`). | yes | A sum of averages is the classic wrong report |
| R18 | **Two new presets.** `date-range-presets.json` gains `this-half` (to date) and `last-half`, with the calendar unit `half`. The three resolvers (`core-query` `metrics/range.rs`, `kn-ui-core` `daterange.rs`, `@kn/blocks` `date-range/model.ts`) and the vectors in `ui/conformance/date-range/` gain it. `half` is not a bucket unit. | yes | Half years are a normal reporting period |

### B. The checker

| # | Rule | Visible? | Why |
|---|---|---|---|
| R19 | **`POST /api/report-checks`** with `{definition}` stores nothing and answers `201` with `{valid, problems, datasets}`. A problem is `{pointer, code, severity, detail, hint?}`; `severity` is `error`, `warning` or `notice`; `valid` is false only for an error. The two `…_UNAVAILABLE` problems are warnings: the same definition is sound for a reader who may read the field, and for one who may not it runs with the field hidden (R30–R32). So a misspelt field leaves `valid: true` with a warning, and an unknown name cannot be told from a hidden one (R21). `datasets` lists each dataset's keys and values with their types and formats. A broken envelope is `400`. | yes | The builder, a model's repair loop, packages and the CLI use the same answer |
| R20 | **One checker.** `core_reporting::check` is the only code that decides whether a definition is sound. The preview, and every later slice, calls it. It is pure: it takes the metadata it needs as `Facts`. | no | Two checkers drift |
| R21 | **It checks as the caller.** A field hidden from the caller, a collection they may not read and a name that does not exist get the same code, `REPORT_FIELD_UNAVAILABLE` or `REPORT_COLLECTION_UNAVAILABLE`, and the same words. | yes | The checker must not become a way to learn hidden names |
| R22 | **It reads no records and estimates nothing.** No row count, plan cost or sample is in the answer. | yes | The database's estimate counts rows the caller may not see |
| R23 | Problem codes are a closed list in `kn-protocol/schemas/reporting/report-problems.json`, each with its English text and hint. Texts name labels, not SQL or type names. An encrypted or server-only field is `REPORT_FIELD_PROTECTED`, only for a caller who may see that it exists. | yes | The same words in every client |

### C. Running, and what a reader sees

| # | Rule | Visible? | Why |
|---|---|---|---|
| R24 | **`POST /api/report-previews`** with `{definition, parameters?, timeZone?, datasets?}` checks and runs, keeps nothing and answers `201` with a `report-result.v1` document, `Cache-Control: no-store`. A definition with an error is `422 REPORT_INVALID` with its problems. `timeZone` defaults to the caller's own, then `UTC`. `datasets` runs only those keys and what they blend. | yes | |
| R25 | **One snapshot.** The whole run is one `REPEATABLE READ READ ONLY` `TenantTx`, with one access decision per collection, as metrics do. Every dataset agrees with every other. | no | |
| R26 | **The scope is inside the statement.** The root's rows are a subselect with the root's `ReadScope`. Each target is its own subselect with that target's `ReadScope`, left-joined on `id`. Report filters are applied outside those subselects and can only narrow them. No statement is built for a collection without its scope: the builder takes `(Source, ReadScope)` pairs, and nothing else can be joined. | no | Shares the one tested scope path with lists (K2), and keeps the row predicates' alias as it is |
| R27 | **A record the caller cannot open** is left out, as in a list. | yes | K2 |
| R28 | **A related record the caller cannot open** leaves the root row in place, in one group "No access" (`{"state": "noAccess"}`), so totals still match the root's list. All of them share that one group, also when the key is the reference itself. A deleted target reads the same. A row with no reference at all is the empty group (`{"value": null}`). | yes | Separate groups under bare ids would show how records split between accounts the reader may not know |
| R29 | **A filter on a related field never matches a "No access" row**, whatever the operator, `neq` and `isnull` included. The dataset carries the note `RELATED_RECORDS_NOT_ALL_READABLE` whenever a filter's target limits the caller's rows. The note has no count. | yes | An unreadable value is unknown, not empty |
| R30 | **A field the caller cannot read, as a key or a value,** is removed, with every calculation that uses it. The dataset's `hidden` says how many: `{"rows": 0, "columns": 0, "values": 1}`. It never names them. | yes | Plan §5 |
| R31 | **A field the caller cannot read, in the dataset's filter, sort, limit or comparison,** stops the dataset: `status: "refused"`, reason `HIDDEN_FIELD_DECIDES`. In one value's own `filter`, it removes that value (R30). | yes | Dropping a filter silently changes every number; ordering by a hidden value reveals it |
| R32 | **A root the caller cannot read** gives `status: "noAccess"`. A target they cannot read at all makes its fields hidden fields (R30, R31). A metric they may not query (p8/09 R7) is a hidden value. | yes | |
| R33 | **A blend** drops a refused or closed member's values and counts them as hidden. If every member is gone it is `noAccess`. | yes | |
| R34 | **The result**: `ranAt`, `timeZone`, the parameter values used, and per dataset `key`, `status` (`ok`, `refused`, `noAccess`, `tooLarge`, `timedOut`), `reason?`, `rowKeys`, `columnKeys`, `values`, `rows`, `columns`, `cells`, `hidden`, `notes`, `totalsCoverAll?`. A row has `keys` (each `{value, label}` or `{state}`) and `kind` (`group`, `subtotal`, `other`, `total`). `cells[row][column][value]` is `{value, previous?}` or `null`. One refused dataset never fails the others. | yes | A screen, a phone, a spreadsheet and a model all read the same shape |
| R35 | **Labels** follow p8/09 R14: option labels, a reference's display value read under its own scope, `kn.value.*` for booleans, all in the caller's language. A date or a period (`bucket`) has no label, only its `value`: how it reads is for its reader's language and place (p11/02 R41), and a program reads the `value`. A number range has one. | yes | |

### D. Statements and limits

| # | Rule | Visible? | Why |
|---|---|---|---|
| R36 | **A bounded number of statements per dataset**, at most six, in this order: the smallest and largest value of a bucketed field with no range; the choice of the first n groups; the groups (`GROUPING SETS`, so totals and subtotals come with them); "Other"; and the last two again for the comparison range. Pivoting, pairing, blending and calculations happen in Rust on grouped rows. | no | Work per dataset has a ceiling that can be read off the definition |
| R37 | **Top n reaches the database.** With a `limit` sorted by a key or a plain value, the database picks the n keys, so "top 10 of 50,000 customers" works. Sorted by a calculation, every group has to be read first and R38 applies; the problem's hint says so. | yes | |
| R38 | **Too many groups is an answer, never a cut.** More than `reports.max-groups` row-by-column groups is `status: "tooLarge"` with `meta.limit` and the hint to narrow the range, use a larger bucket or add a limit. No partial table is served. | yes | A cut table looks complete |
| R39 | **`records` datasets** serve at most `reports.max-records` rows and say `more: true` when there are more. | yes | A list that says it is partial is honest; a total that is partial is not |
| R40 | **Time.** A run has `reports.max-live-seconds`, and each statement gets what is left of it as its statement timeout. When it ends, finished datasets are served and the rest are `timedOut`. The setting may not reach `api.request-timeout-seconds`; the settings check (`core_settings::hooks`) refuses it. | yes | Rule 8; part of an answer is better than a 503 |
| R41 | **Concurrency.** Per process, `reports.concurrency.per-user` and `reports.concurrency.per-tenant` runs at once. One more waits up to `reports.concurrency.wait-ms`, then answers `429 REPORT_BUSY` with `Retry-After`. A cancelled request frees its place. | yes | One person refreshing a heavy report must not take the pool |
| R42 | **Settings** (scopes platform, tier and tenant; a tenant's value only lowers): `reports.max-groups` 5,000; `reports.max-records` 2,000; `reports.max-live-seconds` 20 (at most 25); `reports.max-path-depth` 2 (at most 3, p8/40's own limit); `reports.max-definition-bytes` 262,144; `reports.concurrency.per-user` 2; `reports.concurrency.per-tenant` 4; `reports.concurrency.wait-ms` 2,000. | no | Rule 1 |
| R43 | **The planner is behind a trait.** `core_reporting::Reads` has one method per kind of statement (`extent`, `top`, `groups` for the groups, "Other" and the comparison alike, `records`) and `labels`; Postgres implements it. The test evaluator (R48) is the second implementation. | no | A replica or a column store can come later without touching a definition |
| R44 | **Fix: grouping by a declared key of a `DEFINED_VALUES` field.** `aggregate.rs` `select` groups, selects and orders by `column(&key.column)`, the whole stored object, where filters use `field_expr`, the key's own expression. Keys and measures use `field_expr`. The test that shows the defect was written first and failed: grouping by a declared key answered `500 INTERNAL_ERROR`. | yes, for `_aggregate` | Found by reading, then reproduced. Reports would have inherited it |

### E. Permission, agents and the crate

| # | Rule | Visible? | Why |
|---|---|---|---|
| R45 | **`CREATE_REPORTS`** (category "Data & Reporting", not setup grade, delegation grantable) is seeded on the six internal profiles that hold `GENERATE_DOCUMENTS`; not on Portal User, Minimum Access or Guest. Both routes need it: `403` without. A guest is `401`. | yes | Plan Q3. Writing and trying a definition is the authoring step |
| R46 | **Tags and paths.** Both operations are `x-kn-agent {expose: tool, tier: read, gate: {system: CREATE_REPORTS}}`, `previewReport` with `toolset: reports` and `checkReport` with none, so it gets no tool (R47), `x-kn-caller: member`, `x-kn-tree: {scope: reach}` and `x-kn-no-location`. Their paths join `COMPUTE_ONLY` in `core-authz/src/delegated.rs`. `.github/security-paths.yaml` gains `core-reporting/src/access.rs`, `core-query/src/report.rs`, `kn-core/src/reports.rs` and `kn-core/src/reports/`. kn-mcp's consent names `CREATE_REPORTS` (a new kn-mcp version), as it does every delegated permission. The org-tree isolation catalog lists the two operations as not claimed, with the reason: what they read is what the list route reads, and R50 compares the two at a node. | yes | They store nothing, so a read-only token may call them |
| R47 | **Two MCP tools** in a new toolset `reports`: `preview_report`, and `describe_report_format`, written by hand and read only, listed exactly when `preview_report` is (the same gate, toolset switch and bound). A preview runs the same check and answers the same problems, each error with its pointer and `meta.hint`, so `check_report` would be a second tool for one job; the builder and the CLI use its route. `describe_report_format` answers the format, six worked examples and the problem codes, in at most 16 KB; the agent doc `kn://docs/reports` is the same text. It says "prefer a metric", "say whose data it is and what was hidden", and "use `limit` and `datasets` to keep an answer short". A delegated call is decided on the meet of the person and the assistant (p5/01 C11). Both are on the user address (p8/41 R15). A preview's answer is bounded by `max-model-result-bytes`, and one over it names `limit` and `datasets` (p8/41 R18, R19). | yes | "Report on anything" works from an assistant as soon as the engine does. Many clients do not read resources, so the doc alone does not reach the model |
| R47a | **A definition is a plain object in every tool.** The contract's `definition` is `{type: object}` with one line that names `describe_report_format`; `report.v1` is not reached by a `$ref` from an operation's request body. `core_reporting::check` alone decides what is in it (R20). Listed as `tools/list` sends it, no report tool is over 4 KB and the toolset is at most 20 KB. This holds for R2 and R4. The user address's list budgets of p8/41 R10 are 20,000 bytes higher for it: 130,000, and 116,000 for a caller without system permissions. | yes | A tool's schema is in the model's context before it does anything. kn-mcp copies every `$ref` where it is used: `preview_document` is 1.5 MB today for a 27 KB format (2026-12-30) |
| R48 | **`core-reporting`** has no I/O: the model, `check`, `plan`, `shape`, `calc`, `blend`, and under its `testing` feature a plain in-memory evaluator that the property tests compare against. SQL is `core-query/src/report.rs`; routes are `kn-core/src/reports/`. | no | |
| R49 | **Metrics**: `kn.report.runs` by `outcome` and `kn.report.duration`, with no tenant, user or collection label. The run's span carries the tenant through `kn_telemetry::tenant::record`. Neither a definition nor a value is logged. | no | p5/17 C5 |

### F. Proof

| # | Rule | Visible? | Why |
|---|---|---|---|
| R50 | **The access matrix.** A database test builds every combination of: root scope (all, owner, org reach, none) × target scope (the same four) × hidden field (none, key, value, value filter, dataset filter, sort) × binding (root, node) × caller (member, delegated, portal). For each it compares every group of the engine with a count over the records that same caller gets from the list route, read one by one. | no | A total that includes a record its reader cannot open is the worst failure of this feature |
| R51 | **The conformance set** `kn-protocol/schemas/reporting/conformance/`: definition, rows, caller facts, expected result. Core runs it on Postgres and on the evaluator; R2's core and R4's tools run it too. | no | |
| R52 | **Property test**: random definitions over random rows give the same result from Postgres and from the evaluator. | no | |
| R53 | **The benchmark**: five reference reports over a collection of 1,000,000 rows with a 50,000-row target, as a caller with an owner scope and as an unrestricted one. It records timings and plans in `reports/p11/engine-benchmark.md` and fails if one misses `reports.max-live-seconds`. It runs in the nightly job. | no | The plan leaves caching out until this is measured |

### Differences from the plan

| Plan | Here | Why |
|---|---|---|
| `"calc": "shareOf(bookings, column)"` | a structured `calc` (R12) | The check can point at a member, and `core-formula` needs no functions that only work on a finished table |
| `$me`, `$orgNode` | `{"$user": "id"}`, `{"$user": "orgNode"}` | Those tokens exist already |
| `previousPeriod` | `previous`, `previous-year` | p8/09's words |
| "One statement per dataset" | a small fixed number (R36) | An exact "Other", and a top n over many groups, need their own |
| The checker reports cost | it does not (R22) | It would leak row counts |
| `CREATE_REPORTS` comes with R2 | it comes here (R45) | The preview is the first thing that needs it |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The reference's report engine and its `execute` and `export` endpoints | A different design; unused | `analytics.reports`; 0 requests in 30 days |
| Formula fields as keys, values or detail columns | They are computed after the read and have no column. The check says so and suggests a `calc` | p2/03; `core-authz/src/metrics.rs` |
| Many-valued fields as keys | One row would count in several groups, so totals would not add up | `aggregate.rs` refuses them today |
| Encrypted and server-only fields | Never admitted | p2/21, p2/24 |
| System collections as a root | Flow runs, users and the like have their own access rules. R7 opens them one by one | p8/09 R5 does the same |
| A cache | Measure first (R53) | plan §5 |

## 5. Open questions

- **Q1 (built as recommended: the spec was approved with it, and Craig gave no separate answer). May a report split a metric by a field the metric does not list?** For p8/09 you decided that a metric query groups only by
  the metric's declared dimensions. Reports as planned group "Bookings" by the account's region, which no metric can declare
  today. *Recommendation:* yes, in reports only, with the notice of R8. The number keeps its one definition (measure and filter);
  only the split is free. The alternative is to refuse it, and people would then rebuild the metric by hand as a plain sum, which
  is the drift metrics were made to stop.

## 6. Test map

Unit tests are in `core_reporting` unless another crate is named. "DB" tests are kn-core's `records_it::reports` and
`authz_it::report_access`. "Suite" is `acceptance/api/tests/reports/engine.spec.ts`; "access suite" is `…/engine-access.spec.ts`.
"Tree suite" is
`acceptance/org-tree/tests/reports.spec.ts`.

| Rule | Test | Where |
|---|---|---|
| K1 | `aggregate.spec.ts`, `aggregate-time-buckets.spec.ts`, `metrics.spec.ts`, unchanged | existing suites |
| K2, R26, R27, R50 | `authz_it::report_access::matrix_matches_the_list`; `core_query::report::tests::every_source_carries_its_scope` (SQL snapshots) | DB, unit |
| K3 | `check::tests::open_currency_is_a_problem`; suite `money needs a currency` | unit, black-box |
| K4 | suite `months fill and follow the time zone` | black-box |
| K5, R11 | `shape::tests::{buckets_pair_by_index, two_ranges_cannot_compare}`; suite `beside last year` | unit, black-box |
| K6 | `shape::tests::decimals_stay_text` | unit |
| K7 | `authz_it::report_access::matrix_matches_the_list` (binding axis); tree suite `a node user counts their part` | DB, black-box |
| R1, R2, R3 | `model::tests::{closed_schema, dataset_shapes, no_keys_is_one_total}` | unit |
| R4 | `check::tests::{path_depth, child_path_hint}`; suite `group by a field of the account` | unit, black-box |
| R5 | `check::tests::key_types`; `shape::tests::number_edges` | unit |
| R6 | suite `a value with its own filter`, `each function`; `check::tests::function_types` | black-box, unit |
| R7 | `records_it::reports::median_and_percentile_are_exact` | DB |
| R8 | `check::tests::metric_values`; suite `a metric agrees with its results route` | unit, black-box |
| R9 | `check::tests::filter_limits`; `core_query::report::tests::any_groups`; suite `either of two conditions` | unit, black-box |
| R10 | `model::tests::parameters`; suite `parameters: default, none, required` | unit, black-box |
| R12, R13 | `calc::tests::{expressions, each_function, cycle, division_by_zero_is_empty, mixed_currency_is_empty}` | unit |
| R14, R39 | suite `a detail list and its limit` | black-box |
| R15 | `blend::tests::{all_and_first, key_types, calc_over_blend}`; suite `budget beside actuals` | unit, black-box |
| R16 | `shape::tests::{default_order, other_is_last, limit_is_on_the_outer_key}` | unit |
| R17 | `records_it::reports::totals_come_from_records` (average, median, distinct); suite `subtotals` | DB, black-box |
| R18 | `ui/conformance/date-range/resolve.json`, run by the three resolvers | shared vectors |
| R19 | suite `check answers with pointers` | black-box |
| R20 | `scans::one_report_checker` | kn-core unit |
| R21 | access suite `a hidden field reads like a missing one` | black-box |
| R22 | `authz_it::report_access::a_check_runs_no_query_on_records` | DB |
| R23 | `check::tests::every_code_is_listed`; kn-protocol `report-contract.test.mjs` | unit |
| R24 | suite `preview: runs, keeps nothing, invalid is 422` | black-box |
| R25 | `records_it::reports::one_snapshot` (a write commits between two datasets) | DB |
| R28 | access suite `records of an account I cannot open`; `authz_it::report_access::no_access_is_one_group` | black-box, DB |
| R29 | `authz_it::report_access::related_filters_never_match_unreadable` (`eq`, `neq`, `isnull`) | DB |
| R30, R31 | access suite `a hidden value is removed`, `a hidden filter stops the dataset` | black-box |
| R32, R33 | access suite `a closed collection`; `blend::tests::closed_member` | black-box, unit |
| R34 | the conformance set against `report-result.v1` | shared |
| R35 | suite `labels in the caller's language`; `plan::tests::a_date_has_no_label` | black-box, unit |
| R36 | `plan::tests::statement_count_is_bounded` | unit |
| R37, R38 | suite `top ten of many`, `too many groups is refused whole` | black-box |
| R40 | `records_it::reports::finished_datasets_survive_a_timeout`; `core_settings::seed::tests::report_settings` | DB, unit |
| R41 | `reports::concurrency::tests::{waits_then_429, cancel_frees}` | kn-core unit |
| R42 | `core_settings::seed::tests::report_settings` | unit |
| R43, R48, R52 | `records_it::reports::postgres_equals_evaluator` (its random definitions and rows: `testing::property`); `scans::core_reporting_has_no_io` | DB, unit |
| R44 | `records_it::reports::group_by_a_defined_key` (first, on `_aggregate`) | DB |
| R45 | tree suite `needs CREATE_REPORTS`; `authz_it::report_access::seeded_profiles` | black-box, DB |
| R46 | kn-protocol `jsonapi-lint`; `core_authz::delegated::tests::compute_only_paths`; `route-table` snapshot | unit |
| R47 | `mcp-operations.spec.ts › P11.01 reports toolset` (`check_report` is not listed; a refused preview has pointers and hints); kn-mcp `reports::tests::{format_is_the_doc, format_fits, format_names_every_problem, examples_are_sound}` (the examples pass `core_reporting::check` with no problem) | black-box, unit |
| R47a | kn-mcp `operations_tests::report_tools_are_small` (each tool and the set, in bytes); kn-protocol `report-contract.test.mjs › a request takes the definition as an object` | unit |
| R49 | `telemetry_it::a_report_run_is_stamped` | DB |
| R51 | `records_it::reports::conformance`; `testing::tests::conformance` | DB, unit |
| R53 | `records_it::reports::benchmark` (ignored; nightly) | nightly |

## 7. Contracts touched

- New: `schemas/reporting/{report.v1,report-check.v1,report-preview.v1,report-result.v1}.schema.json`, `report-problems.json`,
  `conformance/`; `openapi/core/reports.yaml` with `checkReport` and `previewReport`.
- Changed: `ui/date-range-presets.json` and its vectors; `schemas/agent/toolsets.json` (`reports`); the error codes
  `REPORT_INVALID`, `REPORT_PARAMETER_REQUIRED`, `REPORT_BUSY`.
- `report-checks` and `report-previews` become reserved collection names. The migrate step `check-reserved-collection-names`
  covers a tenant that already uses one.

## 8. Docs to update

- `kn-core/CLAUDE.md` (the crate's row), `kn-core/docs/query.md` (Reports), `docs/errors.md`, `docs/authorization.md`.
- `kn-mcp/docs/agents/reports.md`, and the toolset in kn-mcp's module settings (a new kn-mcp version).
- `ROADMAP.md` (lines on the decision of 2026-11-17 and the `kn-analytics` row): reports are rebuilt in core, in-product AI for
  them is allowed on the LLM step, and `kn-ai` and `kn-analytics` stay not planned.
- `inventory/features.yaml`: `analytics.reports` and `core.query.reports`.
- This status line, and the plan's slice table.

## 9. What ran

| What | Where | Result |
|---|---|---|
| Unit and DB tests of §6 | the implementer's laptop, PostgreSQL 15 | pass |
| The 26 `@p11-01` cases (`acceptance/gate/p11.yaml`: api 23, org-tree 2, platform-modules 1) | a native stack (`scripts/dev-native.sh`, all services in one `kn`), 2026-12-30; the platform-modules case again after R47 and R47a changed the tools | pass |
| The same cases in a gate run, both topologies | | not run: `p11.yaml` joins the gate when `distribution.yaml` reaches Phase 11 |
| The benchmark (R53), a million deals on 50,000 accounts, debug build | the same laptop | pass: the slowest report within 2 s, the limit is 20 s ([`engine-benchmark.md`](../../reports/p11/engine-benchmark.md)) |

The org-tree suite's sign-in helper `clientFor` posted the API's wire id to the assignment picker, which takes the stored UUID
(p10/09 C8), so no case that signs in at a node could pass. This slice fixes that helper; other cases of the suite compare a
token's `org_assignment` with a wire id and are not fixed here.
