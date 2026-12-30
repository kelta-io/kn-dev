# P11.05 — Paper and files: PDF, Excel, CSV, attachments

> **Status:** 🟡 Approved by Craig for building once p11/04 is merged, 2026-12-30. Not built. The reviewer bot has not read it yet. §5 Q1 and Q2 are built as recommended unless Craig says otherwise.
> **Plan:** [`README.md`](README.md) §9 and slice R5. **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), screen The PDF. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`01-report-engine.md`](01-report-engine.md), [`02-reports-and-sharing.md`](02-reports-and-sharing.md), [`03-ai.md`](03-ai.md) and [`04-builder.md`](04-builder.md) (its chart geometry and its builder), all merged; p6/12 and p6/18 (documents and their renderer), p2/46 (the shared UI core), p2/07, p4/07 and p10/13 (notify and its port), p8/26 (the list export).
> **Security slice:** files leave Kelta, are kept for a while, and travel by mail. The build touches `documents-render/`, `core-documents/`, `core-wasm/`, `kn-core/src/reports/` and all of `kn-notify/`, listed paths. Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-ui-core/`, `kn-notify/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/` (one menu item), `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` had CSV and PDF export of a report. The PDF route had no requests in 30 days (`inventory/features.yaml` `analytics.reports`). The job is kept (K1).
> **Source checked:** kn-dev `main` at `e49a5b55f`, by reading. Nothing was run. R1 to R4 are not merged, so what this spec says about them comes from their specs.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. "The engine" is p11/01, "the reports spec" p11/02, "the AI spec" p11/03, "the builder spec" p11/04.

## 0. Why

A report on screen stops at the edge of Kelta. People still print for a meeting, hand a workbook to a colleague in finance, and
load a table into another tool. This slice makes those three files, from the same definition and with the same access as the page.
It also teaches mail to carry a file, which schedules (R6) need.

### What exists and is reused

| Need | Already there | Note |
|---|---|---|
| Typesetting | `kn-core/crates/documents-render`: Typst in a sandbox with no imports, exports `render`, `render-form` and `inspect` | R3 adds one export |
| Formatting numbers and dates by language | its `format.rs`, on ICU4X | It becomes the locale of the shared UI core on paper (R4) |
| The page itself | `kn-ui-core`: models, texts, default layout, one tree for every renderer. `kn-mcp` already runs it on a server (`open.rs`) | R3 |
| Chart shapes | `kn-chart` (builder spec R31) | Pure, so it can be used inside the sandbox |
| Room and turns for renders | `KN_RENDER_SLOTS`, `KN_PREVIEW_SLOTS`, `wasm.render.*` | Shared with documents |
| Sealed bytes with an owner | the reports spec, R28 | R14 follows it |
| Which rows a person may take away | `EXPORT_RECORDS` (p8/26 R21), `ui/export-values.v1.json` | |
| Mail | `kn-notify` `smtp.rs`: HTML with an optional text part. No attachment of any kind | R20 |

### Terms

- **Record rows**: rows of a `records` data set, one per record. **Totals**: rows of a `groups` or `blend` data set.
- **File**: one made file of one report, for one person, in one format.

## 1. Scope

Inventory rows: `analytics.reports` (its export part, the last one open); new `core.reports.files` and `notify.email-attachments`.

This slice delivers a report as PDF, Excel and CSV; the builder's PDF screen; "Email it to me"; and attachments in kn-notify.

Black-box suites: `acceptance/api/tests/reports/files.spec.ts`, `acceptance/api/tests/notify-attachments.spec.ts`,
`acceptance/ui-runtime/tests/report-files.spec.ts` (`forSlice('p11/05')`). No earlier suite moves.

Out of scope: schedules and sending to others (R6), files in flows (R7), PowerPoint and images, a report inside a document template,
printing lists, attachments to mail that a person or module writes.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A person can download a report as a file, with the filters they chose. | `kelta-io/kelta` report export (the job only) |
| K2 | A file holds what its person may see at that moment, and nothing else. | p11/01 K2; p8/26 R21 |
| K3 | Record rows leave Kelta only with `EXPORT_RECORDS`. | p8/26 R21; plan Q6 |
| K4 | No value of a record is ever Typst source, and the renderer reaches nothing. | p6/12 C18, C19 |
| K5 | Documents and form documents are made as before, byte for byte. | p6/12, p6/17, p6/18 tests |
| K6 | Mail with no attachment is sent as before. | `kn-notify` `smtp.rs` tests |

## 3. Deliberate changes

### A. Paper

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`report.v1` gains `paper`**: `{size?, orientation?, breakBefore?}`. `size` is `A4`, `LETTER`, `A3` or `LEGAL`; `orientation` is `portrait` or `landscape`; `breakBefore` lists layout nodes that start a page. What is left out comes from `reports.paper.size` (platform, tier, tenant; `A4`) and portrait. | yes | |
| R2 | **What is on the page**, as drawn on the canvas. Top of page one: the title, the period and the other chosen values in words, the workspace's brand. Every page: a foot with the date and time with its zone, "Data visible to <name>" (§5 Q1), and "Page 1 of 2". What was hidden or refused is said where it would have been, in the words of the reports spec, R36. | yes | A page that is passed on has to explain itself |
| R3 | **The page draws itself.** The renderer component links `kn-ui-core` and `kn-chart`, and gains one export, `render-report`. It opens the report page in the shared core from the definition's page, the finished result and the language, and turns the core's tree into Typst. There is no second reading of a layout, no second default layout and no second choice of labels. All text goes in as data (K4). | no | Plan §15: "two PDF and layout paths drift apart" |
| R4 | **Text is formatted inside the renderer**: its ICU4X formatter becomes the core's `Locale`. It must pass kn-protocol's `ui/conformance/format/specs.json`. A form ICU4X cannot draw in a language is drawn in full ("$6,520,000", not "$6.52M"), never left out; the exceptions are listed in the test. | yes, in rare cases | The same rule on every host |
| R5 | **Screen to paper.** Figures stand up to four across. Two columns stay two, or become one where a block would be narrower than 80 mm. Tabs are printed one after the other under their titles. A block's heading stays with its first lines. Charts are lines, not pictures, with a label for each series and the patterns of the builder spec, R30. Nothing on paper pretends to be a button. | yes | |
| R6 | **Tables** repeat their heading row on every page. One too wide for the page is set smaller, down to 7 pt; still too wide, its columns continue on the next page with the row names repeated. A number is never cut or wrapped. | yes | |
| R7 | **It can be read aloud.** The PDF is tagged: headings, tables with header cells, reading order, the language, and for each chart the sentence the page gives a screen reader. | yes | |
| R8 | **Limits**: `reports.files.max-pages` (100) and the renderer's own fuel, memory and time. Too long is `422 REPORT_FILE_TOO_LARGE` with the limit and the hint to shorten the list or take Excel, never a shorter PDF. A PDF holds at most `reports.max-records` record rows. | yes | p11/01 R38 |
| R9 | **Measured first.** Before anything else is built, the component is built with both crates, and size, compile time, fuel and memory are recorded in `kn-core/docs/documents.md`, as p6/12 C39 did, for a 1-page report, a 20-page one and a 100-page one. It must stay inside today's `wasm.render.*` limits and compile in at most 45 seconds (28.7 today). If not, `render-report` becomes its own component, compiled on first use. | no | The component is already 38 MB, and every process compiles it after start |

### B. Excel and CSV

| # | Rule | Visible? | Why |
|---|---|---|---|
| R10 | **Excel** (`core_reporting::files::xlsx`, on the new dependency `rust_xlsxwriter`): one sheet per data set, named by its title, in the page's shape: row keys on the left, column keys across the top, totals and "Other" where the page has them, the heading frozen. Sheets hold no merged cells and no formulas. A sheet **About** comes last: the report, the person, the time with its zone, the chosen values, what was hidden, and the address of the report. | yes | Numbers first, then where they came from |
| R11 | **Cells are typed.** Numbers are numbers with the value's format, dates are dates, percents are fractions shown as percent, and a money value has its currency in its format. "No access", an empty group and an empty cell read as on the page. A number with more than 15 digits is written as text, because Excel would change it, and About says so. Text is always a text cell, whatever it begins with. | yes | |
| R12 | **CSV** (one data set): one line per group, each row key and column key in a column of its own, then the values. No totals, no subtotals, no title line. Values are written as `ui/export-values.v1.json` says, with its guard against text that begins like a formula. UTF-8 with a byte order mark. | yes | A CSV is for another program; a table with totals in it is counted twice there |
| R13 | **More rows than the screen.** In Excel and CSV a `records` data set has up to `reports.files.max-records` rows (50,000, never above `data-export.max-rows`) instead of `reports.max-records`. Above it the file is refused with the number and the limit. `reports.max-groups` does not change. | yes | |

### C. Making and fetching a file

| # | Rule | Visible? | Why |
|---|---|---|---|
| R14 | **`POST /api/report-files`** `{report, format: pdf\|xlsx\|csv, dataset?, parameters?, timeZone?, mode?, emailMe?}` runs the saved report as the caller, once, and makes the file. `mode: live` answers `201`; `mode: background` answers `202` and queues `core.report.file`, which runs as the reports spec's R27 does. The run is logged in `report-runs`. `dataset` is required for CSV when there are several. An unsaved report has no file. | yes | |
| R15 | **Kept a short while.** The bytes are sealed under the documents' key purpose and kept `reports.files.retention-hours` (24). `GET /api/report-files/{id}` and `…/content` answer their person alone, and only while the access fingerprint of the reports spec, R28, still matches; else `409 REPORT_RESULT_OUTDATED`. Others get `404`, administrators too. The person may delete it. An executed erasure deletes them all. | yes | A file already downloaded cannot be called back; one still here can |
| R16 | **`…/content`** answers as a document's file does (p6/12 C26): an attachment, `nosniff`, `no-store`. The name is the report's title and the day, "Bookings by region 2026-12-30.pdf". | yes | |
| R17 | **Who.** `EXPORT_REPORTS` ("Download reports as files"), seeded on the six internal profiles that hold `CREATE_REPORTS`, not setup grade, not delegation grantable; portal users do not have it. Without `EXPORT_RECORDS`, `records` data sets are left out of every format, the PDF included, and the file says "A list of records was left out. You need permission to export records." If nothing else is in the report, the request is `403` with that reason. | yes | K3; §5 Q2 |
| R18 | **Groups that are records.** A data set grouped by a unique field, or by the root's own display field, is a list in disguise and counts as record rows here, by the rule the AI spec already uses (R31 there). | yes | Otherwise "count by invoice number" walks around K3 |
| R19 | **Limits and log.** `reports.files.max-per-user-per-hour` (30), `reports.files.max-bytes` (10 MiB), `reports.files.max-tenant-bytes` (1 GiB). The audit event `report.exported` has the report, format, data sets, number of rows and whether record rows were in it; no title of a private report, no value and no chosen value. Agents have no access to these routes (`x-kn-agent: never`). | yes | p8/26 R21, R25 |

### D. Attachments in kn-notify

| # | Rule | Visible? | Why |
|---|---|---|---|
| R20 | **`kn-notify.send` version 5**: `notify` gains `attachments`, at most five `{kind, id, name}`. The only `kind` is `report-file`. A caller names a file; it never sends bytes or an address to fetch. | no | No route in Kelta may turn mail into a way to send any file anywhere |
| R21 | **Only core may use it** in this slice. The REST route, modules and flow tools have no such member. Core calls the port through the broker's own function with the caller `kn-core`; the broker has doors only for modules today. | no | |
| R22 | **Fetched when sent.** The worker reads `GET /internal/report-files/{tenantId}/{id}/content?recipient=…` on core's internal listener for each attempt, under `notify.core-call.attachment-timeout-ms` (10,000). Core answers only when the file was made for that recipient. The bytes are never in the queue, the database or a log of kn-notify. | no | The queue holds messages of up to 1 MiB, and a copy there would outlive the file |
| R23 | **All or nothing.** If the file is gone or refused, the mail is not sent and the delivery is `FAILED` `ATTACHMENT_UNAVAILABLE`. If core cannot be reached, it is tried again as any other attempt. | yes | A mail that says "attached" with nothing attached is worse than none |
| R24 | **Size and type.** `notify.email.max-attachment-bytes` (platform, tier, tenant; 7 MiB for all attachments together, before encoding) is beside `notify.message.max-bytes`, which keeps judging the text. Over it, core makes the mail with a link instead (R26). Types are PDF, `.xlsx` and `.csv`; the first two are checked against their first bytes, a CSV for being UTF-8. Names are encoded as RFC 2231 says. | yes | Many mail servers refuse more than 10 MB, and encoding adds a third |
| R25 | **Channels.** Attachments are for `email` alone. The in-app row and the push of the same notice link to the file's page. | yes | |

### E. Screens

| # | Rule | Visible? | Why |
|---|---|---|---|
| R26 | **Email it to me** sends the finished file to the caller's own account address, as the template `report.file_ready` in the category `reports` (new; not mandatory, on for email and in-app). A file over R24 comes as a link to it. The link opens the app and needs a sign-in. | yes | Large files, and phones |
| R27 | **Download** on a report: PDF, Excel, CSV (with the data set when there are several), Email it to me. It uses the values now chosen on the page. If the file takes more than 10 seconds, the page says "Still working. We'll email it to you." and offers to wait instead. The Apple app has only Email it to me, since it cannot save a file yet (p8/26). | yes | |
| R28 | **The builder's PDF tab** (builder spec R25): the pages as pictures, size, orientation, and in the Outline "Start on a new page". `POST /api/report-paper-previews` `{definition, parameters?, pages?}` needs `CREATE_REPORTS`, answers up to three pages as PNG, stores nothing, and takes the turns of document previews (p6/12 C33): 600 ms after a change, the newer one stops the older. | yes | |
| R29 | **The browser's own Print** on a report opens a line, "For a clean copy, download the PDF", and prints the page as it is. | yes | No second paper layout in CSS |
| R30 | **The summary** (AI spec R29) is in the PDF and in About when the report has it on. It is written for the file's own figures under the AI spec's rules, and reuses a stored text when the facts are equal (R37 there). If there is none in time, the file is made without it. | yes | |

### Differences from the plan

| Plan | Here | Why |
|---|---|---|
| `paper` has `repeatHeader` and `footer` | neither | Nobody wants a second page without headings, or a page that does not say whose data it is |
| "One sheet per dataset, plus a sheet naming the filters" | the same, and that sheet is last | People open the file to see the numbers |
| CSV text escaping "same" as Excel | only CSV needs it | R11 writes text cells; the apostrophe would be visible there |
| "The run is the document's owner in place of a record" | report files are not documents | A document is kept for good and read by whoever may read its record. A report file is one person's and lasts a day |
| Attachments are "references to stored files" | references to report files only | R20. Another kind is one more value when something needs it |
| "Attachments above a size setting become a link" | here, not in R6 | R24, R26 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Printing through a browser on the server | A browser is a large thing to run and to keep safe, and Typst is here | p6/12 C2 |
| A password on the file | It is mailed next to the password in practice, and gives a false sense of safety | — |
| Charts in the Excel file | They would be Excel's own, and differ from the page. The numbers are there to chart | R10 |
| Export of a report through MCP | p8/26 decided that agents do not export. An assistant shows the report instead | p8/26 R21 |

## 5. Open questions

- **Q1. Should every page name the person whose data it shows?** *Recommendation:* yes, as the canvas has it. Two people print the
  same report and get different figures; without the name nobody can tell why. It also makes people think before passing it on. The
  alternative is to leave it out on workspace reports, which look cleaner with a customer.
- **Q2. A report that is a list of records cannot be downloaded by ordinary members at first.** That follows from your answer to
  plan Q6: record rows need `EXPORT_RECORDS`, which only System Administrator holds until an admin grants it. *Recommendation:* keep
  it, and say so on the button. The alternative is to let PDF through, which is hard to load into another program, but is still a
  list of customers in an attachment.

## 6. Test map

"DB" is kn-core's `authz_it::report_files`. Suites are named in §1. None is written yet.

| Rule | Test | Where |
|---|---|---|
| K1, R14 | `files.spec.ts › three formats, chosen values, live and background, csv needs a data set` | black-box |
| K2, R15 | `files.spec.ts › mine only, an administrator gets 404, outdated after a field is hidden`; DB `erasure_deletes_files`, `files_expire` | black-box, DB |
| K3, R17, R18 | `files.spec.ts › record rows left out, nothing else is 403, a unique key counts as records`; DB `seeded_profiles` | black-box, DB |
| K4 | `documents_render::report::tests::values_are_never_source` (labels `#panic()`, `$x$`, `*b*`) | component |
| K5 | the component's own suites and vectors, unchanged | component |
| K6 | `kn_notify::smtp::tests`, unchanged | unit |
| R1 | kn-protocol `report-contract.test.mjs`; `check::tests::paper` | unit |
| R2, R5, R6 | `documents_render::report::tests::{head_and_foot, columns, tabs_in_order, wide_table_splits, heading_repeats}`; page pictures of four fixture reports | component |
| R3 | `documents_render::report::tests::same_texts_as_the_tree` (every text of the core's tree is on the page) | component |
| R4 | `ui/conformance/format/specs.json` run by the renderer, with its list of exceptions | component |
| R7 | `documents_render::report::tests::tagged_structure` | component |
| R8 | `files.spec.ts › too long is refused` | black-box |
| R9 | `documents-render-host` `the_report_record`, and the table in `docs/documents.md` | component, by hand |
| R10, R11 | `core_reporting::files::xlsx::tests` (written, read back with `calamine`, compared cell by cell: long numbers, dates, `=1+1` as text) | unit |
| R12 | `core_reporting::files::csv::tests` over `ui/export-values.v1.json` | unit |
| R13 | DB `more_rows_than_the_screen`, `over_the_limit_is_refused` | DB |
| R16 | `files.spec.ts › name and headers` | black-box |
| R19 | `files.spec.ts › hourly limit`; DB `audit_has_no_values`; kn-protocol `jsonapi-lint` | black-box, DB |
| R20, R21 | kn-protocol port vectors; `kn_notify::notifications::ops::tests::attachments_only_from_core`; `core_modules::ports::tests::core_is_a_caller` | unit |
| R22, R23 | `kn_notify::worker::tests::{fetch_per_attempt, gone_fails, unreachable_retries}`; DB `content_only_for_its_recipient` | unit, DB |
| R24 | `kn_notify::smtp::tests::{attachment_parts, names, size, wrong_type}` | unit |
| R25, R26 | `notify-attachments.spec.ts › the mail has the file, the inbox a link, a large one is a link` | black-box |
| R27 | `report-files.spec.ts › the menu, by permission, slow becomes mail` | browser |
| R28 | `report-files.spec.ts › the PDF tab`; DB `a_newer_preview_stops_the_older` | browser, DB |
| R29 | `ReportPage.test.tsx › print line` | unit |
| R30 | `files.spec.ts › with a summary, without one in time` (stand-in model) | black-box |

## 7. Contracts touched

- New: `openapi/core/reports.yaml` `createReportFile`, `getReportFile`, `getReportFileContent`, `deleteReportFile`,
  `createReportPaperPreview`; `openapi/internal/reports.yaml` `getReportFileForDelivery`; `schemas/ports/kn-notify.send.v5`.
- Changed: `report.v1` (`paper`); `wit/kn-render/render.wit` (1.3.0, `render-report`); `event-types.v1.yaml` (`report.exported`);
  `errors.yaml` (`REPORT_FILE_TOO_LARGE`); the notify package (template, category, settings, the port).
- `.github/security-paths.yaml`: `core-reporting/src/files/` (what leaves in a file). The rest is listed already.
- Migration: one, the next free number: `report_file` with its bytes, personal by `user`. A job `core.report-files.retention`.
- New dependency: `rust_xlsxwriter` in `core-reporting`, in the same PR (`deny.toml` checked).

## 8. Docs to update

- `kn-core/docs/documents.md` (the fourth export, the measurements), `docs/runbooks/reports.md`, `docs/authorization.md`.
- `kn-notify/CLAUDE.md` (attachments), `kn-ui-core/CLAUDE.md` (a third native host), `kn-sdk-web/CLAUDE.md`, `kn-shell/CLAUDE.md`.
- `specs/p6/12-documents.md` C17 and C18 (the exports), `specs/p10/13-notification-channels.md` R27 (version 5).
- `inventory/features.yaml`, this status line, and the plan's slice table.
