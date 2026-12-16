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
| `SKIPPED` | a slot not run: `reason` `OVERLAP` (a run was in progress), `MISSED` (`missedRuns: skip`) or `MODULE_NOT_ACTIVE` (the type's module install is not `active`; a run now too) |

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

## Work that ended at a node (kn-dev spec p9/06)

A queue job, flow run or bulk job checks its node context at every hop. When its node was deleted
or suspended, its assignment ended, or the node left the assignment's reach, the work ends for
good: a queue job moves to `job_queue_dead` with `reason` `org-context-ended: <reason>`
(`node-deleted`, `node-suspended`, `assignment-ended`, `out-of-reach`, `mismatch`), a flow run
fails with `Flow.OrgContextEnded` (`error.details.reason`), a bulk job stops with `errorCode`
`ORG_CONTEXT_ENDED`. Resuming the node or the assignment does not revive it; an admin's retry is a
new run, bound now. To look:

```sql
SELECT id, tenant_id, kind, org_node_id, org_assignment_id, bound_at, reason, dead_at
  FROM job_queue_dead WHERE reason LIKE 'org-context-ended:%' ORDER BY dead_at DESC LIMIT 50;
```

Unfinished runs and bulk jobs block their node's delete (`409 IN_USE`, dependants `flow-runs`,
`bulk-jobs`): cancel them first.

## A stuck or failed bulk job

A bulk record job (kn-dev spec p6/09, `docs/query.md` → Bulk record jobs) runs one batch per
queue job of kind `core.records.bulk`; each batch commits its rows, their results, the cursor and
the next queue job together, so a crash re-runs the batch from the same cursor.

```sql
SELECT tenant_id, id, status, error_code, rows_total, rows_processed, rows_failed, started_at, finished_at
FROM bulk_job WHERE status IN ('QUEUED', 'RUNNING', 'FAILED') ORDER BY created_at DESC LIMIT 50;
```

| `errorCode` | Means | Do |
|---|---|---|
| `ACTOR_UNAVAILABLE` | at a batch's start the owner was not `ACTIVE`, had lost `API_ACCESS` or `BULK_RECORD_JOBS`, or the tenant was not routable | restore the user's access and create the job again |
| `CREDENTIAL_REVOKED` | the PAT or connected-app token that created the job was revoked or expired | create the job again with a live credential |
| `COLLECTION_GONE` | the collection was deleted, or recreated under the same name | create the job again on the new collection |
| `TIMEOUT` | the last batch attempt ran past `bulk.batch-timeout-seconds` | lower `bulk.batch-size` or `bulk.batch-max-seconds` (the row's statements may be slow: hooks, rollups) |
| `EXHAUSTED` | every attempt of a batch was busy (authorization not converged, `DATABASE_BUSY`, an audit lane closed) | raise `bulk.batch-retry.max-attempts` or `.backoff-seconds`, or find the contention |
| `ABANDONED` | a replica lost the batch's lease, or the queue job died and retention found the job orphaned | look for crashed or stalled workers; create the job again |

Rows a committed batch wrote stay written whatever the job's end: the results say which. A job
that stays `QUEUED` or `RUNNING` with no live queue job is ended `ABANDONED` by the next
`core.bulk-jobs.retention` run once twice `bulk.batch-timeout-seconds` has passed (armed or not).

- **Settings to move.** Pace: `bulk.rows-per-second`, `bulk.batch-size`, `bulk.batch-max-seconds`
  (tenants may only lower the first two). Retries: `bulk.batch-timeout-seconds` (at least twice
  `bulk.batch-max-seconds`, check `at-least-twice`), `bulk.batch-retry.max-attempts`,
  `bulk.batch-retry.backoff-seconds`. Admission: `bulk.max-active-jobs`,
  `bulk.max-active-jobs-per-user`, `bulk.max-concurrent-creates`. Cancel: `bulk.cancel-lock-timeout-ms`.
  Every one is live; a running job reads them at its next batch.
- **The authorization fence.** A running batch holds its job's row lock and the authorization
  fence's shared lock for at most `bulk.batch-max-seconds`. A profile, grant or field-security
  change takes that fence exclusively, so it waits at most that long behind a batch, and the next
  batch applies the change from its first row. A cancel waits for the same row lock, at most
  `bulk.cancel-lock-timeout-ms`, then answers `503 DATABASE_BUSY`.

## Operation plans that do not settle

`core.operation-plans.sweep` (seeded job `operation-plans-sweep`, every minute, overlap `skip`;
kn-dev spec p8/06 R12, R14) runs per tenant in that tenant's `TenantTx`. It makes `pending` plans
past `expiresAt` (`operations.plans.ttl-seconds`, 3600) `expired`, and `reserved` plans with no
outcome after `operations.plans.reservation-seconds` (120) `unknown`, at most 200 a batch and 10
batches a kind per run, each audited (`operation-plan.expired`, `.unknown`). Its output is
`{expired, unknown}`. A read already shows a lapsed `pending` plan as `expired`.

An `unknown` plan means the owning service reserved it and never reported the outcome (a crash
or a lost `POST /internal/operation-plans/{id}/outcomes`). The operation may or may not have
happened: check the target (the plan's `operation`, `parameters`) and its audit trail, then tell
the person. A plan never moves out of `unknown`; the person drafts a new one if needed.

## Retention

Every growing log has its own retention job type (kn-dev spec p3/04), run once per tenant on
the queue like any job, each seeded as an active `scheduled-jobs` row at its own time:

| Type | Seeded job (UTC) | Deletes | Window, dry-run |
|---|---|---|---|
| `core.job-runs.retention` | `job-runs-retention`, 03:17 | final runs that ended before the window, keeping each job's newest final run | `jobs.log-retention.max-age-days` (60), `.dry-run` |
| `core.flow-runs.retention` | `flow-runs-retention`, 03:23 | final root flow runs that ended before the window, each with its child runs, step rows and signals (spec p3/08 C13); a tree with a run still open stays | the flow's `retentionDays`, else `flows.log-retention.max-age-days` (60); `flows.log-retention.dry-run` |
| `core.history.retention` | `history-retention`, 03:29 | config (`record_version`) and record (`data_record_version`) versions created before the window, and with `history.retention.max-versions-per-record` above `0` a record's versions beyond its newest that many; never a record's newest | `history.retention.max-age-days` (365), `.dry-run` |
| `core.audit.retention` | `audit-retention`, 03:41 | `audit_event` rows older than the window; `audit_receipt` rows stay | `audit.retention-days` (365, at least 30), `audit.retention.dry-run` |
| `core.pats.retention` | `pats-retention`, 03:47 | personal access tokens whose end (revoked, or expired) is before the window; never a live token | `pat.retention.max-age-days` (90), `.dry-run` |
| `core.org-node-invitations.retention` | `org-node-invitations-retention`, 03:49 | `org_node_invitation` rows created before the window (kn-dev spec p9/07 R23: the hour's rate count reads only the last hour) | `org-tree.invitations.retention.max-age-days` (30), `.dry-run` |
| `core.quota-usage.retention` | `quota-usage-retention`, 03:53 | `quota_usage` periods that ended before the window, by the key's period in the quota catalog; never a current period | `quota.retention.max-age-days` (400, at least 35; platform and tier), `.dry-run` |
| `core.bulk-jobs.retention` | `bulk-jobs-retention`, 03:57 | first, armed or not, ends orphaned bulk jobs (`QUEUED` or `RUNNING` with no live queue job for twice `bulk.batch-timeout-seconds` become `FAILED` `ABANDONED`, their parsed rows deleted); then final bulk jobs whose `finishedAt` is before the window, with their results (kn-dev spec p6/09 C15) | `bulk.retention.max-age-days` (90; platform, tier, tenant), `bulk.retention.dry-run` (true) |
| `notify.email-log.retention` (kn-notify) | `email-log-retention`, 04:07 | `SENT` and `FAILED` email-log rows created before the window | `notify.log-retention.max-age-days` (90), `.dry-run` |
| `kn-identity.authorization.retention` (kn-identity) | `authorization-retention`, 03:59 | grants whose `expires_at` is before the window, revoked or not, with their tokens; never a grant whose refresh family is still live (kn-dev spec p5/08 C24) | `identity.grant-retention.max-age-days` (30), `.dry-run` (true) |
| `core.lifecycles.retention` | `lifecycle-transitions-retention`, 03:37 | `record_transition` rows created before the window (kn-dev spec p10/01 R27); the seeded window `0` keeps every row and a run does nothing | `lifecycles.transition-retention-days` (0 = keep), `lifecycles.transition-retention.dry-run` (false) |

- **Arming.** Every type starts dry-run: a run selects what it would delete and deletes nothing.
  Read a dry run's `output.matched`, then turn the type's `.dry-run` off for a tenant (or for the
  platform). A run reads its window and dry-run once, at its start; a change applies to the next
  run. The audit and token settings are guard settings: a personal access token cannot write
  them (spec p2/31 R49).
- **Output.** Every type's run has the same `output`: `dryRun`, `cutoff` (the run's start less
  the window), `matched`, `deleted`, `remaining`. The run's `dryRun` column repeats `dryRun`.
- **The bound.** A run deletes oldest first in batches of `retention.batch-size` (1000), at most
  `retention.max-batches` (20) per log table, each batch its own short transaction. A run that
  hit the bound says `remaining: true`; the next run continues. Nothing counts a table, so a dry
  run's `matched` is bounded the same way. A run stopped mid-way keeps the batches it committed.
- **Records.** A delete publishes no event and writes no version. The metric
  `kn_retention_rows_total{type,outcome}` (`matched`, `deleted`) counts the rows; an armed audit
  run that deleted rows also writes one `audit.retention-applied` entry (`cutoff`, `deleted`).
  Each audit batch lowers `audit_storage_usage` by the rows and their recorded `payload_bytes` in
  the same transaction.
- **Native job calls** (kn-dev spec p4/07 C14–C17, C21). A type whose module has a non-withdrawn
  distribution version runs only natively, never in an install: a signed native call
  `POST {native address}/jobs/{key}` (`KN_NATIVE_MODULE_URLS`, `docs/modules.md` → Native calls)
  with the job-call body below, `settings: {}`, `Idempotency-Key` the run's id and no access
  token. The version must declare the job `runtime: native`, else the run fails `TARGET_MISSING`;
  no address in this process, or a tenant that is not `ACTIVE`, is transient `MODULE_UNAVAILABLE`
  (the type's retry runs it once the module is deployed). Answers map as below; a native module
  has no breaker.
- **Job calls** (kn-dev spec p4/04 C17, C18). Any other module's type runs in the tenant's install
  of the module: a signed `POST {baseUrl}/jobs/{key}` (kn-protocol
  `job-call.v1`) with `Idempotency-Key` = the run's id, within the least of the job's `timeoutMs`
  and the run's remaining timeout. `200 {"output": {…}}` is stored on the run. A timeout, a
  transport failure, a `5xx` or no principal token is transient (the type's retry). A `4xx`
  fails the run `HANDLER_FAILED` with the module's first error code, or `HTTP <status>`; `202`
  or a malformed answer fails it `MODULE_ANSWER_INVALID`. No install of the module in the
  tenant, or a version that no longer declares the job: `TARGET_MISSING`. An install that is
  not `active`: `SKIPPED`, reason `MODULE_NOT_ACTIVE`. A degraded install (open breaker): the
  transient failure `MODULE_UNAVAILABLE`, so the run retries and may run once the module
  recovers (`docs/modules.md` → Invocation).
- **Not swept.** `platform_audit_event` rows wait for a platform-scope schedule (spec p3/04).
