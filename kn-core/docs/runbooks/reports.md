# Saved reports runbook (kn-dev spec p11/02)

Who may open and change a report is in [`authorization.md`](../authorization.md) → Sharing; the error
codes are in [`errors.md`](../errors.md) → Saved reports.

## A background run does not finish

1. `GET /{slug}/api/report-runs/{id}` as the person who asked for it (nobody else can read it):
   `queued`, `running`, then `completed`, `timedOut`, `failed` or `cancelled`.
2. It is one job of the queue kind `core.report.run`. `queued` for long means the job workers are busy or
   down: `docs/runbooks/jobs.md`. A job whose worker died is claimed again, and the run starts over.
3. A person may have `reports.background.max-per-user` waiting or running (`429 REPORT_BUSY`). They can stop
   their own with `PATCH {status: cancelled}`; a run being computed stops at its next statement.
4. `timedOut`: it passed `reports.max-background-seconds`. The data sets that finished are in the result.

## A run `failed`

The run says nothing about why, since its person may no longer be allowed to know. The causes, in the order
the job checks them: the person is no longer active or lost the assignment they asked with; they can no
longer open the report (a share was removed, it was taken back or deleted); the definition no longer passes
the check; an erasure ended every run of the workspace. Anything else is an error in the log, on the span
`kn.report.run`.

## "Run it again" on a finished run (`409 REPORT_RESULT_OUTDATED`)

Expected. A kept result is served only while its reader's access is what it was built with: the node they
work at, the rows and fields of each collection it read, the org tree at and below their node, and the
definition. Any change to those ends it, so a change to the org tree ends many at once.

## Ask or summaries do not work (kn-dev spec p11/03)

`GET /{slug}/api/report-options` as an administrator says what is missing (`missing`), and who sets it:
the platform's `llm.platform-enabled`, the workspace's `llm.enabled`, `reports.ai.model`,
`reports.ai.drafts` or `reports.ai.summaries`. `MODEL_OUTPUT_SMALL` is a model whose
`limits.maxOutputTokens` is under 8,192: long proposals are then cut off and fail.

- The metric `kn.report.ai.requests` counts by `kind` and `outcome` (`completed`, `none`, `cancelled` or
  the reason in lower case); `kn.report.ai.duration` is how long each took. The span is `kn.report.ai`.
- `NOT_UNDERSTOOD` for most questions means the model does not hold the format: compare it with the one
  in `reports/p11/ask-quality.md`. `llm-calls` with `purpose` `report-draft` shows the calls, their
  tokens and codes; the question itself is nowhere but in the person's own sealed draft.
- `none` summaries: the text was refused twice (a number written out, a claim that does not hold, a word
  that compares). The page then shows nothing, by design.
- A summary that never appears for a small report: groups of fewer than `reports.ai.min-group-records`
  records are not told to the model, and with no figure left there is no summary.
- Turning a switch off stops what is waiting; a call already on its way is not used.

### Changing a prompt, or scoring a model

The three packaged prompts are `metadata/system/records/llm-prompts.json`. After a change:

1. raise the prompt's `version`, and the constant that names it (`reports/drafting.rs`,
   `reports/summarizing.rs`);
2. `scripts/report-questions.sh --record` from the kn-dev root, with `KN_ANTHROPIC_KEY_FILE` naming the
   file that holds the key. It sends only the made-up workspace of
   `kn-protocol/schemas/reporting/questions/`, asks only for answers that are not recorded yet, and costs
   about 60 to 70 calls when the drafting prompt changed. Try a few first with `--only <id>,<id>`;
3. read `reports/p11/ask-quality.md` and commit it with the recordings. CI replays them
   (`core_reporting::ask::quality::replay`) and never calls a model.

## Versions (kn-dev spec p11/04)

Table `report_version`, one row per save that changes the title, the description or the definition.

- "An older version is gone": the newest `reports.versions.max-per-report` are kept, and the cut is made at a
  report's next save. Publishing, taking back or handing over a report deletes every version but the present one,
  on purpose; so do the owner's anonymizing and an erasure. None can be brought back.
- "I cannot see the versions" from someone who can edit the report: expected. Only the owner can.
- A version may fail today's check (a field was deleted). It can still be opened in the builder and repaired.

## Files: PDF, Excel, CSV (kn-dev spec p11/05)

A file is one job of the queue kind `core.report.file`, for one person, sealed like a stored result and
deleted after `reports.files.retention-hours`. Mailing one is a second job, `core.report.file-mail`.

- "My file failed": its person sees the reason in `problem.code`. `REPORT_FILE_TOO_LARGE` has what there is
  too much of (`of`: `pages`, `records`, `bytes`, `content`) and the most there may be. A PDF ends at about 30,000
  table cells whatever the page limit says; Excel does not.
- "The button is missing, or a list is missing in the file": downloads need `EXPORT_REPORTS`, and rows of
  records also `EXPORT_RECORDS`. A data set grouped by a unique field counts as rows of records.
- `429 REPORT_FILE_LIMIT`: `reports.files.max-per-user-per-hour`. A deleted file still counts in its hour.
  `409 REPORT_FILE_STORAGE_FULL`: `reports.files.max-tenant-bytes`; it empties as files expire.
- `409 REPORT_RESULT_OUTDATED` on a file that was there a minute ago: expected, for the same reasons as a
  finished run, and also when its person may no longer export.
- "The mail never came": in kn-notify's email log the delivery `FAILED` with `ATTACHMENT_UNAVAILABLE` means core
  refused the file when the mail was about to go: it was deleted, it expired, or its person's access changed.
  A mail is never sent without its file. One that was too large to attach goes with a link instead.
  A person who switched reports off for mail, or whose address is suppressed, gets only the in-app notice.
- The same hourly job `core.reports.retention` deletes files past their time.

## Schedules, copies and alerts (kn-dev spec p11/06)

A schedule is a row of `report_schedule` with its own next time, on the same clock as scheduled jobs. When it
is due the scheduler writes a run (`report_schedule_run`) and a job of the queue kind `core.report.deliver`.
Each such job makes one message and queues the next, so a long run does not hold up another. kn-notify sends
it; `core.report.settle` asks what became of it after 1, 5, 20 and 60 minutes.

**"My Monday report did not come."** In this order:

1. The schedule's owner opens it (`/app/reports/schedules/:id`). `pausedReason` says why it stopped:
   `byOwner`, `stoppedByAdmin`, `ownerLeft`, `noAccess`, `noPermission`, `copyChanged` or `failing` (five
   failures in a row). Starting it again is the owner's; after `stoppedByAdmin` it is not.
2. The last run. `skipped` with `overlap` (the run before still went), `nonWorkingDay`, `limitReached`
   (`reports.schedules.max-runs-per-day`), `conditionInvalid`, `parametersInvalid` (the report changed) or
   `paused`; `failed` with `tooManyRecipients`. No run at all at that time: the scheduler did not run; see
   [`jobs.md`](jobs.md).
3. The message. An owner sees of another person's own figures only `handled`, or that the person `stopped` it,
   `switchedOff` its channels or has `left`. **This is on purpose**: anything else would let whoever writes the
   report and its line find out the other person's figures. Nobody can look up more, an administrator included:
   kn-notify leaves these messages out of its email and delivery logs. Ask the person themself whether it came,
   and look at the addresses the run marks as refused (the suppression list).
4. Everyone's are late: `kn.report.deliveries{status,reason}` counts them across workspaces. `late` means the
   hour's limit `notify.reports.max-sends-per-hour` or the room `reports.deliveries.max-tenant-bytes` held them
   back for longer than `reports.deliveries.max-delay-minutes`. `broken` means three tries failed; kn-core's log
   has the error with the delivery's id and no value of the report.

- **A copy** needs `SEND_REPORT_COPIES`, which no seeded profile holds. The built-in profiles cannot be changed,
  so make a profile for the people who may. Outside addresses also need their domain in
  `reports.copies.allowed-domains`. Any change to the report, the recipients, the files or the chosen values
  stops the copy (`copyChanged`) until its owner has looked and confirmed again.
- **To stop someone else's schedule**: `PATCH /{slug}/api/admin/report-schedule-registrations/{id}`
  `{active: false}`, with `MANAGE_REPORTS`. The list shows whose it is, its kind, how many it reaches and when.
- **"I stopped it and it came once more"**: a mail already handed to the mail server cannot be taken back. A
  stop holds for a later schedule of the same owner for the same report too, and the link works when its own
  schedule is gone; only the person can undo it.
- **"The alert has no summary"**: with a condition only the owner's own message has one. The log of model calls
  would otherwise say for whom the condition held.
- **A change while a run goes**: turning it into a copy or back, or confirming a copy anew, ends the rest of that
  run (`paused`). The next one goes by the new terms.
- Files of a delivery (`report_delivery_part`) are sealed like a stored result and go when their mail has
  settled, after a day at the latest. An executed erasure deletes them at once.
- Runs and their messages are kept for `reports.runs.retention-days`.

## Reports on pages, on Home and from flows (kn-dev spec p11/07)

- **"Home shows an old figure"**: a block or a card may answer with a run of the same person that is up to
  `reports.reuse.max-seconds` old (15 minutes); the line under it says when. Refresh, and the report's own page,
  always run. `0` at the platform, a tier or the workspace switches it off. It is never another person's result,
  never one from before their access changed, and never yesterday's for a report of "today".
- **"The report on this page is empty for some people"**: it draws nothing for whoever cannot open it. A portal
  user opens no workspace report.
- **`409 IN_USE` when a workspace report is renamed, deleted or taken back**: a page or a flow names it. The
  answer lists them.
- **"Why is this report slow?"** `GET /{slug}/api/admin/report-usage?filter[days]=7|30` (`MANAGE_REPORTS`, the
  root; the page Reporting in setup) has each report's runs, failures and times, slowest first. It counts what
  people ran themselves, not deliveries or flows, and names no reader: fewer than three are not even counted.
- **A flow's `report.run` failed**: `Report.TimedOut` at `reports.max-live-seconds`: narrow it, or send it with
  `report.send`, which waits. `Report.TooLarge`: more than `reports.flow.max-groups` groups in a data set cut it off with
  `more`; over 64 KB in all is the error. `Report.Forbidden` also for a collection whose flow access is `none`.
- **"The flow sent nothing"**: the flow's run says only `{run}`, on purpose: with each person's own figures, what
  became of a message says something of what they see. The person it ran as opens the run under their schedules.
  `Report.LimitReached` is `reports.flow.max-sends-per-day` of the workspace.
- **A copy from a flow** needs `SEND_REPORT_COPIES` of the person named in the flow's `runAs`. A report that
  changed between the step and the message sends nothing (`reportChanged`); the next run of the flow does.
- **A person's stop** of such a message holds for that flow name and report, a flow made again included.

## Stored results

- `report_run_result` holds each result, a background run's and one kept for reuse, sealed under the workspace's data key of the purpose `documents`.
  `kn protection status` counts them, and `rewrap` covers them (`field-keys.md`).
- They go after `reports.results.retention-hours`, and with their run, their report, their person, or any
  executed erasure.
- The job type `core.reports.retention` (seeded schedule `reports-retention`, hourly) deletes results past
  their time and ended runs older than `reports.runs.retention-days`, in batches; its output has `deleted`
  and `remaining`. If it has not run, the results are still not served past their time.

## Someone left

- Deactivated: what they shared keeps working, since every reader runs it as themselves. Their schedules pause
  (`ownerLeft`), and schedules of others no longer reach them.
- Anonymized: their unshared reports, their runs, their schedules, their stops and the shares that named them are gone. The ones they
  shared stay under "Former member". A holder of `MANAGE_REPORTS` finds them in
  `GET /{slug}/api/admin/report-registrations` and gives them a new owner with
  `POST /{slug}/api/report-transfers` `{to: "user"}`; that is audited as `report.transferred`.
