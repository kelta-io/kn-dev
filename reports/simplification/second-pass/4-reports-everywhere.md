# 4. Reports everywhere (p11/07), and how many ways there are to get a number, a chart or a table

Read on `origin/main` at `5700f045f`, read only. Nothing was built or run. Every file:line below is from main today.
"Product" excludes tests, golden fixtures and generated files. Line estimates are mine, from the ranges I read; each says how.

## 0. What p11/07 really added

`5700f045f` adds 34,291 lines. Classified by path (script `a4_cls.py` in the scratchpad):

| Kind | Lines | Note |
|---|---|---|
| Golden render fixtures (`kn-protocol/ui/conformance`) | 12,758 | recorded by tests, section 8 |
| Product code | 9,553 | kn-core 3,084 · kn-ui-core 2,248 · kn-sdk-web 1,712 · kn-shell 1,069 · kn-cli 998 · kn-apple 419 |
| Tests beside the code | 5,731 | |
| Generated (catalogs, `package.v1`, agent tools, protocol types) | 3,047 | |
| Contracts and seeds | 1,640 | |
| Acceptance tests | 1,141 | |

So the slice is about 9,500 lines of product, not 34,000. Most of it extends mechanisms that existed (section 3).
The duplication that matters is older than p11/07 and still there: metrics have their own engine beside the report engine.

## 1. Every way to get aggregated or tabular data

| # | Way | Entry point | Query builder | Size (product) | Same builder as reports? |
|---|---|---|---|---|---|
| 1 | Report engine | `POST /api/report-runs` (`kn-core/src/reports/runs.rs`); `core-reporting/src/run.rs` | `core-query/src/report.rs`: `Groups::select` :775, `Top::select` :972, `Extent::select` :1056, `Records::select` :1110 | core-reporting ≈14,300; `report.rs` 1,241; `kn-core/src/reports/` 17,900 | — |
| 2 | `_aggregate` | `core-api/src/records.rs:1135`; `core-query/src/engine.rs:834` | `core-query/src/aggregate.rs:464` `select`, one collection, no joins | 818 + `buckets.rs` 266 | **No, a second GROUP BY builder.** Shares `Source`, `ReadScope`, `Condition`, buckets, `as_json_value`, `rendered` |
| 3 | Metric results | `kn-core/src/metric_definitions.rs:85`; `core-query/src/metrics.rs:1171` `results` | none of its own: writes `_aggregate` parameter strings (`read_of` :1000), runs them at `metric_definitions.rs:552` | `metrics.rs` 1,421 + `range.rs` 273; `metric_definitions.rs` 823 | Uses builder 2. **A second metric evaluator**: the report engine evaluates the same metric itself (`core-reporting/src/check.rs:618–745`) |
| 4 | Metric drivers | `metrics.rs:1301` `drivers` | builder 2 | ≈135 + schema 101 | Twin of report drivers (`core-reporting/src/drivers.rs`, 475) |
| 5 | Rollup fields | `core-metadata/src/rollups.rs:165` | own sqlx `QueryBuilder`, in the child's write transaction, no caller scope | 970 | No, and rightly (section 9) |
| 6 | List grouping, totals, tree counts, menu counts | kn-ui-core `record_list_views.rs:1013`, `line_grid.rs:432`, `tree_block.rs:866`; kn-shell `MenuCount.tsx` | route 2 | — | reuse of 2 |
| 7 | Saved list views | `list-views` rows; `GET /api/{collection}` | the list reader (`engine.rs`) | — | rows, not groups; `Records::select` is a second row reader (section 4) |
| 8 | `kn.chart`, `kn.stat`, `kn.pivot`, `kn.data-table` on a page | sources `aggregate`, `metric` (`kn-ui-core/src/controller.rs:1402–1415`), `report` (`report.rs:1135` `block_form`) | routes 2 and 3, or the page's one report run | — | **One set of components, three source kinds** |
| 9 | `kn.dashboard` | `models/dashboard.rs:1` | none: "reads nothing; it only places its tiles" | 271 | layout only |
| 10 | Flow-run aggregates | `kn-core/src/flow_runs.rs:22` | the generic `_aggregate` | — | reuse of 2 |
| 11 | Flow tools | `record.aggregate` (`record_tools.rs:862`) → 2; `report.run` (`reports/report_tools.rs:331`) → 1 | — | — | reuse |
| 12 | List export | `core-api/src/export.rs:27` | walks the list route page by page | 923 | reuse of the list |
| 13 | Report files | `core-report-files/` | none; reads `report-result.v1` | ≈3,300 | CSV reuses `core_api::export::{cells, csv_cell}` (`csv.rs:5`); the PDF draws with `kn_ui_core::UiCore` (`page.rs:7`) |
| 14 | Report usage | `reports/usage.rs:64` | one static SQL over `report_run` | 146 | own statement, small |
| 15 | Search | `core-search/`, `GET /api/_search` | text index | 3,300 | different job |
| 16 | Analytics extraction | `core-analytics/` | renders Postgres views for a read-only login | 4,100 | different job: it publishes, it does not answer |
| 17 | Telemetry queries | `kn-observability/` | a log/trace backend, not Postgres | 11,700 with tests | different store |

**Answer to "do chart and stat blocks read the report engine after p11/07?"** Both paths stand. On an ordinary page a
`kn.chart` or `kn.stat` reads an `aggregate` or `metric` source, as before. The `report` source "stands only in a report's own
layout; anywhere else the validator refuses it" (`view.v1.schema.json`, `reportSource`). p11/07 added a third way, the block
`kn.report`, which embeds a whole report session. So an administrator who wants a number on Home can write it three ways:
`kn.stat` over `aggregate`, `kn.stat` over `metric`, or `kn.report`. The drawing code is one (`models/chart.rs`, `stat.rs`,
one React and one Swift view each). The server has two evaluators behind them.

## 2. Findings, by value

### F1. Metric results and metric drivers are a second evaluator of what the report engine already computes
**Verdict: MERGE (results), DELETE (`metric-drivers`). VERIFIED, both sides read.**

- `metrics.rs:685–1420`: a `Reads` trait, `side_cells`, `cells`, `pair`, `ratio_cells`, `results`, `drivers`. A ratio is two
  `_aggregate` reads divided in memory; a comparison is the same reads again; labels come from `metric_definitions.rs:280–540`.
- `core-reporting/src/check.rs:618–745` turns the same `Metric` into report measures (`What::Plain`, `What::Ratio`), with its
  filter, its sides' filters, money pins and dimensions. `plan.rs` and `shape.rs` then do buckets, comparison by the i-th
  bucket (p11/01 K5 = p8/09 R11), totals and labels (p11/01 R35 "follows p8/09 R14").
- `drivers` twice: `metrics.rs:1301` and `core-reporting/src/drivers.rs:154`. Both require a count or a sum (`additive` :1311,
  `adds` :98), both rank by |delta| and give `share`. `report-drivers` takes an inline `definition` (p11/03 R38) and reads the
  metric's own dimensions (`drivers.rs:216`). The answers have one shape: `total` and
  `dimensions[].values[]{key, value, previous, delta, deltaRatio, share}`; the report's adds `status`, `more`, `column`.
- Consumers of `metric-drivers`: none in kn-ui-core, kn-sdk-web, kn-shell or kn-apple. Only the generated MCP operation tool and tests.
- Recorded reason to keep apart: only p11/01 K1, "`_aggregate` and the metric routes answer exactly as today". That is a
  promise about answers, not about code, and nothing is in production.

**Single mechanism.** A metric query is a one-dataset report: the metric's collection, `rows` = time bucket and `groupBy`
dimensions, one value `{metric}`, `compare`. The route `GET /metric-definitions/{name}/results` stays and maps the result to
`metric-results`. `Metric`, `Metric::visible`, `ask` (parameters), `range.rs` and `core-authz/src/metrics.rs` stay.

**At risk, and how kept.** (a) A metric with a hidden field is `404 METRIC_NOT_FOUND`; a report marks it hidden: keep the
`decided` check (`metrics.rs:1043`) before the run. (b) A metric query may group only by declared dimensions: `ask` keeps
that. (c) Group order and the bucket key in the asker's zone (`bucket_key`, already shared with `plan.rs:11`).
(d) An agent asking what moved a metric posts `report-drivers` with a one-value definition.

**Estimate.** Step 1, delete `metric-drivers`: −135 (`metrics.rs`), −40 (handler), −101 (schema), −60 (OpenAPI), tests
≈ −250: **about −600 in all, effort S, risk low.** Step 2, results on the report engine: −550 to −650 of `metrics.rs`, −100 of
`metric_definitions.rs`, +250 to +350 adapter: **product −350 to −500; with `metrics/tests.rs` (703) mostly replaced by a
mapping test, −700 to −1,000. Effort M to L, risk high.** Security path: yes (`metrics.rs`, `metric_definitions.rs` are listed).
The first plan's "−1,000 to −1,300" holds only with tests counted and with F2 included.

### F2. `_aggregate`'s own GROUP BY builder
**Verdict: KEEP the route; merging the builder is optional and last. VERIFIED.**

`aggregate::select` (`aggregate.rs:464–552`) is 90 lines. The other 730 lines of the file are parameter parsing, bucket
thresholds, gap filling and money rendering, which the report engine already imports (`plan.rs:8–9`, `report.rs:28`).
Rebuilding `select` as a `Groups` with one grouping set removes about 100 to 150 lines and touches the hottest read in the
UI (row 6 above), with a different order rule (count descending) and a different refusal (`403` for a hidden field). The
first plan counted 250 to 300 here; I find less. Do F1 and leave this. Security path: yes.

### F3. The CLI has no contract-driven command; MCP has, and got reports almost free
**Verdict: EXTEND EXISTING. LIKELY (read `reports/`, `quotas.ts`, `api.ts`, `operationPlan.ts`, headers of the rest).**

- kn-mcp over all eleven commits: **+99 lines of Rust** (`git diff 9f2b65e48..HEAD -- kn-mcp/crates`). Its report tools
  (`run_report`, `preview_report`, `check_report`, `drill_report`, `explain_report_change`, `share_report`, the schedule
  tools) come from `kn-protocol/generated/agent-tools.json`, written by `scripts/agent-surface.mjs` from the OpenAPI tags:
  208 operations. The 2,340-line growth of that file is generated.
- kn-cli for the same feature: **998 product lines and 953 test lines**, by hand (`commands/reports/` 784, plus streaming in
  `http/fetch.ts` and `shared/files.ts`, `testing/reports.ts` 179).
- The CLI already bundles the same `agent-tools.json` (`commands/agent-tools.json` is a symlink) and builds requests from it,
  but only for `kelta approve` (`operationPlan.ts:15`). Generic commands exist for three things: `api` (raw), `records` (any
  collection, "nothing in the binary names a collection"), `config` (any config type, flags from the type's schema).
- Hand-written feature verbs: 31, in `audit` 3, `quotas` 3, `tokens` 3, `tenants` 4, `users` 4, `flowRuns` 5, `sandbox` 5,
  `reports` 4: about 2,350 product lines, 76 a verb. They do share `shared/lists.ts` and `request.ts` (credit).

**Single mechanism.** `kelta call <operation> [--param k=v] [--data @file]` over the bundled contract, printing the JSON:API
answer as a table of its attributes, with `--output json`. Keep by hand only what a contract cannot say: `reports export`
(make, wait, stream a file), `flow-runs wait`, the pretty pivot of `reports/tables.ts`, the secret-handling verbs.
`reports list` is `records list reports` with other columns; `check` and the JSON form of `run` are plain operations.

**Estimate.** Adds about 400. Removes about 250 to 350 of `reports/` and, if the older verbs follow, 800 to 1,200 of the
2,350 (my guess: half of each file is argument plumbing; not measured file by file). Effort M, risk low to medium.
Security path: yes (`agent-tools.json`, `api.ts`, `tokens.ts`, `users/`, `tenants.ts` are listed). The larger gain is that
the next feature costs the CLI nothing, as it cost MCP nothing.

### F4. Three written shapes of "conditions and a measure on a collection", with converters between them
**Verdict: MERGE the metric's shape into the report's. VERIFIED.**

| Shape | Where | Form |
|---|---|---|
| List view filter | `ui/list-view-filters.v1` | `[{field, op, value}]`, all ANDed, ≤20 |
| Report filter | `report.v1` `filter`, `condition` | `{all \| any: [{field, op, value} …]}`, nested ≤3, ≤50 |
| Metric filter, view-source filter | `metric-definition.v1` `filter`; `view.v1` `filter` | `{field: {op: value}}` |
| Report value | `report.v1` `functionValue` | `{fn, field?, filter?}` |
| Metric measure | `metric-definition.v1` `measure` | `{kind, field?}` or `{kind: ratio, numerator, denominator}` |

All end in the one list grammar (`core_query::grammar`), which is real reuse. But the shapes need converters:
- list → report: `kn-ui-core/src/report_from_list.rs`, 231 lines. Small, because the list's array is a report's `all`.
- report value → metric: `kn-sdk-web/.../report-builder/metric-from-value.ts`, 360 lines, plus `SaveMetric.tsx` 391 and 488
  of tests. Its header says it refuses "whatever [the metric's] write check would refuse": a second copy, in TypeScript, of
  rules that live in `core-authz/src/metrics.rs` (627). It has 18 refusal reasons (`NO_METRIC`, :55–74).
- metric → report measure: `check.rs:679–745`, through `filter_params` and back through the grammar.

**Single mechanism.** A metric's `measure` is a report value (`{fn, field, filter}`; a ratio is a `calc` of two), and its
`filter` a report filter limited to `all` and literals. "Save as metric" then copies the value; the server's metric write
check is the only judge. **Estimate:** −250 to −300 of `metric-from-value.ts` and its test, −60 in `check.rs`, +100 for the
migration of the `metrics` seed and the narrower check. Net about −250 product, −250 tests. Effort M, risk medium (a config
type's schema changes; nothing is in production). Security path: `core-authz/` yes. Best done with F1 step 2.

### F5. One more bespoke Setup screen
**Verdict: note for the first plan's stage 4 ("turn the simple bespoke Setup screens into ordinary lists and forms"). VERIFIED that it is bespoke; LIKELY for the fold.**

`kn-shell/mfe/setup/src/blocks/reporting/`: 788 product lines of React (`Reporting.tsx` 457, `SlowestReports.tsx` 133,
`reporting.ts` 116, `unsaved.ts` 53, `ReadFailure.tsx` 29) and 440 of tests. It stores nothing of its own (R25) and reuses
`GrantMatrix` and `saveOverride`. Three of its four parts are rows that other pages edit already: five columns of the
profile matrix, and settings of one category. It is not in the shared UI core. Keep the job (one page for reporting);
when the generic settings editor of stage 4 exists, this page is that editor filtered to `reports.*` plus the matrix
filtered to five permissions, about −400.

## 3. What p11/07 did per surface: extended, or parallel?

| Surface | What was added | Verdict |
|---|---|---|
| A report on any page | `kn.report`; target `{reportPage: {embed}}`; `models/report_block.rs` 322; `+104` in `report_page.rs` | **ALREADY REUSED.** One report session, opened embedded. The record tab and the Home card are the same session (`home_reports.rs:2`, `record_reports.rs`). No second renderer of a report |
| Records | `kn.record-reports` (285); `filter[forCollection]` as one hook in the existing `RecordExtension` (`reports/extension.rs` +118); a column `report.parameter_collections` | **EXTENDED.** A section on the generated record page, placed like any block. Not a rival of related lists or rollups: those show child records and a stored number; this runs a saved report filtered by a reference parameter |
| Home | `kn.home-reports` (748) is one more block in the seeded view `core.home` (beside `kn.inbox`, `kn.recent-items`, `kn.favorites`); the list is the own setting `ui.home.reports`, through `models/own_setting.rs`, as `ui.recent` | **EXTENDED.** `home-reports.v1` is the schema of that setting's value (30 lines), not a second page format. Remark: "my own list" now has two stores, own settings (recent, Home reports) and a personal `ui-menus` row (favorites, `favorites.rs:1–6`). Not worth a change alone |
| Lists | `report_from_list.rs` (231), `+96` in `record_list.rs`, `ReportFromList.tsx` (61), effect `report.build` | **EXTENDED**, a one-way copy. See section 4 |
| Metrics | "Save as metric": 751 lines of TypeScript in the builder | **PARALLEL** checker. F4 |
| Flows | `report.run`, `report.send`: `reports/report_tools.rs` 416, `schedules/flow_sends.rs` 281, `terms.rs` 152, `core-reporting/src/answer.rs` 204 | **EXTENDED.** Both are `StepTool`s with a `flow-tools` row, like the other 32. They run through the same `ready` and the same engine as a person's run, and `report.send` is one run of the delivery code ("one function loads its terms for all" three origins, §9 finding 1). There is no generic "call an API operation" flow step to compare with; that is a question for the automation area, not for this slice |
| Modules | `reports` and `report-folders` join the package allowlist; `core-modules/src/package_reports.rs` 151, `reports/packaged.rs` 234 | **EXTENDED.** Reports are config rows like any other in a package; no report-template store (R20). The 385 lines are a plan-time check that only the report engine can make, injected as a trait (`ReportChecks`). The 1,273 lines of `package.v1.schema.json` are `schemars` output |
| Search dialog | `filter[q]` on `GET /api/reports`, asked beside the record search | EXTENDED; reports stay out of the index on purpose (R22) |
| Reuse of results | `maxAgeSeconds`, `reports/reuse.rs` 234 | new, and needed (Home opens often); it keeps results in the existing sealed store |

## 4. A saved list view and a report's `records` data set, field by field

| List view (`config/types/list-views.v1`) | Report `records` data set (`report.v1`) | Same? |
|---|---|---|
| `collectionId` | `collection` (name) | same thing |
| `filters`: `[{field, op, value}]`, AND, ≤20, relative values | `filter`: `{all\|any}` of the same `{field, op, value}`, plus `within`, parameters | report is a superset; same operators, same relative-value schema |
| `columns`: ≤50 field names | `fields`: ≤30 `{key, field (a path), label?, format?}` | report adds paths through references |
| `columnDisplay` | `format` per field | overlap |
| `sort`: ≤5 `{field, direction}` | `sort`: ≤5 `{by: key, dir}` | same |
| `groupBy`: one field | none here; a `groups` data set's `rows` (≤4), with buckets | overlap |
| `pageSize`, cursor paging | `limit.rows` ≤10,000, one capped answer | **differs** |
| `mode`, `modeConfig` (board, calendar, map, …) | — (a layout of blocks) | **differs** |
| `isDefault`, `name`, `ownerId` | a report's owner, shares, folder, versions | **differs**: two sharing models |
| inline edit, selection, mass edit, realtime refresh | none: read only, access marked per cell | **differs** |

**Verdict: KEEP APART. VERIFIED.** The definitions overlap in four members, and those four already share one grammar and
one relative-value schema. What a list is for (paging, editing, selecting, live rows) a report does not do, and what a
report is for (joins, totals, access marks, a frozen result) a list does not do. Making a saved view a report with a table
layout would pull 2,400 lines of `record_list.rs` onto `Records::select`, or the reverse. The copy that exists costs 231
lines and says what it drops (R13). Do not merge.

## 5. kn-apple: what had to be written in Swift

`git diff 9f2b65e48..HEAD -- kn-apple`: +1,858, −198; product +1,330, tests +511.

| File | Lines | What |
|---|---|---|
| `Render/ChartViews.swift` | +540 −186 | the new chart kinds (p11/04) drawn with Swift Charts |
| `Render/ChartModel.swift` | 369 new | reads `kn.chart`'s model once; also the `AXChartDescriptor` for assistive clients |
| `Render/ReportPlaceViews.swift` | 382 new | SwiftUI views of `kn.report`, the record tab, Home's cards (p11/07) |
| others | ≈40 | wiring |

**Verdict: ALREADY REUSED, with one small overlap. VERIFIED for the files above.** No report logic is in Swift: no
requests, no parameters, no queue; the models come from the core and the tests replay the shared fixtures. What Swift
holds is drawing, which the design puts there. The overlap: the web gets mark geometry from Rust (`kn-ui-core/crates/kn-chart/src/geometry.rs`,
625, "no FFI twin"), while Swift works out stacked marks itself (`ChartModel.marks`) and hands them to Swift Charts. That is
two stackers. It buys native axes and the accessibility descriptor. Leave it; if a third renderer comes, export the marks
from `kn-chart` over the FFI instead of writing a third.

## 6. `metric-drivers` against `report-drivers` today

Same job, same answer shape, same additive-only rule (F1). `report-drivers` is the wider one: any value of any data set, a
cell of a pivot, an inline definition, a status per field. `metric-drivers` has no screen. The first plan's row in 6.2
stands unchanged: keep `report-drivers`, retire `metric-drivers`; metrics stay.

**Could `_aggregate` and metrics be report data sets now?** Metrics: yes, and the engine already does it (F1). `_aggregate`:
yes in principle, but the gain is about 100 lines (F2). What would be lost if done carelessly: the `404` for a metric with a
hidden field, the `403` for `_aggregate` with one, `_aggregate`'s order by count, its cheap cacheable `GET` with canonical
`links.self`, and the refusal of an open-currency sum where a report answers "mixed". Each is a rule at the route, so each
can be kept by the adapter.

## 7. Output shapes of one finished data set (no action)

`report-result.v1` is read by: the block form (`kn-ui-core/src/report.rs:1135`), the flow answer (`core-reporting/src/answer.rs`,
204), the AI facts (`facts.rs`, 851, with privacy rules of its own), CSV and Excel (`core-report-files`), and the CLI's
tables (`kn-cli/.../tables.ts`, 206). The flow answer and the block form carry nearly the same content; the spec's review
chose "a plain shape of the tool's own" (§9 finding 16) so that a flow does not depend on a UI format. At 204 lines that
is right to keep. F3 would let the CLI print the server's CSV instead of its own table code, but that is a choice of taste.

## 8. The 21,900 lines of conformance and the 945 of `components.json`

- **`kn-protocol/ui/conformance/render/`**: 276 golden files, 420,000 lines (as JSON). Each is
  `{description, catalog, manifest, context, steps[{input, expect{patches, effects, tree?}}]}` (p2/46 R52). They are
  **recorded by tests**, not typed: `KN_WRITE_REPORT_FIXTURES=1` in `report_block_tests.rs:348`, `home_reports_tests.rs:372`,
  `record_reports_tests.rs:287`, `report_from_list_tests.rs:360` and three more. Rust, WASM and Swift replay them.
  Content: patches 117,000, full trees 112,000, inputs 79,000, effects 33,000, **catalog copies 53,000 (12.6%)**.
- **Derivable text.** Every fixture carries its own copy of the component descriptors it uses. In the new report fixtures
  that is a large share: `kn.record-reports.json` 1,763 of 2,963 lines, `kn.report-page.embed.json` 897 of 2,833,
  `kn.report-page.card.json` 591 of 1,846. A fixture could name the keys and each runner read them from `compiled.json`.
  That removes about 53,000 lines of repository text and no code, and costs a resolver in three runners and the loss of
  "a fixture is one self-contained file". **Verdict: KEEP, low priority.** It is not maintenance work: nobody edits it.
- **`kn-shell/catalog/components.json`** (25,297 lines) is generated by `pnpm run catalog` from the TypeScript
  descriptors (`kn-shell/CLAUDE.md:61`) and is the same file as `kn-core/metadata/system/records/components.json` (a
  symlink, `monorepo/symlinks.txt:18`). One descriptor source (`descriptors/report-places.ts`, 153 lines) becomes four
  committed derivations: `blocks/catalog.json` +256, `components.json` +373, `compiled.json` +90, and the fixture catalogs.
  All are checked by diff. Generated, not duplicated by hand. No action.

## 9. Looks redundant, right to keep apart

- **Rollup fields** (`rollups.rs`): a stored value, written in the child's transaction under a parent lock, with no caller
  scope. A report reads as a person. Different consistency and different security.
- **`_aggregate` as a route**: the primitive under lists, trees, line grids, menu counts, flow-run counts and
  `record.aggregate`. Keep it whatever happens to its builder.
- **Saved list views and report record sets** (section 4).
- **`record.aggregate` and `report.run`** flow tools: an ad hoc count against a named, governed report.
- **`kn.dashboard`**: layout only; it is not a data path.
- **Analytics extraction, search, telemetry queries**: they publish views, search text, and read another store.
- **The flow answer shape** (section 7) and **Swift chart drawing** (section 5).

## 10. Credit: reuse that is really there

- The report engine reuses the list grammar one condition at a time (`core-reporting/src/filter.rs:1–12`), the read scope,
  `aggregate::buckets`, `bounds_of`, `metrics::range` presets, and the relative-value tokens of list views.
- Reports are rows of the generic record system with one `RecordExtension` (`reports/extension.rs`), not a service of their own.
- Every place a report is drawn is the one report session; charts, tiles, pivots and tables are the page components.
- The PDF is drawn by the shared UI core on the server; the CSV uses the list export's cell writer and its permission.
- Flow tools, package contents, own settings, the Home view, MCP operation tools: each new thing joined an existing registry.

## 11. Changes to the first plan

| First plan | Now |
|---|---|
| Stage 5: "`_aggregate` and metrics as thin forms of the report engine, −1,000 to −1,300" | Split. Metrics: yes (F1), product −350 to −500, with tests −700 to −1,000, plus −600 for `metric-drivers`. `_aggregate`'s builder: about −100, last or never (F2) |
| 6.2: keep `report-drivers`, retire `metric-drivers` | Unchanged and re-verified; it is step 1 of F1 and can go first, alone, effort S |
| (not in the plan) | F3: a contract-driven CLI command. F4: one measure and filter shape for metrics and reports |
| Stage 4: bespoke Setup screens | One more screen to fold (F5) |
| "Change the p11 specs before they are built" | For p11/07 there is little to undo: it reused. The one parallel piece is "Save as metric" (F4) |

## 12. Not looked at

- The report builder itself (p11/04) and the view builder: another area's subject. I read only "Save as metric".
- `kn-core/src/reports/schedules/` beyond `flow_sends.rs` and `terms.rs` headers; delivery, files and AI internals.
- `core-reporting` `plan.rs`, `shape.rs`, `layout.rs` line by line; I read their interfaces and `check.rs`, `drivers.rs`, `filter.rs`, `answer.rs`.
- The 31 older CLI verbs one by one (F3's wider estimate is a guess from two files), and `kn-cli/src/commands/config/`.
- kn-observability's query code, `core-search`, `core-analytics` beyond their headers.
- The acceptance suites, and whether any of the above runs green: nothing was executed.
- The TypeScript view runtime's own handling of sources, if any remains beside kn-ui-core.
