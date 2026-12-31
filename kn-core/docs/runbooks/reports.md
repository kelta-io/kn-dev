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
