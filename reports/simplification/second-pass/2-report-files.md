# Second pass, area 2: a report as PDF, Excel and CSV (p11/05, commit dfb94d818)

Read on `origin/main` at 5700f045f. Read only: nothing was built or run. Line counts are `wc -l`; "product" stops at the
first inline `#[cfg(test)]`. Every estimate of lines saved is an estimate from the sizes of the functions named.

## 1. Short answer

The first plan's warning about p11/05 is **half out of date**.

- **"Puts the whole UI core inside the PDF renderer": not built.** The spec was amended before the build (§9 S7, "Measured
  first"). The core runs in kn-core's process, as kn-mcp runs it. The renderer component does not link `kn-ui-core` or
  `kn-chart` (`kn-core/crates/documents-render/Cargo.toml:24-41`), and `monorepo/affects.toml:298` is unchanged for it.
- **"Adds a second layout-to-Typst writer": built.** `documents-render/src/report/` is a second writer beside `compile.rs`.
  It is smaller than the plan feared, and most of it has no counterpart in the first writer (section 3, F1).
- **The advice "convert the page to content blocks for the existing renderer" was followed in shape, not in format.** The
  page is lowered to blocks in kn-core, but to a new block format (`report-render.v1`), not to `document-template.v1`.

What is left to simplify is small next to the 26,600 lines the commit added: one formatter pair (F2), three small copies
(F4, F5, F6), and one build-cost item (F7). Most of the commit is real reuse or new work with no earlier equivalent.

## 2. What the commit is made of

`git show --numstat dfb94d818`: 254 files, 26,587 lines added.

| Kind | Lines added |
|---|---|
| Fixtures: five page examples (6,763) and one render-model conformance file (3,140) | 9,903 |
| Rust, Typst and SQL in product files (inline test modules included) | 8,205 |
| Test files (Rust `tests.rs`, `authz_it`, TS tests, stories) | 3,169 |
| Contracts (schemas, OpenAPI, the notify module package) | 1,912 |
| Generated files, lock file, snapshots | 1,253 |
| Product TypeScript | 816 |
| Acceptance suites | 685 |
| Metadata, settings, docs, spec | 644 |

Product code by place, today (p11/06 and p11/07 added a little on top):

| Place | Lines | Product | What it is |
|---|---|---|---|
| `kn-core/crates/core-report-files/src/` | 4,097 | about 2,760 | the pure part: page, chart marks, locale, workbook, CSV |
| …`chart.rs` + `svg.rs` | 615 | 590 | `kn-chart` geometry to marks; SVG path to steps |
| …`xlsx.rs` | 632 | 632 | the workbook (tests in `xlsx/tests.rs`, 390) |
| …`locale.rs` | 532 | 433 | the UI core's `Locale` on ICU4X |
| …`paper.rs` + `page.rs` | 748 | 610 | opens the page in the core, lowers its tree to blocks |
| …`csv.rs`, `data.rs`, `name.rs`, `lib.rs` | 534 | 377 | CSV, value kinds, file name |
| …`message.rs` (p11/06) | 178 | 113 | figures and the chart picture for a mail |
| …`samples.rs` | 468 | 0 | test reports |
| `documents-render/src/report/` | 1,452 | 1,018 Rust + 98 Typst | the second Typst writer (tests 336) |
| `kn-core/src/reports/{contents,files,filing,mailing,paper}.rs` | 2,457 | about 2,430 | running, storing, serving, mailing, preview |
| `kn-notify/src/attachments.rs` and changes to 12 files | 757 added | | attachments |
| `kn-ui-core/src/models/report_files.rs` | 535 | 532 | the Download menu's model |
| `@kn/blocks` `report-builder/{PdfScreen.tsx,paper.ts,Outline.tsx}` | 588 | 588 | the PDF tab |

## 3. The eight questions

**Q1. How a report becomes a PDF.**
1. `POST /api/report-files` writes a `report_file` row and queues `core.report.file` (`reports/files.rs:271-318`).
2. The job runs the report as its person (`reports/filing.rs:205-262`), through `contents::read`.
3. `core_report_files::Page::open` starts `kn_ui_core::UiCore` with `paper: true`, answers its one run with the finished
   result, and takes the tree (`core-report-files/src/page.rs:56-101`). **The UI core runs in kn-core, not in the sandbox.**
4. `Page::document` lowers that tree to a page document, `report-render.v1`: blocks `heading`, `text`, `notes`, `tiles`,
   `columns`, `table`, `chart`, `break` (`core-report-files/src/paper.rs:60-95, 154-199`). Charts come from
   `kn_chart::geometry` as marks (`chart.rs:37-66`).
5. `filing::draw` sends the document to the renderer's new export `render-report` (`reports/filing.rs:438-517`), on the
   documents' renderer, slots, limits and fonts.
6. In the component, `report/page.rs:168-200` writes Typst source over `report/prelude.typ`; every text is an input.
7. The bytes are sealed and stored in `report_file.content` (`filing.rs:298-300, 357-372`).

**Writers to Typst: two.** `documents-render/src/compile.rs` (1,266 lines, 1,094 product) for `document-template.v1`, and
`documents-render/src/report/` for `report-render.v1`. They share `world.rs`, `inputs`, `load_fonts`, `rasterize`,
`Moment`, the page-number helpers and `missing_glyphs` (`report/mod.rs:15, 50-92`).

**Committed binary.** `kn-core/crates/core-documents/engine/kn-render.wasm`, 38,874,271 bytes. It has changed in 6 commits
since 2026-11-24 (`git log -- …/kn-render.wasm`), once for this slice. Each new version costs between 1.3 and 12.0 MB in
the pack (`git cat-file --batch-check`, `objectsize:disk`); three of the seven blobs are stored whole at about 12 MB.
**This change does not make it rebuild on UI core changes.** It does rebuild for any change to the look of a report on
paper that lives in the component: the prelude, table widths, tile sizes, chart drawing. p11/06's chart picture and mail
figures needed no rebuild (`git log -- documents-render/src` ends at dfb94d818).

**Q2. The 7,100 lines in `kn-protocol/schemas/documents`.** One schema, `report-render.v1.schema.json` (333 lines), and
five pretty-printed example page documents (299, 1,383, 485, 3,176 and 1,420 lines, 148 KB together). No binary as text.
The examples are the vectors between two Cargo workspaces: `core_report_files::paper::tests` checks that the page makes
exactly these files (`paper.rs:402-405`), and `documents_render::report::tests` typesets them (`report/tests.rs:93-109`).
Most of their length is chart path numbers, one per line. Fixtures, correctly placed. Keep.

**Q3. Excel and CSV.** Section 4, F6.

**Q4. By mail.** Section 4, F3.

**Q5. Stored files.** Section 4, F8.

**Q6. The PDF tab and the paper preview.** Section 4, F5.

**Q7. Two document families.** What they share today: the component, the sandbox call, fonts
(`documents::generate::fonts`, `filing.rs:444`), render slots and limits, the time (`generate::now_in`), the sealing key
purpose, the preview turn-taker, the download header (`documents::read::disposition`, `reports/files.rs:42`). What is
written twice:

| Thing | PDF template | Report paper | Size of the copy |
|---|---|---|---|
| Paper names | `document-template.v1` `page.size` (A3, A4, A5, LETTER, LEGAL, custom); `compile.rs:213-221` | `report.v1` `paper.size` (four names); points table `reports/contents.rs:545-552` | about 10 lines and one enum |
| Page, margins, foot, "Page n of m" | `compile.rs:203-262`, footer blocks with `pageNumber`/`pageCount` | `prelude.typ:5-22`, `report/page.rs:177-183` | about 30 lines |
| Rich text | `core-documents/src/shape/rich.rs` (108) and `compile.rs:977-1040` | `paper.rs:344-390`, `report/page.rs:86-127, 262-287`, `prelude.typ:35-47` | about 130 lines (F4) |
| Side-by-side columns | `compile.rs:587-627` | `report/page.rs:311-321`, `prelude.typ:59` | about 15 lines |
| Number, date and money text | `documents-render/src/format.rs` | `core-report-files/src/locale.rs` | 318 and 433 product lines (F2) |
| Table | `compile.rs:496-585`: one row per related record, `auto` widths | `report/table.rs` (262): measured widths, smaller type, parts | not a copy (F1) |

**Q8. Value formatters.** Section 4, F2. No per-format formatter was added for CSV: it uses the list export's. Excel
has number-format codes of its own (`xlsx.rs:233-320`), which is what a typed cell needs. The PDF has none of its own:
it prints the core's texts.

## 4. Findings, by value

### F1. The second Typst writer
**Verdict: KEEP APART.** The plan's F1 ("report paper should reuse the document compiler") should be closed, not carried.

- **Evidence.** `documents-render/src/report/`: `chart.rs` 325, `page.rs` 336, `table.rs` 262, `mod.rs` 95, `prelude.typ`
  98. Against `compile.rs` 1,094 product lines.
- **What is the same.** Page setup and foot, headings, rich paragraphs, columns, a page break: about 150 to 250 lines.
- **What really differs.**
  - `compile.rs` binds a template to a record: field paths, scopes, conditions, formats, a pointer for every placed
    value, and the cell-overflow marks of `extent.rs`. A report's page document is literal text with none of that.
  - `report/chart.rs` draws vector marks. `compile.rs` has no drawing at all; its only picture is an image asset.
  - `report/table.rs` measures every cell with the fonts' advances, steps the type down to 7 pt and splits a wide table
    into parts with the row names repeated (R6). `compile.rs:496` writes `auto` or `fr` columns and lets Typst wrap.
  - Tiles have no template block.
- **Is the difference essential?** Yes for charts, the measured table and tiles (about 700 of the 1,018 lines). Merging
  the rest means either adding three report-only blocks to `document-template.v1`, or rewriting `compile.rs` onto a
  literal page document under the rule that documents come out byte for byte (spec K5). Either costs more than the
  150 to 250 lines it removes, on a security path with a 38.9 MB artifact.
- **Spec's recorded reason.** §9 "Measured first": linking the core into the component broke five of its 66 document
  tests (shared crates, one feature set). That reason is about where the core runs, not about the block format; the spec
  gives no reason for a new block format. The reason above is this review's, from the code.
- **The plan's estimate** of 1,200 to 1,800 avoidable lines was too high: the whole writer is 1,116.
- **Lines:** 0. **Confidence:** VERIFIED (read both writers).

### F2. Two ICU4X value formatters on the server
**Verdict: MERGE**, `value-format.v1` wins. The first plan already said so ("do it with p11/05 R4"); it was not done.

- **Evidence.**
  - `kn-core/crates/documents-render/src/format.rs`: 524 lines, 318 product. Formats the template's own `format`
    (`template.rs:243-330`) inside the component: number, percent, currency, date, time, boolean labels, lists.
  - `kn-core/crates/core-report-files/src/locale.rs`: 532 lines, 433 product. Implements `kn_ui_core::Locale`
    (`locale.rs:405`) for every `value-format.v1` spec, in kn-core. It passes kn-protocol's shared vectors
    `ui/conformance/format/specs.json` with six listed exceptions (`locale.rs:442-449`).
  - Both pin the same ICU4X versions, on purpose (`core-report-files/Cargo.toml:16-19`).
  - The other hosts of the same trait: web `kn-sdk-web/packages/ui-core/src/locale.ts` (217, `Intl`), Apple
    `kn-apple/Sources/KeltaKit/Core/AppleLocale.swift` (392), and the fixture locale. kn-mcp uses the fixture locale
    because it only prefetches reads (`kn-mcp/.../open.rs:1-4, 422`). So `locale.rs` is the first real server formatter.
- **Count of formatters that turn a value into text for a reader:** five. Three are hosts of one contract (web, Apple,
  `locale.rs`), one is the documents' own (`format.rs`), and one is the web blocks' own
  `kn-sdk-web/packages/blocks/src/format/value.ts` (334), which is outside this area. Machine formats are separate and
  right to keep: the export table (`core-api/src/export.rs`), Excel's format codes, the formula crate's canonical text.
- **Spec's recorded reason.** §9 S10: "The documents' formatter is far from the core's `Locale`. A new one in
  `core-report-files`; documents keep theirs." That is a statement of effort, not a reason they must differ.
- **Single mechanism.** Move the formatter out of `core-report-files` into a small crate with no `kn-ui-core`
  dependency (it needs `serde_json::Value` and ICU only; the 10-line trait impl stays behind). The component links it,
  and a template's `format` becomes a `value-format.v1` spec. `format.rs` goes. The PDF template editor's own
  `FormatEditor` can then be replaced by `@kn/blocks` `FormatControls`, as the first plan's formats item said.
- **Capability at risk.** Documents render byte for byte today (K5). Two formatters differ in places (date lengths,
  boolean texts, joined picklists), so `value-format.v1` must gain what the template format has first, and golden
  documents change once. Nothing is in production.
- **Lines (estimate).** Remove about 320 product and 200 test lines of `format.rs`, and later the shell's `FormatEditor`.
  Add about 100 to 150 (mapping, the two or three missing spec members). Net about −350 to −400.
- **Effort M. Risk medium. Security path yes** (`documents-render/`, `core-report-files/`). One component rebuild.
- **Confidence:** LIKELY. Both formatters were read; the feature-unification problem of S9 was not re-tested for a crate
  without `kn-ui-core`.

### F3. Attachments in mail
**Verdict: ALREADY REUSED (one path).**

- **Before this commit** no mail carried a file. `smtp.rs` at 8b2d69ff2 builds `multipart/alternative` only. Generated
  documents and signed forms were never mailed as files, so there was no earlier path to reuse.
- **Now** there is one: the port member `attachments` (`kn-notify/src/attachments.rs:19-30`), parsed once (`:115-157`),
  fetched from core for each attempt (`:176-215`), attached once (`smtp.rs:205-229, 260-275`). p11/06 widened the same
  path with a second kind and a `part`, instead of adding a second path. Credit.
- Core sends through the port as its other senders do (`reports/mailing.rs:145-157`), on `kn-jobs`.
- **Residue.** Two kinds mean two internal routes in core and two client methods over one shared `file()`
  (`kn-notify/src/core_client.rs:1027-1066`). That follows from the two stores of F8, not from the mail path.
- **Confidence:** VERIFIED.

### F4. Rich text is lowered for Typst twice
**Verdict: MERGE**, the documents' path wins.

- **Evidence.** Documents: `core-documents/src/shape/rich.rs` (108) checks a `rich-text.v1` value with `kn-rich-text`,
  keeps `https:` and `mailto:` links and makes `richBlocks`; `compile.rs:977-1040` writes them. Reports:
  `core-report-files/src/paper.rs:344-390` walks the same document as raw JSON into `paragraphs`;
  `report/page.rs:86-127, 262-287` and `prelude.typ:35-47` write those.
- **Difference.** Reports drop links and fake list markers with a two-column grid; documents use Typst's own lists and
  keep safe links. Neither difference is wanted: it is slice order.
- **Single mechanism.** The `text` block of `report-render.v1` carries `richBlocks`, made by `shape::rich::shape` and
  written by the one `rich_blocks`.
- **Lines (estimate).** Remove about 130, add about 30. **Effort S. Risk low.** One component rebuild, so do it with F2.
  **Security path yes.** **Confidence:** VERIFIED.

### F5. The page-picture preview is written three times on the web
**Verdict: MERGE.** Server side is ALREADY REUSED.

- **Server.** `reports/paper.rs` (229) reuses the documents' turn-taker `preview::Running` as a second instance
  (`documents.rs:187-200`), `generate::busy`, `form_documents::render::images` and `filing::draw`. Keeping report
  previews from cancelling document previews is a recorded choice (§9, small points). Good.
- **Web.** Three copies of "wait 600 ms, post, abort the older, show PNG pages":
  - `kn-shell/mfe/setup/src/blocks/documents/Preview.tsx` (212): `PREVIEW_DELAY_MS` `:18`, abort and timer `:147-173`,
    `PageImage` with a PNG-only check `:50-82`.
  - `kn-shell/mfe/setup/src/blocks/form-templates/FormPreview.tsx` (111): its own abort loop `:38-43`, imports `PageImage`.
  - `kn-sdk-web/packages/blocks/src/report-builder/paper.ts:38-187` (class `Paper`) and `PdfScreen.tsx:68-148`.
- **Why a copy.** The report builder is in `@kn/blocks`; the other two are in the shell's setup bundle, which a package
  cannot import.
- **A real difference to fix either way.** `PdfScreen.tsx:136-138` puts the answer's `image` straight into `src`.
  The documents' `PageImage` refuses anything that is not a PNG data URI (`Preview.tsx:50-56`).
- **Single mechanism.** `PageImage` and one preview hook (delay, abort, page turns) in `@kn/ui` or `@kn/blocks`; the
  three screens use them. This also belongs to the first plan's "one editor shell".
- **Lines (estimate).** Remove about 150, add about 80. **Effort S. Risk low. Security path no** (check
  `security-paths.yaml` for the shell files when doing it). **Confidence:** VERIFIED for the three files; the hook's size
  is an estimate.

### F6. CSV and spreadsheet writers
**Verdict: ALREADY REUSED, one trivial MERGE.**

Every writer in the tree (`git grep` for `text/csv`, `csv_cell`, `rust_xlsxwriter`, `spreadsheetml`):

| Writer | Where | Size | Note |
|---|---|---|---|
| List export, CSV and JSON | `kn-core/crates/core-api/src/export.rs` (`csv_cell` `:201`, `csv_line` `:210`, `cells`) | 923, 786 product | the value table `ui/export-values.v1.json` |
| Report CSV | `kn-core/crates/core-report-files/src/csv.rs` | 366, 224 product | calls `core_api::export::{cells, csv_cell, Column}` (`:5, :57, :89`) |
| Bulk job results CSV | `kn-core/crates/kn-core/src/bulk_jobs/results.rs` (`cell` `:65-72`) | 323 | `cell` is a character-for-character copy of `csv_cell` |
| Report workbook | `kn-core/crates/core-report-files/src/xlsx.rs` | 632 | the only XLSX writer |

- Not CSV writers: audit export and org-node export write `ndjson.gz` parts; config export writes files; kn-cli
  `reports export` (206) and the shell only download what the server made; bulk import *reads* CSV and XLSX
  (`bulk_jobs/parse.rs`).
- **Merge:** `bulk_jobs/results.rs:65` should call `core_api::export::csv_cell`. About 8 lines. It predates this commit.
- **Keep apart:** the report CSV's shape (one line per group, no totals, a period as its start) is a report's, not a
  list's. It shares the cell writer and the value table, which is the part that must not drift.
- **Confidence:** VERIFIED.

### F7. kn-core now rebuilds when any block's descriptor or message changes
**Verdict: EXTEND EXISTING (narrow what is embedded).** A build cost, not a line count.

- **Evidence.** `core-report-files/src/lib.rs:30-31` embeds the blocks' whole compiled catalog (81 descriptors, 161 KB)
  and all their messages (2,003 keys, 124 KB) through two symlinks. `monorepo/affects.toml:178-185` therefore maps both
  files to `core-report-files`, so to kn-core and `kn`. The two files changed in 31 and 32 commits in December.
- The page on paper handles ten block kinds and calls the rest unsupported (`paper.rs:188-199`).
- **Single mechanism.** The generator that writes `compiled.json` also writes a report-only catalog and message file
  with those kinds; kn-core embeds that. It changes when a report block changes, not when any block does.
- **Risk.** A block added to report pages but not to the list prints "unsupported"; a test over the report catalog's
  kinds and `paper.rs`'s match closes that.
- **Lines:** about +40. **Effort S. Risk low. Security path yes** (`core-report-files/`).
- **Confidence:** LIKELY. The affected-set rule and change counts are measured; the CI minutes saved were not.

### F8. Where report files are kept
**Verdict: KEEP APART from kn-files and from documents. ALREADY REUSED for sealing, jobs and cleanup.**

- **Store.** `report_file` (`migrations/0452_report_files.sql`): one row per file, bytes sealed in a `bytea`, with the
  node and assignment it was asked at, a 32-byte access fingerprint and `expires_at`.
- **Reuse.** The documents' `Sealer` and key purpose (`form_documents/seal.rs:36`, `filing.rs:298`); the `kn-jobs`
  queue; the existing hourly job `core.reports.retention`, one more statement (`reports/retention.rs:36-38, 67-75`);
  the reports' fingerprint (p11/02 R28); `documents::read::disposition`. No second cleanup job.
- **Who may download.** Only the person it was made for, in person, and only while the fingerprint still matches and
  they still hold `EXPORT_REPORTS` (and `EXPORT_RECORDS` for record rows) (`files.rs:131-163, 540-562`).
- **Why not kn-files.** kn-files serves presigned links to an object store. A link cannot re-check access on each read,
  which R15 requires. **Why not `document`.** A document is kept for good and read by whoever may read its record. Both
  reasons are recorded (§3 "Differences from the plan") and hold.
- **A neighbour to look at with p11/06.** `report_delivery_part` (`migrations/0453_report_schedules.sql:157-170`) is a
  second table of sealed report files with `expires_at`, its own seal purpose (`seal.rs:38`), its own internal route
  (`reports/schedules/files.rs`, 268) and its own sweep statement. p11/05 §9 S27 expected p11/06 to add columns to
  `report_file`; it added a table. The access rules really differ (a schedule's terms and recipients against one
  person), so this is at most a merge of storage. Not read deeply here. **Confidence:** LIKELY.
- **Confidence (main verdict):** VERIFIED.

### F9. Real reuse worth recording in the plan
**Verdict: ALREADY REUSED.**

- The sandbox call is generic: `render_report` is one `impl Export` and a three-line method
  (`core-wasm/src/render.rs`, +85 lines for the request and output records).
- One maker for every report file: p11/06 calls `filing::bytes`, `filing::draw` and `contents::read_all`
  (`reports/schedules/reading.rs:22-23, 228, 495`).
- The Download menu saves through the list export's `egress::SaveRequest` (`kn-ui-core/.../report_files.rs:11`).
- kn-apple needed no change: it draws the menu the core gives it.
- Labels, default layout and period words on paper are the core's (`ReportWords`, `paper.rs`), with a test that the
  page says what the tree says (`paper::tests::same_texts_as_the_tree`).

### F10. Charts are drawn by three renderers
**Verdict: KEEP APART for now.** Recorded so nobody merges it blind.

- `kn-chart` gives geometry. Web draws it in `@kn/blocks` `chart/{Chart,HorizontalBars,Share}.tsx` (841), Apple in
  `ChartViews.swift`, paper in `core-report-files/src/chart.rs` (503), which says it repeats "the web renderer's own
  choices" (`chart.rs:1-3`).
- A single mechanism would be `kn-chart` emitting the finished marks (rectangles, paths, texts), which paper already
  consumes. The web and Apple renderers also need hover, drill and focus, which marks do not carry.
- **Confidence:** GUESS. The web and Apple drawers were measured, not read.

## 5. What the plan should say now

1. **Section 2, the p11/05 row: replace.** The UI core is not in the renderer. The second writer stays (F1). Remove
   p11/05 from "specs to change before anyone builds them" and from the "code never written" total.
2. **Add F2** (one server formatter, `value-format.v1`) to the authoring section, with F4 in the same PR because both
   rebuild the component.
3. **Add F5** to the "one editor shell" work: one page preview for PDF templates, form templates and report paper.
4. **Add F7** to the build and CI items.
5. **Small:** F6's eight-line CSV copy; the paper-size enum could `$ref` the template's (Q7).
6. **Do not plan:** merging the two Typst writers, moving report files to kn-files, or one chart scene.

Net lines from this area, if F2, F4, F5 and F6 are done: about −550 to −600 (estimate).

## 6. Not looked at

- p11/06's schedule, copy and alert code, beyond how it calls this slice's maker and the one table in F8.
- p11/04's builder, and p11/07. The shell's `FormatEditor` and `@kn/blocks` `format/value.ts` (another area).
- The web and Apple chart drawers, beyond their sizes.
- `xlsx.rs` line by line: outlined and checked for other writers, not reviewed for internal simplification.
- `kn-ui-core` `report_files.rs` beyond its header and its save call.
- Whether Typst tags the PDF as R7 asks; any rendered output. Nothing was built or run.
- Whether a formatter crate without `kn-ui-core` avoids the feature clash that §9 S9 found.
- CI time actually spent on the wider affected set of F7.
