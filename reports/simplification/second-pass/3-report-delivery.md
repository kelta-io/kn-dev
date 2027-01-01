# Second pass, area 3: report schedules, copies and alerts (p11/06)

Read on `origin/main` at `5700f045f`, by reading only. Nothing was built or run. Paths are relative to the repo root.
"Product" lines leave out inline test modules and test files; counts are from `wc -l` and a small splitter script, so
they are close, not exact. Every estimate for a change comes from reading, never from a trial change.

## 1. Summary

The first plan said p11/06 would add "its own clock abstraction, calendar rescan, run log and condition language". As
built, **two of those four did not happen**:

- **Clock and calendar rescan: reused.** There is still one cron parser, one slot calculation and one rescan. The
  amended spec (R5) took the slot arithmetic out of `scheduled_job` into a trait, and `report_schedule` is the second
  table on it. The plan's row for p11/06 is wrong on this point and must be rewritten.
- **Run log: its own**, with a recorded reason that holds (what an owner may see depends on whose figures a row is about).
- **Condition: its own**, 295 lines, five comparisons. The plan's "make it a formula" is no longer worth doing.

What the first plan did not foresee is where the real duplication landed:

1. A **second work queue built on top of the job queue** (`turns.rs`, 556 lines): its own claiming, tries, backoff and
   crash recovery, on rows, because the job queue has no per-kind limit.
2. **kn-notify now knows reports by name** in four places (a stop kind, a budget "purpose", two attachment kinds, a
   core client call). No fourth worker was added: delivery goes through the one `notify` operation.
3. Small copies: a second notify-port client in `reports/`, the preference order again in SQL, cron-to-words three
   times, "act as the owner" inlined in two older handlers.

Honest total: about **−600 to −800 product lines** (F2, F4, F7 to F9, F12, the verified part of F6). Fewer rules, not size.

## 2. What was built, measured

| Part | Files | Product lines |
|---|---|---|
| `kn-core/crates/kn-core/src/reports/schedules.rs` + `schedules/` (20 files; includes p11/07's `flow_sends.rs` 281 and `terms.rs` 152) | 21 | about 7,070 |
| `core-reporting/src/condition.rs` (+139 test) | 1 | 295 |
| `core-report-files/src/message.rs` | 1 | 113 |
| `core-jobs`: `clock.rs` 423 new; `scheduler.rs` 481 → 319; `calendar_rescan.rs` 140 → 102 | 3 | net +223 |
| Migration `0453_report_schedules.sql`: 8 tables | 1 | 238 |
| kn-notify (21 non-test files changed) | 21 | +1,308 −221 |
| Web screens `kn-sdk-web/packages/blocks/src/report-schedule/` (without tests) | 16 | 3,697 |
| kn-cli `scheduleWords.ts` 109 + `approvePlan.ts` +33 | 2 | about 140 |
| kn-mcp `operations.rs`, `describe.rs` | 2 | +31 |
| Contracts (`kn-protocol/`, schemas and OpenAPI) | 33 | +5,746 |
| DB tests `authz_it/reports/schedules*` | 4 | 2,086 (test) |

The whole commit `af18c1953` adds about 29,000 lines; roughly 4,000 are tests, 2,800 generated, 5,700 contracts.

## 3. Answers to the seven questions

### Q1. How a schedule fires; every recurrence and every run log

A report schedule fires from the **same scheduler** as every job. `core_jobs::clock::Timetable`
(`core-jobs/src/clock.rs:118`) is "a table with a cron"; `Scheduler::with_table` (`scheduler.rs:104`) and
`Rescan::with_table` (`calendar_rescan.rs:43`) take more than one. `kn-core/src/lib.rs:496-498` and `:1156` register
`reports::schedules::clock::Reports` (`reports/schedules/clock.rs:141`, 213 lines: statements, `in_progress`, `start`,
`skip`, `undefined`, `upkeep`). It has no cron code of its own.

**Recurrence evaluators in the tree** (all seen today):

| What | Where | Used by |
|---|---|---|
| Cron, with zone and DST | `core-jobs/src/cron.rs` (287 product) | `scheduled_job`, `report_schedule`, the schedule form's checks (`schedules/form.rs:414`, `api.rs:475-521`) |
| Non-working days on a slot | `core-calendars/src/slots.rs`, called from `clock.rs:374` | both tables |
| Repeating periods (`unit`, `every`, anchor, `daysOfMonth`) | `core-calendars/src/periods.rs` (231) | calendars' periods. A span, not an instant: right to keep apart |

Scheduled flows are `scheduled_job` rows of type `flow.run` (`core-flow-runs/src/job.rs:51-59`), so they use the same
clock. Only one system collection has a `cron` field: `scheduled-jobs`. No RRULE anywhere. No second cron parser in Rust.
In TypeScript and the UI core there are three readers of a cron **as words** (finding F7).

**Run logs** (tables that record "this ran, it ended so"):

| Table | Kind | Note |
|---|---|---|
| `job_run` | collection `job-runs` | scheduled and manual jobs |
| `flow_run`, `flow_run_step` | collections | flows |
| `bulk_job` (+ rows, results) | collection | bulk jobs |
| `calculation_run` | collection | plan recommends removal |
| `report_run` (+ result) | collection `report-runs` | who ran which report |
| `report_schedule_run`, `report_delivery`, `report_delivery_part` | **plain tables, own routes** | p11/06 |
| `connector_request`, `config_git_push`, `erasure_request`, `llm_call` | collections | each one call or one job |
| `document_attempt`, `defined_value_revalidation_job`, `legacy_migration_run` | tables | |
| `notify.email_message`, `push_message`, `channel_message`, `notification_send`; `identity.delivery_intent`, `delivery_work` | other services | three message tables in kn-notify |

`report_schedule_run` is not a copy of `job_run`. It is the parent of a work list (one delivery per recipient) and holds
what the run agreed to (`agreed`, `data`, the sealed test form). See F2 for the part that is a copy.

### Q2. The alert condition, and every condition evaluator

A report alert's condition is **its own small language**: `{dataset, value, of: total|anyGroup, is:
above|below|risesBy|fallsBy|notEmpty, amount, repeat}` (`core-reporting/src/condition.rs:48-67`), judged on a finished
`report-result.v1` (`:180`), with exact decimals. It is not a formula.

| Evaluator | Where | Engine |
|---|---|---|
| Validation rules, `applicableWhen`, lifecycle guards, approval conditions, seal rules | `core-metadata/src/conditions.rs` (794) and siblings | shared formula (`core-formula`, 8,060 lines with tests) |
| Report calculations over value keys | `core-reporting/src/calc.rs:6` | shared formula |
| View `visibleWhen` | `kn-ui-core` (`controller.rs`, `record_view.rs`) | shared formula |
| List filters, report filters `{field, op, value}` in `all`/`any` | `core-query/src/grammar*`; `report.v1` `$defs.condition` | one filter grammar, reused by reports |
| Document template conditions | `documents-render/src/condition.rs` (327) | own |
| Form layout rules | `core-documents/src/forms/values.rs:559` | own, same JSON as documents (first plan's finding, still there) |
| Flow `Choice` | `core-flows/src/definition.rs` | own |
| **Report alert condition** | `core-reporting/src/condition.rs` (295) | **own, new** |
| Metric thresholds | none: `metric-definition.v1` has `goodDirection` only | |
| The alerting module outside the repo | no port of its own in `kn-protocol/`; it requires `kn-notify.send` | see Q6 |

The report alert is the only place in the tree that compares an **aggregated number** with a line. So it is a fourth
own shape, but it duplicates no other evaluator.

### Q3. Who receives this

Modelled in several places, with the **rules** shared and the **tables** not:

| Model | Table | Shape |
|---|---|---|
| Who may open a report | `report_share` (`0449_reports.sql:44`) | user, profile or node (+ below) |
| Whom a schedule is sent to | `report_schedule_recipient` (`0453:44`) | the same three, plus address and chat |
| Who stopped one schedule | `report_delivery_stop` (`0453:207`), `report_schedule_gone` | schedule or flow sender × user or address hash |
| What a person switched off | `notification_preference` (collection; user × category or template × channel) | read by kn-notify |
| Addresses that get no optional mail | `email_suppression` (`0094`) | address × reason |
| Where a person is reached | `notification_destination`, push devices, `channel_provider.targets` | |

Shared today (credit): naming limits are the share's own (`rules::may_name`, `schedules/recipients.rs:93-95`); "can this
person open it" is `core_authz::sharing::opens` (`sharing.rs:91`, used at `recipients.rs:208`); the form's people search
is the share's route `/api/report-grantees` (`report-schedule/port.ts:159`); turning a profile or node into people is new
and generic, `core_identity_data::assignments::{with_profile, at_node}` (`assignments.rs:259-266`).

Not shared: see F4 (preference order twice) and F5 (the stop). No record followers or watches exist in the tree.

### Q4. How a scheduled report reaches a person

Through the one port, `kn-notify.send` operation `notify`, like everything else (`schedules/sending.rs:225`, template
`report.delivery`, the delivery id as the idempotency key). Email carries the figures, a chart picture and up to five
files; in-app and push carry the title and a link; a chat channel gets a post. kn-notify fetches each file from core
right before each attempt (`schedules/files.rs:31`), so no bytes sit in the mail queue.

**No new worker.** kn-notify still has three: `src/worker.rs` (497), `src/push/worker.rs` (707 product),
`src/channels/worker.rs` (464 product). I diffed the run loops again today:

- push (`push/worker.rs:169-229`) against channel (`channels/worker.rs:186-246`): **one differing line**, the consumer.
- mail (`worker.rs:163-232`) against push: 21 differing lines, of which one is functional; the rest is formatting and
  comments.
- `broker_down`, `finish`, `nak`: three copies, differing only in a module path and a named constant.

So the first plan's claim stands. p11/06 paid for the three tables: migration `0018_report_deliveries.sql` adds
`unlisted` to `email_message`, `push_message` and `channel_message`, and rewrites the `delivery_v` union view.

What p11/06 added to kn-notify (about 1,300 lines): port version 6 (`address`, `stop`, `purpose`, `unlisted`, five
attachments, `statuses` by notification), a second kind of one-click token and two pages (`unsubscribe/token.rs`,
`unsubscribe/mod.rs`), the stop link in the mail worker (+42), inline chart attachments (`smtp.rs`, `attachments.rs`).
None of it sits beside an existing worker doing the same. See F5 for what is report-specific in it.

### Q5. Who a scheduled run acts as (report only; security path)

| Work | Acts as | Where |
|---|---|---|
| A scheduled job | nobody: `NodeContext::system(tenant, "core.job-run")`, at the root | `core-jobs/src/scheduler.rs:214` |
| A scheduled flow | the scheduled job's `runAs` user (an email), at the root or per node on a fan-out | `core-flow-runs/src/job.rs:59-61` |
| Bulk job, defined-value revalidation, calculation run | the owner, through the assignment stored on the queue job | `bulk_jobs/batch.rs:512-523`, `defined_fields/revalidate.rs:736-747`, `calculations/acting.rs:36-66` |
| **Report schedule: the queue job** | nobody (`NodeContext::system`) | `schedules/turns.rs:255` |
| **Report schedule: each message** | own figures: the **recipient**, in the assignment that made them a recipient. Copy: the **owner**, in the assignment they made the schedule in. Both through `calculations::acting::acting_at`, asked again before each message and each file fetch | `schedules/reading.rs:176`, `opening.rs:67`, `files.rs:27` |

One primitive (`RecordGate::run_identity` / `bound_run_identity`, `core-authz/src/records.rs:383`), three picking
rules: nobody, a configured `runAs`, the row's owner or recipient. That is right: they are different jobs. The report
rule had to put the person on the row, because one queue job serves many people. See F8 for the small copy.

### Q6. Overlap with the alerting module

None in what it judges. Specs p6/01 and p6/02 describe kn-alerting as watches on **outside things**: a target
becomes available, pollers report it, a matcher alerts the member. It provides no port; `kn-protocol/` holds none for
it. Its manifest requires `kn-notify.send` v1 and, optionally, `kn-billing.entitlements` (p6/02 C1, C12), and it sends
with the delivery's id as the idempotency key, as report delivery does. It holds no threshold on a number over time. A
report alert is a threshold on an aggregated figure of Kelta's own records. p11/06 §1 says the same. **KEEP APART.**
The shared part is already shared: both send through `kn-notify.send`. I did not read the module's code.

### Q7. CLI and MCP

- **kn-mcp: no hand-written tool.** `draft_create_report_schedule` comes from one table row,
  `core-authz/src/agent_tier.rs:126` (`plan("POST", "/api/report-schedules", "createReportSchedule")`). The change in
  kn-mcp is generic: a per-toolset size cap read from `toolsets.json` (`operations.rs`, `describe.rs`, +31). **ALREADY
  REUSED.**
- **kn-cli: one per-feature branch.** `approvePlan.ts:288` tests `operationId === 'createReportSchedule'` and calls
  `scheduleWords.ts` (109 lines) to print the plan in words. No other operation has this. See F7.

## 4. Findings

### F1. One clock for both tables. Verdict: ALREADY REUSED
- Evidence: `core-jobs/src/clock.rs:118-171` (trait), `:206-271` (one `tick` and one `rescan` for any table);
  `scheduler.rs:220-282` (`scheduled_job` as the first table); `reports/schedules/clock.rs:141-213` (the second);
  `kn-core/src/lib.rs:496-498, 1156`. Cost: +223 net lines in core-jobs, 213 in reports.
- The first plan advised one platform-managed `scheduled-jobs` row per schedule. What was built is at least as good:
  no second row to keep in step, and no personal data in a config collection. Do not redo it.
- Plan change: delete "its own clock abstraction, calendar rescan" from the p11/06 row, and drop the "900 to 1,300
  lines never written" figure for p11/06. Confidence: VERIFIED.

### F2. A second queue on top of the job queue. Verdict: MERGE (extend `kn-jobs`)
- Evidence: `reports/schedules/turns.rs` (556 lines). It enqueues a job with `max_attempts: 1` and empty payload
  (`:248-254`) that "takes whatever is next", and then re-implements on rows what `kn-jobs` already does for jobs:
  - claiming with a holder check: macros `free!` and `due!` (`:143-177`), `take` (`:295-331`), an advisory lock (`:184`);
  - tries and backoff: `attempts`, `not_before`, `TRIES`, `AGAIN` (`:34-37`, `released` `:334-371`);
  - crash recovery: `stands` (`:193`) called from the clock's `upkeep` hook at every tick of every tenant
    (`schedules/clock.rs:204`, `core-jobs/src/clock.rs:168, 231`);
  - columns `job_id`, `attempts`, `not_before`, `worked_at`, `going`, `opened` on two tables (`0453:88-97, 129-134`).
  `kn-jobs` has leases, attempts, doubling backoff, timeouts, `give_up` and a per-tenant limit
  (`kn-sdk-rust/crates/kn-jobs/src/queue.rs:94-128, 201-227`, `worker.rs:138-165`).
- Why it was built so (spec R8, §9 B1, S13): deliveries must hold only **one** of a workspace's two job places, runs
  must take turns, and waiting for the hourly budget must not count as a try. `kn-jobs` can express none of the three:
  its limit is per tenant for all kinds, and a retry always counts.
- Single mechanism: give `kn-jobs` (a) a limit per kind per tenant and (b) an outcome "later, without counting a try".
  Then a run is a chain, as bulk jobs already are (`bulk_jobs/batch.rs:649-664`: the batch enqueues the next one in its
  own commit, and the queue retries): one queued job per run naming the next delivery, which enqueues its successor in
  the same transaction, also from `give_up`. Oldest-first over one job per run gives the turns. `upkeep`, `stands`, the
  advisory lock and the six columns go.
- Other users of (a): bulk batches, calculation chunks and revalidation pages chain the same way and today share the
  tenant limit with no way to cap one kind. I read only the bulk handler; the others are LIKELY.
- At risk: R8 fairness, R10 "never twice" (the delivery id stays the idempotency key), R15 (three tries, none after a
  timeout), R20 (budget wait). All four have DB tests in `authz_it/reports/schedules/runs.rs` (916 lines), which would
  have to pass unchanged.
- Estimate: `turns.rs` 556 → about 250, `clock.rs` upkeep and migration columns about −40, `kn-jobs` +80 to +120.
  Net **−200 to −300**. Effort M. Risk medium to high. Security path: **yes** (`kn-jobs/src/`, `core-jobs/`,
  `reports/schedules/`). Confidence: VERIFIED that the copy exists; LIKELY for the size of the gain.

### F3. Report run log and deliveries as own tables and routes. Verdict: KEEP APART
- Evidence: six resource types on 16 hand-written routes: `schedules/api.rs` (943), `runs.rs` (526 product),
  `subscriptions.rs` (335), `admin.rs` (194), `store.rs` (592), with local paging and filter helpers
  (`api.rs:75-131`). Bespoke lists on the web for the same reason (`Runs.tsx` 385, `Lists.tsx` 403).
- Recorded reason (spec §3 "Settled in the build", R1/R11/R12; R13): what an owner may see of a delivery depends on
  whose figures it is about, and all of another person's outcomes must read alike (`runs::told`, `runs.rs:420`). No
  field permission can say that. `job-runs` is also an administrator's view, which would show what R13 hides.
- Judgement: the reason holds for runs and deliveries. It is weaker for `report-schedules` itself, which is an
  owner-only row like `notification-preferences`; but about 600 of `api.rs`'s 943 lines are checks a hook would still
  need. Not worth moving. This is the price of R13, about 2,600 lines of routes; the plan should say so, so that
  nobody "fixes" it. Confidence: VERIFIED.

### F4. The preference order and the suppression check, written twice. Verdict: EXTEND EXISTING
- Evidence: kn-notify decides whether a channel is on in `notifications/plan.rs:34-56` (mandatory category, the
  template's row, the category's row, the category default, the channel default). Core repeats the same order in SQL,
  `schedules/recipients.rs:222-230`, and reads `email_suppression` itself at `:234-237`.
- Why: R13 and R14 need "switched off" and "mail is refused" **before** anything is read, as the one thing an owner
  may be told. Essential need, accidental copy. A change to the order in kn-notify (for example quiet hours counting
  as off) would make the owner's page disagree with what is sent.
- Single mechanism: an operation of the port that answers, for recipients and channels, what `notify` would do
  (`enabled`, `refused`), from the one function in `plan.rs`. Core calls it where it runs the SQL today.
- Estimate: −40 in core, +60 in kn-notify and the port schema. Net about 0; one rule. Effort S. Risk low. Security
  path: yes (kn-notify, `reports/schedules/`). Confidence: VERIFIED.

### F5. kn-notify names reports in its mechanism. Verdict: EXTEND EXISTING, when a second user appears
- Evidence: `notifications/ops.rs:133-160`: `StopKind` with one value `ReportSchedule`; `purpose` accepts only
  `report-delivery`, also as a database `CHECK` (`0018_report_deliveries.sql`, `notification_send.purpose`);
  `attachments.rs:31-38`: `Kind::{ReportFile, ReportDelivery}` and `Part::{Pdf, Xlsx, Csv, Chart}`;
  `email_message.stop_schedule_id`; `core_client` `stop_report_schedule`; pages titled "Stop getting this report"
  (`unsubscribe/mod.rs`); setting `notify.reports.max-sends-per-hour` beside `notify.api.`, `notify.flows.` and
  `notify.modules.` (`settings.rs:263-277`).
- It is sound and small, and the port shape (`stop: {kind, id}`) is already generic. But a general delivery service
  now has an enum per feature, against CLAUDE.md rule 1. The second user is foreseeable: a campaign's list
  unsubscribe, or a module's digest that can be stopped one by one.
- Single mechanism: `stop` carries a kind that core resolves on one internal route; the budget is a named lane whose
  limit is the setting `notify.<lane>.max-sends-per-hour`; an attachment is an opaque `{kind, id, part}` that core's
  one file route decides.
- Estimate: near zero lines either way. Effort S. Risk low. Security path: yes. **Do not schedule it alone**; do it
  with the next feature that needs a stop, a lane or a file. Confidence: VERIFIED.

### F6. Three delivery workers in kn-notify. Verdict: MERGE (first plan's row stands)
- Evidence: Q4 above. What I can verify as copied is the run loop and three helpers, about 95 lines, twice over: about
  **−190** with no schema change. The first plan's −500 to −800 needs the three message tables and their stores
  (`store.rs` 520, `push/store.rs` 636, `notifications/store.rs` 520) merged as well; I did not read the `deliver`
  bodies, so that figure stays LIKELY.
- New evidence for doing it: p11/06 had to add one column three times and rewrite a union view.
- Effort M. Risk medium. Security path: yes. Confidence: VERIFIED for the loops, LIKELY for the rest.

### F7. A cron in words, three times; a plan in words, once and only in the CLI. Verdict: MERGE (small)
- Evidence: `kn-sdk-web/packages/blocks/src/report-schedule/cron.ts` (231, localized, also the "When" choices);
  `kn-cli/src/commands/scheduleWords.ts:28-50` (English only); `kn-ui-core/.../models/report_sent.rs:45-60` (`rhythm`).
  Meanwhile the administrator's flow schedule screen still takes a raw cron string
  (`kn-shell/mfe/setup/src/blocks/flows/Settings.tsx:345`).
- Single mechanism: the "When" choices and the words live once in the UI core, and the scheduled-jobs and flow
  screens use them too. The plan's words come from the server with the operation plan, so the CLI needs no
  `operationId` branch (`approvePlan.ts:288`).
- Estimate: −120 to −160 (`scheduleWords.ts`, `rhythm`, most of `cron.ts` moves). Administrators gain the picker and
  "next three dates" (`schedules/api.rs:475`). Effort S to M. Risk low. Security path: no for `kn-cli/src/commands/`
  (only its `auth`, `credentials` and `update` folders are listed); yes if the words move into `reports/schedules/`.
- Confidence: VERIFIED for the copies; GUESS for where the shared code should live.

### F8. "Act as the owner" inlined; the helper lives in a feature the plan removes. Verdict: MERGE, and fix the plan
- Evidence: `calculations/acting.rs:36-66` (`acting`, `acting_at`) is what report schedules call
  (`reading.rs:176`, `opening.rs:67`, `files.rs:27`). The same ten lines are inlined in `bulk_jobs/batch.rs:512-523`
  and `defined_fields/revalidate.rs:736-747`.
- Plan change: section 6.1 recommends removing calculation runs and says "move the shared hash helper". It must also
  move `acting.rs` (103 lines) first, or report delivery stops compiling.
- Estimate: −25. Effort S. Risk low. Security path: yes (it builds identities). Confidence: VERIFIED.

### F9. A second client for the notify port inside `reports/`. Verdict: MERGE (trivial)
- Evidence: `reports/mailing.rs:145-167` (port version 5) and `reports/schedules/notices.rs:46-75` (version 6) both
  wrap `ports::call` for `kn-notify.send` with the same request, requester and error mapping.
- One function, one version constant. −35. Effort S. Risk low. Security path: yes. Do it with F4. Confidence: VERIFIED.

### F10. The alert condition as its own language. Verdict: KEEP APART (reverses the first plan)
- Evidence: `core-reporting/src/condition.rs`, 295 lines: `fits` (`:136`), `judge` (`:180`), `holds` (`:227`), and
  `Judged::sends` for "say it once" (`:111`). Words for it exist on the web, in the CLI and in the mail's sentence.
- As a formula it would save perhaps 80 to 120 lines (`holds` and part of `fits`), still need the walk over groups,
  hidden keys and mixed currencies, need a new `previous` binding for rises and falls, and lose the closed list that
  makes "in words" and the R13 analysis simple. Not worth it.
- If a later slice adds a filter on aggregated values to the report definition (there is none today: `Groups` has
  `filter`, `sort`, `limit`, no "having"), an alert could become "send when the data set is not empty". Note it there.
  Confidence: VERIFIED.

### F11. Delivery reads, files and summaries. Verdict: ALREADY REUSED
- `schedules/reading.rs` makes every message from one read through the files spec's own functions:
  `contents::read_all` (`:228`), `filing::bytes` (`:495`), `summarizing::words` (`:425`), `summaries::plan` (`:206`).
  The flow tool `report.send` (p11/07) starts the same run (`flow_sends.rs`, `report_schedule_run.sender_id`), so there
  is one delivery engine with three ways in: a slot, "Send now" or a test, and a flow.
- `report_delivery_part` beside `report_file`: two sealed stores. Recorded reason (§9 B7): a person's file has a link
  and lives long; a delivery's has neither and goes within a day. KEEP APART. Confidence: VERIFIED for the calls.

### F12. Retention. Verdict: EXTEND EXISTING (adds to the first plan's row)
- `reports/retention.rs` (116) sweeps seven report tables with its own loop, now including `report_delivery_part` and
  `report_schedule_run` (`:41-46`), beside the shared engine's eight logs (`core-jobs/src/retention/mod.rs:479-499`).
- The first plan's "retention declared on the collection" does not reach these: they are not collections. The shared
  engine needs a declaration by table. About −60 here. Security path: yes. Confidence: VERIFIED that it is separate.

## 5. Ranked by value

| # | Finding | Verdict | Lines (estimate) | Effort / risk | Security |
|---|---|---|---|---|---|
| F1 | One clock | ALREADY REUSED; correct the plan | 0 | none | |
| F2 | Queue on a queue (`turns.rs`) | MERGE into `kn-jobs` | −200 to −300 | M / med-high | yes |
| F6 | Three kn-notify workers | MERGE | −190 verified, up to −800 likely | M / med | yes |
| F8 | `acting_at` and the removal of calculation runs | MERGE; fix plan order | −25 | S / low | yes |
| F4 + F9 | One notify client; one preference answer | EXTEND EXISTING | −75, +60 | S / low | yes |
| F7 | Cron and plan in words | MERGE | −120 to −160 | S-M / low | part |
| F12 | Retention by table | EXTEND EXISTING | −60 | S / low | yes |
| F5 | Report names in kn-notify | with the next user | about 0 | S / low | yes |
| F3, F10, F11 | Own run tables; own condition; two file stores; the alerting module (Q6) | KEEP APART | 0 | | |

## 6. What the plan should now say about p11/06

- Section 2's row: "built; the clock is shared; the run tables are its own for a sound reason; the condition stays".
  Stage 0 no longer applies to p11/06, and stage 2 step 3 is done for it.
- Stage 5 gains F2 (job queue: limit per kind, defer without a try) and keeps the kn-notify worker merge.
- Section 6.1: add "move `calculations/acting.rs`" to the condition for removing calculation runs.
- Section 8 gains: report schedule runs and deliveries; the alert condition; delivery files beside report files.

## 7. Not looked at (nothing was built, run or measured at run time)

- The `deliver` bodies and stores of the three kn-notify workers, beyond their run loops and helpers.
- Calculation chunks, revalidation and org export as chains of jobs (F2's "other users"): only the bulk handler was read.
- The web screens beyond imports and sizes (whether they belong in `kn-ui-core` is the UI area's question), and
  whether any web screen approves operation plans: I found none under the UI packages.
- `schedules/opening.rs`, `settling.rs`, `form.rs`, `copies.rs`, `terms.rs`, `flow_sends.rs` past their first part.
- The 33 contract files, the acceptance suites and the DB tests, except for sizes.
- The code of kn-alerting, campaigns and support: only specs p6/01 and p6/02 and the port schemas were read.
