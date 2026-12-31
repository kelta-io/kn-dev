# P11.06 — Delivery: schedules, copies, alerts

> **Status:** 🟡 Approved by Craig for building once p11/05 is merged, 2026-12-30. Not built. The reviewer bot has not read it yet. §5 Q1 and Q2 are built as recommended unless Craig says otherwise. R11 was corrected the same day (how the outcome of a mail is read).
> **Plan:** [`README.md`](README.md) §8 and slice R6. **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), screens Schedule and deliver, and Runs and deliveries. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`05-paper-and-files.md`](05-paper-and-files.md) and everything before it, merged; p3/01 (jobs and slots), p10/20 (calendars), p10/13 (channels, preferences, inbox), p5/13 (one-click unsubscribe), p4/07 (ports), p8/06 (operation plans).
> **Security slice:** a job reads records as people who are not there, and mail carries what it read. The build touches `core-reporting`'s access and files code, `kn-core/src/reports/` and `kn-notify/`, listed paths. Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-notify/`, `kn-mcp/`, `kn-sdk-web/`, `kn-shell/`, `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` had a `REPORT_EXPORT` scheduled job and no recipients. The job "a report comes to me by itself" is new.
> **Source checked:** kn-dev `main` at `e49a5b55f`, by reading. Nothing was run. R1 to R5 are not merged, so what this spec says about them comes from their specs.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. "The engine" is p11/01, "the reports spec" p11/02, "the AI spec" p11/03, "the files spec" p11/05.

## 0. Why

Most reports are read on the same day every week, or only when something has gone wrong. This slice sends them: on a schedule, to
the people who need them, each with their own figures; or only when a figure crosses a line.

### What exists and is reused

| Need | Already there | Note |
|---|---|---|
| When a slot is due, over clock changes, outages and holidays | `core-jobs` `scheduler.rs`, `core-calendars` `slots.rs` | Written for `scheduled_job` rows. R5 lets a second table use it |
| Work that survives a restart | `kn-jobs`: lease, retries, attempts | A tenant has two places at once (`jobs.max-concurrent-per-tenant`), shared with flows. R8 |
| Running as a person | `RecordGate::bound_run_identity`; the reports spec, R27 | |
| Files, and mail that carries them | the files spec | |
| Email, inbox, push, chat; what a person has switched off; send once | `kn-notify.send` op `notify` with its idempotency key (kept 24 hours) | Its op `statuses` knows only a module's own `send` mails. R11 |
| Stopping mail without a sign-in | `kn-notify` `unsubscribe/` | It stops all news mail to an address, which is too much here. R19 |
| An assistant drafts, a person approves | p8/06 plans, as `shareReport` uses them | |

`scheduled-jobs` itself does not fit: it is configuration, needs `MANAGE_WORKFLOWS`, and is in the config tree. A person's Monday report is
none of those.

### Terms

- **Schedule**: when, for whom, how, and on which condition one report is sent. It belongs to one person, its **owner**.
- **Own figures**: the report is run as each recipient. **Copy**: it is run once as the owner, and all get that result.
- **Delivery**: one run for one recipient. **Alert**: a schedule with a condition. There is no second thing by that name here.

## 1. Scope

Inventory rows: new `core.reports.schedules`, `core.reports.copies` and `core.reports.alerts`.

This slice delivers `report-schedules`, `report-schedule-runs` and `report-deliveries`; the jobs behind them; the message; copies
with their permission, chat and outside addresses; the two screens; and the assistant's draft of a schedule.

Black-box suites: `acceptance/api/tests/reports/schedules.spec.ts`, `acceptance/api/tests/reports/copies.spec.ts`,
`acceptance/automation/tests/report-delivery.spec.ts`, `acceptance/ui-runtime/tests/report-schedule.spec.ts` (`forSlice('p11/06')`), and a new case in `mcp-operations.spec.ts`.
No earlier suite moves.

Out of scope: a flow that runs or sends a report (R7), files kept in Drive or on a server, watches on outside things (p6/01, which
stays as it is), SMS.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A slot runs at most once on all replicas, in the schedule's own time zone, also when the clock changes. | p3/01 R3, C5 |
| K2 | Nobody gets a figure they could not open themselves, unless it is a copy, which says that it is one. | plan §6.4, Q2 |
| K3 | A person who has left gets nothing from the next run on, and nothing runs as them. | p10/13 R17; p3/01 C16 |
| K4 | What a person switched off stays off. | p10/13 R20, R22 |
| K5 | Record rows leave Kelta only with `EXPORT_RECORDS`, totals only with `EXPORT_REPORTS`. | the files spec, R17 |

## 3. Deliberate changes

### A. The schedule

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`report-schedules`** (prefix `rsc`, `kind: data`, personal by `ownerId`): `report`, `name?`, `cron`, `timeZone`, `calendar?`, `onNonWorkingDay`, `parameters`, `condition?`, `data` (`own` or `copy`), `recipients`, `channels`, `attach`, `summary`, `active`, and, set by the platform, `pausedReason`, `nextRunAt`, `lastRunAt`, `lastResult`. The body is `report-schedule.v1`. It is in no config tree, export, history, search or realtime frame. | yes | |
| R2 | **Who.** Anyone internal who can open a report may schedule it for themselves. Naming anyone else needs `SHARE_REPORTS`, and finds them through the reports spec, R18. Portal users cannot make one, and can receive one. The owner alone reads and changes it, administrators included; what an administrator can do is R24. | yes | |
| R3 | **Recipients** are people, profiles and org nodes (with "and below"), as shares are. Someone who could not open the report may not be added to `own` figures; the page offers "Share it with them and add". Profiles and nodes are looked up at each run, so joiners and leavers are right. | yes | A schedule must not be a second way to share |
| R4 | **Which place a person works in.** Named through a profile or a node, the report runs in the assignment that made them a recipient; named themselves, in their default one (p9/02 R15). Named in more than one way, a person gets one message, from the node, else the profile, else the name. The owner's own is the assignment they made the schedule in. Below the root the message names the place. | yes | One person can see different figures in two places |
| R5 | **The same clock as every job.** `core-jobs` takes its slot arithmetic out of `scheduled_job` into a trait over a table with a cron, a zone, a calendar and `next_run_at`; `report_schedule` is the second such table, and `core.calendar.rescan` covers both. Missed slots become one run. A slot due while the last run is still going is skipped and says so. | no | K1, once |
| R6 | **How often.** Not closer together than `reports.schedules.min-interval-minutes` (15), checked on save over the next 50 slots. Below that is `400 reportScheduleTooOften`. | yes | |
| R7 | **`condition`** `{dataset, value, of, is, amount?, repeat}`. `of` is `total` or `anyGroup`. `is` is `above`, `below`, `risesBy` or `fallsBy` (a share of the previous period, so the data set needs `compare`), or `notEmpty`. `repeat: always` sends at every slot where it holds; `onChange` (the default when a schedule runs more than once a day) sends when it starts to hold, once, and again only after it has stopped. It is judged on the figures of whoever gets the report, and its state is kept per person. A data set that is refused, too large or hidden sends nothing. | yes | "Tell me when" must not say it every fifteen minutes |

### B. A run

| # | Rule | Visible? | Why |
|---|---|---|---|
| R8 | **One at a time.** The job `core.report.schedule` takes a slot: in one transaction it writes the run, one `waiting` delivery per recipient, and the first `core.report.deliver` job. Each such job does one delivery and, in the transaction that finishes it, queues the next. So a run to 200 people holds one of the tenant's places, not two, and a tenant has at most `reports.deliveries.max-active-runs` (1) going. | no | Fairness; flows share the same queue |
| R9 | **One delivery**: check that the recipient is active and can open the report; run it as them (`bound_run_identity`), once; judge the condition; make the files (files spec, R14); get the summary; call `notify`. The report's own limits hold. | no | |
| R10 | **Never twice.** `(run, recipient)` is unique, and the delivery's id is the idempotency key of `notify`. A crash after the send and before it is recorded finds the first answer again. | yes | p10/13 R28 |
| R11 | **`report-deliveries`** (prefix `rdl`): `run`, `recipient`, `status` (`waiting`, `sent`, `notSent`, `failed`), `reason`, `channels`. Mail counts as `sent` when the mail server took it: the run's last step asks `statuses` for those still going, for up to an hour. For that, version 5's `statuses` also takes `notifications`, ids from the caller's own `notify` answers, and gives each channel's status and error code, never an address. Reasons for `notSent`: `conditionNotMet`, `stopped`, `switchedOff`, `noAccess`, `nothingVisible`, `left`. | yes | |
| R12 | **`report-schedule-runs`** (prefix `rsr`, `kind: log`): `schedule`, `slot`, `status` (`running`, `done`, `failed`, `skipped`), `reason` (`missed`, `overlap`, `nonWorkingDay`, `reportChanged`, `parametersInvalid`), `durationMs`, and counts, served to the owner within R13. Kept with its deliveries for `reports.runs.retention-days`. | yes | |
| R13 | **What the owner sees of others: that it arrived, never what it showed.** No figure, no file, no time taken, and no "opened". **With a condition, not even that it was sent**: for others than the owner, the page and the API say "Checked for 4 people", with no count, reason, time taken or `lastResult`. Whoever could set the line and see who crossed it could find any of the others' figures in a few tries. | yes | |
| R14 | **Addresses that do not work** (suspended, no address, on the bounce list) are looked up for every recipient at every run, sent or not, and shown as "Mail to this person is being refused. It is in their Kelta inbox." | yes | Useful, and says nothing about the condition |
| R15 | **Failures.** A step that may succeed later is tried again by the job queue, three times. The owner is told in their inbox at the first run where something of theirs, or everyone's, failed. Five failed runs in a row pause the schedule (`pausedReason: failing`) and say so, with the event `report.delivery.failed`. | yes | |
| R16 | **It also pauses** when the owner is deactivated, can no longer open the report, or has lost the permission it needs; when the report is deleted, it goes. When someone else changes the report so that its condition or a parameter no longer fits, the run is `skipped` with the reason and the owner is told. | yes | |

### C. The message

| # | Rule | Visible? | Why |
|---|---|---|---|
| R17 | **What it holds**: the title with the first figure and its change; up to six figures; the summary (AI spec R29), written from this recipient's figures; the first chart, as a picture made by the files spec's renderer; a button to the report with the values it used; and a foot that says from whose records it was built. Record rows are never in the text, only in an attached file. Files are `attach: pdf, xlsx, csv`, by the recipient's own permissions (K5), and a link when too large. Without `EXPORT_REPORTS` the recipient gets the title and the button. | yes | What leaves Kelta follows one rule |
| R18 | **Channels**: `email`, `in-app` and `push`, in the category `reports`; each person's own choices win (K4). A push has the report's title and no figure (p10/13 R42). `reports.deliveries.figures-in-mail` (tenant, default on) turned off makes every mail a title and a button. | yes | Some workspaces do not want figures in a mailbox |
| R19 | **Everyone can stop it**: "Stop getting this report" in the message, on the report, and in the list of what they get. In mail it is also the mail program's own one-click button, and works without a sign-in. For that a queued message may carry `stop: {kind: report-schedule, id}`; kn-notify's unsubscribe page then asks core to stop this one schedule for this one person and leaves other mail alone. The owner sees "Stopped by them" and cannot add them again; the person can, by themselves. | yes | A list you cannot leave becomes noise |
| R20 | **Own budget.** Core's sends count against `notify.reports.max-sends-per-hour` (1,000), not against flows, modules or sign-in mail. At the limit the run waits, for at most `reports.deliveries.max-delay-minutes` (120); what is left then is `failed` with `late`. | yes | A Monday morning must not hold up a password reset |

### D. Copies

| # | Rule | Visible? | Why |
|---|---|---|---|
| R21 | **`data: copy`** needs `SEND_REPORT_COPIES`, "Send figures from your own access to others", seeded on no profile, not delegation grantable, checked on save and at every run. The report runs once, as the owner, and everyone gets that result. The files are made under the owner's permissions: record rows need the owner's `EXPORT_RECORDS`. | yes | K2 |
| R22 | **It says what it does.** Before it starts, the page says "This shows figures from your records to 13 people, also to those who can't open them", and the owner confirms. The message says "A copy of <name>'s report, sent to 13 people." It has a button to the report only for those who can open it. | yes | |
| R23 | **Bound to what was confirmed.** The schedule keeps the hash of the definition the owner confirmed. If anyone else changes the report, the next run is `skipped` with `reportChanged` and the owner is asked to look and confirm again. | yes | Otherwise a person who may edit the report could add a table and have the owner's access mail it to them |
| R24 | **Logged.** `report.copy_scheduled` and `report.copy_sent` in the audit log: schedule, report, owner, number and kind of recipients, domains, whether record rows were in it; no figure and no private title. The administrators' list (reports spec, R17) shows each schedule's owner, kind, recipients in number and next run. A holder of `MANAGE_REPORTS` can stop any schedule there and cannot start or change one. | yes | |
| R25 | **Outside addresses** only on a copy, and only at the domains in `reports.copies.allowed-domains` (tenant; empty, so off). An exact match, no wildcards. Each address gets its own mail and never sees the others; the mail is news mail to kn-notify, so p5/13's list and one-click stop hold. Changing the list is audited. A domain taken off stops at the next run. | yes | Plan Q5 |
| R26 | **Chat.** A chat channel has many readers, so a post there is a copy: title, figures and a button, with no file. With `chat: link` it is a title and a button only, and needs `SHARE_REPORTS` instead. The channel is one an administrator set up (p10/13 R15). | yes | |

### E. Screens, and assistants

| # | Rule | Visible? | Why |
|---|---|---|---|
| R27 | **Schedule and deliver** (`/app/reports/:id/schedule`), as on the canvas: When, Send it, Who gets it, How it arrives; the next three dates; **Send me a test** and **Start schedule**. When is a choice of every hour, day, weekday, week, month or quarter, kept as a cron; a cron written elsewhere is shown in words and can be kept. A new one starts as: weekly, Monday 8:00, the person's own zone, to them alone, by mail and inbox. | yes | |
| R28 | **Send me a test** sends the message to the caller, from their own figures, now, and logs a run marked as a test. The picture beside the form is that message, filled from the run the page already has. A condition is not applied, and the message says whether it would have held. | yes | |
| R29 | **Runs and deliveries** (`/app/reports/schedules/:id`): each run, opened to its recipients within R13; Pause, Send now, Edit, Delete. | yes | |
| R30 | **Scheduled**, a tab in Reports: those I send, and those I get with who sends each and Stop. The report's header says "Sent to you on Mondays". | yes | |
| R31 | **An assistant drafts, the person starts it.** `createReportSchedule` is tier `plan` in the toolset `reports`; the tool `draft_create_report_schedule` leaves a plan that says in words when, to whom and whether it is a copy. Nothing is sent before a person approves it in Kelta. Changing one is tier `plan` without a tool; `report-schedules` is `agent: never` in the record tools. It is the ninth report tool, inside the size of the engine's R47a. The test route is `never`: a draft must not send mail. | yes | |
| R32 | **Limits** (platform, tier, tenant): `reports.schedules.max-per-user` 20; `reports.schedules.max-recipients` 200, counted at each run after profiles and nodes are looked up; over it, the run fails and says so rather than leaving some out; `reports.schedules.max-runs-per-day` 500 a tenant, tests not counted. | yes | |
| R33 | **When people go.** Deactivated: K3 and R16. Anonymized: their schedules and stops are deleted, and their name on others' deliveries becomes "Former member". An executed erasure deletes all of it. | yes | p10/08 |

### Differences from the plan

| Plan | Here | Why |
|---|---|---|
| A job type `report.deliver` on `scheduled-jobs` | an own table on the same clock (R5) | `scheduled-jobs` is an administrator's configuration (§0) |
| `report-subscriptions` | `report-schedules` | It is what the button and the page call it |
| The sender "sees that it arrived" | not when there is a condition (R13) | Sent or not sent tells which side of the line the other person's figure is on |
| The design shows "Opened" for others | not shown | p8/27 C7: nobody reads another's inbox |
| `create_report_schedule` "saves always switched off" | a plan a person approves (R31) | Kelta has one way for that already |
| "A setting can suppress groups smaller than N in copies" | later | In a table with totals a hidden group can be worked out by taking the others away. Doing half of it would promise something false |
| Summaries, "spread over a window" | one delivery after the other, with a budget (R8, R20) | It spreads by itself |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Knowing who opened a mail | It needs a hidden picture, which mail programs block and people do not want | R13 |
| One run shared by people with equal access | Whether two people's access is equal is a question the platform does not answer today, and a wrong yes is a leak | the reports spec, R28 |
| Files put on a file server or in cloud storage | Nobody has asked. A flow can do it after R7 | — |

## 5. Open questions

- **Q1. May someone send a report to people who did not ask for it?** The spec lets a manager send to a profile of 12 people; each
  can stop it with one click. *Recommendation:* yes. The alternative is that each person must accept first, which is quieter, and
  means that most will never see it.
- **Q2. Who may send copies?** You decided that nobody holds the permission at first. *Recommendation:* as decided; the first
  attempt to choose "a copy of mine" says "Ask an administrator for the permission Send report copies". No default changes here.

## 6. Test map

"DB" is kn-core's `authz_it::report_schedules`. Suites are named in §1; `P` is `report-delivery.spec.ts`, with a stand-in mail
server and the test clock. None is written yet.

| Rule | Test | Where |
|---|---|---|
| K1, R5 | `core_jobs::scheduler::tests`, unchanged, and the same set over `report_schedule` (clock change, outage, overlap, holiday); `core_jobs::calendar_rescan::it::both_tables` | unit, DB |
| K2, R9 | `P › two people get their own figures`; `P › a report shared no longer sends nothing` | black-box |
| K3, R16, R33 | `P › a recipient who left`, `the owner left`; DB `anonymize_deletes_schedules`, `erasure_deletes_all` | black-box, DB |
| K4, R18 | `P › mail switched off, inbox still arrives; figures-in-mail off` | black-box |
| K5, R17 | `P › no EXPORT_REPORTS is a title and a link; record rows only by file`; `message::tests::{first_figure, six_at_most}` | black-box, unit |
| R1, R2 | `schedules.spec.ts › schema, mine only, an administrator gets 404, naming others needs SHARE_REPORTS`; the reports spec's closed-doors test covers the three collections | black-box |
| R3, R4 | DB `recipients::{profile_and_node_at_run_time, once_per_person, the_place_that_named_them, no_open_no_add}` | DB |
| R6 | `schedules.spec.ts › too often is refused` | black-box |
| R7 | `core_reporting::condition::tests::{each_kind, any_group, on_change_once, refused_sends_nothing}` | unit |
| R8 | DB `a_run_holds_one_place`, `second_run_waits` | DB |
| R10 | DB `crash_between_send_and_record_sends_once` | DB |
| R11, R12 | DB `statuses_settle`, `one_row_per_reason`, `retention`; `kn_notify::ports::it::statuses_of_my_notifications_only` | DB |
| R13 | DB `owner_rows_with_and_without_a_condition` (the two answers differ in no member when the condition holds or not) | DB |
| R14, R15 | `P › a refused address, five failures pause` | black-box |
| R19 | `P › one click stops this schedule and no other mail`; `kn_notify::unsubscribe::tests::a_stop_names_one_schedule` | black-box, unit |
| R20 | DB `waits_at_the_budget_then_late`; `kn_notify::ports::it::reports_have_their_own_budget` | DB |
| R21, R22 | `copies.spec.ts › needs the permission, on save and at the run; says whose it is` | black-box |
| R23 | `copies.spec.ts › an editor's change stops the copy until the owner confirms` | black-box |
| R24 | DB `copies_are_audited_without_values`; `copies.spec.ts › an administrator stops it, cannot start it` | DB, black-box |
| R25 | `copies.spec.ts › no domain, a listed one, a subdomain, one taken off; separate mails` | black-box |
| R26 | `P › chat: a copy, a link` (stand-in connector) | black-box |
| R27, R28, R29, R30 | `report-schedule.spec.ts › make, test, run history, scheduled tab, by keyboard, on a phone` | browser |
| R31 | kn-mcp `operations_tests::{report_tools_are_small, schedule_is_a_plan}`; `mcp-operations.spec.ts › a drafted schedule sends nothing until approved` | unit, black-box |
| R32 | `schedules.spec.ts › the three limits` | black-box |

## 7. Contracts touched

- New: `schemas/reports/report-schedule.v1.schema.json`; `openapi/core/reports.yaml` `createReportSchedule` and its siblings,
  `sendReportScheduleTest`, `runReportSchedule`, `stopReportSchedule`; `openapi/internal/reports.yaml` `stopReportScheduleFor`.
- Changed: `kn-notify.send` version 5 (`stop`, `statuses` by notification, an attachment shown in the text, core's budget); `event-types.v1.yaml`
  (`report.delivery.failed`, `report.copy_scheduled`, `report.copy_sent`); `errors.yaml`; the notify package (templates
  `report.delivered`, `report.copy`, `report.schedule_problem`, settings).
- The internal file route of the files spec, R22, answers for a recipient named by a delivery as well. A delivery's file is kept
  `reports.deliveries.file-retention-days` (7), so that Friday's link works on Monday.
- Migration: one, the next free number: the three tables, the stops, the condition's state, `SEND_REPORT_COPIES`.
- `.github/security-paths.yaml`: `core-reporting/src/deliveries/` (who gets whose figures).

## 8. Docs to update

- `docs/runbooks/reports.md` (a schedule that does not arrive, step by step), `kn-core/docs/authorization.md` (running as another).
- `kn-notify/CLAUDE.md` (`stop`, the budget), `kn-core/CLAUDE.md` (two tables on one clock), `kn-shell/CLAUDE.md`, `kn-mcp/CLAUDE.md`.
- `specs/p3/01-jobs-schedules.md` (C1's note on the second table), `specs/p5/13-suppression-unsubscribe-feedback.md` (`stop`).
- `inventory/features.yaml`, this status line, and the plan's slice table.
