# P11.04 — Report builder: data, layout, chart kinds, versions

> **Status:** 🟡 Approved by Craig for building, 2026-12-30. Built (§9 "What ran" says what ran where); it waits for Craig's review. Q1 and Q2 of §5 are built as recommended. Reviewed against merged `main` (`9f2b65e48`) before any code, 2026-12-31: seven blockers, sixteen smaller findings, all answered in §9, and the rules below are amended to match.
> **Amended by [p8/45](../p8/45-one-authoring-system.md) (2027-01-02):** R4 (the shared edit session; a conflict still offers a copy), R16 (the filter editor is shared, and a field's comparisons come from the server).
> **Plan:** [`README.md`](README.md) §4, §9 and slice R3. It is built after R4 (plan Q7). **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), screens Builder: data and Builder: layout. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`01-report-engine.md`](01-report-engine.md), [`02-reports-and-sharing.md`](02-reports-and-sharing.md) and [`03-ai.md`](03-ai.md) R3 (the source card), all merged; p2/35 (the view builder), p2/43 and p8/36 (charts), p2/46 (the shared UI core), p8/40 (formulas).
> **Security slice, in part:** versions add rows and two reads under `kn-core/src/reports/`, a listed path (p11/01 R46). They are §3 B. The rest is screens and drawing, but it passes through other listed paths: `kn-apple/`, `kn-sdk-web/packages/mcp-view/` with `kn-protocol/ui/mcp-view/` (its built bundle), and `kn-sdk-web/packages/mfe-vite/` (the shared list, R24). Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-ui-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/` (drawing the new chart kinds and `kn.text`), `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** today's Kelta has a report form with fields, groupings and a chart type. Its job is kept (K1); its shape is not.
> **Source checked:** written against `e49a5b55f`, before R1, R2 and R4 were built. Checked again against `9f2b65e48`, with all three merged; §9 says what changed.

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
| Drawing a page that is not saved | `{reportPage: {given: {page, definition}}}` of the shared core (AI spec R7) | The page is the check's. R20 adds edits to the open session |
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
| R1 | **Two addresses**: `/app/reports/new` (route `core.app.report-new`) and `/app/reports/:id/edit` (`core.app.report-edit`), seeded views over one block, `kn.report-builder`. Both need `CREATE_REPORTS`. **New report** is on the library; **Edit** is on a report for whoever may change it (reports spec R10). An editor from whom the definition is withheld (R25 there) sees Edit off, with "This report uses fields you can't see, so you can't edit it"; the page says so with `editWithheld`, so it is told from someone who may only open the report. They have **Save a copy**, as before. The buttons are drawn only where the builder can run: the core draws them when the host names the capability `report-builder`. | yes |  |
| R2 | **Starting.** New report asks "What is it about?": one search over the collections and metrics the person may use, from `GET /api/report-sources` (`{name, label, description, metrics: [{name, label, description}]}`; needs `CREATE_REPORTS`; the collections Ask would be offered, system collections left out; no counts). `GET /api/report-sources/{collection}` gains `start`, a definition made by `core_reporting::start`: a count, by month of the default date field if there is one, over all records: a report that starts filtered leaves records out before anyone asked for it. Each of its metrics gains one too: the metric, the same way, split by currency when its currency is open. `?collection=`, `?metric=` and `?draft=` (an AI draft of the person) skip the question. **`start` is added by the route alone**: `core_reporting::sources::card` and the cards a question sends stay as they are (AI spec R45), and kn-mcp takes it out of `describe_report_format`. | yes | A first screen with a figure on it teaches more than an empty one |
| R3 | **Saving is a button.** The header says "Not saved yet", "Unsaved changes" or "Saved 14:02". **Save** (also Cmd or Ctrl+S) sends one write with `If-Match`; the first asks for a title and makes a private report. A report others can open has a line beside the button: "Saving changes it for everyone who can open it." A definition with an error cannot be saved; the button's text says how many problems there are and opens the first. If the write answers that the report changed, the builder reads it again: when its title, description and definition are what the edit began from (someone moved it to a folder), it saves once more; otherwise a dialog offers theirs, or a copy of mine. Nothing is overwritten. | yes, unlike the canvas | §5 Q1 |
| R4 | **Undo, and the draft.** Undo and redo cover the whole definition, 100 steps, by button and key; typing joins into one step after 400 ms. The unsaved definition is kept in the tab (`sessionStorage`, by workspace, report and user, as the flow designer does), offered back after a reload, and cleared by Save, Discard and signing out. Leaving with changes asks first. | yes |  |
| R5 | **Change with AI** opens a panel in the builder: one question, sent to `POST /api/report-drafts` with the definition as it stands, saved or not. The model's questions back are answered there, and its report comes in as one step that Undo reverts. The person never leaves the page, so nothing is lost and there is no way back to find. **Edit in builder** on a draft in Ask opens `/app/reports/new?draft=`, or `/app/reports/:id/edit?draft=` for a draft that changes a saved report; one no longer served says "This draft is no longer kept. Ask again." Neither button is there when Ask is off. | yes | The canvas has the button; §9 S9 |

### B. Versions

| # | Rule | Visible? | Why |
|---|---|---|---|
| R6 | **Each save that changes the title, description or definition keeps a version**: a row of `report_version`, `{report, number, title, description, definition, savedBy, savedAt}`, written in the save's own transaction, whatever wrote it (the page, an assistant, a plan, a package). The newest `reports.versions.max-per-report` (50; platform, tier, tenant) are kept; a lower number takes effect at a report's next save. The migration gives each report already saved its first version. | yes | Plan §4 |
| R7 | **`GET /api/report-versions?filter[report]=`** lists them, newest first and without their definitions, 50 to a page; the filter is required. `GET /api/report-versions/{id}` serves one. An owned report's are its owner's alone; a workspace report's are for holders of `PUBLISH_REPORTS` at the root binding. Anyone else gets `404`, an `edit` person and an administrator included, and the same `404` answers a report that is not there. **Only the person themself**: a connected app, an assistant or staff acting as them gets `403`, as for a draft. There is no generic route, history, export or search over these rows. A workspace report, being configuration, also keeps its ordinary metadata history (p2/30) as before; the builder reads only this. | yes, new read in a guarded path | §5 Q2 |
| R8 | **Only the present version changes hands.** A transfer of any kind (publish, take back, hand over; reports spec R14) deletes the earlier versions; its dry run and its answer count them (`removedVersions`), and its dialog says so. They go too when the report is deleted, when its owner is anonymized and keeps a shared report, and for the whole workspace when records are erased, since an old filter can name what was erased. | yes | An owner may have taken a name out before publishing |
| R9 | **Versions** is a drawer in the builder: who, when, and what changed in words (`core_reporting::explain`, AI spec R23, on both, and only the lines that differ; the check answers it, R12). Choosing one draws it on the page; one that no longer passes the check is listed with its problems and can still be used and repaired. **Use this version** puts it into the builder as one undoable step; Save makes it the newest. | yes | Restoring is an edit like any other, so it needs no route |

### C. Data

| # | Rule | Visible? | Why |
|---|---|---|---|
| R10 | **What there is** (left): the data set, a search, the collection's metrics, then its fields, with references that open into the target's fields as deep as `reports.max-path-depth`. It is the source card and nothing else; cards of targets are read when opened. A field in use has a check mark. Lists over 200 rows are windowed. | yes | |
| R11 | **Adding.** Click or Enter puts a field where it usually belongs: a metric or an amount on Values (an amount as its sum), a date on Columns by a step that fits the range (`auto`), anything else on Rows. Dragging, or the field's menu ("Add to values, rows, columns, filters"), chooses. A shelf that cannot take a field says why and changes nothing. Chips move by drag or by "Move left", "Move right" and "Move to" in their menu. | yes | Everything a pointer does, a key does |
| R12 | **The shelves** say the definition in words: "Close date by month", "Region from Account", "Stage is Closed won". The words are `explain`'s, so the builder and Ask read the same: a check asked with `forBuilder` answers `reading`, and each of its rows has the `pointer` of the entry it speaks of. | yes |  |
| R13 | **A chip's settings** (right). A value: what it measures and, for a metric, its description; the function; its own filter; a label; the format. A key: a label, the date step or number edges, the sort, "Keep: all rows, top 5, 10, 25, 50 or a number", with "Put the rest in Other", and subtotals. Compare: the previous period or the same period last year. | yes | p11/01 R5, R6, R11, R16, R17 |
| R14 | **"Also show"** on a value has the boxes Share of the column, Share of the total, Running total, Change, Change in percent, Rank and Moving average. Each adds its own calculated value beside the first; unchecking takes it away with whatever used it, after saying what that is. | yes, unlike the canvas's choice of one | The original has to stay in the definition, since the calculation refers to it. A block chooses which values it shows (R22) |
| R15 | **Calculated value** opens the shared formula editor with the earlier values as its only names: `FormulaEditor` gains `usedBy: "report-value"`, whose check is `report-checks`. | yes | One formula editor |
| R16 | **Filters** are one group, "All of these" or "Any of these", with nested groups. The operator and the value control follow the field's type. A value can be fixed, relative ("this half", "me", "my part of the organization") or **Ask the reader**, which makes a parameter with the present value as its default. The reader's controls are listed above the filters: label, order, whether they are required. | yes | People do not think of "parameters" |
| R17 | **Totals or a list.** A data set shows Totals, or A list of records (columns, order, how many). Switching keeps the filters and asks before it drops the rest. Data sets are added, renamed, copied and removed from the menu at the top, up to eight. **Combine two data sets** makes a `blend`: which two to four, what they match on (only keys whose types agree are offered), and whether to keep rows found in only one. | yes | p11/01 R14, R15 |
| R18 | **The result is live.** 400 ms after a change the builder sends a check; if it has no error it runs a preview of the open data set only, and drops the one before. The last good figures stay, dimmed, until new ones arrive. If a run takes longer than 3 seconds by the builder's own clock, or stops for time, runs wait for a **Run** button, and the page says so. Below the result stands what p11/01 says about it: currency, what was hidden, what a total covers. | yes | A builder that hammers a slow query helps nobody |
| R19 | **Problems have a way out.** A problem marks its chip, by the pointer, and is listed in words with its hint. `report-problems.json` gains `fixes` for those with a known answer, and `stops` for a data set with too many groups: "Split by currency" or "Only USD" (the workspace's own currency, `formats.currency.default`; left out when there is none) for a mixed amount, "Add a date range" for a comparison without one, "Keep the top 100" for too many groups. A fix there is a short list of edits from a closed set (`addRow`, `addFilter`, `setLimit`) with names the checker fills in; one it cannot fill is left out. With `forBuilder` the check answers each as RFC 6902 operations on the definition sent, so a client applies any fix without knowing it. `detail` and `hint` keep their texts, which a repair request to the model carries (AI spec R45). | yes | Rule 1; a new code can bring its fix with it |

### D. Layout

| # | Rule | Visible? | Why |
|---|---|---|---|
| R20 | **The page itself is the editor.** The core opens `{reportPage: {given: {page, definition}}}` with the page the check made, and each edit reaches the open session as the new input `reportDefinition {session, page, definition}`. The session keeps the reader's values, the state of blocks that are still there and, when the data part is the same, the figures; the builder's marks are in a layer above. It runs one preview for all data sets, and again only when the data part changed: moving a block costs one check and no run. This is p2/35 R35 for a report's page; the view builder does not use it yet. | yes |  |
| R21 | **Automatic until touched.** A report with no `layout` shows the automatic one, labelled "Arranged automatically". With `forBuilder` the check also answers `blocks`: each data set's automatic blocks as a definition writes them. The first change of a block writes them into the definition, and says so once; **Arrange automatically** goes back. From then on a new data set adds its blocks of that answer at the end, and removing a data set removes its blocks, as one undoable step that names them. | yes | Most reports never need this screen. The page a reader gets is made for them and is never written back |
| R22 | **Blocks**: Figure (`kn.stat`), Chart, Table (`kn.data-table`), Pivot, Text, Columns (`kn.grid`), Card, Section and Tabs. Click adds after the selection; drag shows where it will land. A selected block can be moved, copied and deleted, by pointer, by key and in the Outline. Its settings speak of the data, never of paths: which data set, "Across", "One line per", which values, title, height, and for a chart "When someone clicks a point: show the records behind it, or nothing". The builder writes the paths of the reports spec, R41. | yes |  |
| R23 | **The right chart is offered, not imposed.** `suggest`, a pure function of the crate `kn-chart`, ranks the kinds for a data set by a fixed list: time on one key, a line; few groups, bars, sideways if labels are long; many groups or two keys and no time, a pivot. The first is marked with its reason ("Line fits best: 6 months, 4 regions"). A kind that cannot draw the data is off, with why. The automatic layout asks the same function; it knows the shape of the data and not how many groups there are, and then the answer is what it draws today, so no saved report changes. | yes | One opinion, in one place, without a model |
| R24 | **One stage.** The overlay, the measuring and the drop logic move from the setup bundle to `@kn/blocks/design`, a new entry on the shared list that no end-user page imports (`SETUP_ONLY_FACADES` is renamed `LAZY_FACADES` and lists it). They take what they need of a builder (its nodes, slots, selection and edits) through one interface, which each builder implements. The view builder uses it from there with no change in behavior: its tests keep every assertion, and only their imports may change. | no | K5; a second drag and drop would drift |
| R25 | **Desktop and Phone** switch the width of the page. Paper comes with R5. The page's title is edited in place. | yes | |

### E. Charts and text

| # | Rule | Visible? | Why |
|---|---|---|---|
| R26 | **`kn.chart` 1.4.0** adds `stacked: "percent"` (bar and area), `kind: "share"` and `kind: "scatter"`, `reference`, and `drill` (R22; in a report only: a point opens the records of its row, as a cell of a pivot does; off in a read-only session). Nothing in 1.3.0 changes. There is still no chart with two value axes. | yes | Plan §9 |
| R27 | **Share** is a ring of at most six parts, each labelled with its name and percent, the total in the middle. More parts than six become five and "Other", so it draws only values that add up: a count, a sum, or a metric that is one, with no negative. The server says which do: `additive` on a value's column in a result. Over another source the author vouches for it, and only the sign is checked. Anything else draws as bars, with the reason under it. | yes | A ring of averages is a false picture |
| R28 | **Scatter** plots one point per row key: a value across, a value up, optionally a color by a second key, at most 500 points; more is said under the chart, and the table has them all. The model gains `xScales`, chosen by the core as the value axis is. | yes | |
| R29 | **Reference line**: a fixed number, or the average of the values drawn, with a label that says which. It is in the chart's description and table. | yes | |
| R30 | **Never by color alone.** Lines keep their dashes. Areas, bars and parts with two or more series get a pattern in forced-colors mode and in print, from one numbered list in `kn-protocol/ui/theme-scale-defaults.json` that R5 also uses. | yes | Plan §9 "Color": two of the palette's neighbours are hard to tell apart |
| R31 | **Geometry in Rust.** A new crate `kn-ui-core/crates/kn-chart` turns a chart's model and a size into plot, ticks, marks and paths, for all kinds. It is pure and depends on nothing of the core, so R5's paper uses it as it is. The web calls it through one function of the WASM, `chartGeometry(model, size)`, and `layout.ts` is deleted; the model therefore says which kind is drawn and how it is stacked. Sideways bars stay HTML on the web, whose fractions the same function gives. **Apple keeps Swift Charts**, which draws from the same model. | no | Paper and web must show the same picture; Apple's own charts give it touch and voice for free |
| R32 | **Proof that nothing moved.** Before anything else changed, `layout.ts` and `HorizontalBars.tsx` wrote `ui/conformance/chart/geometry.json`: fifteen charts in five forms at three sizes, and the fractions of sideways bars. The crate must give the same numbers (K4), rounding as JavaScript does. The time limit stays p2/43's (8 series of 500 points in under 16 ms, `chart/geometry.bench.ts`), now measured with the call into the WASM, JSON both ways. | no |  |
| R33 | **`kn.text` 1.0.0** draws a `rich-text.v1` document with no data in it: headings, paragraphs, lists, bold, italic and links, edited with the existing rich text editor. It joins the runtime catalog, so any view may use it, and the blocks a report's page may hold. Links open as the text's links do elsewhere, through the core's URL policy. The builder says beside it that everyone who can open the report reads it. | yes | The runtime has no text block today; the reports spec only named one |

### F. The whole

| # | Rule | Visible? | Why |
|---|---|---|---|
| R34 | **Room.** From 1,280 px both side panels stand open; from 1,024 px the right one opens over the page; below that the address says "Building a report needs a wider screen" with a link to the report. New report and Edit are not shown on a phone or in the Apple app. | yes | |
| R35 | **Keyboard and screen reader.** Shelves are lists with roving focus, chips are buttons with a menu, moves are announced, and the result is a table a reader can walk. Both screens pass axe in light and dark, and at 200% zoom. | yes | |
| R36 | **Weight.** `kn.report-builder` is a lazy chunk of `@kn/blocks`, with its state in a pure module that has no DOM and no React (kn-sdk-web's host-free rule). It adds nothing to the end-user walk (B5), and is not in the MCP view app, which does get the new chart kinds and `kn.text`, since it draws saved reports. The core stays inside the limit the reports spec sets (R46 there); §9 "What ran" has the sizes. | no | K6 |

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

### Settled in the build

What the rules above leave open, as built.

| Rule | As built |
|---|---|
| R1, R34 | The Apple app does not name the capability `report-builder`, so it draws neither button |
| R2 | The reader's refusal is the same for the list and for a card: `403` without `CREATE_REPORTS`. A start the checker would not pass is left out, and choosing that source says so instead of opening an empty report |
| R2, R19 | `erasedAt`, which every collection has, is never the date a new report or "Add a date range" begins with |
| R3 | Save stays enabled while the report has a problem: it leads to the first one and saves nothing |
| R6 | The sum of what is kept is per report; two saves that change nothing about the title, description or definition make no version |
| R7 | A version's id is an opaque string (`minLength` 1, `maxLength` 64) in the contract, as every id of the API is, and not a `uuid`. It has no prefix: nothing stores or links to one |
| R10, R11 | What is on a shelf is found by the key of its entry, never by its place, so a chip keeps its settings while it moves |
| R12, R19 | `reading` is one entry per data set, `{key, title, rows}`, each row with its `pointer`. `blocks` is by data set key. Nothing is added to an answer that did not ask `forBuilder` |
| R19 | The check answers the ways out of every data set and status it knows; the page shows them only beside a run that stopped for that reason |
| R22 | A scatter that lacks one of its two values is a problem of the check, and not an empty picture |
| R26 | `drill` is offered in a report alone: over a view's own source the catalog takes it and the core draws no opener |
| R30 | Patterns are the web's, in forced colors and print. Apple tells series apart by dashes on lines and, where the person asked the system to differentiate without color, by symbols |
| R31 | A point between two gaps is a dot on the web, as it was on Apple; before, the web drew nothing there |
| R31 | Apple uses the core's scales and labels and spaces points in time evenly, as before; the web spaces them by time. Neither changed here |
| R33 | A link in any rich text is underlined, not only when pointed at: it may not be told from its sentence by color alone |
| R35 | After a chip or a block is removed the keys go on from the one beside it, or from the shelf or palette when none is left |
| R15, R36 | The formula editor is a chunk of its own, loaded when a calculated value is opened |
| R36 | The builder is counted in no end-user page, and the sizes are in "What ran" |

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

Unit tests are in `@kn/blocks` `report-builder/` unless another place is named. "DB" is kn-core's `authz_it::reports::{versions,builder}`. Suites are named in §1.

| Rule | Test | Where |
|---|---|---|
| K1 | `report-builder-data.spec.ts › from a collection to a saved report` | browser |
| K2, R10 | `report-builder-data.spec.ts › a hidden field is nowhere`; `catalog.test.ts`; DB `sources_and_starts` | browser, unit, DB |
| K3, R19 | `problems.test.ts`; core-reporting `fixes::tests::a_fix_leads_to_a_valid_definition`; kn-protocol `report-contract.test.mjs` (every fix is an edit the file defines) | unit |
| K4, R31, R32 | `kn-chart tests::geometry_conformance`; `chart/geometry.bench.ts` | unit |
| K5, R24 | kn-shell `builder/*.test.ts*` and the `view-builder` suites, every assertion unchanged | existing suites |
| K6, R36 | `scripts/check-bundles.mjs` (B5) and its failing fixture; the host-free guard (`scripts/guards.test.ts`) | build |
| R1 | `report-builder-data.spec.ts › who sees Edit`; `store.test.ts › opening`; the `route-table` snapshot; the route vectors `ui/conformance/routes/match.json` (`/items/new` beside `/items/:id`) | browser, unit |
| R2 | `core_reporting::start::tests::every_start_is_valid` (property); `core_reporting::ask::quality::replay` and `start_never_reaches_the_model`; `report-builder-data.spec.ts › new from a collection, a metric` | unit, browser |
| R3 | `report-builder-data.spec.ts › save, title, conflict`, `an error cannot be saved` | browser |
| R4 | `draft.test.ts`; `store.test.ts › a kept draft`; `report-builder-data.spec.ts › reload offers the draft` | unit, browser |
| R5 | `report-builder-data.spec.ts › change with AI and undo`, `from a draft`, `off` | browser |
| R6 | `versions.spec.ts › one per change, none for a move to a folder`; DB `versions_are_kept` | black-box, DB |
| R7 | `versions.spec.ts › the owner's alone`; DB `versions_are_the_owners` (an editor and an administrator get `404`, a stand-in `403`), `versions_have_no_side_door` | black-box, DB |
| R8 | `versions.spec.ts › publishing leaves one`; DB `only_the_present_one_goes_on` | black-box, DB |
| R9 | `report-builder-data.spec.ts › look at a version, use it, undo`; `screens.test.tsx › the earlier versions` | browser, unit |
| R11, R12 | `model.test.ts › a click on a field`, `chips`; `Shelves.test.tsx`; `report-builder-data.spec.ts › everything by key`; core-reporting `explain::tests::every_row_points_at_its_part` | unit, browser |
| R13, R14 | `model.test.ts › each setting writes one edit`, `what is worked out from a value`; `Inspector.test.tsx` | unit |
| R15 | `formula/FormulaEditor.test.tsx › report-value`; `screens.test.tsx › a calculated value` | unit |
| R16 | `filters.test.ts`; `Inspector.test.tsx › the filters`; `report-builder-data.spec.ts › a reader's control` | unit, browser |
| R17 | `model.test.ts › data sets`; `DatasetMenu.test.tsx`; `report-builder-data.spec.ts › combine two` | unit, browser |
| R18 | `run.test.ts` (fake clock) | unit |
| R20, R21 | kn-ui-core `models::report_ai_tests::{definition_input_keeps_the_session, no_run_for_a_move}`; `layout.test.ts › a page nobody arranged`, `a page whose data changes`; DB `a_check_for_the_builder` | unit, DB |
| R22 | `report-builder-layout.spec.ts › add, move, set, delete`; `layout.test.ts`, `BlockInspector.test.tsx`; core-reporting `layout::tests::a_scatter_needs_both_its_values` | browser, unit |
| R23 | `kn-chart suggest::tests::table`; core-reporting `layout::tests` (no automatic page moves); fixtures `ui/conformance/chart/suggest.json` | unit |
| R25, R34 | `report-builder-layout.spec.ts › phone width`, `too narrow` | browser |
| R26, R27, R28, R29 | kn-ui-core `models::chart_kinds::tests::{percent, share_needs_additive, a_ring_has_six_parts, scatter_scales, reference}`; the fixture `kn.chart.kinds` on web and Apple; `Chart.test.tsx`; `charts.spec.ts › P11.04 chart kinds` | unit, browser |
| R30 | `Chart.test.tsx › patterns tell series apart where colours may not`; `charts.spec.ts › P11.04 chart kinds` (patterns in forced colors; axe, light and dark). Print was looked at, and has no test of its own | unit, browser |
| R33 | `text/Text.test.tsx`; render fixture `text` on web and Apple; kn-protocol corpus | unit |
| R35 | the story harness (axe, light, dark, keyboard); `report-builder-layout.spec.ts › 200% zoom` | browser |

## 7. Contracts touched

- New: operations `listReportSources`, `listReportVersions`, `getReportVersion` in `openapi/core/reports.yaml`, all tier `read` and
  without a toolset, so no MCP tool is added (p11/03 R9); `schemas/reporting/report-version.v1`; `kn.text`'s render model;
  `ui/conformance/chart/{geometry,suggest}.json`.
- Changed: `report-source.v1` (`start`, the list); `report-problems.json` (`fixes`, `stops`); `report-check.v1` (`forBuilder`;
  `reading`, `blocks`, `stops`, a problem's `fixes`); `report-draft.v1` (a reading row's `pointer`); `report-result.v1` (`additive`);
  `report-page.v1` (`editWithheld`); `report-transfer.v1` (`removedVersions`); `render-models/kn.chart.v1` (what is drawn, `xScales`,
  parts, reference); `core-input.v1` (the input `reportDefinition`); the catalog records of `kn.chart`, `kn.text` and `kn.report-builder`; `formula-check.v1`'s `usedBy` is not changed: `report-value` is the
  editor's own and never sent there; `theme-scale-defaults.json` (patterns).
- Migration: one, the next free number: `report_version`, personal by row through `ownerId` (copied and changed with the report's, as
  the shares' is), with the four policies its neighbours have (`tenant_isolation`, `org_root_write_*`), deleted with its report;
  `saved_by` may be empty and outlives the person. It is in no config tree, and in the lists of tables that hold personal rows.
  `report-versions` becomes a reserved collection name.
- Security paths: `core-reporting/src/start.rs` and the migration join the list; `kn-core/src/reports/` is on it already.
- `reports.versions.max-per-report` in the settings.

## 8. Docs to update

- `kn-sdk-web/CLAUDE.md` (`report-builder/`, `design`, `kn.text`, `kn.chart` 1.4.0), `kn-ui-core/CLAUDE.md` (`kn-chart`, `report`),
  `kn-shell/CLAUDE.md` (the moved stage), `kn-apple/CLAUDE.md` (the new kinds).
- `kn-core/CLAUDE.md`, `docs/authorization.md` (versions), `docs/runbooks/reports.md`.
- `specs/p2/35-view-builder.md` R22 and R29 (where the stage lives), `specs/p2/43-chart-stat-date-range.md` R22 and R36 (geometry).
- `inventory/features.yaml`, this status line, and the plan's slice table.

## 9. Review against the merged code, 2026-12-31

An independent reviewer read this spec against `main` at `9f2b65e48` before any code was written, by reading only. Each finding was
checked before it was answered. "B" blocked the build as the spec stood, "S" should be fixed.

| # | Finding | Answer |
|---|---|---|
| B1 | p2/35 R35, an edit into an open session, is specified and not built | Built here for a report's page, as the input `reportDefinition` (R20) |
| B2 | A definition alone cannot be drawn: only the server makes the page | The session opens with `given: {page, definition}`, the page from the check. No new form of the target (R20) |
| B3 | The page a client gets is a reader's projection and must not be written back; the author's automatic layout is private to the server | The check answers `blocks` (R21) |
| B4 | `suggest` in kn-ui-core cannot serve the automatic layout, which the server makes; and it could redraw every saved report | It lives in `kn-chart`, which both use. Without counts it answers what is drawn today (R23) |
| B5 | `start` on the card would reach the model, and every recorded answer would miss | The route adds it, after the card is made (R2) |
| B6 | `fixes` name fields a problem does not carry; "too many groups" is a status, not a problem | A closed set of edits, filled in by the checker and answered as RFC 6902 operations; `stops` beside `problems` (R19) |
| B7 | Nothing serves `explain` for a definition, and its rows do not say what they speak of | The check answers `reading` with a `pointer` per row (R9, R12) |
| S1 | An app or staff acting as the owner could read old versions | `403`, the rule of a draft (R7) |
| S2 | "Withheld" can never happen to a reader R7 allows | The clause and its test are gone |
| S3 | The list's filter, page and refusals were open | R7 says them |
| S4 | The table's policies were not specified | §7 |
| S5 | A report saved before this slice would lose its state at the first save | The migration writes its first version (R6) |
| S6 | Anonymizing, erasure and the transfer's answer were incomplete | R8 |
| S7 | A client cannot tell why Edit is missing | `editWithheld`, and the capability `report-builder` (R1) |
| S8 | A folder move also changes the ETag; the present dialog has no "a copy of mine" | R3. Ask's own "Save changes" is the AI spec's and stays as it is |
| S9 | Going to Ask and back was undefined | The question is asked in the builder (R5) |
| S10 | Only a pivot's cells open records today | `drill` on `kn.chart` (R22, R26). A figure has no point to click, so not there |
| S11 | The stage reads the setup builder's own store and model | One interface, two builders (R24) |
| S12 | Nothing says whether a value adds up | `additive` (R27) |
| S13 | The kind and stacking are props, not in the model; sideways bars have no pixels; the two languages round differently | R31, R32 |
| S14 | `kn.text` is not among a report's blocks, and a changed hint would reach the model | It joins them; no `hint` or `detail` changes (R19, R33) |
| S15 | The list of sources could be heavy | R2: names, labels and metrics, no card is made |
| S16 | §7, §8 and the security paths were incomplete | Amended |

Small points taken: the run time is the builder's own clock (R18), a lower number of versions waits for the next save (R6), signing
out clears the draft (R4), and a route test keeps `new` from being read as an `:id`. Sizes before this slice: the core's WASM is
4,344,305 bytes raw of 4,718,592 and 1,092,889 of 1,258,291 with brotli; the end-user pages are 1,420,079 of 1,471,208 bytes.

The reviewer did not check R10, R11, R13 to R17, R25, R30, R35, the Apple renderers or the MCP view app's size against the code.

### What ran

| What | Where | Result |
|---|---|---|
| Unit, DB, fixture and browser-story tests of §6 | the implementer's laptop, PostgreSQL 15 | pass |
| The 23 `@p11-04` cases (`acceptance/gate/p11.yaml`: api 4, ui-runtime 19), and the report, chart and view builder cases of earlier slices | a native stack (all services in one host `kn`, the shell's image), 2026-12-31, no retries | pass. The view builder's `publish is one write` timed out once beside another suite and passed three times alone. The stand-in model was not connected, so the api suite's `ask` and `summary` cases were skipped |
| The same cases in a gate run, both topologies | | not run: `p11.yaml` joins the gate when `distribution.yaml` reaches Phase 11 |
| `report-page.spec.ts` "200% zoom" (p11/02) | the same stack | failed twice: it measured the Refresh button's color while it faded in. It waits for the fade now, as its siblings do: 10 of 10 |
| `@kn/*` browser suite: every story against the shell's CSP and axe; the field binder | Chromium on macOS, 2026-12-31 | pass. It found the links of `kn.text` told apart by color alone, and the field picker loaded with the builder; both fixed. The recorded pictures are Linux's and are compared in CI only |
| R4's recorded answers (`ask::quality::replay`) | the unit test | pass, recordings, prompts and questions unchanged; no model was called |
| Both screens by keyboard alone, the chart kinds, patterns in print and forced colors, light and dark | looked at in Chromium | two faults found and fixed: a point between two gaps was not drawn, and the focus was lost after a removal (§3 "Settled in the build") |
| The Apple app | its unit tests on macOS and in an iPhone simulator, Xcode 27.3; the chart kinds and `kn.text` looked at as images its renderer drew on both from the core's fixtures | pass. Never signed in to; VoiceOver and the audio graph not listened to; the UI test targets and the watch did not run |

| Size (R36) | Before | After | Limit |
|---|---|---|---|
| The core's WASM, raw | 4,344,305 | 4,433,116 | 4,718,592 |
| The core's WASM, brotli | 1,092,889 | 1,110,333 | 1,258,291 |
| The end-user pages' scripts | 1,420,079 | 1,427,706 | 1,471,208 |
| The MCP view app, raw | 3,124,641 | 3,186,894 | 5,242,880 |
| The MCP view app, brotli | not measured | 1,856,523 | 2,097,152 |
