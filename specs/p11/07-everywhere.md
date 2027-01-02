# P11.07 — Everywhere: record pages, Home, lists, flows

> **Status:** 🟡 Built, 2027-01-01 (§9 "What ran" says what ran where); it waits for Craig's review. Two independent readers compared it with `main` at `775f499ce` before any code was written; §9 has their findings with an answer each, and the rules below are as amended. §5 Q1 and Q2 are built as recommended.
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
the flow tools `report.run` and `report.send`; reports in packages; `kelta reports`; reports in the search dialog; and
the setup page.

Black-box suites: `acceptance/api/tests/reports/places.spec.ts`, `acceptance/automation/tests/report-tools.spec.ts`,
`acceptance/ui-runtime/tests/report-places.spec.ts`, `acceptance/modules/tests/module-reports.spec.ts`,
`acceptance/platform-modules/tests/cli-reports.spec.ts` (`forSlice('p11/07')`). `workspace-home.spec.ts` gains a section.

Out of scope: "as of month end" from data snapshots (p10/07), portal pages with reports, reports for people outside, building on
Apple, a report store shared by workspaces.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A report shows each reader what they may open, wherever it is drawn. | p11/01 K2 |
| K2 | A record page makes at most one more request, after the record is drawn, until its Reports tab is opened. Home without reports makes one more. Neither waits for it. | p8/27 R18; p2/46 budgets |
| K3 | A flow reads only collections with flow access, as the run's person, at the run's node. | p3/06 C12; p9/06 |
| K4 | A tenant's change of a packaged row survives an upgrade. | p1/03 C20 |
| K5 | The CLI writes nothing secret, has an exit code per failure, and prints JSON with `--output json`. | `kn-cli/CLAUDE.md` Idioms |

## 3. Deliberate changes

### A. A report on another page

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`kn.report` 1.0.0** (renderers `web`, `apple`): props `report` (the name of a workspace report), `parameters` (by key: a value in the form a run takes, or `{"$route": name}` for a parameter of one value), `blocks?` (which layout nodes; all when left out), `compact`. **Each block is a session of its own**, opened with the new target `{reportPage: {embed: {id, parameters, blocks?, compact?, inputs?, maxAgeSeconds?}}}`, without an address. The page's core finds the ids of all its blocks' names with one read. The block's session reads the report and sends one run, and nothing else: no options, latest run, files, subscriptions or summary. It draws the title as a heading in a region of that name, the blocks, and a line under them: when it was built, what was hidden, **Open**. No menu and no inputs. A `$route` value the page does not have draws nothing, never an unfiltered report. It stands in any view, so in `detail.tab` and `detail.rail` through the view assigned there; in a report's own layout it is `VIEW_COMPONENT_PLACEMENT`, as are `kn.record-reports` and `kn.home-reports`. | yes | One way to put a report on a page. A session holds one report, and a page may show six |
| R2 | **Only workspace reports in shared pages.** Saving a view checks that the name is a workspace report (`VIEW_SOURCE_UNRESOLVED`: a draft's warning, a publish's error) and that the parameters exist (`VIEW_PROP_INVALID`), and adds an edge to the dependency graph: such a report cannot be deleted, renamed or taken back out of the workspace while a page or a flow names it (`409 IN_USE`). Taking back is a transfer, which the graph did not guard; it does now. A later edit may still remove a parameter a page uses; its block then says that the run failed. | yes | A page must not break when someone tidies their own reports |
| R3 | **Quiet when it cannot show.** For a reader who may not open it the block draws nothing, and a section or a record page's tab with nothing else in it goes too. A portal user opens no workspace report (reports spec, R8), so for them it never draws. A run that fails says so, with **Try again**. | yes | p8/27 R3 |
| R4 | **It waits its turn.** The renderer opens a block's session when the block comes near the screen. The core sends the runs of embedded reports two at a time, over all its sessions; one that is closed gives its place back. `429 REPORT_BUSY` is waited out, 2 to 16 seconds apart and a minute in all, and then it is a run that failed (R3). | yes | engine, R41: a person has two places |
| R5 | **Reuse, when asked for.** `POST /api/report-runs` gains `maxAgeSeconds`; more than `reports.reuse.max-seconds` (900) counts as that. With it, a kept result answers `200` with the run it came from and its own `ranAt`, and writes no row, when it is young enough and of the same person, report, parameter values, day in the run's time zone, time zone, language, data sets and limits (`report_run.reuse_key`, a hash of them) and its access fingerprint is still the one worked out now. Otherwise the report runs, `201`, and its result is kept sealed that long, under the reports spec's R28. A result with a data set that is not `ok` is never kept. `mode: background` or `summary` beside it is `400`. For someone who acts for another (an assistant, an app, a support session) nothing is kept or reused. An erasure deletes kept results and says so on their runs. Blocks and cards ask for 900; **Refresh** and the report's own page never do. | yes: "Updated 9:42 AM" | Home is opened many times a day |

### B. Records

| # | Rule | Visible? | Why |
|---|---|---|---|
| R6 | **A Reports tab** on the generated record page, last, after History, when at least one report the reader may open has a reference parameter for this collection. It is a section with the block `kn.record-reports`, so a page an administrator designs starts with it and may place it anywhere. A tab or section that holds only this block is not there while the block has nothing. The tab appears when the answer does: it moves no other tab, never takes the selection or the focus, and is not announced. `?tab=` naming it waits for the answer. System collections, previews and read-only sessions have none. | yes | |
| R7 | **`GET /api/reports?filter[forCollection]=…`** finds them, from `report.parameter_collections`, which the platform fills at every write of a definition, a package's and a restore's too. The column is served to nobody: a definition may be withheld (reports spec, R25), and it would say what is in it. A parameter on a collection or through a field the reader may not use does not count: such a report is not in the answer. Each answer names that parameter as `forParameter`. It looks at the first 200 reports the reader may open that have one; those nobody but their owner can open take no place from anyone else's. It is one request per collection, asked after the record is drawn and kept for five minutes while the app is open; opening a report's own page drops what is kept. A failed read is no tab and no error. | no | K2 |
| R8 | **The tab** draws one report with its inputs, already filtered to this record through its first reference parameter for the collection: the one this person ran last (`lastRunAt`, reports spec R33), else the first workspace report by name, else the first. Beside it, "More for this <collection name>" lists the others with their owners; they open on their own page with the record in the address (reports spec, R29). **Ask about this <collection name>**, where Ask is on, starts a draft with `about: {collection}`: its first parameter is a record of this collection, a value is required, and every data set is kept to it by an "is" condition that nothing can go round; an answer that does not is sent back for repair. The model is told the collection, in the question's own words so that the packaged prompts stay as they were scored, never which record. It goes with a new report only. A collection the person cannot start a report from is a `400`. | yes | |

### C. Home, lists, metrics

| # | Rule | Visible? | Why |
|---|---|---|---|
| R9 | **A person's own reports on Home.** The own setting `ui.home.reports` holds entries `{report: <id>, parameters}`, 20 at most by its schema and `ui.home.max-reports` (6) by what Home draws and adds: with more stored, the first ones show and **Add a report** is off until some are removed. The same report may stand there twice with other values, never with the same. The block `kn.home-reports`, in `core.home` above the present sections, reads the titles with one request and draws each as a card: the report's first run of `kn.stat` and its first `kn.chart`, or the first five rows of its first table when it has neither. With none it draws only the button. A tenant that changed `core.home` keeps its page and can add the block. | yes | |
| R10 | **Add a report** on Home opens a searchable list of the reports the person can open; the report's own menu has "Add to Home" with the values now chosen, offered only where the page their Home opens holds `kn.home-reports`: `GET /api/report-options` says so in `home`, which follows the same route the manifest does. A card's menu has Open, Refresh, Move up, Move down, Remove; a move keeps the focus and says the new place. A report no longer open to them shows as "This report is no longer available to you" with Remove: unshared and deleted look the same. | yes | |
| R11 | **For everyone** an administrator puts `kn.report` into Home with the view builder. Nothing new is needed. | yes | |
| R12 | **Report on this list**, beside Export on a list, for holders of `CREATE_REPORTS` where the host has the report builder and the page is wide enough for it. It opens the builder with a new, unsaved report: the list's filters; a data set by the list's grouping, else by its stage field, else one row; the count, and the sum of up to three columns now shown that are decimals or amounts of one fixed currency (a whole number may be a version, a year or a rank, so it is listed and not added up); and a second data set with the records and the columns. It is `report_from_list` in the core, so a test can cover it. The core hands it to the host with the effect `report.build`; the web keeps it in the tab until the builder has read it, once. An unsaved new report that is there already is kept until the person says to replace it. | yes | |
| R13 | **What does not carry over is said** before the builder opens: search text, a hand-picked selection, the month of a calendar, a column a report cannot read (formulas, a path longer than `reports.max-path-depth`), a filter a report does not have (a branch of a tree), and the sum of a money column whose currency is open, which is listed and not added up. A list of a system collection, a short list on Home and a read-only page have no such item. | yes | A report with a silently lost filter is wrong |
| R14 | **Save as metric**, on a value in the builder, for holders of `CUSTOMIZE_APPLICATION`: a dialog in the builder, with a name, a label and a description to fill in, and the measure, filter, date field and dimensions shown. Dimensions are the data set's own groups that are fields of the collection; good is up; the range is this month. After saving, **Use the metric** puts it in place of the value. It is offered for a count, sum, average, minimum, maximum, or a ratio of two of them, on the data set's own collection. **The data set's period stays in the report**: one range on a date of the collection that holds for all of it, presets and a period parameter included, is no part of what is measured, so the metric takes its date field and not its range, and the dialog says so. For anything else the item is off and says why: two such ranges, any other relative date, "me", a parameter, or an amount of money, which no metric adds up yet (p10/03 R28). | yes | p8/09 R1 to R6 fix what a metric can be. There is no metric form to open: the setup editor takes no values and needs `VIEW_SETUP` |

### D. Flows

| # | Rule | Visible? | Why |
|---|---|---|---|
| R15 | **`report.run`** `{report, parameters?, datasets?}` runs a workspace report as the run's person at its node, in their time zone, and answers `{ranAt, datasets}`, the data sets by key: `status: ok`, `total` (the values by key, over everything the data set counts, whether or not the report prints a total), up to `reports.flow.max-groups` (200) `groups` of `{keys, labels, values}`, and `more` when there were further ones or the report's own limit left some out. A comparison adds `previousTotal` and each group's `previous`. A number is a JSON number and an amount `{amount, currency, number}`, so a flow can branch on a figure: a Choice orders no texts as numbers. `hidden` counts what the person may not read, as in a report. `records` data sets are named with `status: notReturned`. A literal name is a reference (R2). It takes one of the engine's places, writes no run into the person's history, and its figures stay in the flow's run like any step's output, for whoever may read that; its description says so. | yes | K3 |
| R16 | **Access of both tools** is checked on save for a literal name and again at each run: flow access `read` on every collection whose fields the report reads, a path's and a filter's included. A group by a reference to a collection flows may not read, `users` for one, has its id and no name, as in `record.query`. Errors, each of which can be caught: `Report.NotFound`, `Report.Forbidden`, `Report.Invalid` (the report no longer fits), `Report.ParametersInvalid`, `Report.TooLarge` (also an answer over 64 KB), `Report.TimedOut` (at the engine's `reports.max-live-seconds`, 20, which stays inside the tool's 30; with the advice to narrow it or to send it), `Report.Busy` (retried by default) and, for `report.send`, `Report.LimitReached`. A data set asked for that is refused, too large or out of time is that error, not a part of an answer: a flow must not branch on a figure that is missing. | yes | |
| R17 | **`report.send`** `{report, parameters?, recipients, data, channels?, attach?, summary?}` makes one run of the delivery spec, §3 B, with the step's own commit, so a retried step sends once, and answers `{run}`, its id: the report runs in the queue, however long it takes. `recipients` are 1 to `reports.schedules.max-recipients` user ids; no address, chat, profile or node. `channels` are e-mail and in-app when left out, `attach` is nothing, the time zone is the person's. The default `data: own` gives each their own figures. Everything of a schedule's run holds: own budget, `SHARE_REPORTS` for naming others, rights asked again before each message and each file, choices of the recipients, the log. It **never tells the flow** who got it, who was left out or how it ended; the person it ran as reads that with the id, as for a run of their own schedule. `reports.flow.max-sends-per-day` (500) holds for the workspace and counts apart from people's schedules. `summary` is off when left out; a flow can choose whom it sends to by what it found, so with `own` only the run's person may get one (delivery spec, R13). | yes | One way out of Kelta, with one set of rules |
| R17a | **`data: copy` from a flow** sends the figures of the run's person, so that person must have agreed to it: it needs their `SEND_REPORT_COPIES`, and the flow must name them as its `runAs`. Whoever saves such a flow already has to cover that person's access (p3/06), and a flow an assistant writes waits for a person to put it in use. Otherwise it is `Report.Forbidden`. What was agreed is fixed when the step commits: a report changed after that sends nothing. | yes | Otherwise whoever starts a flow, or edits a record, would have their figures mailed out by its author |
| R17b | **Stop** in such a message stops this report from this flow, whoever it runs as. `report_flow_sender` has one row per flow name and report, made at the first send; it outlives a change, a deletion and a new install of the flow, as a name never changes. Its id is the stop's id, so the port and the links stay as they are. `GET /api/report-subscriptions` lists those that sent something to the caller, with Stop and Resume; one they stopped stays in the list. | yes | Someone who gets only in-app messages has no link to press |
| R18 | **A run with no person** (a system trigger with no actor) cannot use either tool: `Record.ActorUnavailable`, as for every record tool. A run that a person started through an assistant or app reads what both may, and cannot send: `Report.Forbidden`. | yes | There is no one whose access could be used |

### E. Packages, command line, search, Apple

| # | Rule | Visible? | Why |
|---|---|---|---|
| R19 | **A package may hold `reports` and `report-folders`**, a module's too: they join p4/08 C13's list as `moduleWrite: user`, under names that start `<module id>.`, for which the name grammar of the reports spec, R1, gains one dotted prefix. Only that module's own install writes such a name. They are written with no owner, so they are workspace reports and never the administrator's own, and the install, and later the uninstall, need that person's `PUBLISH_REPORTS`. The plan checks each report as them; one that does not fit is the blocker `MODULE_REPORT_INVALID`. What the same package brings or changes is not there yet to check against, so of a report on such a collection the plan checks that its collections and fields are there, and no more. That blocker depends on who asks, so it is not in the plan's digest and the apply asks again; without `PUBLISH_REPORTS` the plan says `CONSENT_EXCEEDS_CALLER`. An enable checks nothing: the rows were never gone. A plan that removes a report warns how many schedules go with it (`REPORT_SCHEDULES_REMOVED`). Someone who takes over a module's report keeps its dotted name, and can publish it again only under another. K4 holds. | yes | "Revenue by plan" with no code |
| R20 | **There are no report templates apart from that.** A workspace report is the template: "Save a copy" makes it one's own. | yes | One thing fewer to explain |
| R21 | **`kelta reports list`, `run`, `export`, `check`**: `list [--folder] [--mine]`; `run <name> [--param key=value] [--dataset]`, a table, or the result as JSON; `export <name> --format pdf\|xlsx\|csv --out <file>`, which makes a file, waits for it and writes it as it comes; `check <file>`, with a problem per line and exit code 1. A name is the person's own report, else the workspace's, else one shared with them; two shared ones with that name are an error that lists their ids, and an id is taken too. A name is the `name`, not the title. `export` of a CSV needs `--dataset` when the report has several; `check` ends with 0 when there are only warnings; a required parameter left out is refused before anything is sent, with exit code 2. They use the public routes as the signed-in person: `export` needs what the files spec, R17, says, and `check` needs `CREATE_REPORTS`. | yes | |
| R22 | **The search dialog** has a group Reports, at most five, by title and description, without regard to case, from `GET /api/reports?filter[q]=…`. It is asked beside the record search, which neither waits for it nor fails with it. Below `search.query.min-length` the server answers an empty list: the setting is not served to clients. "All results" stays about records. Reports stay out of the search index (reports spec, R23). | yes | Private titles do not belong in a shared index |
| R23 | **Apple** draws `kn.report`, the record tab and Home's cards from the core. It has no report builder, so it has neither R12 nor R14, and it draws no slots, so a view assigned to `detail.tab` or `detail.rail` does not show there. The Share sheet came with R6. | yes | |

### F. The setup page, and what it costs

| # | Rule | Visible? | Why |
|---|---|---|---|
| R24 | **Reporting** (`/reporting`, route `core.reporting`, setup category `administration`, permission `VIEW_SETUP`, as the settings page: a setup page opens only on a setup-grade permission, which `MANAGE_REPORTS` is not), as on the canvas: **Who can do what**, a table of profiles against the five permissions Create, Share with people, Publish to everyone, Export and Send copies; **AI**, the two switches and "Leave out personal data" with what each sends; **Limits**, the longest background run, rows in an export, pages in a PDF, days to keep past runs, each with the most the platform allows, and outside domains. Under them, **Slowest this week**, and links to **All reports** (reports spec, R17) and **All schedules** (delivery spec, R24). Each part follows its own permission, the last three `MANAGE_REPORTS`; one whose rows the person may not read says so in its place. | yes | |
| R25 | **It is a screen, not a second store.** Each control writes the row or setting that exists, with that row's own permission; a control the person may not change is shown and off. A built-in profile's permissions cannot be changed through the API, so its boxes are off, and the page says to copy the profile. Turning "Leave out personal data" off asks first. Save writes the changed ones one after another, because permission rows are refused in `POST /api/operations` (p10/02). What is saved stays saved; a refusal is shown at its control, and Save tries only those again. What is not saved outlives a new drawing of the page, which a saved permission causes, and is never shown to another person. The line under the table stays: "Nobody can report on records or fields they cannot open, whatever is ticked here." | yes | |
| R26 | **`GET /api/admin/report-usage`** needs `MANAGE_REPORTS` at the root: per report the number of runs, people, failures, the median and the longest time over 7 or 30 days. For that `report-runs` gains `databaseMs`, the time its statements took, and `rowsRead`, the rows they answered. Fewer than three people is `people: null`: one person's private report would name its reader. No parameters and no names of readers. It counts what people ran themselves, live and in the background; messages, previews and flows write no run row, and the page says so. | yes | |
| R27 | **The audit log's category filter** gains `report`, a new category that the events of the reports, files and delivery specs carry from now on. Entries already written keep `record`: the log is never rewritten. | yes | |
| R28 | **Settings** (platform, tier, tenant; a lower one never raises): `reports.reuse.max-seconds`, `reports.flow.max-groups`, `reports.flow.max-sends-per-day`, `ui.home.max-reports` (served to clients). | no | Rule 1 |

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

"DB" is kn-core's `authz_it::reports`. Suites are named in §1; `P` is `report-places.spec.ts`.

| Rule | Test | Where |
|---|---|---|
| K1, R1, R3 | `P › a report on a page: two readers, two blocks, a missing route value, a portal user, a failed run`; `models::report_block::tests::{one_read_for_all_names, embedded_sends_one_run, missing_route_value_is_hidden}`; conformance `render/models/kn.report.json`; Apple `Render/ReportViewTests` | browser, unit, shared |
| K2, R7 | `P › a record page with no report makes one request, the next one none`; `places.spec.ts › forCollection, a hidden field or collection does not count, the column is not served` | browser, black-box |
| K3, R15, R16, R18 | `report-tools.spec.ts › totals, branch on a figure, no flow access, each error is caught`; DB `schedules::flow_sends::who_it_runs_as` (at a node, no person, an assistant, a step that is tried again); unit `report_tools::tests` | black-box, unit |
| K4, R19 | `module-reports.spec.ts › installs with no owner, needs PUBLISH_REPORTS, a changed one survives, a misfit blocks, a foreign name is refused, a removal warns of schedules` | black-box |
| K5, R21 | `cli-reports.spec.ts › the four commands`; `kn-cli/src/commands/reports/*.test.ts` | black-box, unit |
| R2 | `places.spec.ts › a private report is refused in a view, one in use cannot go, be renamed or be taken back` | black-box |
| R4 | `models::report_block::tests::{two_at_a_time, busy_waits}` | unit |
| R5 | DB `reuse::{same_person_only, not_after_a_field_is_hidden, not_a_partial_result, not_for_a_stand_in, not_across_an_erasure}`; unit `reports::reuse::tests::not_after_midnight_for_today`; `places.spec.ts › reuse` | DB, black-box |
| R6, R8 | `P › the tab, the report run last, others open filtered, ask does not send the record`; `models::record_reports::tests::{arrives_last, tab_in_the_address_waits, hidden_without_reports}`; `core-reporting › ask::tests::a_question_about_a_record`; `authz_it::report_ai::a_question_about_a_record` | browser, unit, db |
| R9, R10 | `workspace-home.spec.ts › add, move, remove, no longer available, six at most`; `models::report_page::tests::add_to_home_only_where_home_shows_it`; `core-api › ui_manifest::tests::the_home_view_is_where_home_lands`; `authz_it::report_ai::options_say_whether_home_draws_reports` | browser, unit, DB |
| R11 | `P › an administrator puts one on Home for everyone` | browser |
| R12, R13 | `report_from_list::tests` (grouped, stage, plain, each filter kind, what is lost); `P › from a list, an unsaved report is kept` | unit, browser |
| R14 | `metric-from-value.test.ts › each kind, refused with a reason`; `P › save as metric` | unit, browser |
| R17, R17a, R17b | `report-tools.spec.ts › own figures, a copy without the permission or a runAs, stop outlives the flow`; DB `schedules::flow_sends::{the_flow_learns_nothing, who_it_runs_as, a_changed_report_sends_nothing, a_file_is_refused_after_a_stop, counted_apart}` | black-box, DB |
| R20 | `P › save a copy of a workspace report` (a packaged one is one) | browser |
| R22 | `P › reports in the search dialog, mine and shared only` | browser |
| R23 | `kn-apple/Tests/KeltaKitTests/Render/ReportViewTests.swift`, `HomeViewTests` | unit |
| R24, R25 | `P › the setup page saves, one refusal keeps the rest, controls I may not change are off` | browser |
| R26 | `places.spec.ts › usage, by permission`; DB `reuse::usage_has_no_reader` | black-box, DB |
| R27 | `P › the audit filter` | browser |
| R28 | `places.spec.ts › a tenant lowers, never raises` | black-box |

## 7. Contracts touched

- New: the components `kn.report`, `kn.record-reports`, `kn.home-reports` 1.0.0 with their descriptors and conformance models;
  `openapi/core/reports.yaml` `listReportUsage`; two `flow-tools` rows, `report.run` and `report.send`, with their errors;
  route and view `core.reporting`; the effect `report.build` in `core-effect.v1`.
- Changed: `event-types` (the category `report`); `runReport` (`maxAgeSeconds`, `200`), `listReports` (`filter[forCollection]`,
  `filter[q]`); `report-draft` (`about`); `report-subscription` and `report-schedule-run` (sent by a flow); `core-input.v1`
  (`reportPage.embed`); `reports` and `report-folders` (`moduleWrite`, the name's prefix); `setting-definitions`; `core.home`;
  the module package allowlist. The port `kn-notify.send` stays at v6.
- `.github/security-paths.yaml`: the migration is listed by name, as 0450 to 0453 are. The rest is covered by `record_tools/`,
  `reports/`, `core-modules/`, the shell's sign-out and `kn-apple/`.
- Migration: one, the next free number: `report.parameter_collections`, filled for the rows there are; `report_run.reuse_key`,
  `rows_read`, `database_ms`; `report_flow_sender`; `report_schedule_run.sender_id`, where a run is a schedule's, a flow's or a test;
  `report_delivery_stop.owner_id` may be empty for a flow's. The new table has 0453's tenant policy.
- The UI core grows. The room the reports spec's R46 made is measured again in this PR.

## 8. Docs to update

- `kn-core/docs/flows.md` (the two tools), `docs/runbooks/reports.md`, `kn-cli/docs/` (generated), `kn-ui-core/CLAUDE.md`.
- `kn-sdk-web/CLAUDE.md`, `kn-shell/CLAUDE.md`, `kn-apple/CLAUDE.md`, the module author's guide in `kn-core/docs/modules.md`.
- `specs/p8/27-workspace-home-notifications.md` R2 (Home's sections), `specs/p4/08-module-ui.md` C13 (the allowlist).
- `inventory/features.yaml`, this status line, and the plan's slice table.

## 9. Review before building

Two readers who did not write this spec compared it with `main` at `775f499ce`, 2027-01-01: 1 to 36 the server, 37 to 62 the
screens. B blocks building, S should be fixed, N is a note.

| # | | Finding | Answer |
|---|---|---|---|
| 1 | B | A run with no schedule is a test in eight places of the delivery code. | R17; a run has one of three origins, and one function loads its terms for all of them. |
| 2 | B | A stop needs a schedule's id and owner. | R17b. |
| 3 | B | Nobody agreed to a copy a flow sends. | R17a. Q2 is built for the person a flow runs as, which is how it was asked. |
| 4 | B | A delivery acts for the person alone, though an assistant started the flow. | R18: such a run cannot send. |
| 5 | S | Flow access of `report.send` is not stated. | R16 is for both tools. |
| 6 | S | Flow runs use up a person's schedules and the one queue. | R17, R28: a limit of their own. The queue takes the run that waited longest, so a schedule waits for one message, not for a whole flow's. |
| 7 | S | Who sees how it ended? | R17: the run's person, by id. Nobody is told of a failure. |
| 8 | S | A summary for others is a condition by another name. | R17. |
| 9 | S | Time zone, defaults, kinds of recipients. | R17. |
| 10 | N | The visit's id is not needed. | R17: the run commits with the step. |
| 11 | S | `tooLarge` is a data set's status, and an error in R16. | R16. |
| 12 | S | 200 groups per data set may be over a flow's state. | R16: 64 KB in all. |
| 13 | S | Figures stay in the flow's history; label collections count. | R15, R16. |
| 14 | S | Names of errors. | R16, R18. |
| 15 | S | Where `report.run` runs, and its place. | R15. It runs before the step's transaction and shares the process's places. |
| 16 | S | The block form lives in the UI core. | R15: a plain shape of the tool's own. |
| 17 | N | Portal people. | R3. |
| 18 | B | The fingerprint does not say which day, time zone or language a result is of. | R5: `reuse_key`. |
| 19 | S | Stand-ins, partial results, erasure, what a hit answers. | R5. Storage has no cap of its own: a result lives 15 minutes and a card makes one. |
| 20 | B | Taking a report back is not guarded. | R2. |
| 21 | S | `view_edges` reads no props, and a slot row names a view. | R1, R2: only views hold the block. |
| 22 | N | `409 IN_USE` lists names. | As it is. |
| 23 | S | `parameterCollections` tells what a withheld definition holds. | R7. |
| 24 | S | `filter[q]` has no hook. | R22; one hook for both filters, in the extension. |
| 25 | S | Names, and who may write a dotted one. | R19. |
| 26 | S | The install plan runs no checker. | R19. |
| 27 | S | An uninstall deletes people's schedules. | R19: the plan warns. |
| 28 | N | Writing with no owner works, and uninstalling needs the permission too. | R19. |
| 29 | S | Built-in profiles; who can read the grants. | R24, R25. |
| 30 | S | Usage: what it misses, one reader, the median, no source for the two columns. | R26. |
| 31 | S | Old audit entries keep their category. | R27. |
| 32 | N | New settings only lower; a longer list stored. | R9, R28. |
| 33 | S | `export` streams; which report a name is. | R21. |
| 34 | S | The migration is a listed path. | §7. |
| 35 | S | Contracts missing. | §7. |
| 36 | N | The new table's policy. | §7. |
| 37 | B | A session holds one report. | R1: each block is a session. |
| 38 | B | Opened as it is, a report sends four requests. | R1. |
| 39 | B | A name does not say which report. | R1, R9: pages name workspace reports, Home holds ids. |
| 40 | B | The builder cannot be handed a report. | R12. |
| 41 | B | There is no metric form. | R14. |
| 42 | B | A tab's block is not mounted, so it cannot decide its tab. | R6. The page asks when its record is there. The tab is last, not before History: then nothing moves. |
| 43 | S | Where the one request is kept. | R7. |
| 44 | S | "Near the screen", and two at a time. | R4. The renderer opens the session then, so no new event is needed. |
| 45 | S | Portal users. | R3: workspace reports are closed to them, so the block never draws. |
| 46 | S | Values and `$route`. | R1. |
| 47 | S | "Never in a report's layout" has no check. | R1, in the three places that check a layout. |
| 48 | S | Slots take a view. | R1, R23. |
| 49 | S | "Opened last" has no store. | R8: `lastRunAt` is served already. |
| 50 | S | Home's entry, limit, moves, compact form. | R9, R10. |
| 51 | S | K2 is not a bound. | K2. |
| 52 | S | A list has no general menu; what cannot map. | R12, R13. |
| 53 | S | The search dialog and `min-length`. | R22. |
| 54 | S | The Share sheet is there. | R23. |
| 55 | S | The setup page's permissions. | R24, R25. |
| 56 | N | The audit filter is a seeded list. | R27. |
| 57 | N | "Save a copy" is built. | R20: only its test is new. |
| 58 | N | Home for everyone. | R11. |
| 59 | N | The MCP view app. | The three blocks are excluded there, with the reason in `excluded.ts`. |
| 60 | N | Accessibility. | R1, R6, R10. |
| 61 | N | Sizes. | R14 is TypeScript in the builder's own bundle, not in the core. |
| 62 | N | More tests. | §6. |

### Accepted limits

- Whoever may publish workspace reports can change one that a flow sends as a copy, and the next send has the new figures. A schedule
  would pause and ask its owner (delivery spec, R23); a flow has nobody to ask. Its recipients are people of the workspace only.
- A flow that is started again as a whole sends again.
- Deliveries and flows are not in "Slowest this week".

### Review of the code

Two more readers went through the finished code, one the server, one the screens. Neither found a way to see or send what one may
not. What they found is fixed, each with a test but the last:

| Found | Now |
|---|---|
| A tab or titled section of a record page stayed when its only report was closed to the reader. | It goes (R3). |
| What was left unsaved on the setup page would have been there after acting as someone else ended. | Kept by person (R25). |
| A report made from a calendar counted every month without a word. | It is said (R13). |
| With more than 50 reports for a collection the tab could miss the one run last. | It asks for 200 (R8). |
| Home said "added" when another window had filled it. | It says that Home is full, and shows what is stored (R9). |
| A second "Add to Home" could undo the first while that was being written. | It waits its turn (R9). |
| Other people's private reports could fill the list `filter[forCollection]` chooses from, and each was asked for by itself. | They take no place, and one statement asks for all (R7). |
| A drafted report "about" a record passed with a condition that let others in ("or", "is not"). | It is sent back (R8). |
| A draft that came with a question forgot what it was about when the question was answered. | It is kept (R8). |
| On Apple a card of Home could stay empty after scrolling away and back. | It opens again when it appears. Not seen on a device |

### What ran

| What | Where | Result |
|---|---|---|
| Unit, DB and component tests of §6 | the implementer's laptop, PostgreSQL 15 | pass |
| The 28 `@p11-07` cases (api 6, automation 5, modules 4, platform-modules 2, ui-runtime 11) | a native stack: every service in one host `kn`, the built shell behind the edge; 2027-01-01, on `main` at `775f499ce` | pass; a page case at a time. They found one fault no other test had: a refused change on the setup page was lost when a saved one redrew it |
| The same cases in a gate run, both topologies | | not run: `p11.yaml` joins the gate when `distribution.yaml` reaches Phase 11 |
| The screens by eye | that stack, 1280 and 375 px, light and dark | the Reports tab, Home's cards, the setup page and the button on a list |
| The Apple package's 316 tests, the render fixtures among them | macOS | pass |
| The report screens of the iPhone app, a screen reader | | not seen: the app builds and starts in the simulator, but signing in there needs a person |
| A question about a record, asked of a real model | | not tried: no model was called, and its quality is not scored |

| Size | Before | After | Limit |
|---|---|---|---|
| The core's WASM, raw | 4,449,942 | 4,511,965 | 4,718,592 |
| The core's WASM, brotli | 1,125,771 | 1,131,825 | 1,258,291 |
| The end-user pages' scripts | 1,437,739 | 1,445,022 | 1,471,208 |
| The MCP view app, raw | 3,202,056 | 3,233,933 | 5,242,880 |
| The MCP view app, brotli | 1,864,463 | 1,884,716 | 2,097,152 |
