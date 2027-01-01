# P11.06 — Delivery: schedules, copies, alerts

> **Status:** 🟡 Approved by Craig for building, 2026-12-30. Built (§9 "What ran" says what ran where); it waits for Craig's review. §5 Q1 and Q2 are built as recommended. Reviewed against merged `main` (`2adfe17a2`) before any code: ten blockers, thirty smaller findings, all answered in §9, and the rules below are amended to match.
> **Plan:** [`README.md`](README.md) §8 and slice R6. **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), screens Schedule and deliver, and Runs and deliveries. Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`05-paper-and-files.md`](05-paper-and-files.md) and everything before it, merged; p3/01 (jobs and slots), p10/20 (calendars), p10/13 (channels, preferences, inbox), p5/13 (one-click unsubscribe), p4/07 (ports), p8/06 (operation plans).
> **Security slice:** a job reads records as people who are not there, and mail carries what it read. The build touches `core-reporting`'s access and files code, `kn-core/src/reports/` and `kn-notify/`, listed paths. Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-notify/`, `kn-mcp/`, `kn-sdk-web/`, `kn-shell/`, `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` had a `REPORT_EXPORT` scheduled job and no recipients. The job "a report comes to me by itself" is new.
> **Source checked:** kn-dev `main` at `2adfe17a2`, with R1 to R5 merged, by reading (§9).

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
| Email, inbox, push, chat; what a person has switched off; send once | `kn-notify.send` op `notify` with its idempotency key (kept 24 hours) and, from version 5, core's files | Its op `statuses` knows only a module's own `send` mails. R11 |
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
| K3 | A person who has left gets nothing from the next run on, and nothing runs as them. It is asked again before each delivery, not only when the run starts. | p10/13 R17; p3/01 C16 |
| K4 | What a person switched off stays off. | p10/13 R20, R22 |
| K5 | Record rows leave Kelta only with `EXPORT_RECORDS`, totals only with `EXPORT_REPORTS`. | the files spec, R17 |

## 3. Deliberate changes

### A. The schedule

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`report-schedules`** (its own tables and routes, no system collection; personal by `ownerId`): `report`, `name?`, `cron`, `timeZone`, `calendar?`, `onNonWorkingDay`, `parameters`, `condition?`, `data` (`own` or `copy`), `recipients`, `channels`, `attach`, `summary`, `active`, and, set by the platform, `pausedReason`, `nextRunAt`, `lastRunAt`, `lastResult`. The body is `report-schedule.v1`. `attach` is a list of `{format, dataset?}`: a CSV of a report with several data sets names one. It is in no config tree, export, history, search or realtime frame. | yes | |
| R2 | **Who.** Anyone internal who can open a report may schedule it for themselves. Naming anyone else needs `SHARE_REPORTS`, and follows the same limits as a share (the reports spec, R13, R18: a profile only from the root, a node in reach and never the root), on save and again at every run. Portal users cannot make one, and can receive one; they may not export, so theirs is a title and a button. The owner alone reads and changes it, administrators included; what an administrator can do is R24. | yes | |
| R3 | **Recipients** are people, profiles and org nodes (with "and below"), as shares are, and for a copy also outside addresses (R25) and chat channels (R26). A person who could not open the report may not be added to `own` figures: `409 REPORT_RECIPIENT_CANNOT_OPEN` to whoever keeps the report, who can share it with them, and the page offers "Share it with them and add". To anyone else it is not said, because that would tell them whom the report is shared with; the page says that only people who can open it get it. Profiles and nodes are looked up at each run, so joiners and leavers are right. | yes | A schedule must not be a second way to share |
| R4 | **Which place a person works in.** Named through a profile or a node, the report runs in the assignment that made them a recipient; named themselves, in their default one (p9/02 R15). Named in more than one way, a person gets one message, from the node, else the profile, else the name. The owner's own is the assignment they made the schedule in. Below the root the message names the place. | yes | One person can see different figures in two places |
| R5 | **The same clock as every job.** `core-jobs` takes its slot arithmetic out of `scheduled_job` into `clock::Timetable`, a trait over a table with a cron, a zone, a calendar and `next_run_at` and over what a slot does there; `report_schedule` is the second such table, and `core.calendar.rescan` covers both. Missed slots become one run. A slot due while the last run is still going is skipped and says so. | no | K1, once |
| R6 | **How often.** Not closer together than `reports.schedules.min-interval-minutes` (15), checked on save over the next 50 slots. Below that is `400 reportScheduleTooOften`. | yes | |
| R7 | **`condition`** `{dataset, value, of, is, amount?, repeat}`. `of` is `total` or `anyGroup`. `is` is `above`, `below`, `risesBy` or `fallsBy` (at least this share of the previous period, so the data set needs `compare`), or `notEmpty`. `repeat: always` sends at every slot where it holds; `onChange` (the default when a schedule runs more than once a day) sends when it starts to hold, once, and again only after it has stopped. It is judged on the figures of whoever gets the report, and its state is kept per person. The first check counts as "did not hold before". A data set that is refused, too large or hidden sends nothing and leaves the state as it was. A change of the condition, the chosen values or the report starts the state afresh. | yes | "Tell me when" must not say it every fifteen minutes |

### B. A run

| # | Rule | Visible? | Why |
|---|---|---|---|
| R8 | **One at a time, in turns.** The clock takes a slot: in one transaction it writes the run and a `core.report.deliver` job. The first such job looks up who is reached and writes one `waiting` delivery each; then a job does one delivery and queues itself again, so runs take turns in the queue and a long one does not hold up another. At most `reports.deliveries.max-at-once` (1) is worked on at a time in a workspace: it holds one of the two places flows share. The job acts for nobody (`NodeContext::system`); who a delivery runs as is on its row. However a job ends (done, out of time, a lost worker, its person gone), the next is queued; a run that still stands still is picked up by the clock. | no | Fairness; flows share the same queue |
| R9 | **One delivery**: check that the owner may still send it and that the recipient is active, has not stopped it, is still named and can open the report; read the report as them (`bound_run_identity`), **once**: the condition, the figures in the message, the chart, the summary and every file come from that one read; call `notify`. Nobody gets a `report-runs` row they did not ask for. The report's own limits hold. | no | |
| R10 | **Never twice.** `(run, recipient)` is unique, and the delivery's id is the idempotency key of `notify`. What was decided (to send) is stored before `notify` is called, and a second try goes by it and does not judge the condition again. The condition's state moves in the transaction that records the send. A crash between the two finds the first answer. | yes | p10/13 R28 |
| R11 | **`report-deliveries`** (ids are bare UUIDs): `run`, `recipient`, `name`, `status` (`waiting`, `handled`, `sent`, `notSent`, `failed`), `reason`, `channels`. A run is over when each message was handed to kn-notify; the statuses settle afterwards: `core.report.settle` asks `statuses` after 1, 5, 20 and 60 minutes, and a mail the server did not take turns `sent` into `failed`. For that, version 6's `statuses` also takes `notifications`, ids from the caller's own `notify` answers, and gives each channel's status and error code, never an address. Reasons for `notSent`: `conditionNotMet`, `stopped`, `switchedOff`, `noAccess`, `nothingVisible`, `left`, `paused`; for `failed`: `late`, `tooLarge`, `mailRefused`, `unreachable`, `broken`. | yes | |
| R12 | **`report-schedule-runs`** (ids are bare UUIDs): `schedule`, `slot`, `test`, `status` (`running`, `done`, `failed`, `skipped`), `reason` (`overlap`, `nonWorkingDay`, `calendarUndefined`, `reportChanged`, `parametersInvalid`, `conditionInvalid`, `tooManyRecipients`, `limitReached`, `paused`), `recipients` (how many), served to the owner within R13. Kept with its deliveries for `reports.runs.retention-days`. | yes | |
| R13 | **Of other people's own figures the owner learns only what does not depend on their records**: that the delivery was `handled`, or that the person stopped it, switched it off, has left or (for whoever keeps the report) cannot open it. It is the same answer with a condition and without one: the owner also writes the report and its filters, so "nothing to show" tells as much as "the line was not crossed". A failure, a file that is too large, a late one and a figure that was not there all read `handled`, no time taken or end of the run is served, and none of them counts for R15. With a condition the page says "Checked for 4 people". What these deliveries send is left out of the mail log and the delivery log (`unlisted`), and the audit log has one row per run with files, written before anyone is read. Whoever could set the line and see who crossed it could find any of the others' figures in a few tries. A copy, and the owner's own delivery, are told in full. | yes | |
| R14 | **Addresses that do not work** (suspended, no address, on the bounce list) are looked up for every recipient at every run, sent or not, and shown as "Mail to this person is being refused. It is in their Kelta inbox." | yes | Useful, and says nothing about the condition |
| R15 | **Failures.** What may succeed later is tried three times; a delivery that ran out of time is not tried again. A run has failed when the owner's own delivery failed, or a copy reached nobody (R13). The owner is told in their inbox at the first such run. Five in a row pause the schedule (`pausedReason: failing`) and say so, with the event `report.delivery-failed`. Waiting for the budget (`late`) and the daily limit never count. Failures of other people's own deliveries are counted for operators (`kn.report.deliveries`), without a tenant. | yes | |
| R16 | **It also pauses** when the owner is deactivated (`ownerLeft`), can no longer open the report or has lost the place they made it in (`noAccess`), or has lost the permission it needs (`noPermission`). When the report is deleted, it goes. When the report changed so that its condition or a parameter no longer fits, the run is `skipped` with the reason and the owner is told. | yes | |

### C. The message

| # | Rule | Visible? | Why |
|---|---|---|---|
| R17 | **What it holds**: the title; the first figure and its change; up to six figures; the summary (AI spec R29), written from this recipient's figures; the first chart, as a picture made by the files spec's renderer; a button to the report with the values it used; and a foot that says from whose records it was built. All of it is in the body. The **subject** and the push name neither a figure nor, in the subject, the report: a subject is kept in the mail log and read by every server on the way (the files spec, R26). Record rows are never in the text, the chart or the summary, only in an attached file; "record rows" is the files spec's test, so a table grouped by a unique field counts. Files are `attach`, by the recipient's own permissions (K5); one that is too large is left out, and the message says to open the report for it. Without `EXPORT_REPORTS` the recipient gets the title and the button. | yes | What leaves Kelta follows one rule |
| R18 | **Channels**: `email`, `in-app` and `push`, in the category `reports`; each person's own choices win (K4). A push has the report's title and no figure (p10/13 R42). `reports.deliveries.figures-in-mail` (tenant, default on) turned off makes every mail a title and a button, without files. | yes | Some workspaces do not want figures in a mailbox |
| R19 | **Everyone can stop it**: "Stop getting this report" in the message, on the report, and in the list of what they get (`report-subscriptions`). In mail it is also the mail program's own one-click button, and works without a sign-in. For that a queued message may carry `stop: {kind: report-schedule, id}`. The link's token names the schedule and the person, so it works after the message is gone; kn-notify then asks core to stop this one schedule for this one person and never falls back to stopping other mail. The mail itself is not news mail, so an old opt-out from news does not stop it. The owner sees "Stopped by them" and cannot add them again; the person can, by themselves. A stop outlives its schedule: it holds for a later one of the same owner for the same report. | yes | A list you cannot leave becomes noise |
| R20 | **Own budget.** What schedules send counts against `notify.reports.max-sends-per-hour` (1,000), not against flows, modules or sign-in mail; a file a person asked to be mailed, and R15's notices, do not count. At the limit the delivery waits, for at most `reports.deliveries.max-delay-minutes` (120) after the slot; what is left then is `failed` with `late`. Mail has one queue for everything, so R8's one at a time is what keeps a password reset from waiting behind a Monday morning. | yes | |

### D. Copies

| # | Rule | Visible? | Why |
|---|---|---|---|
| R21 | **`data: copy`** needs `SEND_REPORT_COPIES`, "Send figures from your own access to others", seeded on no profile, not delegation grantable, and `EXPORT_REPORTS`, both checked on save, at every run, before each delivery and each time kn-notify fetches a file. The report is read once, as the owner, and everyone gets that result. Record rows need the owner's `EXPORT_RECORDS`. | yes | K2 |
| R22 | **It says what it does.** Before it starts, the page says "This shows figures from your records to 13 people, also to those who can't open them", and the owner confirms. The message says "A copy of <name>'s report, sent to 13 people.", with the number of that run. It has a button to the report only for those who can open it. | yes | |
| R23 | **Bound to what was confirmed**: the hash of the report's title and definition, the chosen values, whom it names, the files, the channels and the condition. If any of it is different at a run, whoever changed it, the run is `skipped` with `reportChanged`, and the owner is asked to look and confirm again. Only a person in their own session confirms (R31). What a named profile or node holds may grow, up to R32. | yes | A person who may edit the report, or the owner's own assistant, could add a table and have the owner's access mail it |
| R24 | **Logged.** `report.copy-scheduled` and `report.copy-sent` in the audit log: schedule, report, owner, number and kind of recipients, domains, whether record rows were in it; no figure and no private title. `report.files-scheduled` is written when a run with files starts (R13). The administrators' list (`report-schedule-registrations`, beside the reports spec's R17) shows each schedule's owner, kind, recipients in number and next run. A holder of `MANAGE_REPORTS` can stop any schedule there (`stoppedByAdmin`, which the owner cannot undo without an administrator) and cannot start or change one. | yes | |
| R25 | **Outside addresses** only on a copy, and only at the domains in `reports.copies.allowed-domains` (tenant; empty, so off). An exact match, no wildcards. Each address gets its own mail and never sees the others. Version 6 of the port takes an `address` in place of a `recipient`, from core alone. To kn-notify the mail is news mail, so an address that unsubscribed, complained or bounced gets none; its one-click stop stops this schedule (R19). A file that is too large is left out, and the mail says to ask its sender. Changing the list is audited. A domain taken off stops at the next delivery. An address is kept on a delivery until its mail has settled, and then only as `a…@example.com`. | yes | Plan Q5 |
| R26 | **Chat.** A chat channel has many readers, so a post with figures is a copy: title, figures and a button, with no file. On a schedule of own figures a channel gets the title and a button only, needs `SHARE_REPORTS`, and the owner's own or a workspace report. The channel is one an administrator set up (p10/13 R15), chosen by name from `report-options`. Nobody can stop a channel's post for themselves; the owner and an administrator can. | yes | |

### E. Screens, and assistants

| # | Rule | Visible? | Why |
|---|---|---|---|
| R27 | **Schedule and deliver** (`/app/reports/:id/schedule`), as on the canvas: When, Send it, Who gets it, How it arrives; the next three dates; **Send me a test** and **Start schedule**. When is a choice of every hour, day, weekday, week, month or quarter, kept as a cron; a cron written elsewhere is shown in words and can be kept. A new one starts as: weekly, Monday 8:00, the person's own zone, to them alone, by mail and inbox. | yes | |
| R28 | **Send me a test** sends the message to the caller, from their own figures, now, and logs a run marked as a test (`POST /api/report-schedule-runs` with what the form holds, before there is a schedule). The picture beside the form is that message, filled from the run the page already has. A condition is not applied, and the message says whether it would have held. At most `reports.schedules.max-tests-per-hour` (10) a person. | yes | |
| R29 | **Runs and deliveries** (`/app/reports/schedules/:id`): each run, opened to its recipients within R13; Pause, Send now (the same route, with the schedule), Edit, Delete. Send now keeps R6's distance from the run before it. | yes | |
| R30 | **Scheduled**, a tab in Reports: those I send, and those I get with who sends each and Stop. The report's header says "Sent to you on Mondays". | yes | |
| R31 | **An assistant drafts, the person starts it.** `createReportSchedule` is tier `plan` in the toolset `reports`; the tool `draft_create_report_schedule` leaves a plan that says in words when, to whom and whether it is a copy. Nothing is sent before a person approves it in Kelta. Changing or deleting one is tier `plan` without a tool; `report-schedules` is `agent: never` in the record tools. It is the ninth report tool, inside the size of the engine's R47a. A test and Send now are `never`. `never` closes no route by itself, so making, changing, starting, confirming, testing and Send now all ask for the person's own session, or for the plan they approved: no connected app and no one signed in for support gets further. | yes | |
| R32 | **Limits** (platform, tier, tenant): `reports.schedules.max-per-user` 20; `reports.schedules.max-recipients` 200, counted at each run after profiles and nodes are looked up; over it, the run fails and says so rather than leaving some out; `reports.schedules.max-runs-per-day` 200 a person, tests not counted; past it a slot is skipped with `limitReached`. Files of deliveries are kept apart from the files people ask for and count in nobody's hour and not in the workspace's room for those. | yes | One alert every 15 minutes is 96 runs a day. A limit for the whole workspace would let one person use it up |
| R33 | **When people go.** Deactivated: K3 and R16. Anonymized: their schedules, their stops, their place among others' recipients and their condition states are deleted, and their name on others' deliveries becomes "Former member". An executed erasure is about records, not about schedules: it deletes the files and condition states kept so far and ends the deliveries that wait for them, as the reports spec's R28 does for stored results. An outside person's address goes with the owner's change, or an administrator's stop; kn-notify's list keeps them from getting more. | yes | p10/08 |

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

### Settled in the build

What the rules above leave open, as built.

| Rule | As built |
|---|---|
| R4 | The owner's own delivery comes first, so that what the owner sees of a run (`running`, `done`) says nothing about the others |
| R1, R11, R12 | The three are plain tables with routes of their own, not system collections: what an owner may see of a row depends on whose figures it is about (R13), which no field permission can say. So they are in no list view, search, realtime frame, export or config tree by construction |
| R3 | A node names who works there. A portal user works at no node, as in a share: they are reached by name or by profile |
| R5 | A slot that comes while the last run is still going is skipped for every schedule. That says a run took long, which is not hidden |
| R11, R12 | `paused` says that the schedule was paused, changed or deleted between the start of a run and this message. Of others' own figures it reads `handled` like everything else |
| R9 | A delivery's files are in their own table, sealed, and have no address: nobody downloads one. They go when the mail has settled, after a day at the latest. The button opens the report as it is then, with the values used |
| R9 | The summary is asked for inside the delivery's job, with the time the files spec gives it (`reports.files.summary-seconds`). Without one in time the message goes without |
| R11 | What kn-notify answers and what the delivery says: a channel `QUEUED`, `SENDING` or `SENT` is `sent`; else every channel skipped for `preference` is `switchedOff`; else `mailRefused` when mail was suppressed; else `unreachable` |
| R9, R32 | Room for delivery files is `reports.deliveries.max-tenant-bytes`. When it is full the next delivery waits, as for the budget of R20 |
| R7 | The message of an alert says in a sentence what crossed the line; a test says whether it would have. That sentence is a figure: where a message may hold none (`figures-in-mail` off, no `EXPORT_REPORTS`, a channel's post of own figures) it is left out |
| R13, R17 | With a condition, only the owner's own message has the summary. Each call to a model is in the workspace's log of them with the person it was for, so a call for somebody else would say that the condition held for them. The form says so beside the choice |
| R13, R29 | Send now refuses in the same words while the last run goes and after it, and looks at the distance first, so that asking again and again does not tell when a run ended |
| R23 | A run keeps what its owner had agreed to when it began. When the schedule turns from own figures to a copy or back, or a copy is confirmed anew, the rest of that run ends (`paused`); nothing read under the old terms goes out under the new ones |
| R19 | A deleted schedule leaves its id, report and owner behind (`report_schedule_gone`), so the link in an older mail still stops a later schedule for the same report. A stop does not reach a schedule that stood beside the stopped one |
| R18 | With `figures-in-mail` off and mail among the channels, the whole message is the title and the button, in the inbox as well: one message has one set of words |
| R21 | The built-in profiles are fixed for everyone who writes through the API, so whoever is to send copies gets a profile of the workspace's own. The seeded administrator profile does not hold the permission either |
| R22 | Someone who cannot open the report gets the copy by mail alone: an inbox row would be a link to a page that answers 404 |
| R25 | kn-notify keeps an outside address in its own mail log until that log's retention removes it, as for all mail |
| R31 | The ninth tool is 6 KB in full. `toolsets.json` says `maxToolBytes: 4096` for `reports`, and kn-mcp lists the largest arguments of such a tool in the short form it already has, with `describe_tool` for the rest |
| R31 | `kelta approve` is where a person approves a plan, so it says in words when, to whom and whether it is a copy. That yes counts as the confirmation of R22 |
| R17 | The picture is a file of the delivery with the port's `inline`, shown in the text by its content id |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Knowing who opened a mail | It needs a hidden picture, which mail programs block and people do not want | R13 |
| A lasting link to the very file that was mailed | The report may have changed, and the person's access with it; the button opens the report and a new file is two presses away | R9 |
| One run shared by people with equal access | Whether two people's access is equal is a question the platform does not answer today, and a wrong yes is a leak | the reports spec, R28 |
| Files put on a file server or in cloud storage | Nobody has asked. A flow can do it after R7 | — |

## 5. Open questions

- **Q1. May someone send a report to people who did not ask for it?** The spec lets a manager send to a profile of 12 people; each
  can stop it with one click. *Recommendation:* yes. The alternative is that each person must accept first, which is quieter, and
  means that most will never see it.
- **Q2. Who may send copies?** You decided that nobody holds the permission at first. *Recommendation:* as decided; the first
  attempt to choose "a copy of mine" says "Ask an administrator for the permission Send report copies". No default changes here.

## 6. Test map

"DB" is kn-core's `authz_it::reports::schedules`, whose kn-notify is a stand-in; "automation" is
`acceptance/automation/tests/report-delivery.spec.ts`, over real SMTP to a local mail catcher. Suites are named in §1.

| Rule | Test | Where |
|---|---|---|
| K1, R5 | `core_jobs::scheduler::tests`, unchanged; DB `runs::the_clock_runs_what_is_due`; `core_jobs::calendar_rescan::it::both_tables` | unit, DB |
| K2, R9 | automation `two people get their own figures; a report shared no longer sends nothing`; DB `runs::each_gets_their_own` | black-box, DB |
| K3, R16, R33 | DB `runs::{a_profile_is_read_at_run_time, a_schedule_pauses_itself, what_is_erased}` | DB |
| K4, R18 | DB `runs::mail_without_figures`; `kn_notify::worker` (a person's choices, unchanged) | DB |
| K5, R17 | DB `runs::{files_follow_their_reader, what_one_may_take_away}`; `form::tests::a_condition_keeps_the_summary_to_the_owner`; `core_report_files::message::tests::{first_figure, six_at_most}` | DB, unit |
| R1, R2 | `schedules.spec.ts › schema, mine only, an administrator gets 404, naming others needs SHARE_REPORTS`; DB `runs::each_gets_their_own` | black-box, DB |
| R3, R4 | `schedules.spec.ts › someone who cannot open the report is not added`; DB `runs::{each_gets_their_own, a_profile_is_read_at_run_time}` | black-box, DB |
| R6 | `schedules.spec.ts › too often is refused`; `form::tests::the_closest_two_slots_count` | black-box, unit |
| R7 | `core_reporting::condition::tests::{each_kind, any_group, on_change_once, refused_sends_nothing}`; DB `runs::conditions_are_each_readers`; automation `an alert says what crossed the line, and only then is sent` | unit, DB, black-box |
| R8, R10 | DB `runs::a_lost_answer_sends_once`, `runs::the_clock_runs_what_is_due` | DB |
| R11, R12 | DB `runs::refused_mail_stops_it`; `sending::tests::outcomes`; `kn_notify::ports::it::statuses_of_my_notifications_only` | DB, unit |
| R13 | `runs::tests::others_read_alike`; DB `runs::conditions_are_each_readers`; `schedules.spec.ts › another person's own figures read the same whether the line was crossed or not` | unit, DB, black-box |
| R14, R15 | DB `runs::refused_mail_stops_it` | DB |
| R19 | automation `one click stops this schedule and no other mail`; DB `runs::a_stop_is_of_one_schedule`; `kn_notify::unsubscribe::tests::a_stop_names_one_schedule` | black-box, DB, unit |
| R20 | DB `runs::waits_at_the_budget_then_late`; `kn_notify::ports::it::reports_have_their_own_budget` | DB |
| R21, R22 | `copies.spec.ts › needs the permission, on save and at the run; says whose it is`; DB `copies::a_copy_is_the_owners` | black-box, DB |
| R23 | `copies.spec.ts › an editor's change stops the copy until the owner confirms`; DB `copies::{a_change_needs_a_new_yes, a_run_keeps_its_terms}`; `copies::tests::everything_agreed_to_is_in_the_hash` | black-box, DB, unit |
| R24 | DB `copies::a_copy_is_the_owners`; `copies.spec.ts › an administrator stops it, cannot start it` | DB, black-box |
| R25 | `copies.spec.ts › no domain, a listed one, a subdomain, one taken off`; automation `a copy goes to an outside address, says whose it is, and can be stopped`; DB `copies::outside_addresses` | black-box, DB |
| R26 | DB `copies::chat_channels` | DB |
| R27 to R30 | `report-schedule.spec.ts` | browser |
| R31 | kn-mcp `operations_tests::{report_tools_are_small, schedule_is_a_plan}`; kn-cli `approve.test.ts`; `mcp-operations.spec.ts › a drafted schedule sends nothing until approved` | unit, black-box |
| R28, R29, R32 | `schedules.spec.ts › {a test goes to the caller alone and says so, the limits}`; DB `runs::tests_and_limits` | black-box, DB |

## 7. Contracts touched

- New: `schemas/reporting/report-schedule.v1`, `report-schedule-run.v1`, `report-delivery.v1` and their siblings; `openapi/core/reports.yaml`
  `createReportSchedule` and the schedules', runs', deliveries', subscriptions' and registrations' operations;
  `openapi/internal/reports.yaml` `getReportDeliveryFile` and `stopReportScheduleFor`.
- Changed: `kn-notify.send` version 6 (`address`, `stop`, `purpose`, `unlisted`, up to five attachments, `statuses` by notification);
  `event-types.v1.yaml` (`report.copy-scheduled`, `report.copy-sent`, `report.files-scheduled`, `report.delivery-failed`); `errors.yaml`; the
  notify package (templates `report.delivery` and `report.schedule_problem`, `notify.reports.max-sends-per-hour`).
- Migration `0453_report_schedules.sql`: eight tables with row security (schedules, their recipients, runs, deliveries, files, stops,
  condition states, what is left of a deleted schedule) and `SEND_REPORT_COPIES`.
- `.github/security-paths.yaml`: the migration, the condition and the clock (who gets whose figures).

## 8. Docs to update

- `docs/runbooks/reports.md` (a schedule that does not arrive, step by step), `kn-core/docs/authorization.md` (running as another),
  `kn-core/docs/errors.md`, `.claude/docs/settings.md`.
- `kn-notify/CLAUDE.md` (`stop`, the budget), `kn-core/CLAUDE.md` (two tables on one clock), `kn-shell/CLAUDE.md`, `kn-mcp/CLAUDE.md`.
- `specs/p3/01-jobs-schedules.md` (C1's note on the second table), `specs/p5/13-suppression-unsubscribe-feedback.md` (`stop`).
- `inventory/features.yaml`, this status line, and the plan's slice table.

## 9. Review against the merged code

An independent reviewer read the spec and `main` at `2adfe17a2`, by reading only, and called it not buildable as written.
"B" stopped the build, "S" needed an answer, "N" is a note.

| # | Finding | Answer |
|---|---|---|
| B1 | A chain of jobs, each queueing the next, breaks when one gives up, loses its worker or runs as someone who left | The job acts for nobody; who a delivery runs as is on its row. Every end of a job queues the next, and the clock picks up a run that stands still (R8) |
| B2 | An owner who can set the line reads others' figures from who got a message | Others' own figures always read `handled`; only what does not depend on records is told (R13) |
| B3 | The same is told by other ways: failures, how long a run took, pauses, notices, operator metrics | A run reads `done` at once for others, no time or count is served, a pause and a notice come from the owner's own delivery alone, and the metrics name no tenant (R13, R15) |
| B4 | kn-notify's two logs show an administrator, who may be the owner, which message went | What is about others' own figures is `unlisted` in both logs. **The price: an administrator cannot see there that such a mail was sent** |
| B5 | R17 and the files spec disagree on the subject | The subject names neither report nor figure; a push has the title and no figure (R17, R18) |
| B6 | An address has no user, so the port cannot send to one, and its file check has nobody to ask about | Version 6 takes an `address`, from core alone; the check asks about the copy and its owner (R25) |
| B7 | `report-files` rows belong to who asked for them, have a link and live long | Delivery files are in a sealed table of their own, without a link, gone when the mail has settled or after a day. Every fetch asks everything again: who it is for, whether they may open it, the permissions, what it was made from, a stop; for a copy the owner's side (R9, R21) |
| B8 | The one-click token names an address and a category, and stopping means "no news mail" | A second kind of token carries the schedule and the person and is sealed apart; the click asks core to stop, and suppresses nothing (R19) |
| B9 | An assistant or an editor can change what a confirmed copy shows | The confirmation is a hash of everything agreed to, compared at every run; only a person's own session gives it (R23) |
| B10 | An executed erasure would leave sealed figures of the erased in files and condition states | It deletes both and ends what waits for them. Schedules stay (R33) |
| S11 | A summary is a row and a job of its own, which a delivery cannot wait for | It is asked for inside the delivery, through the one model client, without a row |
| S12 | Four reads of one report may say four things | One read for everything (R9); `attach` names the data set of a CSV (R1) |
| S13 | Two deliveries at once would take both of a workspace's places | One at a time, in turns (R8) |
| S14 | Version 5 of the port is taken | Version 6 |
| S15 | The budget counts by template or by caller, neither of which is "a schedule" | By `purpose: report-delivery` (R20) |
| S16 | "Its own lane" for mail does not exist | None is added; one at a time does it (R20) |
| S17 | Deciding again on a retry may decide otherwise, and the condition's state is then wrong | What is to be said is kept before it is sent (R10) |
| S18 | kn-notify's answers and this spec's reasons do not match up | One table of them ("Settled in the build", R11) |
| S19 | Nothing says when `statuses` is asked | After 1, 5, 20 and 60 minutes (R11) |
| S20 | Reasons were missing for a full limit, a changed report and people who left | R11, R12 |
| S21 | `agent: never` closes no route | Each of them asks for the person's own session or the plan they approved (R31) |
| S22 | A copy's figures leave Kelta without `EXPORT_REPORTS` | It needs both (R21) |
| S23 | "Record rows" had a second definition | The files spec's (R17) |
| S24 | Delivery files would use up the room and the hour of files people ask for | Counted apart (R32) |
| S25 | The direct way of making a file, which R8 leaned on, was not built | Falls away with R9 |
| S26 | Send now and tests get around R6 | Send now keeps the distance; ten tests an hour (R28, R29) |
| S27 | Twenty schedules every quarter of an hour are 1,920 runs a day from one person | 200 a day (R32) |
| S28 | "Cannot open it" tells an owner who is not the report's whom it is shared with | Only whoever keeps the report is told (R3, R13) |
| S29 | The place a schedule was made in can end | It pauses; and all of it is asked again before each delivery (R9, R16) |
| S30 | Deleting a schedule and making it again undoes a stop | A stop outlives its schedule (R19) |
| S31 | An anonymized person stays in others' recipients, rows and stops; an outside address stays | Cleaned in the same transaction; an address is shortened once its mail has settled, and a stop keeps its hash (R25, R33) |
| N1 | A delivery that ran out of time would run out of it three times | Not tried again (R15) |
| N2 | Portal users have no export permission | A title and a button (R2) |
| N3 | Each delivery would show in "my runs" of the recipient | No such row (R9) |
| N4 | The folder is `schemas/reporting/` | §7 |
| N5 | The migration, the clock and the condition are in no listed path | Listed |
| N6 | The category `reports` says it is about files | Its description is changed |
| N7 | A mail already queued may still go after a stop | So it is; the file is not in it, because it is fetched at each try |
| N8 | Everyone's Monday 8:00 is one minute | One at a time and the budget spread it; a run may be late by up to R20's delay |
| N9 | Caps of parameters, names and lists were not given | In `report-schedule.v1` |

Small points taken: names of channels, words for a cron kept from elsewhere, and where the next three dates come from (the server).

The reviewer did not check the merged code of registrations, grantees, transfers, versions, rules, facts and paper, kn-notify's chat
rules, whether a ninth tool fits R47a, the errors and event contracts, the screens, or the other specs this one names.

### A second review, of the code

Before the pull request another independent reviewer read the finished code for the failures this slice is about. Nine findings; each was
checked against the code.

| # | Finding | Answer |
|---|---|---|
| C1 | The log of model calls names the person a summary was for. With a condition that is who crossed the line, and an owner who may read that log could find anyone's figure | No summary for others when there is a condition ("Settled in the build", R13) |
| C2 | A run did not keep the terms it began with: one of own figures, changed to a copy on the way, would have mailed the owner's figures without the checks of a copy, and a copy confirmed anew would have sent what was read for the old one | A run keeps what was agreed to and ends when that changes (R23) |
| C3 | Send now answered differently before and after a run ended | One answer, and the distance is asked first (R13) |
| C4 | The sentence of an alert named the amount crossed in a channel, and in mail that is to hold no figures | Left out there (R7) |
| C5 | The link in a mail did nothing once its schedule was deleted, and said that it had | What a stop needs outlives the schedule (R19) |
| C6 | Stopping one of two schedules for a report stopped the other when the first was deleted | Only one made after the deletion (R19) |
| C7 | A stop, or an access lost, while a message was being made was not seen | Everything is asked again once it is made |
| C8 | An owner can delete a schedule an administrator stopped and make the same again | Accepted. The stop is of one schedule, and a second could be made beside it anyway. Whoever is not to send loses the permission: `SHARE_REPORTS`, or `SEND_REPORT_COPIES`. The new schedule is in the administrators' list |
| C9 | When kn-notify took a message but its answer was lost at all three tries, an alert that says it once may come again at the next slot | Accepted. From here that looks the same as kn-notify being down, and an alert that never comes is worse than one that comes twice |

What remains of C1: without a condition, the log of model calls still shows that a summary was written for a person, so that they had
something to see.

### What ran

| What | Where | Result |
|---|---|---|
| Unit, DB and component tests of §6 | the implementer's laptop, PostgreSQL 15 | pass. kn-core's DB tests stand in for kn-notify, the renderer and the model; the cases below use the real ones |
| The 20 `@p11-06` cases (`acceptance/gate/p11.yaml`: api 10, automation 4, platform-modules 1, ui-runtime 5) | a native stack: every service in one host `kn`, the real renderer, real SMTP to Mailpit, the shell's image; 2027-01-01, on `main` at `f6b93e598` | pass, each suite in one run without retries; once more after the second review's fixes |
| The whole affected set of Rust tests, 8,892 | the same laptop (macOS) | all pass but four, which this slice does not touch and CI must judge: two of kn-core's `process.rs` read `/proc`, two of kn-edge's `proxy_it` fill a listen queue. One new test, `a_run_keeps_its_terms`, failed once by its own timing; repaired, it passed 25 runs in a row |
| The same cases in a gate run, both topologies | | not run: `p11.yaml` joins the gate when `distribution.yaml` reaches Phase 11 |
| R4's recorded answers (`ask::quality::replay`) | the unit test | pass, recordings unchanged; no model was called |
| By hand on that stack | a due slot taken by the clock, a schedule that pauses itself when its report is no longer shared, a test message with a figure, a chart and three files, the screens at 1280 and 375 px | five faults that no DB test had shown, found and fixed: the chart in a mail was an empty picture; the picture beside the form kept the report's own values when others were chosen; an address that stopped a copy was not shown as stopped; a button's spoken name lacked the words on it; and three tables had no `created_at` |
| Refused addresses, a pause after five failures, a chat channel, mail switched off, the budget, retention | DB tests | pass; not tried over HTTP |
| A real mail program, a workspace's own mail relay, a push message on a phone, a real chat channel, a screen reader | | not tried |

| Size | Before | After | Limit |
|---|---|---|---|
| The core's WASM, raw | 4,444,103 | 4,449,942 | 4,718,592 |
| The core's WASM, brotli | 1,123,723 | 1,125,946 | 1,258,291 |
| The end-user pages' scripts | 1,430,354 | 1,433,436 | 1,471,208 |
| The MCP view app, raw | 3,195,774 | 3,202,056 | 5,242,880 |
| The MCP view app, brotli | 1,860,797 | 1,864,463 | 2,097,152 |
