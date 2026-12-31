# P11.04 — Report builder: data, layout, chart kinds, versions

> **Status:** 🟡 Approved by Craig for building once p11/03 is merged, 2026-12-30. Not built. The reviewer bot has not read it yet. §5 Q1 and Q2 are built as recommended unless Craig says otherwise.
> **Plan:** [`README.md`](README.md) §4, §9 and slice R3. It is built after R4 (plan Q7). **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), screens Builder: data and Builder: layout. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`01-report-engine.md`](01-report-engine.md), [`02-reports-and-sharing.md`](02-reports-and-sharing.md) and [`03-ai.md`](03-ai.md) R3 (the source card), all merged; p2/35 (the view builder), p2/43 and p8/36 (charts), p2/46 (the shared UI core), p8/40 (formulas).
> **Security slice, in part:** versions add rows and two reads under `kn-core/src/reports/`, a listed path (p11/01 R46). They are §3 B. The rest is screens and drawing, but it passes through other listed paths: `kn-apple/`, `kn-sdk-web/packages/mcp-view/` with `kn-protocol/ui/mcp-view/` (its built bundle), and `kn-sdk-web/packages/mfe-vite/` (the shared list, R24). Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-ui-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/` (drawing the new chart kinds and `kn.text`), `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** today's Kelta has a report form with fields, groupings and a chart type. Its job is kept (K1); its shape is not.
> **Source checked:** kn-dev `main` at `e49a5b55f`, by reading. Nothing was run. R1, R2 and R4 are not merged, so what this spec says about them comes from their specs.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. "The engine" is p11/01; "the reports spec" is p11/02; "the AI spec" is p11/03.

## 0. Why

After R4 a person can ask for a report, but cannot take hold of it. Whoever wants the second column gone, a different month
range or a bar in place of a line has to say so in words. This slice gives them the report itself: what is in it (Data) and
how it is laid out (Layout), always drawn with their own figures.

### What exists and is reused

| Need | Already there | Note |
|---|---|---|
| What a collection offers this person | the source card, AI spec R3 | The builder shows this and nothing else |
| Whether a definition is right | `POST /api/report-checks` (p11/01 R19) | The builder has no rules of its own |
| Figures while editing | `POST /api/report-previews` (p11/01 R24) | |
| Drawing a page that is not saved | `{reportPage: {draft}}` of the shared core (AI spec R41) | R19 here adds an open definition |
| Selecting, dragging and dropping blocks on a live page | `kn-shell/mfe/setup/src/blocks/builder/` `StageOverlay.tsx`, `stageBox.ts`, `stageDrop.ts` | In the setup bundle, which a member's pages never load (p2/35 R22). R24 moves it |
| Undo, and a draft that survives a reload | `…/flows/draft.ts` | The pattern, for R4 |
| Chart shapes | `@kn/blocks` `chart/layout.ts`, `HorizontalBars.tsx`: pixels in TypeScript | Paper cannot use it (R31) |

### Terms

- **Data set**: one entry of `datasets`, by its title.
- **Shelf**: one of the rows Values, Rows, Columns, Filters and Compare; a **chip** is one entry on it.
- **Automatic layout**: the page the core makes when `layout` is absent (reports spec R24).

## 1. Scope

Inventory rows: new `core.reports.builder` and `core.reports.versions`; `shell.chart` gains the new kinds.

This slice delivers the builder's two screens, versions of a report, three chart kinds (100% stacked, share, scatter), a
reference line, a text block, and chart geometry in Rust.

Black-box suites: `acceptance/api/tests/reports/versions.spec.ts`,
`acceptance/ui-runtime/tests/{report-builder-data,report-builder-layout}.spec.ts` (`forSlice('p11/04')`), new cases in
`charts.spec.ts`. No earlier suite moves.

Out of scope: the PDF screen, page breaks and paper size (R5); "Report on this list", templates, "Save as metric" and a report on
another page (R7); building on Apple or on a phone; images; fiscal periods.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A person can choose a collection, its columns, filters, grouping, order and a chart, and save the result by name. | `kelta-io/kelta` report form (the job only) |
| K2 | Nothing in the builder shows a name, a value or a count its person could not see elsewhere. | p11/01 R21, R22, R30 |
| K3 | The checker is the only judge of a definition. | p11/01 R20 |
| K4 | Every chart drawn today is drawn the same after the geometry moves, to a hundredth of a pixel. | `chart/layout.ts`; `HorizontalBars.tsx` |
| K5 | The view builder in Setup works as before. | p2/35, its tests and `view-builder` suites |
| K6 | A member's ordinary pages load nothing of the builder. | p2/35 R22; kn-shell B5 |

## 3. Deliberate changes

Copy is message keys with the words below. Layout, spacing and states follow the canvas.

### A. Opening, saving, leaving

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **Two addresses**: `/app/reports/new` (route `core.app.report-new`) and `/app/reports/:id/edit` (`core.app.report-edit`), seeded views over one block, `kn.report-builder`. Both need `CREATE_REPORTS`. **New report** is on the library; **Edit** is on a report for whoever may change it (reports spec R10). An editor from whom the definition is withheld (R25 there) sees Edit off, with "This report uses fields you can't see, so you can't edit it." Someone who may only open it has **Save a copy**, as before. | yes | |
| R2 | **Starting.** New report asks "What is it about?": one search over the collections and metrics the person may use, from `GET /api/report-sources` (`{name, label, description, metrics}`; needs `CREATE_REPORTS`; collections with nothing to report on are left out). The source card gains `start`, a definition made by `core_reporting::start`: a count, by month of the default date field over this year if there is one. For a metric it is the metric, the same way. `?collection=`, `?metric=` and `?draft=` (an AI draft of the person) skip the question. | yes | A first screen with a figure on it teaches more than an empty one |
| R3 | **Saving is a button.** The header says "Not saved yet", "Unsaved changes" or "Saved 14:02". **Save** (also Cmd or Ctrl+S) sends one write with `If-Match`; the first asks for a title and makes a private report. A report others can open has a line beside the button: "Saving changes it for everyone who can open it." A definition with an error cannot be saved; the button's text says how many problems there are and opens the first. If someone else saved meanwhile, `RecordConflictDialog` offers theirs, or a copy of mine; nothing is overwritten. | yes, unlike the canvas | §5 Q1 |
| R4 | **Undo, and the draft.** Undo and redo cover the whole definition, 100 steps, by button and key; typing joins into one step after 400 ms. The unsaved definition is kept in the tab (`sessionStorage`, by workspace, report and user, as the flow designer does), offered back after a reload, and cleared by Save and Discard. Leaving with changes asks first. | yes | |
| R5 | **Change with AI** opens Ask (AI spec R41) with the current definition, saved or not; its answer comes back as one step that Undo reverts. **Edit in builder** on a draft in Ask opens R1's first address with `?draft=`. Neither button is there when Ask is off. | yes | The canvas |

### B. Versions

| # | Rule | Visible? | Why |
|---|---|---|---|
| R6 | **Each save that changes the title, description or definition keeps a version**: a row of `report_version`, `{report, number, title, description, definition, savedBy, savedAt}`, written in the save's own transaction, whatever wrote it (the page, an assistant, a plan). The newest `reports.versions.max-per-report` (50; platform, tier, tenant) are kept. | yes | Plan §4 |
| R7 | **`GET /api/report-versions?filter[report]=`** lists them without their definitions, and `GET /api/report-versions/{id}` serves one. An owned report's are its owner's alone; a workspace report's are for holders of `PUBLISH_REPORTS` at the root binding. Anyone else gets `404`, an `edit` person and an administrator included. A definition with something hidden from the caller is withheld as in R25 of the reports spec. There is no generic route, history, export or search over these rows. A workspace report, being configuration, also keeps its ordinary metadata history (p2/30) as before; the builder reads only this. | yes, new read in a guarded path | §5 Q2 |
| R8 | **Only the present version changes hands.** A transfer (reports spec R14) deletes the earlier versions, and its dialog says so. They go too when the report is deleted, and with an anonymized owner's other rows. | yes | An owner may have taken a name out before publishing |
| R9 | **Versions** is a drawer in the builder: who, when, and what changed in words (`core_reporting::explain`, AI spec R23, on both, and only the lines that differ). Choosing one draws it on the page. **Use this version** puts it into the builder as one undoable step; Save makes it the newest. | yes | Restoring is an edit like any other, so it needs no route |

### C. Data

| # | Rule | Visible? | Why |
|---|---|---|---|
| R10 | **What there is** (left): the data set, a search, the collection's metrics, then its fields, with references that open into the target's fields as deep as `reports.max-path-depth`. It is the source card and nothing else; cards of targets are read when opened. A field in use has a check mark. Lists over 200 rows are windowed. | yes | |
| R11 | **Adding.** Click or Enter puts a field where it usually belongs: a metric or an amount on Values (an amount as its sum), a date on Columns by a step that fits the range (`auto`), anything else on Rows. Dragging, or the field's menu ("Add to values, rows, columns, filters"), chooses. A shelf that cannot take a field says why and changes nothing. Chips move by drag or by "Move left", "Move right" and "Move to" in their menu. | yes | Everything a pointer does, a key does |
| R12 | **The shelves** say the definition in words: "Close date by month", "Region from Account", "Stage is Closed won". The words are `explain`'s, so the builder and Ask read the same. | yes | |
| R13 | **A chip's settings** (right). A value: what it measures and, for a metric, its description; the function; its own filter; a label; the format. A key: a label, the date step or number edges, the sort, "Keep: all rows, top 5, 10, 25, 50 or a number", with "Put the rest in Other", and subtotals. Compare: the previous period or the same period last year. | yes | p11/01 R5, R6, R11, R16, R17 |
| R14 | **"Also show"** on a value has the boxes Share of the column, Share of the total, Running total, Change, Change in percent, Rank and Moving average. Each adds its own calculated value beside the first; unchecking takes it away with whatever used it, after saying what that is. | yes, unlike the canvas's choice of one | The original has to stay in the definition, since the calculation refers to it. A block chooses which values it shows (R22) |
| R15 | **Calculated value** opens the shared formula editor with the earlier values as its only names: `FormulaEditor` gains `usedBy: "report-value"`, whose check is `report-checks`. | yes | One formula editor |
| R16 | **Filters** are one group, "All of these" or "Any of these", with nested groups. The operator and the value control follow the field's type. A value can be fixed, relative ("this half", "me", "my part of the organization") or **Ask the reader**, which makes a parameter with the present value as its default. The reader's controls are listed above the filters: label, order, whether they are required. | yes | People do not think of "parameters" |
| R17 | **Totals or a list.** A data set shows Totals, or A list of records (columns, order, how many). Switching keeps the filters and asks before it drops the rest. Data sets are added, renamed, copied and removed from the menu at the top, up to eight. **Combine two data sets** makes a `blend`: which two to four, what they match on (only keys whose types agree are offered), and whether to keep rows found in only one. | yes | p11/01 R14, R15 |
| R18 | **The result is live.** 400 ms after a change the builder sends a check; if it has no error it runs a preview of the open data set only, and drops the one before. The last good figures stay, dimmed, until new ones arrive. If a run takes longer than 3 seconds, or stops for time, runs wait for a **Run** button, and the page says so. Below the result stands what p11/01 says about it: currency, what was hidden, what a total covers. | yes | A builder that hammers a slow query helps nobody |
| R19 | **Problems have a way out.** A problem marks its chip, by the pointer, and is listed in words with its hint. `report-problems.json` gains `fixes` for those with a known answer, and the builder offers them as buttons: "Split by currency" or "Only US dollars" for a mixed amount, "Add a date range" for a comparison without one, "Keep the top 100" for too many groups. A fix is a small list of edits in that file, not code per problem. | yes | Rule 1; a new code can bring its fix with it |

### D. Layout

| # | Rule | Visible? | Why |
|---|---|---|---|
| R20 | **The page itself is the editor.** The core opens `{reportPage: {definition}}`, takes each edit into the open session (p2/35 R35) and draws it as a reader's page, with the builder's marks in a layer above. It runs one preview for all data sets, and again only when the data part changed: moving a block costs no run. | yes | |
| R21 | **Automatic until touched.** A report with no `layout` shows the automatic one, labelled "Arranged automatically". The first change of a block writes it into the definition, and says so once; **Arrange automatically** goes back. From then on a new data set adds its usual block at the end, and removing a data set removes its blocks, as one undoable step that names them. | yes | Most reports never need this screen |
| R22 | **Blocks**: Figure (`kn.stat`), Chart, Table (`kn.data-table`), Pivot, Text, Columns (`kn.grid`), Card, Section and Tabs. Click adds after the selection; drag shows where it will land. A selected block can be moved, copied and deleted, by pointer, by key and in the Outline. Its settings speak of the data, never of paths: which data set, "Across", "One line per", which values, title, height, "When someone clicks a point: show the records behind it, or nothing". The builder writes the paths of the reports spec, R41. | yes | |
| R23 | **The right chart is offered, not imposed.** `suggest` in `kn-ui-core` ranks the kinds for a data set by a fixed list: time on one key, a line; few groups, bars, sideways if labels are long; many groups or two keys and no time, a pivot. The first is marked with its reason ("Line fits best: 6 months, 4 regions"). A kind that cannot draw the data is off, with why. The automatic layout uses the same function. | yes | One opinion, in one place, without a model |
| R24 | **One stage.** The overlay, the measuring and the drop logic move from the setup bundle to `@kn/blocks/design`, a new entry on the shared list that no end-user page imports (`SETUP_ONLY_FACADES` is renamed `LAZY_FACADES` and lists it). The view builder uses it from there with no change in behavior. | no | K5; a second drag and drop would drift |
| R25 | **Desktop and Phone** switch the width of the page. Paper comes with R5. The page's title is edited in place. | yes | |

### E. Charts and text

| # | Rule | Visible? | Why |
|---|---|---|---|
| R26 | **`kn.chart` 1.4.0** adds `stacked: "percent"` (bar and area), `kind: "share"` and `kind: "scatter"`, and `reference`. Nothing in 1.3.0 changes. There is still no chart with two value axes. | yes | Plan §9 |
| R27 | **Share** is a ring of at most six parts, each labelled with its name and percent, the total in the middle. More parts than six become five and "Other", so it draws only values that add up: a count, a sum, or a metric that is one, with no negative. Anything else draws as bars, with the reason under it. | yes | A ring of averages is a false picture |
| R28 | **Scatter** plots one point per row key: a value across, a value up, optionally a color by a second key, at most 500 points; more is said under the chart, and the table has them all. The model gains `xScales`, chosen by the core as the value axis is. | yes | |
| R29 | **Reference line**: a fixed number, or the average of the values drawn, with a label that says which. It is in the chart's description and table. | yes | |
| R30 | **Never by color alone.** Lines keep their dashes. Areas, bars and parts with two or more series get a pattern in forced-colors mode and in print, from one numbered list in `kn-protocol/ui/theme-scale-defaults.json` that R5 also uses. | yes | Plan §9 "Color": two of the palette's neighbours are hard to tell apart |
| R31 | **Geometry in Rust.** A new crate `kn-ui-core/crates/kn-chart` turns a chart's model and a size into plot, ticks, marks and paths, for all kinds. It is pure and depends on nothing of the core, so R5's paper uses it as it is. The web calls it through one function of the WASM, `chartGeometry(model, size)`, and `layout.ts` is deleted. **Apple keeps Swift Charts**, which draws from the same model. | no | Paper and web must show the same picture; Apple's own charts give it touch and voice for free |
| R32 | **Proof that nothing moved.** Before `layout.ts` is deleted, it writes `ui/conformance/chart/geometry.json`: every fixture chart at three sizes. The crate must give the same numbers (K4). The time limit stays p2/43's (8 series of 500 points in under 16 ms, `layout.bench.ts`), now measured with the call into the WASM. | no | |
| R33 | **`kn.text` 1.0.0** draws a `rich-text.v1` document with no data in it: headings, paragraphs, lists, bold, italic and links, edited with the existing rich text editor. It joins the runtime catalog, so any view may use it. | yes | The runtime has no text block today; the reports spec only named one |

### F. The whole

| # | Rule | Visible? | Why |
|---|---|---|---|
| R34 | **Room.** From 1,280 px both side panels stand open; from 1,024 px the right one opens over the page; below that the address says "Building a report needs a wider screen" with a link to the report. New report and Edit are not shown on a phone or in the Apple app. | yes | |
| R35 | **Keyboard and screen reader.** Shelves are lists with roving focus, chips are buttons with a menu, moves are announced, and the result is a table a reader can walk. Both screens pass axe in light and dark, and at 200% zoom. | yes | |
| R36 | **Weight.** `kn.report-builder` is a lazy chunk of `@kn/blocks`, with its state in a pure module that has no DOM and no React (kn-sdk-web's host-free rule). It adds nothing to the end-user walk (B5), and is not in the MCP view app, which does get the new chart kinds and `kn.text`, since it draws saved reports. The core is to stay inside the limit the reports spec sets (R46 there); its growth here has not been measured. | no | K6 |

### Differences from the plan

| Plan or canvas | Here | Why |
|---|---|---|
| "Saved" as you go, with **Done** | a **Save** button | R3, §5 Q1 |
| One "Show as" per value | several "Also show" | R14 |
| "184 opportunities, 0.3 s" over the result | the time only | A preview does not say how many records it read. Add a count to see it |
| Data, Layout, **PDF** | Data and Layout | R5 brings the third |
| Image, Page break and Paper in the palette | not here | R5 for the last two. An image needs a file store for members, which nobody has asked for |
| Filters and AI summary as blocks | the reader's controls and the summary have fixed places at the top | One place to look for them in every report. The summary is a switch in the page's settings (AI spec R29) |
| Chart geometry used by the web, Apple and paper | the web and paper | R31 |
| Start from a list view or a template | R7 | Both start outside the builder |
| R3 needs only R2 | it also needs the source card of R4, which is built before it | R10 |
| R3 is not a security slice | §3 B is | R7 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The reference's report types | They were fixed joins. A path to a related field does the same with no setup | p11/01 R4 |
| Free placement in pixels | A page has to work on a phone and on paper | plan §9 |
| Two value axes | They invite a false comparison | plan §9 |
| Editing by two people at once | `If-Match` catches it; live co-editing exists nowhere in Kelta | R3 |

## 5. Open questions

- **Q1. Save by button, or as you go?** The canvas says "Saved" and "Done", as if every change were kept at once.
  *Recommendation:* a Save button. Others may have the report open, and half an edit is a wrong report for them; and each save is
  a version, which would mean nothing if there were one per keystroke. Nothing is lost on a reload (R4). The alternative is to
  save as you go for private reports only, which is one step less, but makes the same screen behave in two ways.
- **Q2. May someone with edit access see older versions?** *Recommendation:* no, the owner only. An owner may have removed a
  customer's name or a salary limit before sharing, and would not expect the old one to come along. An editor can still undo
  their own work until they leave the page. The alternative is to show editors the versions since they were given access, which is
  more useful in a team and more to explain.

## 6. Test map

Unit tests are in `@kn/blocks` `report-builder/` unless another place is named. "DB" is kn-core's `authz_it::report_versions`. Suites are named in §1.
None is written yet.

| Rule | Test | Where |
|---|---|---|
| K1 | `report-builder-data.spec.ts › from a collection to a saved report` | browser |
| K2, R10 | `report-builder-data.spec.ts › a hidden field is nowhere`; `catalog.test.ts › only the card` | browser, unit |
| K3, R19 | `problems.test.ts › pointer to chip, fixes from the file`; kn-protocol `report-contract.test.mjs › a fix leads to a valid definition` | unit |
| K4, R31, R32 | `kn-chart tests::geometry_conformance`; `layout.bench.ts` | unit |
| K5, R24 | kn-shell `builder/*.test.ts*` and the `view-builder` suites, unchanged | existing suites |
| K6, R36 | `scripts/check-bundles.mjs` (B5) and its failing fixture; the host-free guard (`scripts/guards.test.ts`) | build |
| R1 | `report-builder-data.spec.ts › who sees Edit`, `withheld`; `route-table` snapshot | browser, unit |
| R2 | `core_reporting::start::tests::every_start_is_valid` (property); `report-builder-data.spec.ts › new from a collection, a metric` | unit, browser |
| R3 | `report-builder-data.spec.ts › save, title, conflict`, `an error cannot be saved` | browser |
| R4 | `draft.test.ts › undo depth, joined typing, kept in the tab, cleared`; `report-builder-data.spec.ts › reload offers the draft` | unit, browser |
| R5 | `report-builder-data.spec.ts › change with AI and undo`, `from a draft`, `off` | browser |
| R6 | `versions.spec.ts › one per change, none for a move to a folder`; DB `every_writer_makes_a_version`, `the_oldest_go` | black-box, DB |
| R7 | `versions.spec.ts › owner only`, `an editor and an administrator get 404`, `withheld`; the side-door walk of the reports spec's R23 gains `report-versions` | black-box, DB |
| R8 | `versions.spec.ts › publishing leaves one`; DB `anonymize_deletes_versions` | black-box, DB |
| R9 | `report-builder-data.spec.ts › look at a version, use it, undo` | browser |
| R11, R12 | `model.test.ts › the usual place, refusals, moves`; `Shelves.test.tsx › keyboard`; `explain` text is the server's | unit |
| R13, R14 | `model.test.ts › each setting writes one edit`, `also show adds and removes`; `Inspector.test.tsx` | unit |
| R15 | `formula/FormulaEditor.test.tsx › report-value names and check` | unit |
| R16 | `filters.test.ts › groups, relative values, ask the reader`; `report-builder-data.spec.ts › a reader's control` | unit, browser |
| R17 | `model.test.ts › totals to list, copy, remove, combine`; `report-builder-data.spec.ts › combine two` | unit, browser |
| R18 | `run.test.ts › waits, drops, slows down` (fake clock) | unit |
| R20, R21 | kn-ui-core `report::tests::{definition_input_keeps_the_session, no_run_for_a_move}`; `layout.test.ts › automatic until touched, data set removed` | unit |
| R22 | `report-builder-layout.spec.ts › add, move, set, delete`; `layout.test.ts › every setting writes a valid path` | browser, unit |
| R23 | kn-ui-core `report::suggest::tests::table`; fixtures `ui/conformance/chart/suggest.json` | unit |
| R25, R34 | `report-builder-layout.spec.ts › phone width`, `too narrow` | browser |
| R26, R27, R28, R29 | kn-ui-core `models::chart::tests::{percent, share_needs_additive, scatter_scales, reference}`; render fixtures `chart.*` on web and Apple; `charts.spec.ts` new kinds | unit, browser |
| R30 | the story harness, forced-colors and print baselines | browser |
| R33 | `Text.test.tsx`; render fixture `text` on web and Apple; kn-protocol corpus | unit |
| R35 | the story harness (axe, light, dark, keyboard); `report-builder-layout.spec.ts › 200% zoom` | browser |

## 7. Contracts touched

- New: operations `listReportSources`, `listReportVersions`, `getReportVersion` in `openapi/core/reports.yaml`, all tier `read` and
  without a toolset, so no MCP tool is added (p11/03 R9); `schemas/reporting/report-version.v1`; `kn.text`'s render model;
  `ui/conformance/chart/{geometry,suggest}.json`.
- Changed: `report-source.v1` (`start`); `report-problems.json` (`fixes`); `render-models/kn.chart.v1` (`xScales`, parts,
  reference); `core-input.v1` (`reportPage.definition`); `formula-check.v1`'s `usedBy` is not changed: `report-value` is the
  editor's own and never sent there; `theme-scale-defaults.json` (patterns).
- Migration: one, the next free number: `report_version`, personal by row through `ownerId` (copied and changed with the report's, as
  the shares' is). `report-versions` becomes a reserved collection name.
- `reports.versions.max-per-report` in the settings.

## 8. Docs to update

- `kn-sdk-web/CLAUDE.md` (`report-builder/`, `design`, `kn.text`, `kn.chart` 1.4.0), `kn-ui-core/CLAUDE.md` (`kn-chart`, `report`),
  `kn-shell/CLAUDE.md` (the moved stage), `kn-apple/CLAUDE.md` (the new kinds).
- `kn-core/CLAUDE.md`, `docs/authorization.md` (versions), `docs/runbooks/reports.md`.
- `specs/p2/35-view-builder.md` R22 and R29 (where the stage lives), `specs/p2/43-chart-stat-date-range.md` R22 and R36 (geometry).
- `inventory/features.yaml`, this status line, and the plan's slice table.
