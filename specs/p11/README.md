# Phase 11 — Reporting

> **Status:** 🟡 Plan accepted by Craig, 2026-12-30, with all seven recommendations (§16). R1,
> [`01-report-engine.md`](01-report-engine.md), is built and waits for Craig's review of the PR; the spec of R2,
> [`02-reports-and-sharing.md`](02-reports-and-sharing.md), is approved for building once R1 is merged; the spec of
> R4, [`03-ai.md`](03-ai.md), is approved for building once R2 is merged; the spec of R3, [`04-builder.md`](04-builder.md),
> is approved for building once R4 is merged; the spec of R5, [`05-paper-and-files.md`](05-paper-and-files.md), is approved for
> building once R3 is merged; the spec of R6, [`06-delivery.md`](06-delivery.md), is approved for building once R5 is merged;
> the spec of R7, [`07-everywhere.md`](07-everywhere.md), is approved for building once R6 is merged.
> A different session builds each slice.
> **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U) (sixteen screens, private to Craig).
> **Source checked:** kn-dev `main` at `e49a5b55f`, read only; nothing was run. Where a slice spec and this plan disagree,
> the spec wins and this file is fixed in the same PR.
> **Reverses a decision:** reports are `drop` today (ROADMAP → Decision of 2026-11-17; `inventory/features.yaml`
> `analytics.reports`). Craig reversed that for reports on 2026-12-30 (Q1). R1 updated both files.

## 1. What we are building

A person asks a question about their data and gets a report: figures, charts and tables laid out on a page. They can build it
by hand, describe it in words inside Kelta, or have any AI assistant build it over MCP. The definition is saved. It is private
until its owner shares it. It can be read on screen or on a phone, printed as a PDF, opened in Excel, sent on a schedule, and
placed on a record page, a home page or in a flow.

**Three rules hold everywhere:**

1. **A report always runs as the person reading it.** It shows only the records and fields that person may already open.
   Sharing a report shares the question, never the owner's data. The one exception is a deliberate, logged copy (§6.4).
2. **A report is data, not code.** One JSON definition, `report.v1`, is what the builder edits, what the AI writes, what MCP
   saves and what every output is drawn from. There is no second path.
3. **AI proposes, Kelta computes.** A model writes a definition that Kelta checks and runs. Every number a reader sees comes
   from the query engine, including the numbers inside an AI summary.

### Where it sits beside what exists

| | What it is | Example |
|---|---|---|
| Metric (p8/09) | One governed number | Bookings |
| **Report (new)** | A question answered: data sets, calculations and a layout. Can be run, shared, scheduled, sent | Bookings by region, this half |
| View or dashboard (p2/43) | A page of the app. May hold report blocks | Home |

A report uses metrics wherever one fits, so "bookings" means the same thing in every report.

### Not in this phase

SQL written by users; joins between any two collections that have no relationship; data outside Kelta (p10/17's extraction
remains the way out to a warehouse); public links with no sign-in; user groups; a second query engine; dashboards as a new
thing; forecasting.

## 2. What exists and what is missing

| Area | Can reuse | Missing |
|---|---|---|
| Query | `_aggregate`: one collection, grouped, with the caller's record scope and field access applied (`core-query/src/aggregate.rs`); metrics with a comparison period | Fields of related records, distinct count, median, a filter per value, sort by value, top N, subtotals, pivots, OR, saved relative dates, calculations over totals |
| Layout | `view.v1`, the shared UI core (`kn-ui-core`) that draws web, Apple and the MCP app; the view builder; `kn.chart`, `kn.stat`, `kn.data-table` | Pivot table, totals rows, more chart kinds, personal ownership (the builder needs `CUSTOMIZE_APPLICATION`) |
| Paper | Typst documents with grids and page setup (p6/12, p6/18 part A) | Charts on paper; a document that belongs to a report instead of one record |
| Files | `EXPORT_RECORDS` list export as CSV and JSON | An Excel writer |
| Schedules | `scheduled-jobs`: cron, time zone, calendar, run-as (admins only) | Schedules a normal person owns |
| Delivery | kn-notify: email, inbox, push; connectors for chat | Email attachments |
| Run as a person | `RecordGate::run_identity`, proven in calculation runs (`kn-core/src/calculations/acting.rs`) | A caller for reports |
| MCP | Tools generated from `x-kn-agent`; own-item tools such as `create_own_list_view`; `show_view` draws a page in the chat | A report toolset |
| AI | The LLM step (p10/12): models, prompts, checked structured output, quotas, cost | A use outside flows; any AI screen in the product |
| Sharing | `personalField` (mine or everyone's) | Sharing one item with chosen people, profiles or parts of the organization |

**Known defects that touch this phase.** p8/39 (flow runs below the root cannot call module actions, and notify's answer is
refused) must land before slice R7's flow tool can send a report. One more is fixed in R1 (its R44): `_aggregate`
with `groupBy` on a key of a `DEFINED_VALUES` field answered `500`, because it selected the raw column.

## 3. Shape of the system

```text
 Builder      "Ask" in Kelta      Any AI over MCP      Module package / config tree
    \               |                    |                    /
     +--------------+---- report.v1 -----+-------------------+
                             |
                   check  (one checker: shape, fields, access, limits)
                             |
        run as the reader:  query plan -> Postgres -> shape -> calculations
                             |
                       report result (typed tables + what was hidden)
             /          |            |            |            \
        screen       phone       MCP app       PDF (Typst)    Excel / CSV
     (kn-ui-core)                               |
                                     subscriptions -> email, inbox, push, chat
```

New crate `kn-core/crates/core-reporting`: the definition model, checker, planner, shaping and calculations, with no I/O. SQL
stays in `core-query`, access in `core-authz`, jobs in `core-jobs`. Routes and storage are in `kn-core/src/reports/`.

**Decision: Postgres, not a second engine.** The roadmap mentions DataFusion for a semantic layer. Reports need the caller's
record scope and field access inside the query, which exists in SQL today and nowhere else. A second engine would have to
repeat that security. We extend `core-query` and keep the planner behind a trait, so a replica or a column store can be added
later without touching definitions.

## 4. The definition: `report.v1`

`kn-protocol/schemas/reporting/report.v1.schema.json`. An example, shortened:

```json
{
  "schemaVersion": 1,
  "parameters": [
    { "key": "period", "type": "dateRange", "label": "Period", "default": { "preset": "this-half" } }
  ],
  "datasets": [{
    "key": "won",
    "collection": "opportunities",
    "filter": { "all": [
      { "field": "stage", "op": "eq", "value": "closed_won" },
      { "field": "closeDate", "op": "within", "value": { "param": "period" } } ] },
    "rows":    [{ "key": "region", "field": "account.region" }],
    "columns": [{ "key": "month", "field": "closeDate", "bucket": "month" }],
    "values":  [
      { "key": "bookings", "metric": "bookings" },
      { "key": "deals", "fn": "count" },
      { "key": "share", "calc": { "fn": "shareOf", "value": "bookings", "of": "column" }, "format": { "kind": "percent" } } ],
    "compare": "previous",
    "sort": [{ "by": "bookings", "dir": "desc" }],
    "limit": { "rows": 10, "other": true },
    "totals": ["rows", "columns"]
  }],
  "layout": { "nodes": [ "…view.v1 nodes whose source is {kind: report, dataset: won}…" ] },
  "paper":  { "size": "letter", "orientation": "portrait", "repeatHeader": true, "footer": "pageNumbers" },
  "summary": { "enabled": true, "instructions": "Name the biggest mover first." }
}
```

- **Datasets.** One to eight. Each has one root collection. A report may put several side by side, or blend them on a shared
  row key (budget beside actuals). Datasets are always totalled first and blended after.
- **Related fields.** A path may follow to-one references up to two steps: `account.region`, `account.owner.name`. To report
  on children, start from the child. This makes double counting impossible.
- **Values.** A metric, or `count`, `countDistinct`, `sum`, `avg`, `min`, `max`, `median`, `percentile`, each with its own
  optional filter ("won value beside all value").
- **Calculations.** Over totals only: arithmetic between values through `core-formula`, plus `shareOf`, `runningTotal`,
  `change`, `rank`, `movingAverage`. Division by zero gives an empty cell, not an error.
- **Rows and columns.** Up to four row and two column fields, with date and number buckets, top N with "Other", sort by any
  value, subtotals. A detail list (no grouping, chosen columns) is the same dataset with `"kind": "records"`.
- **Filters** use the list grammar plus AND/OR groups, and the tokens of `relative-value.v1` (today, now, the reader, the
  reader's org node).
- **Money.** p10/03's rule holds: amounts of different currencies are never added. A report over a variable-currency field
  must group by currency or pin one, and the builder offers both.
- **Parameters** are the controls a reader sees at the top. Changing one never changes the saved report. A record page passes
  its record as a parameter.
- **Layout** reuses `view.v1` nodes, so existing renderers, the builder and accessibility work carry over.
- **Versions.** The definition is a versioned document. Each save keeps a version; a reader can see and restore them.

The members arrive with the slice that reads them: `parameters` and `datasets` in R1, `layout` in R2, `summary` in R4, `paper`
in R5.

**One checker** (`POST /api/report-checks`) answers with problems at JSON pointers and plain words. The builder, the AI's
repair loop, MCP, packages and the CLI all use it.

## 5. Running a report

**Plan.** Each dataset becomes a small, fixed number of statements: root collection, the caller's `ReadScope`, joined to-one
targets each with *their own* `ReadScope`, grouping, `GROUPING SETS` for subtotals. The database picks the top N where it can.
Pivoting, comparison, blending and calculations happen after, in Rust, on the grouped rows.

**When a reader cannot see part of it:**

| Case | What the reader gets |
|---|---|
| A record they cannot open | Left out, as in lists |
| A related record they cannot open | The row stays, grouped under "No access", so totals still match the root collection |
| A field they cannot read, used as a value or group | That value or group is removed and the report says so: "1 column is hidden from you" |
| A field they cannot read, used in a filter, a sort, or to choose the top N | The dataset does not run and says why. Dropping a filter silently would change every number; ordering would reveal the hidden values |
| A collection they cannot open | That dataset's blocks show "You don't have access" |

Today a hidden field in `_aggregate` is a `403` for the whole request. That stays for `_aggregate`; the table above is the
report rule.

**Freshness and cost.**

- Live by default. The result says when it ran.
- Limits are settings: longest live run (20 s, under the request's own limit), groups per dataset (5,000), detail rows on screen (2,000), concurrent runs per
  person and per workspace. Too many groups is an answer the reader can act on ("Narrow the dates or keep the top 100"),
  never a cut-off table that looks complete.
- A report that times out live can be run in the background, as a job, and the page says when it is ready (R2).
- Cached results come later, and only per access fingerprint (scope plus field access), so two people never share a result
  unless their access is the same. R1 measures first.
- R1 adds a benchmark with a million-row collection and records the plan it gets. An admin sees the slowest reports (Setup).

**Drill through.** Any cell opens the records behind it: the dataset's filter plus the cell's row and column keys, as an
ordinary record list. It runs as the reader, so the list can never show more than the total did.

## 6. Ownership, sharing and permissions

### 6.1 Collections

| Collection | Holds | Notes |
|---|---|---|
| `reports` (`rpt`) | name, description, folder, definition, `ownerId` | Private by default. `visibility` is worked out from the owner and the shares ([R2](02-reports-and-sharing.md) R3, R4) |
| `report-folders` | name, parent, order | Folders sort; they never grant access |
| `report-shares` | report, one grantee (user, profile or org node), `open` or `edit` | An org node may include the ones below it |
| `report-runs` | who, when, parameters, status, duration, size, stored result or files | Kept 90 days (setting) |
| `report-schedules` | report, owner, schedule, condition, recipients, formats, channels, on or off | §8 |
| `report-deliveries` | run, recipient, channel, status, reason | |

Each gets `x-kn-tree`, `x-kn-caller` and `x-kn-agent` tags like any other. A report published to the whole workspace is in the
config tree, so it moves between sandboxes and packages; a private or shared one is not, as with personal list views.

### 6.2 Who sees a report

`private`: its owner. `shared`: the people, profiles and org nodes named. `workspace`: every member; the report then belongs to the
workspace and not to a person. A holder of `MANAGE_REPORTS` can list them all by name and take one over, which is logged.
A report someone cannot open does not appear in search, in lists or by id (`404`).

When an owner is deactivated, their reports stay, subscriptions pause, and an admin may hand them to someone else. When a person is
anonymized, their unshared reports are deleted with their other personal rows.

### 6.3 Permissions

| Permission | Allows | Seeded on |
|---|---|---|
| `CREATE_REPORTS` | Try out and save own reports | Every member profile; not portal users |
| `SHARE_REPORTS` | Share with people, profiles, org nodes | Same |
| `PUBLISH_REPORTS` | Make visible to the whole workspace | Managers and admins |
| `EXPORT_REPORTS` | Download PDF, Excel, CSV | Every member |
| `SEND_REPORT_COPIES` | Send figures from your own access to others | Nobody |
| `MANAGE_REPORTS` | Everyone's reports, limits, AI switches | Admins |

Profiles are the tenant's data; these are seeds, not rules in code. Reading a report shared with you needs no permission.
Exporting detail rows, as opposed to totals, also needs `EXPORT_RECORDS` (Q6).

### 6.4 Copies

"Everyone gets a copy of mine" runs the report once as the sender and sends that result. It shows people numbers they could not
get themselves, so it needs `SEND_REPORT_COPIES`, the sender sees a clear statement of what will happen, and the audit log
records the report, the sender, the recipients and the parameters. Addresses outside the workspace can only get copies, only on
domains an admin listed; the list is empty by default. A setting can suppress groups smaller than N in copies.

## 7. AI

### 7.1 Over MCP (any assistant)

The spec is [`03-ai.md`](03-ai.md); where it differs from this section, it wins. A new toolset `reports` in
`kn-protocol/schemas/agent/toolsets.json`. Tools are generated from the API, as nearly all others are:

| Tool | Does | Tier |
|---|---|---|
| `describe_report_format` | The definition format with worked examples (R1); with a collection, what it offers this person (R4) | read |
| `preview_report` | Checks a definition and runs it without saving (R1) | read |
| `create_record` and `update_record` on `reports` | Saves a private report | write |
| `list_records` and `get_record` on `reports`, `run_report`, `drill_report` | Those the person can open; no second tool for a job one already does | read |
| `explain_report_change` | What moved one figure | read |
| `show_report` | Draws it in the chat; the app loads the rows itself, so they do not pass through the model | read |
| `draft_share_report` | A plan the person confirms: who, and what they will be able to do | plan |
| `create_report_schedule` (R6) | Saves a schedule, always switched off until the person turns it on in Kelta | write |

"Make me a report of overdue invoices by account manager, save it" is: read the format, `preview_report`, fix any problems,
`create_record`, `show_report`. An assistant acts as the person, so it can never report on more than they can see, and it can
never publish, send or start anything by itself. Copies are not offered over MCP. The toolset has eight
tools of at most 4 KB each: a definition is a plain object there, and its format is read once, when it is needed.

### 7.2 Inside Kelta

- **Ask.** `POST /api/report-drafts {question, report?}` starts a job that returns a definition, what it assumed ("I read
  *bookings* as won opportunities by close date") and any questions back. The same call with a report edits it ("split it by owner").
- **Summary.** Two to four sentences above the figures. The model returns text with references such as
  `{f12.change}`, codes of figures the server worked out; the page fills in the value. Text with a bare number or a reference that does not
  resolve is refused and retried once, then the summary is left out. A summary is marked as written by AI.
- **What changed.** Extends the metric driver results (p8/09) to any value of a report.

Both use `core-llm`, taken out of the flow tool so a route can call it. They follow `llm.enabled` (off by default), the
workspace's model choice, quotas and cost records. `kn-ai` stays dropped.

**What the model is given.** For a draft: the question; names, types and picklist labels of the collections and fields *this
person* may read; metric definitions. For a summary: the report's totals. Never single records. Labels and values are data
that users typed, so they go in as quoted data and the output can only be a definition or a summary; a hostile field label can
produce at worst a wrong draft, which the checker and the reader's access still bound. Fields marked personal are left out
while the setting says so.

**How we know it is good.** R4 ships a test set of about 60 questions over the acceptance fixtures, each with the expected
collection, groups, values and filters. It is scored on result equality, not on text, and run when a prompt or model changes.
The first score is with Claude Sonnet 5.6 (Craig, 2026-12-30).

## 8. Schedules and delivery

A subscription belongs to a person, not an admin. It sits on the `scheduled-jobs` engine with a new job type, `report.deliver`.

1. At the time (cron, time zone, optional "skip holidays" from a p10/20 calendar) the job lists the recipients. Profiles and org
   nodes are resolved then, so joiners and leavers are right.
2. For each recipient it runs the report **as that person**, evaluates the condition on *their* figures ("only when overdue is
   above 0"), and sends.
3. Every step is recorded in `report-deliveries` with an idempotency key, so a restart never sends twice.

- **Channels:** email, Kelta inbox, phone notification; chat through a connector the admin set up. A chat channel has many
  readers, so posting to one is a copy (§6.4) unless it carries only a link.
- **Formats:** in the message (figures, one chart, the summary), PDF, Excel, CSV, or a link only. Attachments above a size
  setting become a link.
- **Recipients are in charge.** Everyone can stop a report from the message or their settings. The sender sees that it
  arrived, never what it showed the other person.
- **Failures** are retried with the notify rules, shown in the run history with the reason, and tell the owner. After five
  failures in a row the subscription pauses.
- **Alerts** are the same thing with a condition and a frequent check. "Tell me when open invoices pass $250,000" needs no
  separate engine.
- **Pacing.** Notify allows 1,000 flow sends an hour today. Deliveries get their own budget, spread over a window, so a Monday
  8:00 report cannot starve password resets.

kn-notify gains attachments (it has none): references to stored files, fetched at send time, with a size limit.

## 9. Output

| Output | How |
|---|---|
| Web, Apple, MCP app | The render tree of `kn-ui-core`; new source kind `report` |
| PDF | Typst from the same layout: two columns become one or two by width, tables break across pages with repeated headers, interactive parts are dropped. The run is the document's owner in place of a record |
| Excel | `rust_xlsxwriter`: one sheet per dataset with real numbers, dates and formats, plus a sheet naming the filters, the time and the person. Text starting with `=`, `+`, `-` or `@` is written as text |
| CSV | One dataset, same escaping |

**Charts are drawn once.** Chart geometry is TypeScript today (`blocks/src/chart/layout.ts`), so paper cannot use it. It moves
to Rust in `kn-ui-core`, used by the web and Typst, with the existing pictures as the proof that nothing moved. Apple keeps
Swift Charts over the same model ([R3](04-builder.md) R31).

**New blocks:** `kn.pivot` (sticky headers, subtotals, shading, keyboard grid), `kn.report` (a saved report on any page), and on
`kn.chart`: 100% stacked, scatter, share (six parts at most) and a reference line. No charts with two vertical axes.

**Color.** The product's chart colors do not pass the color-blind check on their own (slots 3 and 4 are too close, slot 2 is
too gray). Reports therefore always carry direct labels or a legend plus a table, and R3 adds patterns for black-and-white
print. Changing the palette is a separate decision.

## 10. Fit with the rest of Kelta

| Feature | What reporting adds |
|---|---|
| Lists | "Report on this list" starts one from the list's filters and columns |
| Record pages | A Reports tab: reports that take this collection as a parameter, already filtered |
| Home and pages | The `kn.report` block; people may add their own to their home page |
| Metrics | Preferred values in reports; "Save as metric" for admins |
| Flows | `report.run` returns totals or files, so a flow can branch on a figure or attach a report. Long runs go through the queue, since a flow tool stops at 30 s |
| Approvals, lifecycles, calculation runs | Their collections report like any other. Data snapshots (p10/07) give "as of month end" as a dataset source later |
| Modules and packages | A package can ship reports and folders. `kn-billing` can ship "Revenue by plan" with no code |
| Config tree, sandboxes, CLI | Workspace reports travel; `kelta reports` with `list`, `run`, `export` and `check` |
| Search | Reports by name and description |
| Audit | Shared, published, exported, copied, taken over |
| Observability | Run time, rows and cost per report |
| Apple | Reading, parameters, drill, share; building stays on the web |
| Erasure and retention (p10/08) | Stored results and files are covered by both |

## 11. Screens

On the [canvas](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), one row per step:

| Row | Screens |
|---|---|
| Find it or ask for it | Library with the ask box; Ask with the draft beside the conversation; the same from an AI assistant |
| Build it | Data (values, rows, columns, filters, live result); Layout; the PDF |
| Read it | Report; drill through; phone; dark |
| Share and deliver | Share; schedule; run history |
| Everywhere else | On a record; on Home; admin setup |

Names, companies and numbers there are invented.

## 12. Contracts

New in `kn-protocol/`, before code (rule 9), JSON:API throughout:

- `schemas/reporting/`: `report.v1`, `report-result.v1`, `report-schedule.v1`, and a conformance set (definition + data +
  expected result) that the engine, the builder and MCP all run.
- Resources: the collections of §6.1.
- Operations: `report-checks`, `report-previews` (run unsaved, nothing kept), `report-runs` with
  their results and files, `report-drills`, `report-shares`, `report-transfers`, `report-drafts`, `reports/{id}/versions`.
- `view.v1`: source kind `report`. `documents`: an owner that is a report run. Notify's email message: `attachments`.
- Events through the outbox: `report.shared`, `report.run.completed`, `report.delivery.failed`.

## 13. Slices

One PR each, in the order of the table: R4 comes before R3 (Q7). "Security" means Craig reviews the spec and the PR (rule 10).
Specs: [R1](01-report-engine.md), [R2](02-reports-and-sharing.md), [R4](03-ai.md), [R3](04-builder.md),
[R5](05-paper-and-files.md), [R6](06-delivery.md), [R7](07-everywhere.md).

| Slice | What it delivers | You can then | Needs | Security |
|---|---|---|---|---|
| **R1 Engine** | `report.v1`, checker, extended `core-query`, shaping, calculations, previews, benchmark | Run any report through the API | — | yes: related-record access |
| **R2 Reports** | Collections, sharing, permissions, runs, library and reader screens, parameters, drill through, `kn.pivot` | Open, share and explore reports | R1 | yes: sharing |
| **R4 AI** | MCP toolset, Ask, summaries, the question test set | Ask for one, in Kelta or any assistant | R2 | yes: MCP, model input |
| **R3 Builder** | Data and layout screens, new chart kinds, chart geometry in Rust, versions | Build one by hand | R2, R4's source card | in part: versions, listed paths |
| **R5 Paper and files** | PDF, Excel, CSV, notify attachments | Print and download | R2, R3's geometry | yes: files, notify |
| **R6 Delivery** | Schedules, conditions, copies, history, alerts | Get it every Monday | R5 | yes: runs as others |
| **R7 Everywhere** | Record tab, Home, lists, flow tool, packages, CLI, Apple, admin setup | Use reports across Kelta | R6 | in part: flow tools, packages |

```text
R1 -> R2 -> R4 -> R3 -> R5 -> R6 -> R7
```

R4 does not wait for the builder, so asking an assistant for a report works before the hand-built path is finished. Limits and
the AI switches are settings from the first slice that needs them; R7 only gives them a screen.

## 14. Tests

- **Access** is the largest risk, so R1 carries a matrix: root scope × related scope × hidden field × org node × portal user,
  comparing each report total with a brute-force count of the records that person can list.
- **Correctness:** property tests of the planner and the shaping stage against a naive in-memory evaluator on random data.
- **Conformance set** run by core, the web and MCP.
- **Delivery:** crash between send and record, a recipient who lost access between scheduling and sending, a condition true for
  one person and false for another, a daylight-saving change.
- **Files:** page snapshots of PDFs; Excel files opened with `calamine` and compared cell by cell.
- **AI:** the test set (§7.2); a model answer with an invented number; a field label carrying instructions.
- **Screens:** axe, keyboard and visual baselines through the story harness; black-box suites in `acceptance/reports/`.

## 15. Risks

| Risk | Answer |
|---|---|
| A total reveals records a person cannot open | One scope path in SQL, shared with lists; the R1 matrix; security review |
| Two people see different numbers and do not trust it | The report always says whose data it is built from and what was hidden |
| Slow reports hurt the database | Time and concurrency limits, separate job queue, benchmark, admin list; a replica is the next step |
| AI writes a plausible but wrong report | Assumptions are shown, the definition is readable, metrics are preferred, scored test set |
| Two PDF and layout paths drift apart | One layout, one chart geometry, shared fixtures |
| Email volume | Own budget, pacing, recipients can stop, auto-pause |
| The engine grows into a BI tool | §1's "not in this phase" list; new needs come as a spec row |

## 16. Questions for Craig (answered)

Craig accepted every recommendation on 2026-12-30.

| # | Question | Decision |
|---|---|---|
| Q1 | Reverse the 2026-11-17 decision for reports, and allow AI inside Kelta for them? | Yes to both, on the LLM step already built. `kn-ai` and `kn-analytics` stay dropped as modules. The slice R1 PR updates ROADMAP and the inventory |
| Q2 | Whose data does a shared or sent report show? | The reader's, always. A copy of the sender's figures is a separate permission nobody holds at first |
| Q3 | Who may create reports? | Every member, switched on by default; portal users not |
| Q4 | Share with whom? | People, profiles and org nodes. Groups do not exist in Kelta; add them as their own feature if you want them |
| Q5 | Send to addresses outside the workspace? | Built, but off until an admin lists domains; copies only |
| Q6 | What does downloading detail rows need? | `EXPORT_REPORTS` for totals; also `EXPORT_RECORDS` for record rows, so reports are not a way around the list export rule |
| Q7 | What comes first after R2? | R4 (AI and MCP), then R3. It reaches your "ask for a report on anything" soonest |
