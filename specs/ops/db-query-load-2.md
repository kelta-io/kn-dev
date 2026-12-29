# ops — Database query load on staging, round 2

> **Status:** 🟡 Part A built (2026-12-29); Parts B, C and D not started. A measurement, not a port.
> **Repos:** kn-dev (`kn-sdk-rust/crates/kn-outbox`, `kn-core/`) · **Extractor session:** none ·
> **Implementer session:** a later session, after review.
> **Reference:** none. No response changes. Part B is in `kn-core/crates/core-authz/`, a security
> path (`.github/security-paths.yaml`): its PR waits for Craig's review.

## 1. Scope

Inventory rows: none. This is the performance of existing rows: the outbox relay (spec p1/05), the
principal read (spec p1/06 C18, spec p2/24 → Copies), search indexing (spec p2/32 §9) and the
scheduler's overlap check (spec p3/01).

The measurements come from `pg_stat_statements` on the staging cluster's primary (`postgres-1`,
database `kelta_next`). There were two kinds of read:

- **Totals.** Accumulated from 2026-10-07 to 2026-12-12. They show which statements run once per
  request or per write.
- **Rates.** Two snapshots 185 s apart on 2026-12-12, after `ops/db-query-load` was deployed.
  Nobody used staging during that window, so the rates show only background work.

Plans come from `EXPLAIN (ANALYZE, BUFFERS)` as `kn_app` with the tenant bound.

**Postgres 18 merges statements across schemas.** `pg_stat_statements` on Postgres 18 identifies
a table by its name, not its schema. So one entry holds the same statement on every queue schema
(`public`, `audit_queue`, `identity`, `identity_audit_queue`, `notify`, `files`), and its text shows
whichever schema ran first. Read a queue statement's calls as the sum over every relay.

`ops/db-query-load` (#1012) already fixed the costliest statements: `OTHER_CONFIG` went from
237 ms to 3.6 ms per call, and default-order and deep-offset lists got indexes. The totals still
show the old cost. The remaining load:

| # | Statement | Where | Measured | Cause |
|---|---|---|---|---|
| A | The relay's claim, `SELECT p.partition FROM outbox_partition p WHERE EXISTS … FOR UPDATE OF p SKIP LOCKED`, and its transaction | `kn-outbox/src/relay.rs` `drain_loop` | 254 claims/s while idle, each in its own transaction of 5 statements (`BEGIN`, `set_config`, `SET LOCAL ROLE`, the claim, `ROLLBACK`). That is about 1,300 statements/s: 90% of the database's statements and 55% of its execution time in the idle window. 234 M claims in the totals. | Every drain task polls on its own. 8 relays (kn-core: 2 pods × 2 queues; kn-identity: 2 queues; kn-notify; kn-files) × 4 tasks × 10 polls/s is at most 320/s. This is the idle cost spec p1/05 Q8 chose per *task*; it was never meant to multiply by the tasks of one relay. |
| B | `QUALIFIED` | `core-authz/src/principal.rs` `lost_copies` | 1.80 M calls, 2.8 ms and **1,438 rows per call**, 5,035 s in total. It runs on nearly every principal read: `COPYING` found a permission with `copies` in 1.80 M of 1.86 M reads. | To decide whether a copy is lost, it reads every active field of the tenant, with its `HIDDEN` flag. `copies_lost` only looks at the fields the copies name. |
| C | The definition reads of `definition::load_by_name` / `load_one` (`collection`, `field`, `validation_rule`, `module_wasm_binding` and, where the collection has a tenant field type, `field_type`), and `load_all` | `core-search/src/indexer.rs` `index`, `index_by_id`; `core-search/src/jobs.rs` `step`, `walk_batch`, `job_collections` | Per call: 2.4 M `collection` reads, 3.3 M `field` reads (18 rows each), 3.8 M `validation_rule` and 3.8 M `module_wasm_binding` reads, and 28 k `load_all` field reads of 900–1,400 rows. About 2,100 s in total. | Search reads the whole definition from the database for every record it indexes, and twice for every batch of a walk or reindex step. A reindex step also reads every definition of the tenant to list collection ids. The request path reads the user-collection registry instead (spec p1/08 C21). |
| D | `in_progress`: `SELECT EXISTS (… job_run WHERE tenant_id = $1 AND scheduled_job_id = $2 AND status IN ('QUEUED', 'RUNNING'))` | `core-jobs/src/scheduler.rs` | 41 k calls at 8 ms in the totals. Now 27 ms and 11,501 buffers on a job with 13,804 finished runs. | `job_run_job (tenant_id, scheduled_job_id, queued_at DESC)` reads every run of the job and filters on `status`. The cost grows with the job's history. |

**Out of scope** (found in the same review, owned elsewhere):

- `kn-core-audit-writer` dead-letters every `kn.audit.platform.platform-credential.read` event
  (5,900 an hour, "details do not fit the entry's schema"). 985 `platform_audit_pending` rows are
  retried and never drain. This is a correctness bug, fixed in its own PR.
- The platform settings registry re-reads every definition (672 rows, 18 ms) on each settings
  `ConfigChanged`: 63 k reloads in the totals, 1,171 s. It is already cached and invalidated
  (spec p1/04). Applying a delivery incrementally is a separate change, if it ever matters.
- The 86 ms `COUNT(*)` on `field_type` that `ops/db-query-load` left unexplained now runs in
  1.2 ms (`EXPLAIN ANALYZE`). The totals hold its history. Nothing to do.
- The Postgres exporters' scrapes (`pg_database_size` across 37 databases) are about 13 ms/s on
  database `postgres`, owned by the cluster's monitoring.

## 2. Behavior to keep

| # | Behavior | Source |
|---|---|---|
| K1 | A row committed in this process is relayed at once: `commit` wakes the relay tasks of the process. | spec p1/05 → Wake-up, C13 |
| K2 | A row written by another process (another pod, `migrate`, a crashed writer) is found within `events.outbox.relay.poll-ms` (100 ms) and drained by every drain task the backlog needs. Lag p99 at 1,000 rows/s stays within spike j's target. | spec p1/05 Q8, C13 |
| K3 | The principal is read per request in the request's `TenantTx` with no cache. A grant, a profile change or a field's `HIDDEN` that has just committed counts on the next request, even with the relay stalled. | spec p1/06 C18; spec p2/24 → Copies |
| K4 | A permission whose `copies` names a field that is hidden, or that resolves to no active field, is lost. `copies_lost` is the one predicate for `principal::read` and the compile. | spec p2/24 → Copies |
| K5 | Search indexes a record against the definition that is current in its transaction. The `collection` row is held `FOR SHARE`, so no definition change commits under the indexing. | spec p2/32 §9 (step 2) |
| K6 | A schedule whose job has a `QUEUED` or `RUNNING` run follows its `overlap` policy. | spec p3/01 |

## 3. Deliberate changes

### Part A — one idle poll per relay

| # | Change | Visible? | Why |
|---|---|---|---|
| A1 | **One poll per relay.** While the relay is idle, one drain task at a time holds the poll and wakes on `poll-ms`. The other idle tasks wait for a wake-up: an in-process `commit` (K1) or a wake from the poll (A2). A task takes the poll only while it is idle, and gives it up when it looks (build 2026-12-29: the draft fixed the poll on task 0). | no | The claim is `SKIP LOCKED` across every partition, so one claim per interval answers "is there any work" for the whole relay. Four claims ask the same question four times. A fixed poller would stop polling while it waits for an ack or backs off, and rows another process writes to the other partitions would wait for it. |
| A2 | **The poll wakes the rest.** When the poll claims a partition, its task sends the relay's wake-up before it drains, so the idle tasks claim the other partitions together with it. | no | Keeps K2's drain rate for a backlog that another process wrote. |
| A3 | `poll-ms` keeps its default of 100 ms, and spec p1/05 Q8's lag target is unchanged. Idle cost becomes 10 claims/s per relay instead of 40: at most 80/s on staging instead of 320/s, or about 400 statements/s instead of 1,600. | no | Spike j found 250 ms misses the lag target when wake-ups are lost. A1 cuts the cost without touching the interval. |
| A4 | A change of `events.outbox.relay.tasks` still starts or stops tasks within one interval. A stopped task gives up the poll, so any remaining task takes it. | no | The poll must survive a scale-down. |

### Part B — the principal reads only the copied fields

| # | Change | Visible? | Why |
|---|---|---|---|
| B1 | `QUALIFIED` takes the copied names, collected from `COPYING`'s rows and split into collection and field, and reads only those: `… FROM unnest($3::text[], $4::text[]) AS w(collection, field) JOIN collection c ON c.tenant_id = $1 AND c.name = w.collection JOIN field f ON f.tenant_id = $1 AND f.collection_id = c.id AND f.name = w.field WHERE coalesce(f.active, true)`. The `HIDDEN` subquery is unchanged. It reads `collection_tenant_id_name_key` and `field_tenant_id_collection_id_name_key`, one descent per copied name. | no | `copies_lost` reads `known` and `hidden` only at the names in `copies` (K4). A name absent from the result is unknown, exactly as before. Rows per request drop from about 1,438 to the number of copied fields. |
| B2 | A copied name with no `.`, or with more than one, is passed unsplit as `(name, '')` and so resolves to no field: it is lost, as today. | no | Same answer as the full read, for a malformed catalog entry. |
| B3 | No cache. K3 and C18 hold as they are. | — | The cost was the width of the read, not the fact that it is per request. |

### Part C — search reads the definition from the registry

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | **Lock the row, not the definition.** Search's step 2 reads `SELECT id, name, current_version FROM collection WHERE tenant_id = $1 AND name = $2 AND system_collection IS NOT TRUE FOR SHARE` (by `id` for `index_by_id`, `step` and `walk_batch`). That is one indexed row. | no | K5 needs the `FOR SHARE` lock and the version, not a fresh read of every field. |
| C2 | **The registry's copy when it is current.** If the user-collection registry (`core_storage::registry`, fed only by `ConfigChanged`, rule 3) holds the collection at that `current_version`, search uses it. Otherwise it calls `definition::load_by_name(tx, name, true)` as today. | no | Spec p1/08 C21's rule, applied to search: the registry in the steady state, the database when the broadcast has not arrived yet. One indexed read replaces 4–5 statements per indexed record. |
| C3 | `job_collections` reads `SELECT id FROM collection WHERE tenant_id = $1 AND system_collection IS NOT TRUE AND coalesce(active, true) ORDER BY id` instead of `load_all`. | no | It needs ids only. `load_all` read every field of the tenant (900–1,400 rows) once per reindex batch. |
| C4 | `step` and `walk_batch` read the definition once (C1 + C2), not `load_one` followed by `load_by_name`. | no | Halves the remaining reads. |
| C5 | `Indexer` and `Jobs` take the registry in `main()` (rule 6). With no registry (tests that build them bare), C2 always reads the database. | no | Explicit wiring. |

A collection's `current_version` changes with every definition change that bumps it: fields,
validation rules, the collection itself. Search reads only fields. A tenant field type's own change
reloads the registry for the tenant but bumps no collection version. Until its broadcast arrives,
a record can be indexed against the previous field type. That is the same window spec p1/08 C21
accepts for record reads, and the next write or coverage pass reindexes it (§9.5).

### Part D — an index for the overlap check

| # | Change | Visible? | Why |
|---|---|---|---|
| D1 | A kn-core migration (`<next>_job_run_open.sql`, the next free number when it lands): `CREATE INDEX job_run_open ON job_run (tenant_id, scheduled_job_id) WHERE status IN ('QUEUED', 'RUNNING')`. | no | The partial index holds only open runs, so `in_progress` is one descent whatever the job's history. `job_run_job` stays for the run history list. |

## 4. Not ported

Nothing. No behavior is dropped.

## 5. Open questions

- **Q1 (design, recorded): raise `poll-ms` instead of A1?** No. It is a runtime setting, but spike j
  measured 250 ms missing the lag target when wake-ups are lost. A1 removes three quarters of the
  idle claims and changes no latency. An operator who accepts more lag can still raise it per
  platform without a deploy.
- **Q2 (design, recorded): cache the principal?** No (K3). After B1 the per-request reads are five
  indexed statements of a few rows each. A cache would need a second invalidation path, which
  C18 rejected.
- **Q3 (design, recorded): a `LISTEN`-based cross-process wake?** No: spec p1/05 C13 (PgBouncer
  transaction mode). A NATS wake between relays would publish to tell a publisher to publish. The
  idle poll is cheaper than that once A1 lands.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| A1, A3 | `kn_outbox` `idle_relay_claims_once_per_poll`: 4 tasks, an empty outbox, 2 s: the claims, counted through `kn_outbox::testing`, are at most 2 s / `poll` + 1 | kn-outbox integration (`tests/it.rs`) |
| A2, K2 | `rows_from_another_process_reach_every_task`: rows inserted in 4 partitions with no wake are claimed by four tasks from one poll; the existing `poll_picks_up_rows_from_another_process` and `lag_p99_at_1k_per_second` still pass | kn-outbox integration |
| A1 | `a_blocked_task_does_not_stop_the_poll`: one task waits for an ack; rows another process writes to another partition are still sent | kn-outbox integration |
| A4 | `scale_down_keeps_the_poll`: `tasks` 4 → 1 → rows from another process are still found within an interval | kn-outbox integration |
| K1 | the existing in-process wake tests | kn-outbox integration |
| B1, K4 | `kn_core::authz_it::field_security::copies_read_only_the_copied_fields`: a tenant with 500 fields, one permission copying `users.email`: `QUALIFIED` returns one row; `HIDDEN` on it loses the permission, and so does a copy naming a removed field; `core_authz::field_access::tests` (the `copies_lost` cases) still pass | kn-core integration |
| B2 | `core_authz::principal::tests::malformed_copy_resolves_to_no_field` | core-authz unit |
| K3 | `kn_core::authz_it::field_security::hiding_a_copied_field_counts_on_the_next_request`: with the relay stopped, a committed `HIDDEN` on a copied field loses the permission on the next request (new; no test pins K3 for copies today) | kn-core integration |
| C1, C2 | `kn_core::records_it::search::indexing_reads_the_registry_definition`: with the registry current, indexing 100 records reads no `field` row (a test-build counter on `core_storage::definition` loads); with a field added and its `ConfigChanged` held back, the next record is indexed with the new field (database path) | kn-core integration |
| C3, C4 | `kn_core::records_it::search::reindex_step_lists_ids_only`: a reindex of a 3-collection tenant calls `definition::load_all` 0 times and loads each definition once per batch | kn-core integration |
| K5 | the existing §9 indexing tests, and `every_definition_change_keeps_or_purges` | kn-core integration |
| D1 | `kn_core::records_it::jobs::in_progress_reads_the_open_runs_index`: 5,000 finished runs of one job; `EXPLAIN (FORMAT JSON)` of `in_progress` names `job_run_open` and has no `Filter` on `status` | kn-core integration |
| K6 | the existing overlap tests in `records_it::jobs` | kn-core integration |

## 7. Contracts touched

None. No API, event or setting changes. `events.outbox.relay.poll-ms` keeps its definition; its
description in `kn-core/metadata/system/platform/setting-definitions.json` gains "the idle poll of
one task per relay".

## 8. Docs to update

- spec p1/05: C13 and Q8 say the poll is per relay, not per task (A1).
- spec p2/32 §9: step 2 reads the definition from the registry at the locked version (C1, C2).
- `kn-sdk-rust/crates/kn-outbox` `RelaySettings::poll` doc comment; `kn-sdk-rust/README.md`.
- `kn-core/CLAUDE.md` / `kn-core/docs/schema.md`: `job_run_open`.
- `specs/README.md`: this spec's row; this status line.
