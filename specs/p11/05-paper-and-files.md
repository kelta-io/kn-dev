# P11.05 — Paper and files: PDF, Excel, CSV, attachments

> **Status:** 🟡 Approved by Craig for building, 2026-12-30. Built (§9 "What ran" says what ran where); it waits for Craig's review. Q1 and Q2 of §5 are built as recommended. Reviewed against merged `main` (`8b2d69ff2`) before any code: five blockers, twenty-seven smaller findings, all answered in §9, and the rules below are amended to match.
> **Amended by [p8/45](../p8/45-one-authoring-system.md) (2027-01-02):** R4 (formatted text on paper has real lists, headings, bold and links; one server formatter).
> **Plan:** [`README.md`](README.md) §9 and slice R5. **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), screen The PDF. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`01-report-engine.md`](01-report-engine.md), [`02-reports-and-sharing.md`](02-reports-and-sharing.md), [`03-ai.md`](03-ai.md) and [`04-builder.md`](04-builder.md) (its chart geometry and its builder), all merged; p6/12 and p6/18 (documents and their renderer), p2/46 (the shared UI core), p2/07, p4/07 and p10/13 (notify and its port), p8/26 (the list export).
> **Security slice:** files leave Kelta, are kept for a while, and travel by mail. The build touches `documents-render/`, `core-documents/`, `core-wasm/`, `kn-core/src/reports/` and all of `kn-notify/`, listed paths, and adds `core-report-files/`, the migration and the two contracts of §7 to the list. Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-ui-core/`, `kn-notify/`, `kn-sdk-web/`, `kn-shell/`, `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` had CSV and PDF export of a report. The PDF route had no requests in 30 days (`inventory/features.yaml` `analytics.reports`). The job is kept (K1).
> **Source checked:** written against `e49a5b55f`, before R1 to R4 were merged. Checked again against `8b2d69ff2`, with all four merged; §9 says what changed.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. "The engine" is p11/01, "the reports spec" p11/02, "the AI spec" p11/03, "the builder spec" p11/04.

## 0. Why

A report on screen stops at the edge of Kelta. People still print for a meeting, hand a workbook to a colleague in finance, and
load a table into another tool. This slice makes those three files, from the same definition and with the same access as the page.
It also teaches mail to carry a file, which schedules (R6) need.

### What exists and is reused

| Need | Already there | Note |
|---|---|---|
| Typesetting | `kn-core/crates/documents-render`: Typst in a sandbox with no imports, exports `render`, `render-form` and `inspect` | R3 adds one export |
| Formatting numbers and dates by language | its `format.rs`, on ICU4X | The same library is the locale of the shared UI core on paper (R4) |
| The page itself | `kn-ui-core`: models, texts, default layout, one tree for every renderer. `kn-mcp` already runs it on a server (`open.rs`) | R3 | **The page draws itself.** `core-report-files` opens the report page in the shared core from the definition's page, the finished result and the language, with `paper: true` in the host's context (every tab's and accordion's content is mounted, and the chosen values are written out). It turns the core's tree and `kn-chart`'s shapes into one page document, kn-protocol `documents/report-render.v1`: headings, rows, tables, paths. The renderer component gains one export, `render-report`, which typesets that document and decides nothing about a report. There is no second reading of a layout, no second default layout and no second choice of labels. All text goes in as data (K4). The core runs in kn-core's process, not in the component (§9 "Measured first"). | no | Plan §15: "two PDF and layout paths drift apart" |
| Chart shapes | `kn-chart` (builder spec R31) | Pure, so a server can use it |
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

Black-box suites: `acceptance/api/tests/reports/files.spec.ts`, `acceptance/automation/tests/notify-attachments.spec.ts`,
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
| R4 | **Text is formatted before the sandbox**, by an ICU4X `Locale` of the shared core in `core-report-files`. It must pass kn-protocol's `ui/conformance/format/specs.json`. A form ICU4X cannot draw in a language is drawn in full ("$6,520,000", not "$6.52M"), never left out; the exceptions are listed in the test. | yes, in rare cases | The same rule on every host |
| R5 | **Screen to paper.** Figures stand up to four across. Two columns stay two, or become one where a block would be narrower than 80 mm. Tabs are printed one after the other under their titles. A block's heading stays with its first lines. Charts are lines, not pictures, with a label for each series and the patterns of the builder spec, R30. Nothing on paper pretends to be a button. | yes | |
| R6 | **Tables** repeat their heading row on every page. One too wide for the page is set smaller, down to 7 pt; still too wide, its columns continue on the next page with the row names repeated. A number is never cut or wrapped. | yes | |
| R7 | **It can be read aloud.** The PDF is tagged: headings, tables with header cells, reading order, the language, and for each chart the sentence the page gives a screen reader. | yes | |
| R8 | **Limits**: `reports.files.max-pages` (100) and the renderer's own fuel, memory and time. Too long is `REPORT_FILE_TOO_LARGE` with what there is too much of, the limit and the hint to shorten the list or take Excel, never a shorter PDF: a file's `problem` (R14), and `422` of a preview. With today's memory limit a PDF ends at about 30,000 table cells, before 100 pages of a wide table. A PDF holds at most `reports.max-records` record rows. | yes | p11/01 R38 |
| R9 | **Measured first.** Size, compile time, fuel and memory are recorded in `kn-core/docs/documents.md`, as p6/12 C39 did, for a 1-page report, a 20-page one and a 100-page one, before anything is built on top. It must stay inside today's `wasm.render.*` limits and compile in at most 45 seconds (28.7 before). With `kn-ui-core` and `kn-chart` linked into the component it did, but documents were no longer made as before (K5), so neither is linked in (§9 "Measured first"). | no | The component is already 38 MB, and every process compiles it after start |

### B. Excel and CSV

| # | Rule | Visible? | Why |
|---|---|---|---|
| R10 | **Excel** (`core_report_files::xlsx`, on the new dependency `rust_xlsxwriter`): one sheet per data set, named by its title, in the page's shape: row keys on the left, column keys across the top, totals and "Other" where the page has them, the heading frozen. Sheets hold no merged cells and no formulas. A sheet **About** comes last: the report, the person, the time with its zone, the chosen values, what was hidden, and the address of the report. | yes | Numbers first, then where they came from |
| R11 | **Cells are typed.** Numbers are numbers with the value's format, dates are dates, percents are fractions shown as percent, and a money value has its currency in its format. "No access", an empty group and an empty cell read as on the page. A number with more than 15 significant digits within the digits it is shown with is written as text, because Excel would change it, and About says so; so is a date before 1900, and a text over 32,767 characters is cut and About says so. A comparison has a column of its own, "<name>, before". Text is always a text cell, whatever it begins with. | yes | |
| R12 | **CSV** (one data set): one line per group, each row key and column key in a column of its own, then the values. No totals, no subtotals, no title line; "Other" keeps its line, since without it the lines do not add up. An amount's currency has a column of its own, `<key>_currency_code`. Equal headings are numbered. Values are written as `ui/export-values.v1.json` says, with its guard against text that begins like a formula; a negative number is a number and has none. UTF-8 with a byte order mark. | yes | A CSV is for another program; a table with totals in it is counted twice there |
| R13 | **More rows than the screen.** In Excel and CSV a `records` data set has up to `reports.files.max-records` rows (50,000, never above `data-export.max-rows`) instead of `reports.max-records`. Above it the file is refused with the number and the limit. `reports.max-groups` does not change. | yes | |

### C. Making and fetching a file

| # | Rule | Visible? | Why |
|---|---|---|---|
| R14 | **`POST /api/report-files`** `{report, format: pdf\|xlsx\|csv, dataset?, parameters?, timeZone?, emailMe?}` answers `202` with the file `queued`. The queue kind `core.report.file` runs the saved report once, as the person who asked, where they worked, with the access they have then, as the reports spec's R27 does, and makes the file. `GET /api/report-files/{id}` says `queued`, `running`, `completed` or `failed` with a `problem`. `PATCH {emailMe}` mails it when it is there, or takes that back while it was not mailed. A finished file's run is in `report-runs`, as a completed background run with no kept result. `dataset` is required for CSV when there are several. An unsaved report has no file. | yes | One way to make a file; a request never holds a renderer's place for minutes |
| R15 | **Kept a short while.** The bytes are sealed under the documents' key purpose and kept `reports.files.retention-hours` (24). `GET /api/report-files/{id}` and `…/content` answer their person alone, and only while the access fingerprint of the reports spec, R28, still matches and they still hold what R17 asks for the file; else `409 REPORT_RESULT_OUTDATED`. Only the person themself: a connected app, an assistant or staff acting as them is `403`. Others get `404`, administrators too. The person may delete it; the empty row stays until its time is over, so the hour of R19 counts it. An executed erasure deletes them all. | yes | A file already downloaded cannot be called back; one still here can |
| R16 | **`…/content`** answers as a document's file does (p6/12 C26): an attachment, `nosniff`, `no-store`. The name is the report's title and the day, "Bookings by region 2026-12-30.pdf". | yes | |
| R17 | **Who.** `EXPORT_REPORTS` ("Download reports as files"), seeded on the six internal profiles that hold `CREATE_REPORTS`, not setup grade, not delegation grantable; portal users do not have it. Without `EXPORT_RECORDS`, `records` data sets are left out of every format, the PDF included, and the file says "A list of records was left out. You need permission to export records." If nothing else is in the report, or in the one data set of a CSV, the request is `403 REPORT_RECORDS_NOT_EXPORTABLE`. Previews (R28) follow the same rule. | yes | K3; §5 Q2 |
| R18 | **Groups that are records.** A data set grouped by a unique field, or by the root's own display field, is a list in disguise and counts as record rows here, by the rule the AI spec already uses (R31 there). | yes | Otherwise "count by invoice number" walks around K3 |
| R19 | **Limits and log.** `reports.files.max-per-user-per-hour` (30), `reports.files.max-bytes` (10 MiB), `reports.files.max-tenant-bytes` (1 GiB; checked when a file is asked for, so files being made at the same time can pass it a little). Past them `429 REPORT_FILE_LIMIT`, `REPORT_FILE_TOO_LARGE` and `409 REPORT_FILE_STORAGE_FULL`. The audit event `report.exported` has the report, the format, the number of data sets and of rows, and whether record rows were in it; no title, no data set's name, no value and no chosen value. Agents have no access to these routes (`x-kn-agent: never`). | yes | p8/26 R21, R25 |

### D. Attachments in kn-notify

| # | Rule | Visible? | Why |
|---|---|---|---|
| R20 | **`kn-notify.send` version 5**: `notify` gains `attachments`, at most five `{kind, id, name}`, for a `recipient` that is a user's id. The only `kind` is `report-file`. A caller names a file; it never sends bytes or an address to fetch. | no | No route in Kelta may turn mail into a way to send any file anywhere |
| R21 | **Only core may use it** in this slice. The REST route, modules and flow tools have no such member. Core calls the port through the broker's own function with the caller `kn-core`; the broker has doors only for modules today. | no | |
| R22 | **Fetched when sent.** The worker reads `GET /internal/report-files/{tenantId}/{id}/content?recipient=…` on core's internal listener for each attempt, under `notify.core-call.attachment-timeout-ms` (10,000). Core rebuilds that person where they asked for the file, and answers only when the file was made for them and R15 would serve it to them now; every refusal is the same `404`. The bytes are never in the queue, the database or a log of kn-notify. | no | The queue holds messages of up to 1 MiB, and a copy there would outlive the file |
| R23 | **All or nothing.** If the file is gone or refused, or is too large or not what its name says, the mail is not sent and the delivery is `FAILED` `ATTACHMENT_UNAVAILABLE`. If core cannot be reached, it is tried again as any other attempt. | yes | A mail that says "attached" with nothing attached is worse than none |
| R24 | **Size and type.** `notify.email.max-attachment-bytes` (platform, tier, tenant; 7 MiB for all attachments together, before encoding) is beside `notify.message.max-bytes`, which keeps judging the text. Over it, core makes the mail with a link instead (R26). Types are PDF, `.xlsx` and `.csv`; the first two are checked against their first bytes, a CSV for being UTF-8. Names are encoded as RFC 2231 says. | yes | Many mail servers refuse more than 10 MB, and encoding adds a third |
| R25 | **Channels.** Attachments are for `email` alone. The in-app row and the push of the same notice link to the report with `?file=<id>`, where a press downloads it. | yes | |

### E. Screens

| # | Rule | Visible? | Why |
|---|---|---|---|
| R26 | **Email it to me** sends the finished PDF to the caller's own account address, as the template `report.file_ready` in the category `reports` (new; not mandatory, on for email and in-app). A file over R24 comes as a link to it. The link opens the app and needs a sign-in. A person who switched this mail off, or whose address is suppressed, gets the in-app notice alone. | yes | Large files, and phones |
| R27 | **Download** on a report: PDF, Excel, CSV (with the data set when there are several), Email it to me. It uses the values now chosen on the page. If the file takes more than 10 seconds, the page says "Still working. We'll email it to you." and offers to wait instead. A host that cannot save a file does not name the capability `save-files`, and its page has Email it to me alone, in the menu of its actions: the Apple app (p8/26). | yes | |
| R28 | **The builder's PDF tab** (builder spec R25): the pages as pictures, size, orientation, and in the Outline "Start on a new page". `POST /api/report-paper-previews` `{definition, parameters?, pages?}` needs `CREATE_REPORTS`, answers up to three pages as PNG, stores nothing, takes a place among live runs, and takes the turns of document previews (p6/12 C33): 600 ms after a change, once the check finds no error, the newer one stops the older. | yes | |
| R29 | **The browser's own Print** on a report opens a line, "For a clean copy, download the PDF", and prints the page as it is. | yes | No second paper layout in CSS |
| R30 | **The summary** (AI spec R29) is in the PDF and in About when the report has it on. It is written for the file's own figures under the AI spec's rules, and reuses a stored text when the facts are equal (R37 there). If there is none within `reports.files.summary-seconds` (30), the file is made without it. | yes | |

### Differences from the plan

| Plan | Here | Why |
|---|---|---|
| `paper` has `repeatHeader` and `footer` | neither | Nobody wants a second page without headings, or a page that does not say whose data it is |
| "One sheet per dataset, plus a sheet naming the filters" | the same, and that sheet is last | People open the file to see the numbers |
| CSV text escaping "same" as Excel | only CSV needs it | R11 writes text cells; the apostrophe would be visible there |
| "The run is the document's owner in place of a record" | report files are not documents | A document is kept for good and read by whoever may read its record. A report file is one person's and lasts a day |
| Attachments are "references to stored files" | references to report files only | R20. Another kind is one more value when something needs it |
| "Attachments above a size setting become a link" | here, not in R6 | R24, R26 |

### Settled in the build

What the rules above leave open, as built.

| Rule | As built |
|---|---|
| R1 | `breakBefore` names blocks of the page's top level. One that names nothing is the warning `REPORT_PAGE_BREAK_UNUSED`; the builder drops a break with its block |
| R2 | The brand is the workspace's name (`ui.brand.name`), not its logo |
| R2 | The renderer's fonts have no Chinese, Japanese, Korean, Arabic or Hebrew letters, as documents have none: a PDF with such text shows empty boxes. Excel and CSV are whole |
| R8 | `of` is `pages`, `records`, `bytes` or `content` (the renderer ran out of its memory, fuel or time) |
| R10 | Sheet names are what Excel takes: 31 characters, no forbidden sign, each once. A table over 16,384 columns is refused. The file's creation date is the run's |
| R11 | A month's key is a date shown as "Mar 2026"; a week, a quarter and a year are text |
| R10 | A column is as wide as its widest number or time is shown, with its currency or unit: Excel shows `####` for one that does not fit |
| R12 | A period in a CSV is its start as its key is written, with the offset of the run's zone: in UTC a month could begin in the one before |
| R14 | A failed file is not in `report-runs`, as a failed live run is not |
| R14 | A file that met a busy database, or permissions still settling, is tried twice more, after 5 and after 10 seconds. Every other failure is final at once |
| R16 | The day is the day in the run's time zone |
| R19 | A person may have `reports.background.max-per-user` files waiting or being made |
| R20 | The name of an attachment is in no log, and it is cleared with the rest when the delivery is over |
| R24 | The files do not count toward `notify.message.max-bytes`. The timeout of an SMTP session (30 s) is the same with a file |
| R26 | The mail's subject does not name the report: a subject is read on a locked phone and by every server on the way |
| R27 | `kn-apple/` has no change: it draws the menu the core gives it, and Email it to me is in that |
| R27 | A page opened by a mail's link says that the file is ready, and downloads it on a press, never by itself. A link to a file that is still being made waits for it and then says the same |
| R28 | "Start on a new page" on a page Kelta arranges makes the layout the author's own, as any change of the layout does. The first block has no such item |
| R29 | The line opens after the browser's dialog closes, is not printed, and can be closed |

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

"DB" is kn-core's `authz_it::reports::files`. Suites are named in §1.

| Rule | Test | Where |
|---|---|---|
| K1, R14 | `files.spec.ts › three formats, chosen values, live and background, csv needs a data set`; DB `a_file_of_a_report` | black-box, DB |
| K2, R15 | `files.spec.ts › mine only, an administrator gets 404, outdated after a field is hidden`; DB `a_file_dies_with_its_access` (the definition, the place, the share, an erasure), `authz_it::reports::runs` (retention and the time of a file) | black-box, DB |
| K3, R17, R18 | `files.spec.ts › record rows left out, nothing else is 403, a unique key counts as records`; DB `lists_need_their_own_permission`, `authz_it::reports::moves::seeded_profiles` | black-box, DB |
| K4 | `documents_render::report::tests` (labels `#panic()`, `$x$`, `*b*`) | component |
| K5 | the component's own suites and vectors, unchanged | component |
| K6 | `kn_notify::smtp::tests`, unchanged | unit |
| R1 | kn-protocol `report-contract.test.mjs`; `core_reporting::model::tests`, `page::tests` | unit |
| R2, R5, R6, R7 | `documents_render::report::tests`; the examples of `report-render.v1`, drawn and looked at | component, by eye |
| R3 | `core_report_files::paper::tests::{same_texts_as_the_tree, the_examples_are_what_the_page_makes}` | unit |
| R4 | `core_report_files::locale::tests::the_shared_format_vectors`, with its list of exceptions | unit |
| R8, R13, R19 | `files.spec.ts › too long is refused`, `› hourly limit`; DB `files_have_limits`; the details of `report.exported` in DB `a_file_of_a_report`; kn-protocol `jsonapi-lint` | black-box, DB |
| R9 | the table in `docs/documents.md` | component, by hand |
| R10, R11 | `core_report_files::xlsx::tests` (written and read back: long numbers, dates, `=1+1` as text) | unit |
| R3, R11, R12 | A period in English and German: `core_report_files::{paper::tests::periods_in_the_readers_words, xlsx::tests::a_period_reads_as_on_the_page, csv::tests::a_period_is_its_start}` | unit |
| R12 | `core_report_files::csv::tests` over `ui/export-values.v1.json` | unit |
| R16 | `files.spec.ts › name and headers`; `core_report_files::name::tests` | black-box, unit |
| R20, R21 | kn-protocol port vectors; `kn_notify::attachments::tests::a_file_is_named_and_nothing_more`, `kn_notify::ports::it::files_are_cores_alone_to_name`; `notify-attachments.spec.ts › nobody attaches a file through the API` | unit, DB, black-box |
| R22, R23 | `kn_notify::worker::tests::files_are_read_for_each_attempt`; DB `a_file_dies_with_its_access` (the internal route) | DB |
| R24 | `kn_notify::smtp::tests::files_are_attached`, `kn_notify::attachments::tests` | unit |
| R25, R26 | `notify-attachments.spec.ts › the mail has the file, the inbox a link, a large one is a link`; DB `a_file_is_mailed_to_its_person` | black-box, DB |
| R27 | `report-files.spec.ts › the menu, by permission, slow becomes mail`, `› a mailed link offers the file, and email only says so`; `kn_ui_core::models::report_files_tests`; `ReportPage.test.tsx`, `ReportPage.core.test.tsx` | browser, unit |
| R28 | `report-files.spec.ts › the PDF tab`; DB `paper_previews`; `documents::preview::tests::a_newer_preview_cancels_the_older` (the same turns); `paper.test.ts`, `PdfScreen.test.tsx` | browser, DB, unit |
| R29 | `ReportPage.test.tsx › print line` | unit |
| R30 | `files.spec.ts › with a summary, without one in time` (stand-in model) | black-box |

## 7. Contracts touched

- New: `openapi/core/reports.yaml` (1.4.0) `createReportFile`, `getReportFile`, `mailReportFile`, `deleteReportFile`,
  `downloadReportFile`, `createReportPaperPreview`; `openapi/internal/reports.yaml`; `schemas/ports/kn-notify.send.v5`;
  `schemas/reporting/report-file.v1`, `report-paper-preview.v1`; `schemas/documents/report-render.v1`.
- Changed: `report.v1` (`paper`); `wit/kn-render/render.wit` (1.3.0, `render-report`); `event-types.v1.yaml` (`report.exported`);
  `errors.yaml` (`REPORT_FILE_TOO_LARGE`, `REPORT_FILE_LIMIT`, `REPORT_FILE_STORAGE_FULL`, `REPORT_RECORDS_NOT_EXPORTABLE`,
  `reportDataset`); `report-problems.json` (`REPORT_PAGE_BREAK_UNUSED`); `ui/core-input.v1` (`paper`, the capability `save-files`);
  the notify package 3.5.0 (template, category, settings, the port).
- `.github/security-paths.yaml`: `core-report-files/`, the migration `0452_report_files.sql`, `openapi/internal/reports.yaml` and
  `kn-notify.send.v5`. The rest is listed already.
- Migrations: kn-core `0452_report_files.sql` (`report_file` with its bytes, personal by its user) and kn-notify `0017_attachments.sql`.
  The hourly job `core.reports.retention` deletes files past their time; there is no second job.
- New dependency: `rust_xlsxwriter` in the new crate `core-report-files` (`deny.toml` checked).
- No new environment variable.

## 8. Docs to update

- `kn-core/docs/documents.md` (the fourth export, the measurements), `docs/runbooks/reports.md`, `docs/authorization.md`.
- `kn-notify/CLAUDE.md` (attachments), `kn-ui-core/CLAUDE.md` (a server as a host, and files), `kn-sdk-web/CLAUDE.md`, `kn-shell/CLAUDE.md`.
- `specs/p6/12-documents.md` C17 and C18 (the exports), `specs/p10/13-notification-channels.md` R27 (version 5).
- `inventory/features.yaml`, this status line, and the plan's slice table.

## 9. Review against the merged code, 2026-12-31

An independent reviewer read this spec against `main` at `8b2d69ff2` before any code was written, by reading only. Each finding was
checked before it was answered. "B" blocked the build as the spec stood, "S" should be fixed.

| # | Finding | Answer |
|---|---|---|
| B1 | The core's tree holds only the open tab, so a test that compares the tree with the page would pass with whole tabs missing | `paper: true` in the host's context: every tab and accordion item is mounted (R3) |
| B2 | The internal route has no person, so it cannot check what R15 asks | The file's row keeps the node and the assignment it was asked at; the person is rebuilt and R15's checks run, and any failure is one `404` (R22) |
| B3 | `recipient` is undefined, kn-notify's worker has no user id, and the natural choice would put a mail address in a URL | It is the user's id. A delivery with files and no user is refused (R20, R22) |
| B4 | A live file does not fit in a request, and the ten-second flow has no operation | `mode` is gone: a job makes every file, the page looks for it, and `PATCH {emailMe}` is the operation (R14) |
| B5 | "The file's page" does not exist | The report's page with `?file=<id>` (R25, R27) |
| S1 | A file outlives the permission to export it | Both permissions are checked on every read (R15) |
| S2 | `x-kn-agent: never` closes no route to a connected app or a stand-in | All of these routes are the person's own (R15) |
| S3 | Previews skip R17 and the limits of live runs | They follow R17 and take a place (R28) |
| S4 | A reference among the chosen values has no name on paper: the block reads it over HTTP | kn-core reads the names as the person first; one they may not read says so |
| S5 | A mail's subject reaches administrators through the mail log, and with it a private title | No title in the subject, no attachment name in the log (§3 "Settled in the build") |
| S6 | Lists that forget a new personal table: sealed columns, erasure, anonymizing, the table lists | Extended, each with its test; the sweep of stored results takes the files too, in place of a second job (§7) |
| S7 | The component's digest would depend on five more crates, so every change to the UI core would need a new component | Nothing is linked in (R3). `affects.toml` is as it was for the component |
| S8 | "Compiled on first use" is not how the engine works: no request waits on a compile | Not needed: there is one component |
| S9 | `serde_json`'s features would change inside the component | They did, with five failing document tests; see "Measured first" |
| S10 | The documents' formatter is far from the core's `Locale` | A new one in `core-report-files`; documents keep theirs. Plurals are never an exception (R4) |
| S11 | The component catalog, the words and the language were not named; the core asks for its run | `core-report-files` embeds the blocks' own compiled catalog and words, the workspace's words replace them, the language is the person's, and the run is answered with the finished result |
| S12 | The brand, the fonts and the patterns | The name; the documents' fonts; the patterns from the theme's scale, embedded (§3 "Settled in the build") |
| S13 | The engine cuts a list and does not refuse it | The maker asks for one row more than the limit and refuses when it comes (R13). A PDF takes `reports.max-records` and says that there is more, as the page does (R8) |
| S14 | The vectors of the list export have no percent, ratio, time bucket, "No access" or currency column | R12 says them; the kinds both have are tested against the vectors |
| S15 | Excel's own limits | R11 and §3 "Settled in the build" |
| S16 | How a file's run appears in `report-runs` | R14 |
| S17 | "In time" cannot hold: a summary is a job of its own, a workspace has two job places, and two files that wait would block both of their summaries | The wait has an end, `reports.files.summary-seconds`; then the file is made without one. Two files at once in one workspace can so lose their summaries, never stop. The AI spec's R30 is amended |
| S18 | The browser may not save this file | The path and its three types join the core's list and the web host's |
| S19 | The permission has more homes than the seed | Extended |
| S20 | Refusals without a code, and which steps are audited | §7. Making a file is audited, since only its own person can fetch or mail it; fetching and mailing are not |
| S21 | Today's limit judges the whole message, not the text | Two limits (R24) |
| S22 | The fetch falls outside the renewal of the delivery's lease, and has no end | It is inside, and stops at the limit |
| S23 | "Gone" and "core is away" are two outcomes | Two: the first ends the delivery, the second is tried again (R23) |
| S24 | "Only core" has to mean the caller `kn-core`; kn-identity is a system caller too, and the flow action shares the input | The caller must be exactly `kn-core` (R21) |
| S25 | "Email it to me" can send nothing | R26 says when. The page does not know it, and still says "We'll email it to you" |
| S26 | §7 left out a kn-notify migration, its version, gate entries and security paths | Amended |
| S27 | R6 needs files made by one person for another, kept longer, and the first chart as a picture | Every row has its own end, and the hour is counted where a person asks, not where a file is made. The other columns, the picture and the next version of the port come with R6, whose rules they serve |

Small points taken: the port is called as kn-core's other senders do; the rule of R18 is now shared (`Sound::records`) and covers the root's
own id, display field and unique fields, so grouping by a unique field of a related record is not caught; a preview of a report does not stop a
preview of a document.

The reviewer did not check whether Typst can tag what R7 needs, p10/13 R27's text, the shell's bundle limits, the builder's seams for a third
screen, what a large mail meets at a workspace's own relay, or the inventory rows.

### Measured first (R9)

`kn-ui-core` and `kn-chart` were linked into the component first, as this spec had it. Size (44.7 MB from 38.5), compile time (23.6 s
beside 23.7) and limits were met, but five of the component's 66 tests of existing documents failed: Typst and the core ask
different features of crates they share, and one build has one set of them. A component of its own would have cost every process a
second compile of Typst. So the core runs in kn-core and the component typesets its page document (R3). The price: the core
reads a tenant's figures in kn-core's process, outside the sandbox. It is first-party Rust without `unsafe`, kn-mcp already runs it
that way, and it is given the run's result and no way to ask for more. The numbers are in `kn-core/docs/documents.md` → Reports on paper.

### What ran

| What | Where | Result |
|---|---|---|
| Unit, DB, fixture and component tests of §6 | the implementer's laptop, PostgreSQL 15 | pass. kn-core's DB tests draw with a stand-in renderer; the real one is used by the component's own tests and by the cases below |
| The 12 `@p11-05` cases (`acceptance/gate/p11.yaml`: api 7, automation 2, ui-runtime 3) | a native stack: every service in one host `kn`, the real renderer, real SMTP to Mailpit, a stand-in model, the shell's image; 2027-01-01 | pass, each suite in one run without retries. An earlier run had two failures: two suites at once under one person met `REPORT_BUSY`, and a workbook gave up after two tries while permissions were settling. The second is why a file now has a third try |
| The 120 report and chart cases of p11/01 to p11/04 in `api` and `ui-runtime` | the same stack | pass, no retries |
| The same cases in a gate run, both topologies | | not run: `p11.yaml` joins the gate when `distribution.yaml` reaches Phase 11 |
| R4's recorded answers (`ask::quality::replay`) | the unit test | pass, recordings unchanged; no model was called |
| Files looked at | PDFs drawn by that stack (two columns with cards and charts, a wide table in landscape, tabs, a five-page list), a workbook, three CSVs, the mail with its attachment | four faults found and fixed: every PDF failed, because the locale reached Typst as `en_US` and not `en-US`; amounts were wider than their Excel columns; a linked file still being made claimed to be on its way by email; and an answer that could not be read left the page waiting |
| The workbook | drawn by macOS Quick Look | its values, number formats and column widths are right there. Never opened in Excel or Numbers |
| The Download menu and the builder's PDF tab | looked at in Chromium, and axe in the cases above | no fault left |
| The PDF with a screen reader, a mail in a real mail program, a workspace's own mail relay, the Apple app's menu item in a signed-in app | | not tried |

| Size | Before | After | Limit |
|---|---|---|---|
| The renderer, raw | 38,632,691 | 38,874,271 | none |
| The core's WASM, raw | 4,433,116 | 4,444,367 | 4,718,592 |
| The core's WASM, brotli | 1,110,333 | 1,124,259 | 1,258,291 |
| The end-user pages' scripts | 1,427,706 | 1,430,354 | 1,471,208 |
| The MCP view app, raw | 3,186,894 | 3,196,082 | 5,242,880 |
| The MCP view app, brotli | 1,856,523 | 1,862,841 | 2,097,152 |
