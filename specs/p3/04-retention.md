# P3.04 — Retention job types: every growing log gets a sweep

> **Status:** ✅ Built (2026-11-09). PRs: kn-protocol
> [#157](https://github.com/kelta-io/kn-protocol/pull/157) (the job port, the output schema) and
> [#164](https://github.com/kelta-io/kn-protocol/pull/164) (package examples); kn-sdk-rust
> [#67](https://github.com/kelta-io/kn-sdk-rust/pull/67) (v0.24.1, `audit.retention-applied`);
> kn-core [#173](https://github.com/kelta-io/kn-core/pull/173) (v0.38.0) and
> [#177](https://github.com/kelta-io/kn-core/pull/177) (v0.40.0: `core.flow-runs.retention`, C9,
> B9; kn-sdk-rust v0.26.0); kn-notify [#43](https://github.com/kelta-io/kn-notify/pull/43) (v0.3.0)
> and [#44](https://github.com/kelta-io/kn-notify/pull/44) (v0.3.1); kn-identity
> [#65](https://github.com/kelta-io/kn-identity/pull/65) (v0.6.10) and
> [#66](https://github.com/kelta-io/kn-identity/pull/66) (v0.6.11); kn-dev
> [#449](https://github.com/kelta-io/kn-dev/pull/449) (`kn` pins, this status). Spec reviewed
> (Craig, 2026-11-08: "i approve them all"; drafted 2026-11-08).
> **Repos:** kn-core (six retention job types, their seeded `scheduled-jobs` rows and settings, the
> module job port's caller, indexes), kn-notify (`notify.email-log.retention` and the module job
> port), kn-protocol (catalog entries, output schema, the job port contract, as spec text until
> Craig approves), kn-dev (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner
> session, 2026-11-08 · **Implementer session:** the p3/04 implementer, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

> **Amended by [p10/01](../p10/01-lifecycles.md) (R27, 2026-12-16):** the catalog gains the job type `core.lifecycles.retention` (`record_transition` rows by `created_at`; window `lifecycles.transition-retention-days`, seeded `0` = keep every row, via `Log::keeps`; `lifecycles.transition-retention.dry-run`), scheduled by the seeded row `lifecycle-transitions-retention`.

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`. "Spec p1/NN",
"p2/NN" and "p3/NN" are earlier slices; their terms (`TenantTx`, `PlatformTx`, job type,
`scheduled-jobs`, `job-runs`, run now, `PlatformWriter`, guard setting, provenance) are used as
defined there. README design call 10 ("retention is job types reading settings") and Decision Q4
(logs only) apply.

## 1. Scope

Inventory rows: `core.flows.log-retention`. Carried from Phase 2: the retention of record versions
(spec p2/30, Phase 2 design call 5), the audit log (spec p2/11 → Phase 3 follow-up), PATs (spec
p2/01 D9), quota periods (spec p2/06) and kn-notify's email log (spec p2/07); and from slices 01
and 03, the job log and the flow-run log.

Today two sweeps bound two logs (flow and job logs, record versions), both on every pod, both
dry-run until an operator arms them; the audit, PAT, email and history tables grow without bound,
and the audit retention setting the UI shows deletes nothing. Kelta Next gives each log one job
type that reads its settings, seeds one `scheduled-jobs` row of it in every tenant, and runs it on
slice 01's queue: visible, pausable and logged like any job, dry-run until armed.

| Job type (owner) | Log | Settings | Seeded row |
|---|---|---|---|
| `core.job-runs.retention` (core; slice 01) | `job-runs` | `jobs.log-retention.*` | `job-runs-retention`, 03:17 UTC |
| `core.flow-runs.retention` (core) | `flow-runs` and their steps | `flows.log-retention.*`, a flow's `retentionDays` | `flow-runs-retention`, 03:23 UTC |
| `core.history.retention` (core) | config and record versions | `history.retention.*` | `history-retention`, 03:29 UTC |
| `core.audit.retention` (core) | the tenant's audit log | `audit.retention-days`, `audit.retention.dry-run` | `audit-retention`, 03:41 UTC |
| `core.pats.retention` (core) | ended personal access tokens | `pat.retention.*` | `pats-retention`, 03:47 UTC |
| `core.quota-usage.retention` (core) | ended quota periods | `quota.retention.*` | `quota-usage-retention`, 03:53 UTC |
| `notify.email-log.retention` (`module:kn-notify`) | kn-notify's email log | `notify.log-retention.*` | `email-log-retention`, 04:07 UTC |

It moves no gate suite. Its cases are `acceptance/automation/tests/retention.spec.ts`
(`forSlice('p3/04')`), which the Phase 3 gate runs.

### Terms

| Term | Meaning |
|---|---|
| retention type | A job type that deletes rows of one log older than a window; parameters none, output the shared retention output (C3). |
| window | How old a row must be to go, in days; a setting (C1). |
| cutoff | The run's start time minus the window. |
| dry-run | A run that selects what an armed run would delete, deletes nothing and reports the counts. |
| armed | A type whose dry-run setting is `false` for the tenant. |
| bound | At most `retention.batch-size` × `retention.max-batches` rows per log table per run (C4). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Flow executions that ended (completed, failed, cancelled) longer ago than a window are deleted with their step logs; the default window is 60 days. | `W/repository/FlowLogRetentionRepository.java:48`, `:51-62`; `W/service/FlowLogRetentionSweep.java:74` |
| R2 | A flow's own retention days, when set, replace the default window for its executions; the flow designer edits it (1–3650). | `FlowLogRetentionRepository.java:51-62`; `UI/pages/FlowDesignerPage/components/TriggerEditSheet.tsx:190-208` |
| R3 | Job execution logs older than the same window are deleted. | `FlowLogRetentionSweep.java:168`; `FlowLogRetentionRepository.java:128-141` |
| R4 | Record versions older than a window (default 365 days), or beyond a per-record cap when one is set (default off), are deleted. | `W/service/RecordVersionRetentionSweep.java:30-31`, `:53-55`; `W/repository/RecordVersionRepository.java:47-124` |
| R5 | A sweep is dry-run by default: it reports what it would delete and deletes nothing until an operator arms it. | `FlowLogRetentionSweep.java:24-28`, `:73`; `RecordVersionRetentionSweep.java:23`, `:53` |
| R6 | A sweep's work per cycle is bounded: a batch size and a number of batches per table, so a first arming against a large table spreads over cycles. | `FlowLogRetentionSweep.java:45-46`, `:75-76` |
| R7 | Each sweep counts what it removed (a metric per sweep) and logs it. | `FlowLogRetentionSweep.java` (`kelta_worker_flowlog_purged`); `RecordVersionRetentionSweep.java` (`kelta_worker_record_versions_purged`) |
| R8 | An admin sets how long audit entries are kept (shown with a default of 90 days). | `UI/pages/ObservabilitySettingsPage/ObservabilitySettingsPage.tsx:34-140`; `W/controller/ObservabilitySettingsController.java:15-18` |

## 3. Deliberate changes

### One mechanism

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The row says when; settings say how much.** A retention type takes no parameters (`parametersSchema` `{"type": "object", "additionalProperties": false}`): its window and dry-run are settings read at the run's start, with seeded platform defaults that a tier or tenant overrides where the setting's scopes allow (C14). The `scheduled-jobs` row holds the schedule and `active`. Spec p3/01 C15 is amended to match: `core.job-runs.retention` reads `jobs.log-retention.*` and its seeded row has `parameters: {}`. A retention row with parameters is refused `400` `additionalProperties` at `/data/attributes/parameters/<name>`. | yes | One source per value (two would disagree); an operator's floor and a tier's default need settings (rule 1); README design call 10 |
| C2 | **One seeded row per type in every tenant** (provenance `core`; kn-notify's package for its row), at the staggered times of §1, `overlap: skip`, `missedRuns: once`, `active: true`. A tenant may change the time or pause a row like any config (spec p3/01 C9); a paused sweep only lets its log grow. Rows are seeded for existing tenants by the migration step that loads core's package, and for new tenants with the package. | yes | R5's posture made visible: the operator and the tenant see each sweep, its schedule and its runs |
| C3 | **One output shape** for every retention type (`schemas/jobs/retention-output.v1`): `dryRun`, `cutoff` (RFC 3339), `matched` (rows selected, at most the bound), `deleted` (`0` in dry-run), `remaining` (`true` when the bound was reached and older rows are left). Counts are of the log's own rows (runs, versions, entries, tokens, periods, messages), not of rows that go with them. | yes | an operator reads what a run did, or would do, on the run (spec p3/01 C13) |
| C4 | **Bounded, indexed, uncounted.** A run deletes oldest first in batches of `retention.batch-size`, at most `retention.max-batches` per log table; each batch is its own short `TenantTx` that selects ids through an index on the age column (`FOR UPDATE SKIP LOCKED`), deletes them and commits. Dry-run selects the same way without deleting, so `matched` is bounded and no run issues a `COUNT(*)` over the table. Each log gets the index its predicate needs (§7). | no | R6. Today each cycle counts the whole table first, and nothing indexes `COALESCE(completed_at, started_at)` or `changed_at` (reference finding 5) |
| C5 | **Once per tenant, on the queue.** A run is a slice 01 queue job of one tenant, claimed once across replicas, under the tenant fairness bound (spec p3/01 C14) and the type's enforced timeout (600 s; rule 8). A replica that dies mid-run leaves committed batches deleted and the rest for the retry or the next run. | no | Today every sweep runs on every pod with no lock, on one scheduler thread shared with the resume and bulk pollers (`W/config/SchedulerConfig.java:37-44`) |
| C6 | **A retention delete is not an event.** It publishes no record event, no `ConfigChanged` and no outbox message per row, writes no version of the rows it removes, and needs no `DeleteGuard`. The job run is its record (C3), the metric `kn_retention_rows_total{type,outcome}` (`matched`, `deleted`) counts it, and `core.audit.retention` also audits itself (C10). | no | R7; removing old log rows is not a change anyone subscribes to |
| C7 | **Runs as the type's system writer** (spec p3/01 C16): `runsAs: system`, the `PlatformWriter` `jobs.<type key>`, in the tenant's `TenantTx`. No retention type crosses tenants. | no | Rule 4. Today every sweep runs one global statement under RLS's admin bypass |

### Each log

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **Job runs** (`core.job-runs.retention`): a final run (`SUCCEEDED`, `FAILED`, `SKIPPED`, `CANCELLED`) whose `finishedAt` is before the cutoff (`jobs.log-retention.max-age-days`), except each scheduled job's newest final run, which keeps `lastRunAt` and `lastStatus` true for a job that runs less often than the window. A run that is not final is never deleted. | yes | Today job logs go by age alone, a `RUNNING` one included (`FlowLogRetentionRepository.java:128-141`) |
| C9 | **Flow runs** (`core.flow-runs.retention`): a root run (no parent) that is final (`SUCCEEDED`, `FAILED`, `CANCELLED`), whose `finishedAt` is before its cutoff, goes with its descendant runs and every step row and signal (spec p3/08 C13) of each. The window is the flow's `retentionDays` when set (1–3650, either direction from the setting), else `flows.log-retention.max-age-days`; a run whose flow was deleted (spec p3/03 C17) uses the setting. A child run never goes without its root, so a running parent never loses a child's record; a waiting run (slice 08) is not final. The type joins `job-types` when `flow_run` exists (slice 03: catalog entries join with their engines). | yes | R1, R2; p3/03 C17 and D1 point here |
| C10 | **Audit** (`core.audit.retention`): `audit_event` rows of the tenant older than `audit.retention-days` (30–3650, default 365, spec p2/11), deleted in batches that lower `audit_storage_usage` in the same transaction. Receipts (`audit_receipt`) stay, so a late duplicate is still acknowledged as stored and never reinserted (spec p2/11). An armed run that deleted rows writes one audit entry, event type `audit.retention-applied` (`cutoff`, `deleted`). `audit.retention-days` and `audit.retention.dry-run` are guard settings (spec p2/31 R49): a PAT cannot shorten or arm the audit sweep. | yes | R8. Today the setting is stored and shown, and nothing deletes an audit row (`ObservabilitySettingsController.java:15-18`: "enforced via OpenSearch ISM policies", which do not exist) |
| C11 | **Record and config versions** (`core.history.retention`): rows of `record_version` (config, spec p1/03) and `data_record_version` (records, spec p2/30) created before the cutoff (`history.retention.max-age-days`), and, when `history.retention.max-versions-per-record` is above `0`, a record's versions beyond its newest that many; never a record's newest version (spec p1/03 Q7), so `_history` always shows the current state. A removed version answers `404` on `_history/{id}` and `_diff`; `_revert` to it is refused like any missing version. | yes | R4; spec p2/30 "versions accrue until Phase 3" |
| C12 | **PATs** (`core.pats.retention`): a token whose end, the earlier of `revokedAt` and a past `expiresAt`, is before the cutoff (`pat.retention.max-age-days`). A live token is never deleted. No table holds a foreign key to a token; the audit log names it by id, which stays readable as data. The `pat.retention.*` settings are guard settings like every tenant-scope `pat.*` setting (spec p2/31 R49). | yes | spec p2/01 D9 and its follow-up |
| C13 | **Quota periods** (`core.quota-usage.retention`): a `quota_usage` row whose period ended before the cutoff (`quota.retention.max-age-days`, its period length read from the `quotas` catalog entry), never the current period of a key. Platform and tier scopes only: usage is the operator's evidence. | yes | spec p2/06 ("a sweep then drops periods older than a seeded setting") |
| C14 | **Email log** (`notify.email-log.retention`): a `notify.email_message` row in `SENT` or `FAILED` whose `createdAt` is before the cutoff (`notify.log-retention.max-age-days`); `QUEUED` and `SENDING` rows stay, whatever their age. A removed message leaves the record timeline (spec p2/30's kn-notify activity source). kn-notify runs it as a module job (spec p4/07 C21), so its run's start is the job call's `dueAt`: every attempt of one run has the same cutoff. | yes | spec p2/07 → Log retention |

### Module job port

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **A module's job type runs in the module.** Core's scheduler and queue own every run (spec p3/01 D1). For a type whose `owner` is `module:<id>`, core's handler calls the module's internal `POST /internal/jobs/runs` (`schemas/internal/job-run.v1`: `runId`, `tenantId`, `jobType`, `dueAt`, `parameters`) with the internal token and a deadline of the run's remaining timeout (rule 8). The module runs the type in its own schema, in a `TenantTx` per batch, and answers the type's output; core stores it on the run. A timeout, a refused connection or a `5xx` is transient (the type's retry, spec p3/01 C12); a `4xx` fails the run `HANDLER_FAILED` with the module's code. The run id is the idempotency key: a repeated call runs the sweep again, which is safe because a retention run is idempotent. kn-notify is the first module with a type; spec p3/01 D1's "Phase 3's job types are all core's" is amended. Replaced by spec [p4/07](../p4/07-ports-notify.md) C21: core calls kn-notify's job `email-log.retention` as a native call; the job type is `kn-notify.email-log.retention`. | no | kn-notify owns its schema; core never deletes another service's rows. Phase 4 (protocol v2) gives modules per-caller credentials for this route |

### Settings and limits

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C16 | **Settings** (category `retention`, so the settings view shows them together; spec p2/41). Keys from spec p1/04 Appendix A where it names them: `jobs.log-retention.max-age-days` (P T N, 1–3650, 60), `jobs.log-retention.dry-run` (P N, `true`); `flows.log-retention.max-age-days` (P T N, 1–3650, 60), `flows.log-retention.dry-run` (P N, `true`); `history.retention.max-age-days` (P T N, 1–3650, 365), `history.retention.max-versions-per-record` (P T N, 0–100000, 0: no cap), `history.retention.dry-run` (P N, `true`); `audit.retention-days` (Phase 2, unchanged), `audit.retention.dry-run` (P N, `true`, guard); `pat.retention.max-age-days` (P N, 1–3650, 90), `pat.retention.dry-run` (P N, `true`); `quota.retention.max-age-days` (P T, 35–3650, 400), `quota.retention.dry-run` (P, `true`); `notify.log-retention.max-age-days` (P T N, 1–3650, 90), `notify.log-retention.dry-run` (P N, `true`); and the shared bounds `retention.batch-size` (P, 100–10000, 1000) and `retention.max-batches` (P, 1–1000, 20). This slice defines every key here except `audit.retention-days` (Phase 2) and `jobs.log-retention.*` and the shared bounds (slice 01, with its retention type; spec p3/01 §7). The `history.retention.*` keys are only in kn-core's test list `APPENDIX_A` today, though spec p2/30 said they were seeded. Appendix A's per-log `history.retention.batch-size`, `max-batches` and `flows.log-retention.batch-size`, `max-batches` are replaced by the shared pair, and its job row `flow-log-retention` is named `flow-runs-retention`. | yes | Rule 1; R5, R6 |
| C17 | **No UI of its own.** The retention settings are in the generated settings view, the seeded rows and their runs in slice 01's scheduled-jobs view, a flow's `retentionDays` in the flow editor (slice 13). | yes | README design call 8 |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| The stale-running reaper (`kelta.flow.stale-running-hours`, `Abandoned`) | spec p3/03 C19: a run is a chain of leased queue jobs, so a crashed step is retried or `ABANDONED` by the queue (p3/01 C12) | `FlowLogRetentionSweep.java:77`, `:123` |
| Deleting job logs that are still running | reference bug (C8) | `FlowLogRetentionRepository.java:128-141` |
| Global sweeps under RLS's admin bypass, on every pod | C5, C7 | `FlowLogRetentionSweep.java:93`; `RecordVersionRetentionSweep.java:70` |
| Trace and log retention settings (`trace_retention_days`, `log_retention_days`) | operator infrastructure: Loki and Tempo retention is their configuration in homelab-argo, not tenant data | `kelta-worker/src/main/resources/db/migration/V1__baseline.sql:3233-3235`; `ObservabilitySettingsController.java:15-18` |
| Analytics event retention | joins with `kn-analytics` (Phase 6, `analytics.capture`) | `W/service/analytics/AnalyticsRetentionSweep.java:62` |
| Expired authorization sweep | kn-identity, Phase 5 (`identity.authorization-retention`, spec p1/09b finding 20) | `kelta-auth/src/main/java/io/kelta/auth/service/AuthorizationRetentionSweep.java:94` |
| Telehealth archive purge, SEO page prune | their modules (`telehealth.archival` is `later`); the SEO prune goes with its feature | `W/service/telehealth/RetentionPurgeSweep.java:70`; `W/service/seo/SeoPageGenerationService.java:94` |
| Platform audit rows (`platform_audit_event`) | they need a platform-scope job row, `platform-scheduled-jobs` (spec p3/01 D2), which no Phase 3 slice builds; they grow with platform-admin actions only. `core.audit.retention`'s `scopes` already include `platform`, so its platform row arrives with that resource | spec p3/01 D2 |
| Audit receipt collection | a receipt may go only when no retry or dead-letter replay can still deliver its event, and nothing bounds a replay's age yet (spec p2/11, receipts outlive rows) | spec p2/11 (receipts outlive row retention; no receipt collection in Phase 2) |
| Per-collection record retention, legal hold, erasure | Q4 (Craig, 2026-11-08): logs only | README → Decisions |

## 5. Open questions

None for Craig. Design calls this spec makes, open to review:

- **D1. Settings, not parameters** (C1). Spec p3/01 C15 put `dryRun` and `maxAgeDays` on the row;
  README design call 10 and spec p1/04 Appendix A put them in settings. Settings win: a tier
  default and an operator's floor (audit's 30 days) need scopes, one value cannot live in two
  places, and the row stays the schedule. p3/01 C15 and its case change in this PR (01 is not
  built).
- **D2. The module job port now, for kn-notify** (C15). The alternative, core deleting
  `notify.email_message` itself, breaks schema ownership; deferring the email log to Phase 4 leaves
  recipients and subjects without retention for a phase. The port is one internal route with the
  internal token, the same trust as `notify.send`, and Phase 4 restricts its caller.
- **D3. Armed is per log and per tenant.** One dry-run setting per type keeps today's "arm one
  sweep after reading its counts" workflow (R5); a tenant may arm its own logs where the setting
  allows `N`, except quota periods (operator data). Audit's arming is a guard setting (C10).
- **D4. Keep each scheduled job's newest run and each record's newest version** (C8, C11): a
  computed `lastRunAt` and a `_history` that always shows the current state matter more than a
  few old rows.

## 6. Test map

### Black-box (`acceptance/automation/tests/retention.spec.ts`, `forSlice('p3/04')`)

| Rule | Test |
|---|---|
| C1, C3, C7 | `retention.spec.ts › the job-types catalog lists every retention type without parameters` |
| C2 | `retention.spec.ts › every tenant has one active retention job per type at its own time` |
| R5, C16 | `retention.spec.ts › every retention type is dry-run by default` |
| C1 | `retention.spec.ts › a retention job refuses parameters` |
| R5, C3, C5, C15 | `retention.spec.ts › each retention type runs to SUCCEEDED in dry-run with the shared output` |
| R5, C3 | `retention.spec.ts › a dry-run run deletes nothing` |
| R3, C8 | `retention.spec.ts › an armed job-runs sweep keeps runs inside its window` |
| R2, C9 | `retention.spec.ts › a flow's retentionDays is bounded` |
| C10, C16 | `retention.spec.ts › audit retention cannot go below 30 days` |
| C16 | `retention.spec.ts › a member cannot change retention settings or run a sweep` |

### Internal (unit and integration tests)

As built (B10): kn-core's retention tests are in `kn_core::records_it::retention` (`ri::` below) and
`kn_core::audit::retention_it`, beside the slice 01 job tests they share helpers with.

| Rule | Test | Where |
|---|---|---|
| C1 | `ri::reads_window_and_dry_run_at_the_run_start` (a setting changed mid-run applies next run) | kn-core integration |
| C4 | `ri::deletes_oldest_first_in_bounded_batches`, `::remaining_is_true_at_the_bound`, `::dry_run_matches_the_same_rows_and_deletes_nothing`, `::no_count_star` (the statements a run issues) | kn-core integration |
| C4 | `ri::each_predicate_uses_its_index` (`EXPLAIN` of each type's select); `kn_notify::retention::it::the_selects_use_the_ended_index` | kn-core, kn-notify integration |
| C5 | `ri::two_replicas_run_a_tenant_sweep_once`, `::a_killed_run_keeps_committed_batches` | kn-core integration |
| C6 | `ri::deletes_publish_no_event_and_write_no_version` (outbox, `record_version` unchanged) | kn-core integration |
| C7 | `ri::a_run_touches_only_its_tenant` | kn-core integration |
| C8 | `ri::job_runs_keeps_non_final_and_each_jobs_newest` | kn-core integration |
| R1, R2, C9 | `ri::root_runs_go_with_descendants_and_steps`, `::a_flows_retention_days_replaces_the_setting_both_ways`, `::a_deleted_flows_runs_use_the_setting`, `::a_child_of_a_running_root_stays` (B9) | kn-core integration |
| C10 | `kn_core::audit::retention_it::deletes_old_entries_and_lowers_storage_usage`, `::receipts_stay_and_a_late_duplicate_is_acknowledged`, `::an_armed_run_is_audited`, `::dry_run_writes_no_audit_entry` | kn-core integration |
| C10, C12 | `core_settings::seed::tests::audit_and_pat_retention_settings_are_guards` | kn-core |
| R4, C11 | `ri::age_and_cap_both_apply_to_config_and_record_versions`, `::a_records_newest_version_is_never_deleted`, `::a_removed_version_is_404_on_history_and_diff` | kn-core integration |
| C12 | `ri::ended_tokens_go_after_the_window_live_ones_never` | kn-core integration |
| C13 | `ri::ended_periods_go_the_current_one_never` (daily and monthly keys) | kn-core integration |
| C14 | `kn_notify::retention::it::sent_and_failed_go_queued_and_sending_stay` | kn-notify integration |
| C15 | `core_jobs::module_port::tests::a_module_type_runs_through_the_port_with_the_remaining_deadline`, `::timeout_and_5xx_are_transient_4xx_fails`; `ri::a_module_type_runs_to_succeeded_through_the_port`; `kn_notify::api::tests::the_port_runs_a_tenant_job_and_answers_its_output`, `::a_repeated_run_id_is_safe`; `kn/tests/notify.rs › core_runs_notify_jobs_through_the_loopback_listener` | kn-core, kn-notify, kn |
| C2 | `ri::every_tenant_gets_each_retention_row`, `::migrate_seeds_rows_for_existing_tenants` | kn-core integration |
| C16 | `core_settings::seed::tests::defaults_match_appendix_a` (kn-core's `APPENDIX_A` list updated: the shared bounds replace the per-log ones), `::audit_and_pat_retention_settings_are_guards`; `kn_notify::settings::tests::compiled_package_has_all_twenty_reviewed_defaults` | kn-core, kn-notify |

## 7. Contracts touched

kn-protocol (spec text here until Craig approves; then one kn-protocol PR):

- `job-types` entries (core's package; kn-notify's for its own): each of §1's seven keys with
  `owner`, `scopes` (`tenant`; `core.audit.retention` also `platform`, D2 of p3/01),
  `runsAs: system`, `parametersSchema` `{"type": "object", "additionalProperties": false}`,
  `outputSchema` `$ref` the retention output, `timeoutSeconds` 600, `retry` `{maxAttempts: 3,
  backoffSeconds: 60}`.
- `schemas/jobs/retention-output.v1.schema.json` (C3): `dryRun` (boolean), `cutoff` (date-time),
  `matched`, `deleted` (integers ≥ 0), `remaining` (boolean); all required, no other member.
- `schemas/internal/job-run.v1.schema.json` (C15): request `runId` (uuid), `tenantId` (uuid),
  `jobType`, `dueAt`, `parameters`; answer `{output}` or a JSON:API error. `openapi`: kn-notify's
  `POST /internal/jobs/runs` (`x-kn-caller` internal, spec p2/40).
- Settings (C16) in core's package (kn-notify's for `notify.log-retention.*`), category
  `retention`; `guard: true` on `audit.retention-days`, `audit.retention.dry-run` and (as every
  tenant-scope `pat.*`) `pat.retention.*`.
- `event-types`: `audit.retention-applied` (security, core's package; C10).
- Seeded `scheduled-jobs` rows (C2) in core's package and kn-notify's.
- Migrations (no contract): indexes `job_run (tenant_id, finished_at)` where final;
  `flow_run (tenant_id, finished_at)` where final and root; `record_version (tenant_id,
  created_at)`; `data_record_version (tenant_id, created_at)`; `audit_event (tenant_id,
  occurred_at)` if not already; `personal_access_token (tenant_id, least(revoked_at,
  expires_at))`; `quota_usage (tenant_id, period_start)`; `notify.email_message (tenant_id,
  created_at)` where final.

## 8. Docs to update

kn-core `CLAUDE.md` (the retention types; the module job port's caller), `docs/jobs.md` (retention:
arming, the output, the bound); kn-notify `CLAUDE.md` (its job type and the port); kn-dev
`CLAUDE.md` (the `kn` section: kn-notify's job port on the loopback listener); spec p3/01 C15 and
D1 (amended here, with a pointer); spec p1/04 Appendix A (the shared bounds, the job row name);
spec p2/11, p2/01, p2/06, p2/07 and p2/30's Phase 3 follow-ups (a pointer here);
`inventory/features.yaml` `core.flows.log-retention` (green when built); this status line.

## 9. Build notes

Design calls the build made where the spec left a question open, and one fix the build found (B13), 2026-11-09.

- **B1. The output schema is inlined.** Each retention entry's `outputSchema` is the C3 schema
  itself, not a `$ref`: a published catalog row embeds no `$ref` (kn-protocol's compound rule).
  kn-protocol's `schemas/jobs/retention-output.v1.schema.json` is the source, and its
  `retention-contract.test.mjs` checks every entry's copy equals it.
- **B2. `audit.retention-applied`** is in kn-sdk-rust's audit catalog (v0.24.1) with category
  `audit` (no `security` category exists), severity `warning` and the ordinary lane; it names the
  `cutoff` and the `deleted` count.
- **B3. Exact storage decrement.** The audit writer now records the bytes it charged
  `audit_storage_usage` for each entry in `audit_event.payload_bytes` (migration 0052); the sweep's
  delete lowers the usage by their sum in the same transaction. A row stored before the column
  existed counts `octet_length(details::text) + 512`, the writer's own estimate.
- **B4. Quota period length.** A `quota_usage` row's period is a month for the keys the embedded
  `quotas` catalog defines monthly, and a day for every other key, one no quota defines any more
  included. The window's minimum of 35 days makes the day reading safe for any removed key.
- **B5. Reaching a module.** Core reaches kn-notify's port at `KN_NOTIFY_INTERNAL_URL` (the split
  stack) or the loopback listener (`kn serve`). A `module:<id>` type whose module core has no
  address for fails the run `TARGET_MISSING`, which is not retried.
- **B6. No `x-kn-caller`** on `POST /internal/jobs/runs` in kn-protocol's internal OpenAPI: no
  internal route there carries it. The route takes the internal token like every `/internal/**`
  route, and Phase 4 narrows its caller.
- **B7. Categories.** `jobs.log-retention.*` (slice 01) and `audit.retention-days` (spec p2/11)
  moved to category `retention` with the new keys, so the settings view shows every retention
  knob together.
- **B8. History in two passes.** `core.history.retention` runs an age pass (versions created
  before the cutoff, bounded by the `(tenant_id, created_at)` index), then, only when
  `history.retention.max-versions-per-record` is above `0`, a cap pass over versions created from
  the cutoff on. The passes share each table's `retention.max-batches`, so the bound is per table
  as C4 says, and no version is counted twice. One select for both would make the cutoff
  non-bounding and could scan a whole table.
- **B9. Flow runs joined with slice 03.** `core.flow-runs.retention`, its seeded row
  `flow-runs-retention` and the `flows.log-retention.*` settings joined `job-types` in kn-core
  v0.40.0, the first release after slice 03's `flow_run` tables (C9: catalog entries join with
  their engines). The sweep selects final root runs (`parent_run_id` null) through
  `flow_run_finished`, skips a root with a run still open below it (`root_run_id`), and deletes
  each root with its tree (`flow_run_step` rows go by cascade); `matched` and `deleted` count root
  runs. The black-box suite's `RETENTION` list includes the type only once the stack has built
  p3/03 (`acceptance/automation/support/retention.ts`).
- **B10. Test paths.** kn-core's retention tests live beside slice 01's job tests
  (`kn_core::records_it::retention`) and the audit integration tests
  (`kn_core::audit::retention_it`), not in per-crate `core_*::retention` modules: they need the
  records and audit fixtures. §6 lists the built names.
- **B11. kn-notify's port answers.** In order: `401` (no body) without the internal token, `503`
  while not admitted, `400 INVALID_PAYLOAD` for a body that is not `job-run.v1`, `400
  UNKNOWN_JOB_TYPE` at `/jobType`, `400 PARAMETERS_INVALID` at `/parameters` unless they are `{}`,
  `404 TENANT_NOT_FOUND` for a tenant core does not know or that is not active, `200 {"output":
  …}`. kn-notify reads the shared bounds (core's `retention.batch-size` and `max-batches`) by
  adding `retention.` to the setting prefixes it loads; the index is kn-notify migration
  `0003_email_log_retention.sql`.
- **B12. An idempotent send after its row is gone** is a new message: kn-notify's idempotency key
  lives on the `email_message` row, so a send retried after the sweep removed its row (90 days by
  default) sends again. No producer retries a send that late.
- **B13. System-maintained fields are not package content** (kn-core
  `core_metadata::provenance::content_hash`; spec p1/03 R28 amended). The hash counted them, so
  the scheduler's first `nextRunAt` write made every seeded `scheduled-jobs` row read as
  tenant-modified. Package updates to those rows then stopped applying, and a full plan of a tree
  exported before the write reset each row: a destructive step, which made the config-plan tests
  flaky under load. The hash now leaves them out, as the item form (F2) does. A hash recorded
  under the earlier rule still reads as unedited while it matches the row, and the package loader
  re-records it. Tests:
  `core_metadata::provenance::tests::system_maintained_fields_are_not_content`,
  `::db::a_hash_of_the_previous_rule_reads_as_unedited`,
  `kn_core::authz_it::config_plan::scheduler_writes_leave_seeded_jobs_unmodified`.
