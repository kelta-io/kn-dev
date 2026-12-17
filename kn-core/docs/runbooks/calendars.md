# Calendars and cutoffs runbook (kn-dev spec p10/20)

## A job did not run on a day it should have

1. Read the job: `calendar`, `onNonWorkingDay`, `nextRunAt`. `run` (the default) ignores the calendar.
2. List its `job-runs`. A slot on a non-working day is a run with status `SKIPPED` and reason `NON_WORKING_DAY`; `next` and `previous` move the slot instead and leave no skipped run.
3. A run `FAILED` with `errorCode` `CALENDAR_NOT_DEFINED` means no rule of the calendar's chain covers that date. Add a `calendar-rules` row covering it; the next slot recovers on its own (the rescan below moves `nextRunAt`).
4. Ask the evaluation what the calendar says: `POST /api/calendar-evaluations` with `{"operation": "is-working-day", "calendar": "<key>", "date": "<date>"}`; `meta.chain` lists the calendars consulted.

## `nextRunAt` looks stale after a calendar edit

A write to `calendars`, `calendar-rules` or `calendar-days` enqueues one `core.calendar.rescan` job in the write's own transaction (deduped while one is pending for that calendar). It recomputes `nextRunAt` of every job on the calendar and its descendants. The scheduler also re-reads the calendar when a job falls due, and the calendar wins, so a stale `nextRunAt` costs a late or early wake-up, never a wrong run. Look at the queue (`docs/runbooks/jobs.md` → Dead queue jobs) for a dead `core.calendar.rescan`; replay it.

## A calendar write answers `409 CALENDAR_CYCLE` or `calendarDepth`

A calendar's `parent` chain may not loop and may not be longer than `calendar.max-depth` (default 5). Parent writes of a tenant are serialized by one advisory lock, so two concurrent writes that would each close the loop answer one `409`.

## Limits

`calendar.max-range-days`, `calendar.max-shift-days`, `calendar.max-list`, `calendar.max-batch`, and the count quotas `quota.calendars`, `quota.calendar-rules-per-calendar`, `quota.calendar-days-per-calendar`, `quota.schedules-per-calendar`, `quota.cutoff-rules-per-calendar` are settings. The platform ships no calendar content: holiday packs are packages or modules that write `calendar-days`.

## Who may write

The five collections are `root-write` (a node reads them, only the root writes) and need `MANAGE_CALENDARS`. Reads need `read` on the collection.
