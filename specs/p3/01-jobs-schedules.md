# P3.01 — Jobs and schedules: the job queue, `job-types`, `scheduled-jobs`, `job-runs`

> **Status:** ✅ Built (2026-11-09). Built and green on a local all-in-one stack; kn-core v0.36.0 is released with it (2026-11-09). PRs: kn-sdk-rust [#65](https://github.com/kelta-io/kn-sdk-rust/pull/65) (`kn-jobs` v0.23.0, released); kn-protocol [#148](https://github.com/kelta-io/kn-protocol/pull/148), [#150](https://github.com/kelta-io/kn-protocol/pull/150), [#151](https://github.com/kelta-io/kn-protocol/pull/151) (and p3/02's [#154](https://github.com/kelta-io/kn-protocol/pull/154): `runAsNotPermitted`); kn-core [#171](https://github.com/kelta-io/kn-core/pull/171); kn-edge [#56](https://github.com/kelta-io/kn-edge/pull/56) (closed: kn-edge v0.6.7 moved to kn-sdk-rust v0.24.0). `kn` pins it from kn-core v0.37.0 (kn-dev #434), with kn-core [#172](https://github.com/kelta-io/kn-core/pull/172) on kn-sdk-rust v0.24.0. Spec reviewed (Craig, 2026-11-08: "i approve them all"; drafted 2026-11-08). Field errors follow the platform (2026-11-08): `400` at the
> field's pointer with a camelCase constraint code from `errors.yaml` → `constraints` (spec p2/08,
> p2/33, p2/34); `422` stays for checks inside `definition` (like spec p2/29's `VIEW_INVALID`) and
> for action refusals.
> **Amended by spec p10/20:** `scheduled-jobs` gains `calendar` and `onNonWorkingDay` (`run`, `skip`, `next`, `previous`); the stored `next_run_at` is then the effective instant, and a skipped slot is a `job-runs` row with reason `NON_WORKING_DAY`.
> **Repos:** kn-sdk-rust (new crate `kn-jobs`), kn-core (the `job-types` catalog, the
> `scheduled-jobs` config type, the `job-runs` log, the scheduler, the first job type), kn-protocol
> (schemas, as spec text until Craig approves), kn-dev (`kn` wiring, `acceptance/automation/`) ·
> **Extractor session:** the Phase 3 planner session, 2026-11-08 · **Implementer session:** the p3/01 implementer, 2026-11-08
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`. "Spec p1/NN" and "spec p2/NN" are earlier slices;
their terms (`TenantTx`, `PlatformTx`, `ConfigChanged`, package, provenance, natural key, config
type, tree, plan/apply, outbox) are used as defined there. Design calls 1, 2 and 10 of
[`README.md`](README.md) apply.

## 1. Scope

Inventory rows: `core.flows.scheduled-jobs`

Today a tenant schedules work in `scheduled_job` rows (8 tenants, 16,337 rows in the job log), a
poller runs each due row once per minute, and every platform sweep is a separate `@Scheduled`
loop with `kelta.*` properties nobody can see or pause. This slice builds the one mechanism every
later slice uses for background work:

- **`kn-jobs`** (kn-sdk-rust): a durable job queue in a service's own schema. Jobs are claimed with
  `FOR UPDATE SKIP LOCKED` under a lease, retried with backoff, timed out, and finished exactly
  once. Flow steps (03), resumes (08), scheduled runs (here) and sweeps (04) are all queue jobs.
- **`job-types`**: a read-only catalog of what can run: key, parameter schema, output schema,
  timeout, retry, which scopes may schedule it. Entries join with their engines (README → Definition
  of done): this slice ships one, `core.job-runs.retention`, which bounds this slice's own log.
- **`scheduled-jobs`**: a config type. A row names a job type, its parameters, a cron schedule in an
  IANA time zone, whether it is active, and its overlap and missed-run policies. It is in the tenant's
  tree like any config.
- **`job-runs`**: the run log, a system collection that refuses edits and deletes (its one write is run now): one row per due slot or manual run,
  with its status, timing, attempt count, error code and the type's small output.
- **Run now**: `POST /api/job-runs` naming a scheduled job.

It moves no gate suite. Its cases are `acceptance/automation/tests/scheduled-jobs.spec.ts`
(`forSlice('p3/01')`), which the Phase 3 gate runs.

### Terms

| Term | Meaning |
|---|---|
| queue job | A row of a service's `job_queue`: a kind, a tenant, a small payload of ids, when it may run, its lease, its attempts. Internal. Every queue job has a tenant in Phase 3 (D2). |
| job type | A `job-types` entry: what a scheduled job runs. |
| scheduled job | A `scheduled-jobs` row: a job type with parameters and a schedule. |
| slot | One due time of a scheduled job's cron, in its time zone. |
| run | A `job-runs` row: one slot or one manual request, from `QUEUED` to a final status. |
| scheduler | The background task that turns due slots into runs and queue jobs. |
| tick | How often the scheduler looks for due slots: `jobs.scheduler.tick-seconds`. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A scheduled job names what to run (a job type), its parameters, a cron expression and a time zone (default `UTC`), and whether it is active. | `W/repository/ScheduledJobRepository.java:51-160`; `scheduled_job` columns |
| R2 | An invalid cron expression or time zone is refused when the job is saved, with the field it is in. Today only the cron is checked (`validate-cron`, flow save); the time zone is not. | `W/controller/ScheduledJobActionsController.java`; `W/listener/FlowScheduleSyncHook.java` |
| R3 | Each slot runs at most once across every replica. | `ScheduledJobRepository.java:51-160` (an `UPDATE … WHERE next_run_at = ?` claim) |
| R4 | A slot fires no earlier than its due time and, while the scheduler is healthy, within one tick plus the queue's claim delay after it. | `SchedulerConfig` (60 s poll) |
| R5 | When the scheduler was down across several slots, they collapse into one catch-up run (today's only behavior; C6 makes it a policy). | `ScheduledJobRepository.java` (next run computed from now) |
| R6 | Every run writes a log row: status, start, end, duration, error message. Statuses today: `SUCCESS`, `FAILED`, `SKIPPED`. | `W/service/ScheduledJobExecutorService.java:239-290`; `job_execution_log` |
| R7 | A paused (inactive) job runs no slot; resuming it computes its next slot from now. | `ScheduledJobActionsController.java` (`pause`, `resume`) |
| R8 | A job whose target is missing or inactive (today: a flow or script) records a `FAILED` run, not a silent skip. | `ScheduledJobExecutorService.java:239-290` |
| R9 | The next run and the last run's time and status are visible on the job. | `nextRunAt`, `lastRunAt`, `lastStatus` columns |
| R10 | Scheduled jobs are tenant data: one tenant never sees, runs or edits another's. | RLS on `scheduled_job` |
| R11 | Only an admin with the automation permission creates, edits or runs scheduled jobs. | `MANAGE_WORKFLOWS` on the `scheduled-jobs` route |
| R12 | Logs do not grow without bound: a retention sweep deletes old job log rows, dry-run by default, its window a setting. | `W/service/FlowLogRetentionSweep.java` (job logs use the global window) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **One durable queue** (`kn-jobs`) replaces the 60 s poller, the resume poller and every `@Scheduled` loop. A queue job is claimed in a labelled `PlatformTx` that returns only `(tenant, job id)`, and the job then runs in its own `TenantTx` (README design call 1; CLAUDE.md rule 4 names the claim beside the outbox relay). Since p11/06 the one clock serves a second table, `report_schedule`: the same slot arithmetic, calendars and misfire rule (`core_jobs::clock`), with runs and history of its own. | no | one claim path, one lease, one retry policy, one place to observe; rule 4 |
| C2 | **`job-types` catalog.** What can run is data with a parameter schema, not a Java enum (`FLOW`, `SCRIPT`, `REPORT_EXPORT`, `DATA_EXPORT`, `MODULE_ACTION`). Each entry joins with its engine: `flow.run` with slice 03, the retention types with 04, report and data export with their Phase 6 modules, scripts after Phase 4 (spec p3 → Decisions, Q2). This slice ships `core.job-runs.retention`. A `jobType` that names no entry is `400 reference` at `/data/attributes/jobType` (spec p2/08 G1); one whose `scopes` lack the row's scope is `400` `jobTypeNotSchedulable` there. | yes | ROADMAP → Catalogs; rule 1 |
| C3 | **Parameters are checked against the type's schema on save**, `400` with the constraint's code at `/data/attributes/parameters/…` (spec p2/08, as any `x-kn-schema-from` value). Today `config` is free JSON, and `DATA_EXPORT` keeps its JSON in a 36-character id column. | yes | a bad parameter fails at save, not at 3 a.m. |
| C4 | **A schedule is a 5-field cron** (minute, hour, day of month, month, day of week; `*`, lists, ranges, steps, `L`, `#` and the names of months and days), plus the macros `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`. No seconds field: the smallest interval is one minute, the tick is seconds. The Phase 7 converter maps today's 6-field expressions with second `0` and flags any other. Any other expression is `400` `cronInvalid` at `/data/attributes/cron`. | yes | one dialect, the common one; today accepts 5 and 6 fields and normalizes |
| C5 | **The time zone is an IANA name**, checked on save (`400` `timeZoneUnknown` at `/data/attributes/timeZone`). Slots are computed in that zone: a local time skipped by a DST change does not run that day; a repeated local time runs once (the first). | yes | R2's gap; DST is where schedules break |
| C6 | **Missed runs are a policy**: `missedRuns: once` (default, R5) or `skip`. With `skip`, the missed slots are not run and one `SKIPPED` run with reason `MISSED` records them. | yes | some jobs (a daily digest) must not double up after an outage |
| C7 | **Overlap is a policy**: `overlap: skip` (default) records a `SKIPPED` run with reason `OVERLAP` when a slot is due while the job's previous run is `QUEUED` or `RUNNING`; `allow` queues it anyway. Today flows overlap freely and inline jobs block the poller. | yes | a slow run must not pile up behind itself |
| C8 | **Run now works.** `POST /api/job-runs` with relationship `scheduledJob` answers `201` with a `QUEUED` run (`trigger: MANUAL`); today `/execute` answers "triggered" and runs nothing. It runs an inactive job too (testing a paused job); with `overlap: skip` and a run in progress it answers `409` `JOB_RUN_IN_PROGRESS` with `meta.runId`. | yes | reference bug |
| C9 | **No pause or resume endpoints, no `validate-cron` endpoint.** Pausing is `PATCH` `active: false` (it is config, in the tree, and under "managed by git: block" it goes through a pull request like any config). A cron is checked by saving, or without saving by a config plan (spec p2/31). | yes | one way to do each thing; Cut or merged |
| C10 | **Run statuses** are `QUEUED`, `RUNNING`, `SUCCEEDED`, `FAILED`, `SKIPPED` and `CANCELLED`, with `reason` on `SKIPPED` (`OVERLAP`, `MISSED`) and `errorCode` on `FAILED` (`TIMEOUT`, `TARGET_MISSING`, `TARGET_INACTIVE`, `PARAMETERS_INVALID`, `HANDLER_FAILED`, `ABANDONED`). A run is final once in the last four. | yes | a status per real outcome; error codes, not message strings |
| C11 | **Every run has an enforced timeout**: the job type's `timeoutSeconds`, which a scheduled job may lower but not raise (`400` `timeoutAboveType` at `/data/attributes/timeoutSeconds`); at most `jobs.max-timeout-seconds`. A run past it is cancelled and `FAILED` `TIMEOUT` (CLAUDE.md rule 8). | yes | the reference had none |
| C12 | **Retries are the job type's**: `retry.maxAttempts` (default 1: no retry) and `retry.backoffSeconds` with doubling, for a failure the handler marks transient. The run shows `attempts`. A replica that dies mid-run loses its lease; the job is claimed again and counts an attempt; after the last attempt the run is `FAILED` `ABANDONED`. | yes | at-least-once with a bound, visibly |
| C13 | **A run's output is the type's small summary** (`outputSchema`; for retention: rows matched and deleted, dry run or not), at most `jobs.run.max-output-bytes`. Never a record value or a secret. | yes | an operator sees what a run did without a log search |
| C14 | **Fairness.** At most `jobs.max-concurrent-per-tenant` queue jobs of one tenant run at once in one service, so one tenant's backlog cannot starve the others. | no | multi-tenant queue |
| C15 | **The job log has its own retention job type**, `core.job-runs.retention`, seeded as an active `scheduled-jobs` row in every tenant (provenance `core`, daily at 03:17 UTC, `parameters: {}`). Its window and dry-run are the settings `jobs.log-retention.max-age-days` (default 60, today's flow-log window) and `jobs.log-retention.dry-run` (default `true`), not row parameters (amended by spec p3/04 C1, D1, which gives every log its retention type). | yes | R12; the first job type proves the catalog end to end |
| C16 | **A run acts as a principal.** Each job type declares `runsAs`: `system` (a named `PlatformWriter`, spec p2/24, `jobs.<type key>`) or `user` (the scheduled job's `runAs` user, which must be an active user of the tenant: `400` `runAsInactive` at `/data/attributes/runAs` otherwise, and `400 reference` when it names no user). `runAs` on a row of a `system` type is `400` `runAsNotAllowed`. **Acting as another user needs a superset of their rights** (spec p3/06 C17 (c), Craig 2026-11-08): every write of a row whose resulting `runAs` names another user (a create, a `runAs` change, activation, any other edit) needs the writer's profile to give every system permission, object grant and field grant the `runAs` user's profile gives in the tenant's compiled Cedar bundle (spec p2/14; record-level access is not compared; the same profile always passes; a PAT applying a plan is checked as its user), else `400` `runAsNotPermitted` at `/data/attributes/runAs`. `core.job-runs.retention` runs as `system`. Slice 03's `flow.run` runs as `user`. | yes | every write has an actor (README design call 6) |
| C17 | **`job-runs` is not config**: it is not in the tree, not in a bundle, not exported. `scheduled-jobs` is (spec p2/20), and its computed attributes (`nextRunAt`, `lastRunAt`, `lastStatus`) are not. | yes | tree membership (spec p2 → Decisions, Q2) |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| `POST /api/scheduled-jobs/{id}/execute` as a no-op | reference bug; C8 runs | `ScheduledJobActionsController.java` |
| `pause`, `resume`, `validate-cron` endpoints | C9 | — |
| A job created through the generic collection without `next_run_at` never running | reference bug: the next slot is the scheduler's state, computed on every save | reference finding 10 |
| An invalid cron at claim time stopping the job forever | reference bug: R2 refuses it at save, and a row that becomes invalid (a job type's schema changed) records `FAILED` `PARAMETERS_INVALID` each slot instead | reference finding 10 |
| `SCRIPT`, `REPORT_EXPORT`, `DATA_EXPORT`, `MODULE_ACTION` job kinds | not in this slice: each joins `job-types` with its engine (C2) | — |
| `kelta.scheduler.enabled`, `poll-interval-ms` | `jobs.scheduler.tick-seconds` and the queue settings (§7) | — |

## 5. Open questions

None for Craig. Design calls this spec makes, open to review:

- **D1.** The queue lives in each service's own schema (core's `job_queue` in `public`, a module's
  in its schema), like each service's outbox (spec p1/05, kn-identity's `identity` outbox). A
  scheduled job of a module's job type is a core row; core's scheduler enqueues the run to the
  module through its port. Spec p3/04 C15 adds that port for kn-notify's email-log retention, the
  first module job type; protocol v2 modules use it in Phase 4.
- **D2.** Platform-scope jobs (a sweep with no tenant) are `scheduled-jobs` rows of the platform
  resource `platform-scheduled-jobs` (spec p1/04's platform resources), visible to the platform
  admin. Phase 3 needs none: every retention type runs per tenant. The type's `scopes` already
  allows `platform` so the resource can arrive without a catalog change.
- **D3.** The scheduler's state is three system-maintained columns of `scheduled_job`:
  `next_run_at`, `last_run_at`, `last_status` (the `users.lastLoginAt` precedent; built
  2026-11-08, replacing "a tenant table beside the config rows"). The `scheduled-jobs` normalize
  hook recomputes `nextRunAt` on a create and on a save that sends `cron`, `timeZone` or `active`;
  the scheduler moves it; the run handler writes `lastRunAt` and `lastStatus` when a run ends. They
  are outside the item form (`core_metadata::config::in_item_form`), so they are not in the tree and
  an apply that changes nothing moves nothing; a caller who sends one gets stage 4's `400`.

### Built (2026-11-08): design calls the spec left open

- **Missed-run grace.** With `missedRuns: skip`, a slot due within two ticks of now still runs; older
  due slots are recorded as one `SKIPPED` run with reason `MISSED` (C6).
- **Waking a worker.** Run now and the scheduler write the queue job in the caller's transaction;
  the workers find it on their next poll, `jobs.queue.poll-ms` (new platform setting, 100–60000,
  default 1000), so no wake-up crosses a commit.
- **`attempts` on an abandoned run** is clamped to the type's `retry.maxAttempts` (the lease that ran
  out counted one more).
- **Runs go with their job.** `job_run` references `scheduled_job` with `ON DELETE CASCADE`: a
  deleted scheduled job's runs are deleted with it (its log has no other owner).
- **Retention writes no versions.** `core.job-runs.retention` deletes `job_run` rows directly in short
  `TenantTx` batches: a run log row has no history, no event and no pipeline write, so no
  `PlatformWriter` is involved (C16's `jobs.<type key>` writer applies to a type that writes records
  through the pipeline).
- **Platform-only knobs** (`jobs.scheduler.tick-seconds`, `jobs.workers`, `jobs.lease-seconds`,
  `jobs.queue.poll-ms`, `jobs.run.max-output-bytes`, `retention.*`) have exposure `platform`; the
  per-tenant ones (`jobs.max-concurrent-per-tenant`, `jobs.max-timeout-seconds`,
  `jobs.log-retention.*`) `admin`. Appendix A's `jobs.scheduler.enabled` and
  `jobs.scheduler.poll-interval-ms` rows are replaced by `jobs.scheduler.tick-seconds`.
- **Read with `VIEW_SETUP`.** `scheduled-jobs` is read with `VIEW_SETUP` like every other config
  type; create, edit and run need `MANAGE_WORKFLOWS` (R11). With `MANAGE_WORKFLOWS` on reads, a
  setup admin without it could no longer export or plan the whole tree (spec p2/20's
  `EXPORT_INCOMPLETE_VISIBILITY`). `job-runs` (not config) stays `MANAGE_WORKFLOWS` for both.
- **C3 is the validator's.** `x-kn-schema-from` only annotates the parameters for the tree walk; the
  `scheduled-jobs` validator checks them against the type's `parametersSchema` with the platform's
  JSON Schema subset (`core_catalogs::json_schema`), each violation at its pointer below
  `/data/attributes/parameters` with its constraint code (`additionalProperties` at the property).
- **A `runsAs: user` type without `runAs`** is `400 required` at `/data/attributes/runAs` (as spec
  p3/02 catalogued `runAsInactive`); an unknown user is the validator's `400 reference`.
- **`runAs` is an email, not a reference.** `users` is a record collection, not a config type, and
  a config tree's tenant reference names a config type (kn-dev `metadata-contract › schemas.spec.ts`).
  So `runAs` is a plain STRING, as p3/02 made `flows.runAs`, and the `scheduled-jobs` validator
  checks it: `400 reference` when it names no user of the tenant, `runAsInactive` when not
  `ACTIVE` (kn-protocol #151).
- **The superset check (spec p3/06 C17 (c)) is one hook for both slices.** core-authz's
  `run_as::RunAsCovered` (built with spec p3/02 on kn-core #170, the same file on #171) is a
  validator bound on `flows` and `scheduled-jobs`. It compares the two profiles in the compiled
  bundle's `Input`: system permissions as a subset, every collection action the target is allowed
  (`compiler::grants_action`, so a permission that grants an action counts), and each field at
  least as visible (the effective hidden and read-only sets). The writer itself, the same profile,
  the typed platform writers and a platform administrator pass; a bundle that is not usable is
  `503 DATABASE_BUSY`. PAT plan applies write as the PAT's `Actor::User`, so they take the same
  path; no separate PAT test. Its declared reads (`users.email`, `profileId`, spec p2/24 §1) mean a
  profile that cannot read `users` writes no scheduled job at all, even one without `runAs`: with
  `MANAGE_WORKFLOWS` admin-grade (spec p3/06 C17 (a), (b)), a job writer reads users (as spec
  p3/02 D15 records for flows: acting as users means seeing them).

## 6. Test map

### Black-box (`acceptance/automation/tests/scheduled-jobs.spec.ts`, `forSlice('p3/01')`)

| Rule | Test |
|---|---|
| C2, C15 | `scheduled-jobs.spec.ts › the job-types catalog lists the job-runs retention type with its schemas` |
| C15, C17 | `scheduled-jobs.spec.ts › every tenant has the job-runs retention job, active and dry-run` |
| R1, R9 | `scheduled-jobs.spec.ts › a saved job shows its next slot in its time zone` |
| R2, C4 | `scheduled-jobs.spec.ts › an invalid cron is refused at its pointer` |
| R2, C5 | `scheduled-jobs.spec.ts › an unknown time zone is refused` |
| C3 | `scheduled-jobs.spec.ts › parameters outside the type's schema are refused at their pointer` |
| C2 | `scheduled-jobs.spec.ts › an unknown job type is refused` |
| C8, C10, C13 | `scheduled-jobs.spec.ts › run now queues a run that succeeds with the type's output` |
| C8 | `scheduled-jobs.spec.ts › run now while a run is in progress is 409 JOB_RUN_IN_PROGRESS` |
| R3, R4, R6 | `scheduled-jobs.spec.ts › an every-minute job runs each slot once` |
| R7, C9 | `scheduled-jobs.spec.ts › an inactive job runs no slot and clears its next slot` |
| C11 | `scheduled-jobs.spec.ts › a timeout above the type's is refused` |
| C16 | `scheduled-jobs.spec.ts › runAs must name an active user of the tenant` (with 01's one type, `system`: `runAs` is refused; a `user` type's unknown user is slice 03's `flow.run` case) |
| R11 | `scheduled-jobs.spec.ts › a member cannot create, edit or run a scheduled job` |
| R10 | `scheduled-jobs.spec.ts › another tenant's jobs and runs are invisible` |
| C17 | `scheduled-jobs.spec.ts › job-runs refuse edits and deletes` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | `kn-jobs::it claim::skip_locked_claims_each_job_once` (two claimers, one database) | kn-sdk-rust |
| C1 | `kn-jobs::it claim::returns_tenant_and_id_only` | kn-sdk-rust |
| C12 | `kn-jobs::it lease::expired_lease_is_reclaimed_and_counts_an_attempt` | kn-sdk-rust |
| C12 | `kn-jobs::it retry::transient_failure_backs_off_and_doubles` | kn-sdk-rust |
| C11 | `kn-jobs::it timeout::a_handler_past_its_timeout_is_cancelled` | kn-sdk-rust |
| C14 | `kn-jobs::it fairness::one_tenant_cannot_take_every_worker` | kn-sdk-rust |
| R3 | `kn-core records_it::jobs::two_schedulers_enqueue_a_slot_once` | kn-core |
| R5, C6 | `kn-core records_it::jobs::missed_slots_collapse_or_skip_by_policy` | kn-core |
| C7 | `kn-core records_it::jobs::overlap_skip_records_a_skipped_run` | kn-core |
| C4, C5 | `core-jobs cron::tests::dst_gap_skips_and_repeat_runs_once` (America/New_York, Europe/Amsterdam) | kn-core |
| C4 | `core-jobs cron::tests::grammar_vectors` (accepted and refused expressions) | kn-core |
| R8, C10 | `kn-core records_it::jobs::invalid_parameters_at_run_time_fail_with_parameters_invalid` | kn-core |
| C15, R12 | `kn-core records_it::jobs::dry_run_counts_and_deletes_nothing`, `…::deletes_only_final_runs_older_than_max_age` | kn-core |
| C17 | `kn-core records_it::jobs::scheduled_jobs_round_trip_without_computed_attributes` (the item form) | kn-core; `acceptance/metadata-contract/` picks the type up by rule |
| C16 (p3/06 C17 (c)) | `kn-core authz_it::run_as::creating_a_job_as_another_user_needs_their_grants` (refused below the target's grants; self, the same profile and a covering profile pass; a writer who cannot read users is `403`), `…::every_edit_of_a_job_running_as_another_user_is_checked` (`runAs` change, activation, other edit) | kn-core |
| C16 (p3/06 C17 (c)) | `core-authz run_as::tests::a_writer_covers_a_target_only_with_every_grant` (spec p3/02's) | kn-core |

The `metadata-contract/` suite iterates every registered system collection, so `job-types`,
`scheduled-jobs` and `job-runs` are checked there without a new case (its count moves with the
Phase 3 gate list, slice 16).

## 7. Contracts touched

kn-protocol (one PR; as built 2026-11-08, the schemas are kn-core's generated config type schemas):

- `schemas/config/types/scheduled-jobs.v1.schema.json`: `name` (natural key, `^[a-z][a-z0-9-]{0,62}$`),
  `jobType` (`x-kn-ref` to `job-types` by `key`), `parameters` (object; checked against the type's
  `parametersSchema` by the validator, not by this schema), `cron`, `timeZone`, `active` (default
  `true`), `overlap` (`skip` | `allow`), `missedRuns` (`once` | `skip`), `timeoutSeconds`
  (optional), `runAs` (a user's email, checked by the validator, not an `x-kn-ref`; only for
  `runsAs: user` types; `x-kn-access`, spec p2/31 R21/R49: a `flow.run` job acts with that user's
  permissions, so a plan that changes it lists it under `access` and a PAT needs consent to apply
  it; spec p3/06 C16),
  `description`.
- `schemas/config/types/job-types.v1.schema.json` (built: kn-protocol has no `schemas/catalogs/`; read-only catalogs such as `event-types` publish there): `key` (`^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`),
  `displayName`, `description`, `owner` (`core` | `module:<id>`), `scopes` (`tenant`, `platform`),
  `runsAs` (`system` | `user`), `parametersSchema`, `outputSchema`, `timeoutSeconds`, `retry`
  (`maxAttempts`, `backoffSeconds`), `since`.
- `job-runs` (built: no hand-written schema; as the log `audit-events`, its schema is the generated `collection-definitions` `schema`): attributes `jobType`, `trigger` (`SCHEDULE` |
  `MANUAL`), `dueAt`, `status`, `reason`, `errorCode`, `errorDetail`, `attempts`, `queuedAt`,
  `startedAt`, `finishedAt`, `durationMs`, `dryRun`, `output`; relationships `scheduledJob`,
  `requestedBy` (`users`, manual runs).
- `openapi` (built: all served by the generic record API, `openapi/core/records.yaml`, as `audit-events`; no `jobs.yaml`): `GET /api/job-types`, `GET /api/job-types/{id}` (generic, read-only);
  `GET|POST|PATCH|DELETE /api/scheduled-jobs…` (generic config CRUD); `GET /api/job-runs`,
  `GET /api/job-runs/{id}`, `POST /api/job-runs` (run now). Every route `x-kn-caller` as spec p2/40.
- `errors.yaml`: `JOB_RUN_IN_PROGRESS` (409); constraints (`400`): `cronInvalid`, `timeZoneUnknown`,
  `jobTypeNotSchedulable` (a type whose `scopes` lacks the row's scope), `timeoutAboveType`,
  `runAsNotAllowed` (a `system` type), `runAsInactive` (catalogued by spec p3/02 C7, which covers both; a
  missing `runAs` on a `user` type is `required`), `runAsNotPermitted` (spec p3/06 C17; kn-protocol #154, p3/02); `meta.runId`.
- Settings (core package `setting-definitions`): `jobs.scheduler.tick-seconds` (1–60, default 5,
  platform), `jobs.workers` (1–64, default 4, platform), `jobs.lease-seconds` (15–600, default 60,
  platform), `jobs.queue.poll-ms` (100–60000, default 1000, platform; built), `jobs.max-concurrent-per-tenant` (1–64, default 2, platform/tier),
  `jobs.max-timeout-seconds` (60–86400, default 3600, platform/tier), `jobs.run.max-output-bytes`
  (256–65536, default 4096, platform); for C15, `jobs.log-retention.max-age-days` (1–3650,
  default 60, platform/tier/tenant), `jobs.log-retention.dry-run` (default `true`,
  platform/tenant) and the shared retention bounds `retention.batch-size` and
  `retention.max-batches` (spec p3/04 C4, C16).
- `event-types`: none. Run changes are `job-runs` record events on `KELTA_RECORDS` only if the
  collection is realtime-subscribable; the run monitor (13) polls in Phase 3.

## 8. Docs to update

kn-sdk-rust `CLAUDE.md` (the `kn-jobs` crate row); kn-core `CLAUDE.md` (crate map: the jobs crate,
the scheduler task, `docs/runbooks/jobs.md` for stuck and failed runs); kn-dev `CLAUDE.md` rule 4
(the job queue's claim beside the outbox relay) and the `kn` section (the scheduler and queue
workers as background tasks of `serve`); `inventory/features.yaml` `core.flows.scheduled-jobs`
(`planned: slice p3/01`, green when built, with C2's later job types noted); this status line.
