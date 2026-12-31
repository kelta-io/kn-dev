# P11.07 — Everywhere: record pages, Home, lists, flows

> **Status:** 🟡 Approved by Craig for building once p11/06 is merged, 2026-12-30. Not built. The reviewer bot has not read it yet. §5 Q1 and Q2 are built as recommended unless Craig says otherwise. R16, R19, R22, R25 and R27 were corrected the same day against the code.
> **Plan:** [`README.md`](README.md) §10 and slice R7. **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), row "Everywhere else": On a record, On Home, Admin setup. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`06-delivery.md`](06-delivery.md) and everything before it, merged; p2/34 (record slots), p8/27 (Home), p8/34 (the list on its route), p8/09 (metrics), p3/06 (flow tools), p4/08 (what a module's package may hold), p5/19 to p5/22 (the CLI), p2/32 (search).
> **Security slice, in part:** the two flow tools read records as a flow's person and send what they read (§3 D), and packages may now bring reports (§3 E). They touch `kn-core/src/record_tools/`, `kn-core/src/reports/` and `core-modules/`. The rest is screens and commands, though `kn-apple/` is a listed path. Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-ui-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/`, `kn-cli/`, `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` had dashboards apart from its records and lists. The jobs below are new.
> **Source checked:** kn-dev `main` at `e49a5b55f`, by reading. Nothing was run. R1 to R6 are not merged, so what this spec says about them comes from their specs.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. "The engine" is p11/01, "the reports spec" p11/02, "the AI spec" p11/03, "the builder spec" p11/04, "the files spec" p11/05, "the delivery spec" p11/06.

## 0. Why

After R6 a report can be found, built, asked for, printed and sent, all from the Reports page. People spend their day elsewhere: on
an account, in a list, on Home. This slice puts reports there. It lets flows use them, lets a package bring them, and gives the
administrator one page for it all.

### What exists and is reused

| Need | Already there | Note |
|---|---|---|
| A report drawn by the shared core on every renderer | `{reportPage}` (reports spec, R34) | R1 puts it inside another page |
| A place on a record page | the slots `detail.tab` and `detail.rail` (p2/34 R15); `core.home` as a seeded view | |
| A person's own small lists | own settings, `userEditable` (`ui.recent`, p8/27 R6) | R9 |
| A list's filters and columns as data | the list's query grammar; the core's `query.rs` | R12 |
| Flow tools that act as the run's person | `record_tools/`, `flowAccess` (p3/06 C12) | A tool stops at 30 seconds |
| Sending, with access, budget, files and log | the delivery spec | R17 |
| Package contents by type | config types are package types; the module allowlist (p4/08 C13) lacks reports | R19 |

### Terms

- **Reference parameter**: a report parameter that takes one record of a collection (engine, R10).
- **Block**: a `view.v1` component. **Card**: a report drawn small on Home.

## 1. Scope

Inventory rows: `analytics.dashboards` stays dropped, and its text names `kn.report`, which does the job; new `core.reports.embedded`,
`core.reports.flow-tools`, `core.reports.packages`, `core.reports.setup` and `cli.reports`.

This slice delivers the block `kn.report`; the Reports tab on records; reports on Home; "Report on this list"; "Save as metric";
the flow tools `report.run` and `report.send`; reports in packages; `kelta reports`; reports in the search dialog; Share on Apple;
and the setup page.

Black-box suites: `acceptance/api/tests/reports/places.spec.ts`, `acceptance/automation/tests/report-tools.spec.ts`,
`acceptance/ui-runtime/tests/report-places.spec.ts`, `acceptance/modules/tests/module-reports.spec.ts`,
`acceptance/platform-modules/tests/cli-reports.spec.ts` (`forSlice('p11/07')`). `workspace-home.spec.ts` gains a section.

Out of scope: "as of month end" from data snapshots (p10/07), portal pages with reports, reports for people outside, building on
Apple, a report store shared by workspaces.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A report shows each reader what they may open, wherever it is drawn. | p11/01 K2 |
| K2 | A record page and Home open as fast as before for a person with no reports, and make at most one more request. | p8/27 R18; p2/46 budgets |
| K3 | A flow reads only collections with flow access, as the run's person, at the run's node. | p3/06 C12; p9/06 |
| K4 | A tenant's change of a packaged row survives an upgrade. | p1/03 C20 |
| K5 | The CLI writes nothing secret, has an exit code per failure, and prints JSON with `--output json`. | `kn-cli/CLAUDE.md` Idioms |

## 3. Deliberate changes

### A. A report on another page

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`kn.report` 1.0.0** (renderers `web`, `apple`): props `report` (a name), `parameters` (literals, or `$route` bindings), `blocks?` (which layout nodes; all when left out), `compact`. The core opens the report inside the page's session, sends one run and draws its blocks, with a line under them: when it was built, **Open**, and what was hidden. It may stand in any view and in the slots `detail.tab` and `detail.rail`; never in a report's own layout. | yes | One way to put a report on a page |
| R2 | **Only workspace reports in shared pages.** Saving a view checks that the name is a workspace report and that the parameters exist, and adds an edge to the dependency graph: such a report cannot be deleted or taken back out of the workspace while a page shows it (`409 IN_USE`). | yes | A page must not break when someone tidies their own reports |
| R3 | **Quiet when it cannot show.** For a reader who may not open it, portal users included, the block draws nothing. A run that fails says so, with **Try again**. | yes | p8/27 R3 |
| R4 | **It waits its turn.** A block runs when it comes near the screen, two at a time on one page. The engine's `429 REPORT_BUSY` is waited out, not shown. | yes | engine, R41 |
| R5 | **Reuse, when asked for.** `POST /api/report-runs` gains `maxAgeSeconds` (at most `reports.reuse.max-seconds`, 900). With it, a result of the same person, report, values (with "this month" worked out to its dates), time zone and access fingerprint that is young enough is answered again with its own `ranAt`; else the report runs and its result is kept sealed for that long, under the reports spec's R28. Blocks and cards ask for 900; the report's own page never does. | yes: "Updated 9:42 AM" | Home is opened many times a day |

### B. Records

| # | Rule | Visible? | Why |
|---|---|---|---|
| R6 | **A Reports tab** on the generated record page, last, when at least one report the reader may open has a reference parameter for this collection. A page an administrator designed gets it as the block `kn.record-reports`. System collections have none. | yes | |
| R7 | **`GET /api/reports?filter[forCollection]=…`** finds them, from `parameterCollections`, which the platform fills when a definition is saved. It is one request per collection, kept while the app is open and dropped when a report is saved in it. A parameter the reader may not use does not count. | no | K2 |
| R8 | **The tab** draws one report in full, already filtered to this record: the one this person opened last from this tab, else the first workspace report by name. Beside it, "More for this <collection name>" lists the others with their owners; they open with the record in the address (reports spec, R29). **Ask about this <collection name>**, where Ask is on, starts a draft whose first parameter is a record of this collection. The model is told the collection, never which record. | yes | |

### C. Home, lists, metrics

| # | Rule | Visible? | Why |
|---|---|---|---|
| R9 | **A person's own reports on Home.** The own setting `ui.home.reports` holds up to `ui.home.max-reports` (6) entries `{report, parameters}`. The block `kn.home-reports`, in `core.home` above the present sections, draws each as a card with the report's first row of figures and first chart. With none it draws only the button. A tenant that changed `core.home` keeps its page and can add the block. | yes | |
| R10 | **Add a report** on Home opens a searchable list of the reports the person can open; the report's own menu has "Add to Home" with the values now chosen. A card's menu has Open, Refresh, Move, Remove. A report no longer open to them shows as "No longer shared with you" with Remove. | yes | |
| R11 | **For everyone** an administrator puts `kn.report` into Home with the view builder. Nothing new is needed. | yes | |
| R12 | **Report on this list**, in the list's menu, for holders of `CREATE_REPORTS`. It opens the builder with a new, unsaved report: the list's filters; a data set by the list's grouping, else by its stage field, else one row; the count, and the sum of up to three number columns now shown; and a second data set with the records and the columns. It is `report_from_list` in the core, so it is the same everywhere and a test can cover it. | yes | |
| R13 | **What does not carry over is said** before the builder opens: search text, a hand-picked selection, and a column a report cannot read. A list of a system collection has no such item. | yes | A report with a silently lost filter is wrong |
| R14 | **Save as metric**, on a value in the builder, for holders of `CUSTOMIZE_APPLICATION`: it opens the metric form filled from the value, its filter and its date field, and after saving offers to use the metric in the report. It is offered for a count, sum, average, minimum, maximum, or a ratio of two of them, on the data set's own collection. For anything else the item is off and says why. | yes | p8/09 R1 to R6 fix what a metric can be |

### D. Flows

| # | Rule | Visible? | Why |
|---|---|---|---|
| R15 | **`report.run`** `{report, parameters?, datasets?}` runs a workspace report as the run's person at its node, and answers, per data set, `status`, `total`, and up to `reports.flow.max-groups` (200) groups in block form (reports spec, R41). `records` data sets are named with `status: notReturned`. So a flow can branch on a figure. A literal name is a reference: the report cannot be deleted while a flow names it. | yes | K3 |
| R16 | **Its access** is checked on save for a literal name and again at each run: flow access `read` on every collection the report reads. The errors are `Report.NotFound`, `Report.Forbidden`, `Report.ParametersInvalid`, `Report.TooLarge` and `Report.TimedOut` (at the engine's `reports.max-live-seconds`, 20, which stays inside the tool's 30; with the advice to narrow it or to send it). Each can be caught. | yes | |
| R17 | **`report.send`** `{report, parameters?, recipients, data, channels?, attach?, summary?}` makes one run of the delivery spec, §3 B, and answers its id at once: the report runs in the queue, however long it takes. `recipients` are user ids. The default `data: own` gives each their own figures; `copy` sends those of the run's person and needs their `SEND_REPORT_COPIES`. Everything there holds: own budget, `SHARE_REPORTS` for naming others, choices of the recipients, log. The run has no schedule: its row names the flow, and "Stop" stops this report from this flow. The visit's id makes it send once. | yes | One way out of Kelta, with one set of rules |
| R18 | **A run with no person** (a system trigger with no actor) cannot use either tool: `Report.Forbidden`. | yes | There is no one whose access could be used |

### E. Packages, command line, search, Apple

| # | Rule | Visible? | Why |
|---|---|---|---|
| R19 | **A package may hold `reports` and `report-folders`**, a module's too: they join p4/08 C13's list as `moduleWrite: user`, under names that start `<module id>.`, for which the name grammar of the reports spec, R1, gains one dotted prefix. They are written with no owner, so they are workspace reports and never the administrator's own, and the install needs that person's `PUBLISH_REPORTS`. The checker runs as them too; a report that does not fit is a blocker of the install plan. K4 holds. | yes | "Revenue by plan" with no code |
| R20 | **There are no report templates apart from that.** A workspace report is the template: "Save a copy" makes it one's own. | yes | One thing fewer to explain |
| R21 | **`kelta reports list`, `run`, `export`, `check`**: `list [--folder] [--mine]`; `run <name> [--param key=value] [--dataset]`, a table, or the result as JSON; `export <name> --format pdf\|xlsx\|csv --out <file>`, which makes a file and waits for it; `check <file>`, with a problem per line and exit code 1. They use the public routes as the signed-in person, and `export` needs what the files spec, R17, says. | yes | |
| R22 | **The search dialog** has a group Reports, at most five, by name and description, from `GET /api/reports?filter[q]=…`, asked beside the record search, from the same length (`search.query.min-length`). Reports stay out of the search index (reports spec, R23). | yes | Private titles do not belong in a shared index |
| R23 | **Apple** draws `kn.report`, the record tab and Home's cards from the core, and gains the Share sheet of the reports spec, R40, as SwiftUI. | yes | |

### F. The setup page, and what it costs

| # | Rule | Visible? | Why |
|---|---|---|---|
| R24 | **Reporting** (`/reporting`, route `core.reporting`, setup category `administration`), as on the canvas: **Who can do what**, a table of profiles against the five permissions Create, Share with people, Publish to everyone, Export and Send copies; **AI**, the two switches and "Leave out personal data" with what each sends; **Limits**, the longest background run, rows in an export, pages in a PDF, days to keep past runs, and outside domains. Under them, **Slowest this week**, **All reports** (reports spec, R17) and **All schedules** (delivery spec, R24). | yes | |
| R25 | **It is a screen, not a second store.** Each control writes the row or setting that exists, with that row's own permission; a control the person may not change is shown and off. Save writes the changed ones one after another, because permission rows are refused in `POST /api/operations` (p10/02). What is saved stays saved; a refusal is shown at its control, and Save tries only those again. The line under the table stays: "Nobody can report on records or fields they cannot open, whatever is ticked here." | yes | |
| R26 | **`GET /api/admin/report-usage`** needs `MANAGE_REPORTS` at the root: per report the number of runs, people, failures, the usual and the longest time over 7 or 30 days. For that `report-runs` gains `rowsRead` and `databaseMs`. No parameters and no names of readers. | yes | |
| R27 | **The audit log's category filter** gains `report`, a new category that the events of the reports, files and delivery specs carry. | yes | |
| R28 | **Settings** (platform, tier, tenant): `reports.reuse.max-seconds`, `reports.flow.max-groups`, `ui.home.max-reports`. | no | Rule 1 |

### Differences from the plan

| Plan | Here | Why |
|---|---|---|
| The flow tool `report.run` "returning totals or files" | totals; `report.send` sends | A file made with one person's access and mailed to another by a mail step is a copy that nobody called one |
| "Long runs go through the queue" | `report.send` does; `report.run` ends at the engine's live limit | A flow that waits for figures has `Report.TimedOut` to act on |
| R7's flow tool needs p8/39 | it does not | Both are core's own tools, which already run at any node |
| Templates | "Save a copy" | R20 |
| Observability "cost per report" | time and rows, on the setup page | The engine's metrics have no report label on purpose (R49 there) |
| R7 needs only R2 | it comes after R6 | One PR, and `report.send` and the setup page need R5 and R6 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A separate dashboard thing | A page with `kn.report` blocks, or a report with several data sets, does the job | plan §4 |
| Counting the reports in the tab's label, as the design shows | It would need the list before the tab is drawn, on every record | K2 |
| Saving a report's file on a record, from a flow | `document.generate` does that for documents. Nobody has asked for it with reports | p6/12 |

## 5. Open questions

- **Q1. Should the Reports tab appear by itself?** It shows as soon as one report fits the collection. *Recommendation:* yes;
  otherwise an administrator has to add it to every page, and few will. The alternative is a switch per collection.
- **Q2. Should flows send copies?** *Recommendation:* yes, when the person the flow runs as holds the permission, which nobody does
  at first. Without it, "send the regional figures to a partner manager who has no access" cannot be automated. The alternative
  is `own` only.

## 6. Test map

"DB" is kn-core's `authz_it::report_places`. Suites are named in §1; `P` is `report-places.spec.ts`. None is written yet.

| Rule | Test | Where |
|---|---|---|
| K1, R1, R3 | `P › a report on a page: two readers, a portal user, a failed run`; conformance `render/models/kn.report.json`; Apple render snapshot | browser, shared |
| K2, R7 | `P › a record page with no report makes one request, the next one none`; `places.spec.ts › forCollection` | browser, black-box |
| K3, R15, R16, R18 | `report-tools.spec.ts › totals, branch on a figure, no flow access, at a node, no person, each error is caught` | black-box |
| K4, R19 | `module-reports.spec.ts › installs with no owner, needs PUBLISH_REPORTS, a changed one survives, a misfit blocks, a foreign name is refused` | black-box |
| K5, R21 | `cli-reports.spec.ts › the four commands`; `kn-cli/src/commands/reports/*.test.ts` | black-box, unit |
| R2 | `places.spec.ts › a private report is refused in a view, one in use cannot go` | black-box |
| R4 | `models::report_block::tests::{two_at_a_time, busy_waits}` | unit |
| R5 | DB `reuse::{same_person_only, not_after_a_field_is_hidden, not_after_midnight_for_today}` | DB |
| R6, R8 | `P › the tab, the report opened last, others open filtered, ask does not send the record` | browser |
| R9, R10 | `workspace-home.spec.ts › add, move, remove, no longer shared, six at most` | browser |
| R11 | `P › an administrator puts one on Home for everyone` | browser |
| R12, R13 | `report_from_list::tests` (grouped, stage, plain, each filter kind, what is lost); `P › from a list` | unit, browser |
| R14 | `metric_from_value::tests::{each_kind, refused_with_reason}`; `P › save as metric` | unit, browser |
| R17 | `report-tools.spec.ts › own figures, a copy without the permission, a retried step sends once` | black-box |
| R20 | `P › save a copy of a packaged report` | browser |
| R22 | `P › reports in the search dialog, mine and shared only` | browser |
| R23 | `kn-apple/Tests/KeltaKitTests/ReportTests.swift` | unit |
| R24, R25 | `P › the setup page saves, one refusal keeps the rest, controls I may not change are off` | browser |
| R26 | `places.spec.ts › usage, by permission`; DB `usage_has_no_reader` | black-box, DB |
| R27 | `P › the audit filter` | browser |
| R28 | `places.spec.ts › a tenant lowers, never raises` | black-box |

## 7. Contracts touched

- New: the components `kn.report`, `kn.record-reports`, `kn.home-reports` 1.0.0 with their descriptors and conformance models;
  `openapi/core/reports.yaml` `listReportUsage`; two `flow-tools` rows, `report.run` and `report.send`; route and view
  `core.reporting`.
- Changed: `event-types` (the category `report`); `createReportRun` (`maxAgeSeconds`), `listReports` (`filter[forCollection]`, `filter[q]`); `report-draft` (`about`);
  `setting-definitions`; `core.home`; the module package allowlist.
- `.github/security-paths.yaml`: nothing new; `record_tools/` and `reports/` are listed.
- Migration: one, the next free number: `report.parameter_collections`; two columns on `report_run`; `report_schedule_run` may
  name a flow in place of a schedule, and a stop likewise.
- The UI core grows. The room the reports spec's R46 made is measured again in this PR.

## 8. Docs to update

- `kn-core/docs/flows.md` (the two tools), `docs/runbooks/reports.md`, `kn-cli/docs/` (generated), `kn-ui-core/CLAUDE.md`.
- `kn-sdk-web/CLAUDE.md`, `kn-shell/CLAUDE.md`, `kn-apple/CLAUDE.md`, the module author's guide in `kn-core/docs/modules.md`.
- `specs/p8/27-workspace-home-notifications.md` R2 (Home's sections), `specs/p4/08-module-ui.md` C13 (the allowlist).
- `inventory/features.yaml`, this status line, and the plan's slice table.
