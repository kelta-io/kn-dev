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

## Stored results

- `report_run_result` holds each result sealed under the workspace's data key of the purpose `documents`.
  `kn protection status` counts them, and `rewrap` covers them (`field-keys.md`).
- They go after `reports.results.retention-hours`, and with their run, their report, their person, or any
  executed erasure.
- The job type `core.reports.retention` (seeded schedule `reports-retention`, hourly) deletes results past
  their time and ended runs older than `reports.runs.retention-days`, in batches; its output has `deleted`
  and `remaining`. If it has not run, the results are still not served past their time.

## Someone left

- Deactivated: nothing changes. What they shared keeps working, since every reader runs it as themselves.
- Anonymized: their unshared reports, their runs and the shares that named them are gone. The ones they
  shared stay under "Former member". A holder of `MANAGE_REPORTS` finds them in
  `GET /{slug}/api/admin/report-registrations` and gives them a new owner with
  `POST /{slug}/api/report-transfers` `{to: "user"}`; that is audited as `report.transferred`.
