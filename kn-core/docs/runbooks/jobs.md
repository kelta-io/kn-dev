# Runbook: jobs and schedules

Jobs (kn-dev spec p3/01) run a `job-types` entry on a `scheduled-jobs` row's cron, in its IANA
time zone. Every `serve` process runs two background tasks:

- `job scheduler`: every `jobs.scheduler.tick-seconds` it walks the routable tenants, one
  `TenantTx` each, takes the due active rows (`FOR UPDATE SKIP LOCKED`), writes a `job_run` and a
  `job_queue` row per slot to run, and moves `next_run_at`. Two processes never take one row, so
  a slot runs at most once.
- `job workers`: kn-sdk-rust's `kn-jobs` workers on `public.job_queue`, `jobs.workers` at a time,
  at most `jobs.max-concurrent-per-tenant` per tenant across the processes. A claim holds a lease
  of `jobs.lease-seconds`, renewed while the job runs; a lease that ran out is reclaimed by any
  process. The `core.job-run` handler moves a run from `QUEUED` to `RUNNING` to its final status.

`job_run` is the run log (`job-runs`, a log collection); `job_queue` is the delivery; a job that
the queue gave up on is in `job_queue_dead`. Run the queries below as `kn_platform` (or a
superuser) on the primary; the app role sees nothing outside a transaction that binds it.

## A run's statuses

| Status | Means |
|---|---|
| `QUEUED` | the run and its queue job are written; no worker has started it |
| `RUNNING` | a worker runs it (`attempts` counts the attempts so far) |
| `SUCCEEDED` | done; `output` is the type's summary, capped at `jobs.run.max-output-bytes` |
| `FAILED` | `errorCode` says why: `HANDLER_FAILED`, `TIMEOUT`, `ABANDONED`, `TARGET_MISSING`, `PARAMETERS_INVALID` |
| `SKIPPED` | a slot not run: `reason` `OVERLAP` (a run was in progress) or `MISSED` (`missedRuns: skip`) |

## Stuck runs

A run `QUEUED` or `RUNNING` for longer than its type's timeout plus a lease:

```sql
SELECT r.tenant_id, r.id, r.job_type, r.status, r.attempts, r.queued_at, r.started_at
FROM job_run r
WHERE r.status IN ('QUEUED', 'RUNNING') AND r.queued_at < now() - interval '2 hours'
ORDER BY r.queued_at LIMIT 50;
```

Then look at its queue job (`payload->>'runId'` is the run):

```sql
SELECT id, tenant_id, kind, attempts, run_at, leased_until, last_error
FROM job_queue WHERE payload->>'runId' = '<run id>';
```

- No queue row and none in `job_queue_dead`: the queue job was lost to a manual delete. Mark
  the run `CANCELLED` (`UPDATE job_run SET status = 'CANCELLED', finished_at = now(), updated_at
  = now() WHERE id = …`): with `overlap: skip`, its job runs again only once no run is in progress.
- `run_at` in the future: it waits for a retry (`last_error` says why).
- `leased_until` in the past and nothing claims it: no `serve` process runs the `job workers`
  task, or every worker is busy. Check readiness and `jobs.workers`.
- Every job of one tenant waits: that tenant is at `jobs.max-concurrent-per-tenant`.

## Failed runs

```sql
SELECT tenant_id, id, job_type, error_code, error_detail, attempts, finished_at
FROM job_run WHERE status = 'FAILED' ORDER BY finished_at DESC LIMIT 50;
```

| `errorCode` | Do |
|---|---|
| `PARAMETERS_INVALID` | the row's `parameters` no longer pass the type's `parametersSchema` (an upgrade changed it): fix the row |
| `TARGET_MISSING` | the type is gone from `job-types`, or this binary has no engine for it: deactivate the row or deploy the module |
| `TIMEOUT` | the run took longer than the least of the type's, the row's and `jobs.max-timeout-seconds` |
| `HANDLER_FAILED` | the type failed, or a transient failure used up `retry.maxAttempts`: `errorDetail` says what |
| `ABANDONED` | a worker's lease ran out too often (a process crashed or stalled mid-run) |

## Dead queue jobs

A queue job the workers gave up on is moved to `job_queue_dead` with its `reason` and last error. Its run is
already final, so replaying one is rarely right; to look:

```sql
SELECT id, tenant_id, kind, attempts, reason, last_error, dead_at FROM job_queue_dead ORDER BY dead_at DESC LIMIT 50;
```

## Run log retention

`core.job-runs.retention` (the seeded job `job-runs-retention`, daily at 03:17 UTC) deletes final
runs that ended before `jobs.log-retention.max-age-days`, keeping each job's newest final run. It
starts with `jobs.log-retention.dry-run` on: its runs say how many rows it would delete
(`output.matched`) and delete none. Turn it off per tenant (or for the platform) once the count
looks right. A run that hit `retention.max-batches` says `output.remaining: true`; the next run
continues.
