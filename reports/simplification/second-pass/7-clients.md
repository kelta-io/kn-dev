# 7 (second pass). Clients and the shared UI core: what one feature still costs

Scope: kn-ui-core, `@kn/blocks`, `@kn/ui-core`, `@kn/mcp-view`, kn-shell, `kn-shell/mfe/setup`, kn-apple, kn-cli, kn-mcp's client side, the UI contracts and fixtures in kn-protocol. Read on `main` at `5700f045f`. Nothing was built or run. This extends `simplification-evidence/7-ui.md` ("first pass"); it does not repeat it.

**How sizes were counted.** `wc -l` on the checkout; added lines from `git show --numstat` of the four reporting commits (`8b2d69ff2` p11/04, `dfb94d818` p11/05, `af18c1953` p11/06, `5700f045f` p11/07). Tests are split by file name (`*.test.ts(x)`, `testing/`, `*_tests.rs`, `tests.rs`, `tests/`). A Rust file with an inline `#[cfg(test)]` module counts as product in the diff numbers, so kn-ui-core's "product" is an upper bound. Every "estimate" is a judgement, not a count.

## The answer in short

- **The renderers are thin. The cost is elsewhere.** Swift draws 62 keys in 12,151 lines and holds almost no logic. The web draws the same core models with small `*Node` components. That part of the design works and the reporting slices used it (places, pivots, charts).
- **57% of the client code reporting added never went through the core.** The report builder, the schedule screens and the reporting setup page are React-only blocks with their own fetching, forms, lists and words: ≈14,500 of ≈25,500 product lines. They exist on the web only.
- **A module can get a list with row actions from metadata; the platform cannot.** `kn.data-table` reads a `module-route` source and runs `moduleRoute` row actions. There is no such source for a platform operation, so each platform resource that is not a collection gets hand-written React.
- **kn-mcp got reporting for 55 lines; kn-cli for 1,130.** Both call the same operations. kn-mcp is driven by the generated operation list; the CLI is hand-written per verb.
- **TypeScript twins of core logic are still alive**, some with no caller, each replaying the shared vectors.

## 1. What one feature costs (the four reporting commits, added lines)

| Layer | Product | Test | Other | Per commit, product (04 / 05 / 06 / 07) |
|---|---:|---:|---|---|
| kn-ui-core (Rust) | 5,438 | 2,557 | | 2,038 / 854 / 298 / 2,248 |
| `@kn/blocks` | 16,220 | 5,243 | descriptors 502, messages 1,881, stories 670, generated catalog 807 | 10,690 / 726 / 3,399 / 1,405 |
| `@kn/ui-core` (TS driver) | 158 | 23 | | 119 / 14 / 0 / 25 |
| `@kn/mcp-view` | 10 | 0 | built bundle and catalog 58 | |
| kn-shell `src` | 213 | 213 | | 93 / 2 / 2 / 116 |
| `kn-shell/mfe/setup` | 917 | 441 | descriptors 73, messages 70 | 118 / 0 / 0 / 799 |
| `kn-shell/catalog` | 0 | 0 | generated 933 | |
| kn-apple | 1,330 | 522 | | 914 / 0 / 0 / 416 |
| kn-cli | 1,130 | 1,014 | docs 139 | 0 / 0 / 132 / 998 |
| kn-mcp | 55 | 44 | | 21 / 0 / 31 / 3 |
| `kn-protocol/schemas/ui` | 911 (schemas) | | corpus and vectors 777 | |
| `kn-protocol/ui/conformance` | | | recorded fixtures 21,856 | 6,220 / 3,140 / 0 / 12,496 |
| `kn-protocol/ui/mcp-view` | | | generated 604 | |

Client product total ≈ 25,500: `@kn/blocks` 64%, kn-ui-core 21%, kn-apple 5%, kn-cli 4%, setup 4%.

Inside `@kn/blocks` the 16,220 lines are: `report-builder/` 10,287, `report-schedule/` 3,381, `design/` 999 (the stage moved out of setup, shared), `report/` 691, `chart/` 504, the rest 358.

**Layers that should have needed nothing, or nearly nothing**

| Layer | Needed | Verdict |
|---|---:|---|
| kn-mcp | 55 | as designed: tools come from `kn-protocol/generated/agent-tools.json` |
| `@kn/mcp-view` | 10 | as designed: it reuses the web's node components; only `excluded.ts` changed |
| kn-shell `src` | 213 | near nothing: a host effect (`ReportFromList.tsx` 61), an editing guard, search words |
| `@kn/ui-core` driver | 158 | one new boundary call (`chartGeometry`) |
| kn-cli | 1,130 | **not as designed**: finding B |
| `kn-shell/mfe/setup` | 917 | **a new bespoke admin screen**: finding A |
| `@kn/blocks` beyond node renderers | ≈13,700 | **React-only feature code**: finding A |

**Two patterns, side by side** (VERIFIED by reading both):

| | Through the core (p11/07 places: `kn.report`, `kn.record-reports`, `kn.home-reports`) | React only (p11/06 schedules) |
|---|---|---|
| Core | `report_block.rs` 322, `record_reports.rs` 285, `home_reports.rs` 748 | none |
| Web | `Report.tsx` 35, `RecordReports.tsx` 67, `HomeReports.tsx` 256 | `report-schedule/` 3,378 |
| Apple | `ReportPlaceViews.swift` 382 | not available |
| MCP view | two of three for free; one excluded on purpose (it writes) | not available |
| Data | core effects, one timeout rule, one error model | `useInfiniteQuery` in `Lists.tsx` and `Runs.tsx`, own `port.ts` 204 |

## 2. Renderers

**Counts** (`kn-shell/catalog/components.json`, 239 descriptors; `kn-protocol/schemas/ui/render-models/`, 59 schemas):

| | Count |
|---|---:|
| Keys the core models (`render-models/*.v1`) | 59 |
| Prop-only layout keys drawn from the tree (`kn.page`, `kn.grid`, `kn.table`…) | 17 |
| Web renderers | `blocks/src/view-runtime/registry.tsx`, 81 entries; `renderer-web.json` lists 151 view keys with setup's and the shell's |
| Swift renderers | 62 keys in `kn-apple/catalog/renderer-apple.json`; `ComponentViews.swift` has 61 table entries |
| MCP view | 57 keys, the web's own components (`mcp-view/src/registry.tsx`) |
| Web-only runtime components | 38: 14 have a core model and no Swift view yet, 24 are React only |
| Web-only setup ("authoring") components | 86, all React only |
| Code-only design-system components | 53 |

So there are **two renderers, not three**: the MCP view is a subset build of the web renderer. And **110 of the 186 placeable components are outside the core altogether**.

**The Swift renderer is disciplined.** `ListSelection.swift:1–9`, `ProgressViews.swift:1–5` and `LineGridViews.swift:1–8` each say the core decides and the view draws, and the code agrees: the calendar reads `weekdays` and days from the model (`ListViews.swift:986`), the HTTP port hands every status to the core (`HttpPort.swift:171–202`). The only date arithmetic is the native date picker's conversion (`InputViews.swift:581–620`), which is required.

**Where logic is repeated outside the core: the three clearest cases**

1. **Stack arithmetic of a chart, in Rust and in Swift.** `kn-ui-core/crates/kn-chart/src/geometry.rs:250–293` (`Bases`: positive and negative bases, a percent stack's whole) and `kn-apple/Sources/KeltaKit/Render/ChartModel.swift:180–208` (`marks`: `above`, `below`, `whole`). Same rule, two languages. Finding F.
2. **A cron in words, three times.** `blocks/src/report-schedule/cron.ts` (231 lines, `MACROS` at :33), `kn-cli/src/commands/scheduleWords.ts:29` (`cronWords`, `NICKNAMES` at :8), and the core's `models/report_sent.rs:47` (`rhythm`). Finding E.
3. **Which comparisons a field takes.** The list reads them from the field type's served `operators` (`blocks/src/list/query.ts:23–28`; core `models/record_list_views.rs:1165`). The report builder hardcodes a table per type in TypeScript (`blocks/src/report-builder/filters.ts:107–127`). Finding D.

Also: the value formatter exists in Rust (`format.rs` 739) and in TypeScript (`blocks/src/format/value.ts` 334), held together by `ui/conformance/format`. Finding C.

---

## Findings, ranked

| # | Finding | Verdict | Removes (estimate) | Adds | Effort | Risk | Security path |
|---|---|---|---:|---:|---|---|---|
| A | Platform operations as a view source and a row action | EXTEND EXISTING | ≈800 now; unlocks first-pass finding 5 (1,500–2,500) | ≈250–400 Rust | M | med | no (egress is: yes if the URL policy changes) |
| B | CLI: one contract-driven `op` command; stop adding verbs | EXTEND EXISTING | ≈900–1,200 + ≈800 test, if old verbs are retired | ≈300–400 | M | low–med | yes (`kn-cli` listed files) |
| C | TypeScript twins of core logic | DELETE, then MERGE | ≈2,900 dead + ≈330 | ≈30 | S | low | the WASM crate, for the one new export |
| D | One condition editor | MERGE | ≈600–800 | ≈150 | M | low–med | no |
| E | Cron in words once | MERGE | ≈250 | ≈80 | S | low | no |
| G | Block dispatch: one registration per block | MERGE | ≈0 net; up to 10 edits become 1 | | S | low | no |
| H | Catalog chain: stop committing intermediate copies | DELETE from git | ≈59,000 generated lines leave diffs | | S–M | low | `mcp-view` bundle |
| F | Chart stack ends in the model | MERGE | ≈60–90 Swift | ≈30 Rust | S | low | yes (`kn-apple/`) |
| I | Date and error helpers of React-only screens | MERGE | ≈200–300 | ≈60 | S | low | account pages: yes |

### A. Platform operations as a view source and a row action — EXTEND EXISTING

**Evidence (VERIFIED).**
- `kn-protocol/schemas/ui/view.v1.schema.json` defines these source kinds: `aggregate`, `report`, `metric`, `query`, `record`, `module-route`. `moduleRouteSource` is "one `GET` of a module's own route"; the core reads it at `controller.rs:3958–4000` (`module_route_spec`) and `:1380`.
- `models/row_actions.rs:1–15`: a `kn.data-table` row runs `navigate` or `moduleRoute` (`POST`, `DELETE`, or a saved file), with confirmation and a row error.
- So a module's resource that is not a collection already gets a paged table with actions on web, Apple and the MCP view, from metadata alone (p4/16).
- The platform's own such resources have no equivalent. p11/06 R1 made `report-schedules`, runs and deliveries "plain tables with routes of their own, not system collections" (reason recorded at its line 142: what an owner sees depends on whose figures it is; I did not re-judge that, it is the backend reviewer's). The client consequence: `report-schedule/Lists.tsx` 403 and `Runs.tsx` 385 hand-draw five lists (sent, got, registrations, runs, deliveries) with `useInfiniteQuery`, their own empty, error and paging states, and their own date words (`context.tsx` `useMoment`, `saidOf`).
- The same gap is why first-pass finding 5's screens exist (`Tenants`, `PlatformCredentials`, `JobRuns`, `SetupAudit`…). Setup now has 54 files that call `useQuery` and 86 raw `api.<verb>` call sites in 36 files.

**Single mechanism.** Widen `module-route` to a declared operation: a source `{kind: "operation", operation: <operationId>, params, query}` and a row action of the same kind, resolved against the generated operation list (`kn-protocol/generated/jsonapi-operations.json`; how the core learns which operations a caller may use is a design step I did not work out: the manifest's `moduleRoutes` is the model). `module-route` becomes the case where the operation belongs to a module. One code path in `controller.rs` and `row_actions.rs`, not two.

**What it replaces now.** The two schedule list files (≈790 lines, plus ≈300 of tests; estimate from file sizes) become seeded views. The schedule *form* (≈2,000 lines: `ScheduleForm`, `WhenPart`, `WhoPart`, `SendPart`, `HowPart`, `form.ts`) stays React: the core has no form over an operation's request schema (`JsonSchemaForm.tsx` 1,157 is React only), and I do not propose building one.

**Also in this finding: `kn.reporting-setup`** (`mfe/setup/src/blocks/reporting/`, 788 product, 440 test; p11/07 R24). Its header says it is "a screen over rows that exist": setting values and `profile-system-permissions` rows. The settings half repeats `kn.settings`, which already takes a `category` (`descriptors/config.ts:272–286`, `SettingsEditor.tsx` 291). The permission grid is by permission across profiles; `kn.grant-matrix` is by profile, so that half is not a copy. Estimate: ≈250–350 lines go if the page is a seeded view of `kn.settings {category}` + the grid + a table of slowest reports. LIKELY (I read the first 140 lines and the helpers' names).

**At risk.** Schedule lists have per-row words built from several fields (`cronWords`, recipients); a data table shows columns. Keep the words by serving them (finding E). **Capability gained:** the lists appear on Apple and in the MCP view, where they do not exist today.
**Confidence:** VERIFIED for the gap and its users; LIKELY for the line count.

### B. kn-cli: a contract-driven command — EXTEND EXISTING

**Sizes.** `kn-cli/src/commands`: 59 files, 7,994 lines (tests apart: 9,027 in all of `src`). Infrastructure outside `commands/`: 3,721.

| Part | Lines | Kind |
|---|---:|---|
| `api.ts` (`kelta api <METHOD> <path>`) | 151 | generic: any operation, raw |
| `records/` (5 files) | 710 | generic over every collection |
| `config/` (13 files) | 1,370 | generic over every config type |
| `shared/` (lists, request, refs, input, files, segments) | 506 | shared plumbing; every list verb uses `runList` |
| `mcp/`, `auth.ts`, `profile.ts`, `update.ts`, `sdk.ts`, `manifest.ts`, `docs.ts`, `describe.ts`, `reference.ts`, `version.ts` | ≈2,030 | the tool itself |
| **Hand-written domain verbs**: `tenants` 182, `quotas` 154, `tokens` 139, `audit` 139, `users/` 156, `sandbox` 389, `flowRuns/` 410, `reports/` 784 + `scheduleWords` 109, `approve*` + `operationPlan` 764 | ≈3,280 | about 32 verbs |

**Evidence (VERIFIED).** The platform has 208 agent operations (`kn-protocol/generated/agent-tools.json`: name, method, path, parameters, body, summary). kn-mcp turns each into a tool with no code per operation, which is why reporting cost it 55 lines. The CLI already links that same file (`src/commands/agent-tools.json` is a symlink) but uses it only to describe a plan in `approve`. For most of the 208 a person has only `kelta api` and must know the path. The CLI is well built inside this choice: commands are declarative `CommandDefinition`s and lists share one helper. The repetition is between the CLI and the contract, not inside the CLI.

**Single mechanism.** `kelta op <name> [--<param> …] [--body @file]`, generated from `agent-tools.json`: help from `summary` and `parameters`, `dangerous` from the method (as `api.ts` does), lists through `runList`, JSON out, and a generic table of the resource's first attributes in text mode.

**Honest share.** About 14 of the 32 verbs are one call with a column list: `tenants list|get`, `tokens list|revoke`, `audit` ×3, `sandbox list|show`, `flow-runs list|get|cancel|retry`, `reports list`. That is ≈900–1,200 product lines and ≈800 of tests (estimate: those verbs' share of their files). The generic command cannot replace: name lookups (`--tenant <slug>`, a folder by name), `reports export` (a download), `flow-runs start --wait`, a report's tables as text (`reports/tables.ts` 206), `quotas set` (two calls and a check), `approve` (a plan in words, a security rule). Those stay.

**Recommendation.** Add `op` and change the rule for new slices: a verb is written by hand only when it does more than one call or adds a safety check. Retire the 14 plain verbs only if their curated columns are not missed; that is a product call. Without retiring anything the gain is the future: p11/07's four verbs would have been one (`export`).
**Confidence:** VERIFIED for the mechanism and the counts; LIKELY for the share.

### C. TypeScript twins of core logic — DELETE the dead, MERGE the live

p11/04 showed the pattern that works: chart geometry moved to Rust (`kn-chart`), the web calls `chartGeometry` through the WASM, and `blocks/src/chart/layout.ts` (223) with its test and bench was deleted in the same commit. The same treatment is owed to these (all VERIFIED by grep for callers over kn-sdk-web, kn-shell, kn-cli):

| TypeScript | Lines | Core twin | State on main |
|---|---:|---|---|
| `view-runtime/check.ts` | 1,827 (+413 test) | `kn-core/crates/core-views` | no production caller; first-pass finding 2. **Edited again by p11/04 and p11/07**: `REPORT_PLACES` is at `check.ts:1323` and at `core-views/src/definition.rs:18` |
| `date-range/model.ts` `resolveRange` + `init.ts` | ≈290 of 388 | `daterange.rs` 710 | called only by `init.ts`, which is only re-exported; the node renderer imports a type; two editors import the constant `PRESETS` |
| `data-table/format.ts` `formatCell`, `valueAt` | ≈70 of 109 | `data_table.rs` (`CellMemo`) | no caller; the file's own comment says "the core formats the cell" |
| `decimal-exact.ts`, `transitions.ts`, `upgrade.ts` | 321 | `exact.rs` | as the first pass found; unchanged |
| `format/value.ts` `formatValue` | 334 | `format.rs` 739 | live: three editor previews (`FieldDisplayEditor.tsx`, `field-binder/sample.ts`, `report-builder/SaveMetric.tsx`) |
| `relative.ts` 359, `list/query.ts` 122, `list/state.ts` 284, `list/fixed.ts` 166, `fields.ts` 509, `clientRules.ts` 212, `tree/` 1,568 | ≈3,200 | `relative.rs`, `query.rs`, `fields.rs`, `tree_block.rs` | live only through the React record stack; they go with first-pass finding 1 |

**Mechanism.** Delete the dead rows (≈2,900–3,100 with tests; nothing calls them; `registry.tsx` imports one type from `check.ts`, which moves). For `formatValue`, export the core's formatter from the WASM crate as `chartGeometry` was (one function, ≈30 lines, a security path) and delete the TS formatter and its vector replay (≈330 + test).
**At risk.** Out-of-tree modules may import `formatCell`, `formatBytes` or `resolveRange` from `@kn/blocks`' index; kn-billing was not checked. **Confidence:** VERIFIED (no caller in this repo).

### D. One condition editor — MERGE

Three editors of "field, comparison, value" on the web (VERIFIED by reading each):

| Editor | Where | Shape |
|---|---|---|
| The list's | core model `record_list_views.rs:3255–3290` (`filterBuilder`: fields, operators with labels, rows), drawn by `FilterBuilderPanel` (`list/RecordListNode.tsx:592`) | flat, all ANDed; operators from the field type's metadata |
| The standalone `FilterBuilder` | `list/FilterBuilder.tsx` 509 + `query.ts` + `relative.ts`; used by `schema-form/FieldRefControls.tsx:83` and stories | flat; same words; its own state |
| The report builder's | `report-builder/Filters.tsx` 647 + `filters.ts` 376 | groups of all or any to depth 3, values the reader is asked for; operators from a hardcoded table (`filters.ts:107–127`) |

**What really differs:** groups and asked values are real and only the report has them. The operator table is an accident: the report's card fields carry a `type`, and the table maps type to comparisons in code, which rule 1 says is data. p8/40 unified `FieldBinder`, `FormulaEditor` and `FilterBuilder` once; the report builder did not join.
**Mechanism.** The report's editor is the superset. Give it `maxDepth` and an "ask the reader" switch as props, read comparisons from the field type as the list does, and use it where the standalone `FilterBuilder` is used. The core's list model stays (it serves Apple too).
**Removes** ≈600–800 (the standalone editor's state and most of `query.ts`; estimate). **Not checked:** setup's two further condition editors (`documents/editors.tsx`, `form-templates/Rules.tsx`), which belong to the documents reviewer. **Confidence:** LIKELY.

### E. A cron in words, once — MERGE

Three parsers (section 2, case 2). The server already validates the cron and knows the zone. **Mechanism:** the schedule resource serves `whenText` (or the core's `report_sent.rs` wording grows from a rhythm name to the full sentence and both clients read it). The web form keeps `cronOf` (choices to a cron, ≈60 lines), which is input, not wording. **Removes** ≈170 of `cron.ts`, ≈80 of `scheduleWords.ts`; **adds** ≈80 in one place. The CLI's copy exists for a safety reason (its header: words "built from the request `kelta approve` sends, never from the agent's note"), so the CLI must get the words from the platform's answer to its own request, not from the agent. **Confidence:** VERIFIED for the copies; LIKELY for the design.

### G. Block dispatch: one registration per block — MERGE

`kn-ui-core/…/models/blocks.rs` (522 lines) is ten hand-kept `match key` tables: `has_reads` :19, `block_model` :84, `restarts` :143, `start` :200, `answered` :241, `resume` :296, `changed` :327, `fired` :349, `picked` :371, `event` :410. A new block adds an arm to each that applies; a forgotten arm falls into `_ => {}` and fails silently. The functions' signatures differ by accident (some take `props`, some do not), which is what blocks a table.
**Mechanism:** each module exports one `Block` value (key, flags, function pointers); `blocks.rs` holds a list. Net lines about equal; **edits per new block drop from up to 10 to 1**. Effort S, risk low (the fixtures cover every key). **Confidence:** VERIFIED.

### H. The catalog chain — stop committing the copies

One descriptor edit regenerates, and commits, all of: `blocks/catalog.json` 14,013, `ui/catalog.json` 2,828, `kn-shell/catalog/components.json` 25,297, `kn-protocol/ui/mcp-view/catalog.json` 5,592, its byte-for-byte copy `mcp-view/built/catalog.json` 5,592, and `core-catalog.json` 5,655. The reporting commits carried ≈1,900 such lines. This extends first-pass finding 9. **Keep** the descriptors (hand-written, the one source for props) and one built catalog where a consumer reads it from git (kn-apple links `compiled.json`; kn-core seeds the `components` records). **Confidence:** VERIFIED for sizes; LIKELY for which copies a consumer needs in git.

### F and I (small)

- **F.** Put each mark's two ends (`from`, `to`, in value units, no pixels) in `kn.chart`'s model; `kn-chart` and Swift both read them. Removes `ChartModel.marks` and keeps Swift Charts. S, VERIFIED.
- **I.** 12 `formatDate`-like functions and 11 "first error detail" helpers are defined across kn-shell, setup and `@kn/blocks`; `Intl.DateTimeFormat` or `toLocale*` is called in 30 files. One helper pair in `@kn/sdk`. Most of these files are the React-only screens of finding A and first-pass findings 5 and 11, so this shrinks as they do. S, VERIFIED for counts.

---

## ALREADY REUSED (credit, with evidence)

- **Chart geometry** moved to Rust once for web, paper and the automatic layout; the TS copy was deleted (`8b2d69ff2`: `chart/layout.ts` −223).
- **The designer stage**: p11/04 moved `StageOverlay` (−404 in setup) and the tree and edit helpers into `blocks/src/design/` (1,092), so the view builder and the report builder share the stage and the undo history (`design/history.ts`).
- **Report places** went through the core and cost each renderer about 360 to 380 lines (table in section 1).
- **`home_reports.rs` reuses `own_setting.rs`** for its own-setting write (7 call sites), as `record_links`, `layout`, `split_view` and the list do.
- **One grid renderer per client for two core engines**: `related-list/LineGrid.tsx` and `LineGridViews.swift` draw both the line grid and the draft grid.
- **Messages have one source**: `blocks/src/messages.ts`; the core's and Apple's catalog is generated from it and linked.
- **Fixtures are stored once** (section 8).
- **kn-mcp and the MCP view** needed nothing per feature.

## KEEP APART (looks redundant, is right)

- **Two renderers of one render tree** (React, SwiftUI), and three appliers of render patches (`store.ts`, `TreeStore.swift` 266, the core's own). This is the necessary price.
- **Sign-in three times**: the shell (`auth/` 2,278: browser PKCE), the CLI (`auth/` ≈1,000: loopback, device), Apple (`Auth/` 2,080: system browser, DPoP, keychain, watch hand-over). Different platforms, different secure storage, all security paths.
- **Host ports**: `HttpPort.swift` 319, `AppleLocale.swift` 392 against `@kn/ui-core`'s `locale.ts`. Each implements the core's trait over its platform.
- **Swift Charts on Apple, SVG paths from `kn-chart` on the web.** Native charts bring the audio graph and system accessibility (`ChartModel.swift:303` `descriptor`). Only the stack arithmetic is shared work (F).
- **`line_grid.rs` (2,764) and `draft_grid.rs` (1,871).** Saved rows written one at a time against drafts saved with their parent. They share `Position`, `can_add`, `cell_editable`, `judge`, `scale_of` and the form's controls; seven more functions have the same names. Merging needs "edit a parent and its lines in one save", which p8/32 deferred on purpose. Read: headers and function lists only, so LIKELY.
- **The view builder's inspector (generic, from `propsSchema`) and the report builder's (`BlockInspector.tsx:77–136`, one case per block, "in the words of the data").** Two audiences. The cost to know: each new report block needs a hand-written case there.
- **The realtime reconnect policy**, in `kn-shell/src/realtime/client.ts:27–51` and `RealtimeSocket.swift:36–38,92` with the same constants (1 s, 30 s, 5 s, close codes 1012 and 4001). It could be a core state machine, but both copies are small and stable, and the web's client also serves non-core React. Leave it until one of them changes.
- **`mcp-view/src/excluded.ts`**: a closed hand list with reasons. It is a security statement, not a catalog copy.
- **Render-model schemas in kn-protocol beside untyped Rust builders.** The schema is the contract (rule 9) and the fixtures hold the Rust to it.

## 3. Places edited to add one block

Measured on `kn.home-reports` (p11/07): 44 files name the key.

**Written by hand (16):**
1. `kn-ui-core/crates/kn-ui-core/src/models/<block>.rs` and its `_tests.rs`
2. `…/models/mod.rs`
3. `…/models/blocks.rs` (up to ten tables; finding G)
4. `kn-protocol/schemas/ui/render-models/kn.<key>.v1.schema.json`
5. `kn-protocol/schemas/ui/view-corpus.v1.json`
6. `kn-protocol/ui/conformance/render/keys/kn.<key>.json` and `models/kn.<key>.json` (inputs written, `expect` recorded)
7. `kn-sdk-web/packages/blocks/src/descriptors/<name>.ts` and `descriptors/index.ts`
8. `blocks/src/<dir>/<Block>.tsx`, its test and story
9. `blocks/src/view-runtime/registry.tsx`
10. `blocks/src/messages.ts`
11. `blocks/src/index.ts`
12. a placement rule twice: `kn-core/crates/core-views/src/definition.rs` and the dead `blocks/src/view-runtime/check.ts`
13. `kn-sdk-web/packages/mcp-view/src/registry.tsx` or `excluded.ts`
14. `kn-apple/Sources/KeltaKit/Render/<X>Views.swift`, the entry in `ComponentViews.swift`, a test
15. `kn-core/metadata/system/records/ui-views.json` (the seeded view that places it)
16. three `CLAUDE.md` files

**Regenerated and committed (14):** `blocks/catalog.json`; `view-runtime/compiled.json`; `view-runtime/messages.json`; `kn-shell/catalog/components.json`; `renderer-web.json`; `kn-apple/catalog/renderer-apple.json`; `kn-protocol/ui/mcp-view/{catalog,core-catalog,core-requests}.json`; `mcp-view/built/{catalog.json,view.html,manifest.json}`; `kn-protocol/packages/protocol/src/index.ts`; `generated/type-names.json`; `schemas/metadata/package.v1.schema.json`; the committed WASM.

Necessary: 1, 4, 6, 7, 8, 9, 10, 14, 15. Removable: the second half of 12 (finding C), most of 3 (G), most of the generated list from git (H and first-pass 9).

**One more repeat of text:** a prop's bounds are in the descriptor (`descriptors/inbox.ts:20–23`, 1 to 20) and again where the core reads it (`models/inbox.rs:37–42`). The server validates props against the descriptor before the core sees them, so the second check is defensive. Not worth a mechanism.

## 4. `@kn/blocks` (the largest TypeScript package)

| Part | Lines |
|---|---:|
| Product (`.ts`, `.tsx`) | 56,443 |
| Tests and `testing/` | 25,690 |
| Stories | 4,729 |
| Descriptors | 8,604 |
| Messages | 4,262 |
| Generated (`catalog.json`, `compiled.json`) | 20,901 |

Product by area: files at the root 16,426 (the React record stack of first-pass finding 1 is most of it: `RecordDetail` 1,251, `JsonSchemaForm` 1,157, `RecordForm` 1,127, `Tree` 1,094, `RecordList` 680, `FieldControl` 624); `report-builder/` 10,034; `list/` 4,100; `view-runtime/` 3,422; `report-schedule/` 3,378; `report/` 2,223; `field-binder/` 1,735; `tree/` 1,568; `formula/` 1,212; `design/` 1,092; `chart/` 996.

**So 24% of the package is the report builder and the schedule screens, and a further ≈9,000 lines are the old React record stack and its twins.**

Internal repeats:
- **Tables and grids**: `list/RecordTable.tsx` 323, `related-list/LineGrid.tsx` 693, `RelatedList.tsx` 392 (old stack), `data-table/DataTable.tsx` 235, `report/Pivot.tsx` 380, `list/ModelBodies.tsx` 799, and the hand-drawn lists of `report-schedule/Lists.tsx` and `Runs.tsx`. The first five each draw a different core model and are right apart; `RelatedList.tsx` goes with first-pass finding 1; the schedule lists go with finding A.
- **Field pickers**: `list/FieldSelect.tsx` 101, `field-binder/FieldPicker.tsx` 329, `report-builder/Sources.tsx` 243 and `Shelves.tsx` 247. The report's pick from a report card (datasets, values, groups), not from a collection's fields, so they are a different job. KEEP APART, LIKELY.
- **Condition editors**: three (finding D).
- **Date inputs**: four files use a bare `type="date"` or `time` input (`defined/DefinedValues.tsx`, `report-builder/Filters.tsx`, `report-schedule/SendPart.tsx`, `WhenPart.tsx`) beside `date-range/DateRangeInput.tsx`. Small.
- **Dialogs**: `AlertDialog` in 9 files, `ConfirmDialog` in 5, `Dialog` in 2. Not a real repeat.
- **Data access**: 16 product files call `useQuery` directly; `report-builder/port.ts` 207 and `report-schedule/port.ts` 204 are two private API clients, each wrapping `api.get`, `api.post` and `api.patch` for its own JSON:API documents.

## 5. kn-shell, setup and module micro-frontends

- **Routing, sign-in and boot are written once**, in kn-shell (`router/` 1,700, `auth/` 2,278, `boot/` 1,910). Setup and modules get them through `@kn/shell-api` (432 lines: `useNavigation`, `usePermissions`, `useRouteTable`, `useWorkspace`). No second router or sign-in was found in setup.
- **Data fetching and error handling are written per screen** wherever a screen is React only: finding A and finding I. That, not routing, is the repeat here.
- First-pass findings 3 (page resolution in three places) and 11 (token and session lists twice) are unchanged on main: neither `WorkspaceManifest.swift` nor `kn-shell/src/pages/blocks.tsx` was touched by the eleven commits.
- No module micro-frontend source is in this repository (kn-billing is out of tree), so that side was not compared.

## 6. kn-apple

| Part | Lines | Share of KeltaKit | Judgement |
|---|---:|---:|---|
| `Render/` (31 files) | 12,151 | 65% | the renderer; required |
| `Auth/` (9) | 2,080 | 11% | native sign-in; KEEP APART |
| `Core/` (6: session, runtime, host, tree store, locale, page parameters) | 1,604 | 9% | the core's host; required |
| `Ports/` (5: HTTP, realtime, device, auth port) | 837 | 4% | thin; the core decides |
| `Wire/` (5: manifest, JSON value, assignments, config, push payload) | 653 | 3% | `WorkspaceManifest.swift` 319 holds the page resolution of first-pass finding 3 |
| Theme, Push, Registry, Views, Accessibility, Workspace, Layout, Feedback | 1,423 | 8% | platform work |
| **KeltaKit** | **18,748** | | |
| `App/` 1,646, watch ≈450, `KeltaKitTesting` 1,674, tests 6,322 | | | |

- **No caching and no offline store**: the manifest is "kept in memory only" (`WorkspaceSession.swift:1–5`). Nothing is duplicated there because nothing is built.
- **Re-implemented core logic found:** page resolution (first pass), chart stack arithmetic (F), the reconnect policy (kept apart). About 500 lines of 18,748.
- **The app is what the design promised: under 3% of it repeats logic.** The Apple gap is coverage, not duplication: 14 modelled keys have no Swift view, and every React-only feature (finding A) is absent.

## 7. kn-cli — see finding B.

## 8. Conformance fixtures

- `kn-protocol/ui/conformance`: 308 files, 433,355 lines; `render/` is 419,733 of them (`render/models` 320,539 in 125 files, `render/keys` 51,379 in 76).
- **Recorded, not hand-written.** A fixture's inputs are written by hand or by a Rust harness (`KN_WRITE_*_FIXTURES=1 … write_fixtures`); each step's `expect` is recorded from the core (`KN_WRITE_CORE_FIXTURES=1`).
- **Stored once.** The web and Apple read the same files through symlinks (`monorepo/symlinks.txt:53–81`). The web replays them on the committed WASM (`ui-core/src/conformance.test.ts`); Apple runs them through the FFI and checks what SwiftUI draws (`RenderSnapshotTests.swift`); Rust runs them natively. No expectation is kept per client.
- **Cost:** they are 17% of the reporting commits' added lines (21,856) and nobody reviews them line by line. That is the price of whole-tree snapshots. KEEP. A cheaper form (recording only the node under test) is possible but I did not measure it.

## First-pass findings: state on main today

Still open, unchanged: 1 (React record stack: every file is still there), 2 (`check.ts` grew from 1,809 to 1,827), 3, 5 (grew: `kn.reporting-setup` and the schedule screens), 6 (`@kn/formula` 985 product), 9, 10 (`mcp-view/src/registry.tsx:85` `PRIMITIVES`), 11. Nothing in the eleven commits closed one of them.

## Not looked at

- The report builder's internals beyond its file list, imports, `Filters`, `filters.ts` and `BlockInspector`'s switch: whether its `store.ts` (801) and the view builder's `store.ts` (736) could share more than the history was not judged.
- The document, form-template and flow editors in setup, and their condition editors.
- `record_list.rs` against `data_table.rs`, and any line-level comparison of `line_grid.rs` with `draft_grid.rs`.
- Most Swift view bodies: I read headers, the chart model, the list selection, the ports and the registries.
- kn-billing and any out-of-tree module's use of `@kn/blocks` exports.
- Accessibility, visual parity between renderers, bundle sizes, performance.
- Whether p11/06's reason for non-collection tables holds (backend).
- Nothing was built, run or tested; "no caller" means grep found none in this repository.
