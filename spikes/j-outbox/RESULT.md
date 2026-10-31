# Spike (j): transactional outbox relayed to NATS JetStream

**Verdict: PASS, with one design change forced.**

- **1k writes/s, relay lag p99 < 100 ms: PASS.** Four 90 s runs at 1,007 committed writes/s
  had commit→JetStream-ack lag p99 of **4.1, 4.4 and 4.6 ms**, plus **92.0 ms** in a run with a
  host stall. Writes kept going during the stall.
- **No lost event under `kill -9`: PASS.** Across 32 relay kills, 110 exits between ack and
  DELETE, 20 writer kills, 2 NATS kills and 14 job-worker kills, every committed write had
  exactly one JetStream message, matched by id. No rolled-back write was published.
- **Forced change:** the relay must not be woken by `NOTIFY` inside the business transaction.
  That caps the whole database at **≈840–870 commits/s**, whatever the concurrency. Notify
  after the commit instead, and keep the poll as a fallback (§3.1).

Re-run (about 20 minutes; it starts `kn-spike-j-pg` and `kn-spike-j-nats` on random loopback
ports and always removes them):

```bash
cd ~/GitHub/kn-dev/spikes/j-outbox && ./run-suite.sh
# KN_PHASES="tests load crash-relay"  KN_RESULTS=<dir>
```

Phases: `tests notify load baseline ceiling backlog crash-relay crash-failpoint crash-writer
crash-nats dupwindow jobs bloat`. Each scenario starts on fresh tables and a fresh stream.

Summaries are in `results/`:

| File | Contents |
|---|---|
| `summary.txt` | Every verify line and crash count |
| `lag.md` | Lag percentiles |
| `dbstats.txt` | Table and index statistics |
| `bloat-outbox-stats.txt` | Bloat timeline |
| `tests.txt`, `run.log` | Test output and the full run log |
| `repeat-load-{1,2,3}/` | The repeated 1k runs |

Raw per-event logs are in `results/**/raw/`, which is gitignored.

Stack: rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`, sqlx 0.9.0, async-nats 0.51.0,
tokio 1.54, jiff 0.2. Images, pinned by digest in `scripts/up.sh`: `postgres:15` (15.19) with
`shared_buffers=256MB`, `autovacuum_naptime=10s` and a 1 GB memory limit; `nats:2.10-alpine`
(2.10.29) with JetStream on file storage and a 512 MB limit. The host is the shared homelab box
(32 cores, other workloads running, load average 5–8). Both containers have one instance each,
on a local Docker volume. `synchronous_commit` is on.

## 1. What was built

### `crates/kn-db`

Copied from spike (a): `TenantId`, `TenantTx`/`PlatformTx`, role-split RLS and dynamic
collection SQL. Spike (j) adds:

- **`queue.rs`**: one `FOR UPDATE SKIP LOCKED` mechanism, used by the outbox and the job queue
  alike.
- `update_increment`, so record events cover UPDATED.
- `platform_scan`, for the verifier.
- `DbOptions` session timeouts: `statement_timeout` and `idle_in_transaction_session_timeout`.

**The shared queue mechanism (`kn_db::queue`).** Every queue family has the same table shape:
`<q>`, `<q>_dead` and `<q>_partition`. The live table holds `seq`, `id`, `tenant_id`,
`partition`, `kind`, `payload`, `attempts`, `max_attempts`, `run_at`, `locked_by`,
`locked_until`, `last_error` and `created_at`. Both live and dead tables get FORCE RLS with the
`tenant_isolation` policy. They are owned by the BYPASSRLS platform role; the app role is only a
grantee. Every family uses the same five operations:

| op | outbox (relay) | job queue (worker) |
|---|---|---|
| `enqueue(&mut TenantTx, …)` | in the business transaction; the tenant always comes from the tx | same function |
| `claim(&mut PlatformTx, …, Hold)` | `Hold::Transaction`: rows stay locked by the open claim tx, nothing is written | `Hold::Lease`: the claim sets `locked_by`, `locked_until` and `attempts + 1`, then commits |
| `complete` | `DELETE` of the acked prefix | fenced `DELETE` (`locked_by` + `attempts` token), or `complete_in_tenant` in the job's own `TenantTx` |
| `retry` | not used: a failed head row blocks only its partition | `run_at = now() + backoff`, lease cleared |
| `dead_letter` | permanent publish errors (oversize) | `attempts >= max_attempts` |

Two order modes:

- `Partitioned`: primary key `(partition, seq)`. That one index serves both the drain scan and
  the ack `DELETE`.
- `Scheduled`: primary key `seq`, plus an index on `(run_at, seq)`.

`claim_partition` takes the partition row with `FOR UPDATE SKIP LOCKED` and holds it for the
rest of the transaction. The scan rotates its starting point so the relays spread out.

### `crates/kn-outbox`

| Piece | Shape |
|---|---|
| `envelope.rs` | The reference `PlatformEvent<RecordChangedPayload>`, written in Jackson's field order with nulls included. `payloadOmitted` appears only when true. The slim form removes the `data` and `previousData` keys. Pinned by a golden JSON test. |
| `outbox.rs` | `emit_record_changed(&mut TenantTx, …)`. It builds `eventId` (UUIDv7), `tenantId`, the subject `kelta.record.changed.<tenant>.<collection>` and the partition (FNV-1a of tenant/collection/record, mod P) from the `TenantTx`; the caller never passes the tenant. It applies the slim rule at write time. `NotifyMode` is `InTx`, `AfterCommit` or `None`. |
| `relay.rs` | `tasks` drain loops per process (detail below). Wake-ups come from `LISTEN` through a `watch` channel, so a notification that lands between an empty claim and the wait is not lost. Poll fallback. Every send and every ack has an enforced timeout (rule 8). A failpoint exits the process between ack and DELETE. |
| `jobs.rs` | A leased `Worker`. The handler timeout is the lease length. Exponential backoff with jitter. Dead-letter after `max_attempts`. `complete_in` puts the job's effects, its outbox events and its completion in one `TenantTx`. |
| `streams.rs` | The reference `JetStreamInitializer` streams: add-if-absent, file storage, a 2 min duplicate window clamped to max age. |
| `main.rs` | `kn-spike-j` with subcommands `setup`, `writer`, `relay`, `verify`, `monitor`, `report`, `jobs-enqueue`, `jobs-run` and `jobs-verify`. |

One drain loop iteration is one `PlatformTx`:

1. `claim_partition`.
2. `claim` up to 500 rows in `seq` order.
3. Publish them all pipelined on one connection, with `Nats-Msg-Id` = event id, `X-Tenant-Id`
   and a new `Kelta-Outbox-Seq` header.
4. Await the acks in order.
5. `DELETE` only the acked prefix.
6. Commit.

**The verifier** (`kn-spike-j verify`) treats the DB as the truth and reads the whole stream
with an ordered consumer. Each record carries a `version` that every committed UPDATE bumps, so
the committed events are exactly the versions 1..v of each record. For each `(record, version)`
it counts the messages: none means lost, more than one means duplicated. It also fails on:

- duplicate `Nats-Msg-Id`s;
- messages for versions or records that never committed;
- rolled-back writes, which carry an `rb-` marker;
- a subject, header or envelope that does not match;
- non-empty `outbox` or `outbox_dead` tables.

It also reports records whose versions are out of order in stream order.

**Tests:** 26 checks.

- 12 kn-db unit tests, copied from spike (a).
- 6 unit tests: envelope golden, slim rule, refuse-when-slim-too-big, subject, partition
  stability and spread, backoff schedule.
- 8 integration tests against the real containers (`tests/queue.rs`):
  - two job workers claim disjoint sets;
  - an expired lease is re-claimed with `attempts = 2`, and the old owner's completion is
    fenced (`LeaseLost`);
  - a failing job retries at 200 ms, then 400 ms, never before its backoff, then dead-letters
    at attempt 3 with the error kept;
  - a job's effect, its outbox event and its completion commit atomically: a crashed first
    attempt leaves nothing behind;
  - a rolled-back write leaves no outbox row, and the tenant comes from the tx;
  - the partition lock is exclusive and is released at once when its holder drops;
  - an oversized event is stored slim;
  - the relay de-duplicates a re-published row and dead-letters a poison row larger than
    `max_payload` without blocking the row after it.

## 2. Numbers

Lag is measured from commit to JetStream ack. The writer records the time right after `COMMIT`
returns, and the relay records the time of the ack; both run on the same host clock and are
joined by outbox `seq`. The `insert→ack` column measures from `created_at`, so it also includes
commit latency. Every write is one business row plus one outbox row. The mix is 70 % creates,
25 % updates on a hot set of 300 records (lock contention, for the ordering check) and 5 %
deliberate rollbacks. The writer runs 32 concurrent tasks (128 for the ceiling runs). There are
2 relay processes with 4 tasks each, batch 500, poll fallback 250 ms.

### 2.1 Pass criterion: 1k writes/s for 90 s, after-commit notify

| run | commits/s | min / max per s | p50 | p90 | p99 | p99.9 | max |
|---|---|---|---|---|---|---|---|
| suite run | 1,007 | **434 / 1,814** | 1.3 ms | 8.0 ms | **92.0 ms** | 203 ms | 398 ms |
| repeat 1 | 1,007 | 989 / 1,026 | 1.0 ms | 1.7 ms | **4.1 ms** | 6.4 ms | 20.9 ms |
| repeat 2 | 1,006 | 880 / 1,125 | 1.0 ms | 1.6 ms | **4.4 ms** | 10.5 ms | 155 ms |
| repeat 3 | 1,007 | 981 / 1,024 | 1.0 ms | 1.7 ms | **4.6 ms** | 10.9 ms | 77.1 ms |

The suite run's tail is a host-level stall: in second 32 only 434 writes committed, then 1,814
in the next. No checkpoint ran in that window, and the Postgres log shows nothing at that
moment. Commits and relay acks stalled together, which points at fsync on the shared host
volume. Even so, its p99 stayed under 100 ms, the outbox never held more than 87 rows, and
`verify` passed.

### 2.2 Wake-up mode at 1k/s (30 s each)

| mode | commits/s | p99 | p99.9 | note |
|---|---|---|---|---|
| `NOTIFY` in the business tx | **840** (asked for 1,007) | 2.1 ms | 2.9 ms | **Capped.** An earlier probe got 867/s with 32 writers and 874/s with 64: concurrency does not help. |
| `NOTIFY` after commit (own statement) | 1,007 | 2.7 ms | 6.8 ms | **Chosen.** Adds one round trip to the write path. |
| no notify, poll 250 ms | 1,007 | 111 ms | 220 ms | Fails the lag target. |
| no notify, poll 20 ms | 1,007 | 12.8 ms | 19.9 ms | Passes, but costs 50 claim queries/s per idle relay task. |

The cap comes from Postgres itself. `PreCommit_Notify` takes a database-wide lock and holds it
until the commit record is flushed, so every notifying transaction commits serially, one fsync
at a time, and group commit cannot batch them. This is a property of `NOTIFY`, not of this code.

### 2.3 Ceiling

**Write path.** c = 128, 30 s per step:

| target ops/s | committed/s | p50 | p99 | p99.9 |
|---|---|---|---|---|
| 2,000 | 1,899 | 4.2 ms | 38.3 ms | 162 ms |
| 4,000 | 3,801 | 1.3 ms | 26.1 ms | 83.1 ms |
| 8,000 | 7,602 | 3.4 ms | 16.9 ms | 43.6 ms |
| 12,000 | 11,407 | 5.8 ms | 27.5 ms | 81.3 ms |
| 16,000 | **12,908** (saturated) | 7.3 ms | 32.7 ms | 52.3 ms |

The ceiling is about **12.9k committed writes/s** with relay lag p99 still around 33 ms. The
limit is Postgres commit throughput on this box, not the relay. The 2k row's tail is host
noise; it is not monotonic with load.

**Relay drain.** 150k rows were left in the outbox with the relays stopped, then drained:

| relays | drain rate |
|---|---|
| 1 relay × 4 tasks | **30.5k msgs/s** (152k rows in 5.0 s) |
| 2 relays × 4 tasks | **34.5k msgs/s** (152k rows in 4.4 s) |

The relay is not the bottleneck. One process drains about 2.4× the write ceiling.

## 3. Crash tests

Every row ends with `verify` checking every committed event by id:

| scenario | injected | committed events | stream messages | lost | duplicated | leaked rollbacks | out of order |
|---|---|---|---|---|---|---|---|
| relay `kill -9`, 2 slots, every 3–7 s, 90 s at 1k/s | **32 kills** | 90,597 | 90,597 | 0 | 0 | 0 | 0 |
| relay `exit(137)` exactly between ack and DELETE (0.2 % of batches), 60 s | **110 exits** | 60,447 | 60,447 | 0 | 0 | 0 | 0 |
| writer `kill -9` (c = 128, txs in flight) every 3–7 s, 90 s | **20 kills** | 93,919 | 93,919 | 0 | 0 | 0 | 0 |
| NATS `kill -9`: down 15 s at t = 20 and 5 s at t = 60, 100 s at 1k/s | **2 kills** | 100,719 | 100,719 | 0 | 0 | 0 | 0 |
| job workers `kill -9` (2 × 4 workers, lease 1 s) every 2–5 s, 20k jobs | **14 kills** | 19,313 job effects | 19,313 | 0 | 0 effects doubled | – | 0 |

Notes on each scenario:

- **Relay kills.** JetStream acked 7 rows as duplicates: re-published rows that `Nats-Msg-Id`
  dropped. Lag stayed at p99 3.2 ms; p99.9 was 441 ms, the windows when both relays were down
  or restarting. 2.2 % of lag samples are missing because a killed relay loses its last
  ≤ 250 ms of ack log.
- **Exits between ack and DELETE.** Relays exited in exactly that window 110 times, and
  JetStream de-duplicated **129** re-published rows. The window is real, and the de-dup covers
  it.
- **Writer kills.** Postgres aborted every in-flight transaction. Committed rows were published
  and aborted ones were not.
- **NATS kills.** Writers never slowed (1,007/s throughout); the outbox absorbed the outage.
  - 15 s outage: the backlog peaked at 16.3k rows and fell to ≤ 50 rows **1.2 s** after NATS
    came back.
  - 5 s outage: the backlog peaked at 8.2k rows (reconnect backoff included) and was cleared in
    3.2 s.
  - JetStream's file store kept every acked message across `kill -9`, and its de-dup state was
    rebuilt.
  - Lag before the first outage: p99 2.7 ms.
- **Job-worker kills.**
  - 687 jobs dead-lettered after 5 failed attempts. That matches the injected failures (10 % of
    jobs fail 1..6 times, so about 667 expected).
  - The job queue was empty afterwards (`live = 0`), and every job's outbox event was published
    exactly once.

**Duplicate window vs. restart delay.** Here the stream's window was 3 s; a relay exited after
its acks and was restarted after a delay:

| restart delay | duplicates | stale re-deliveries |
|---|---|---|
| 1 s | 0 | 0 |
| 6 s (longer than the window) | **44** | **32** records got an old version after a newer one |

This is the one way to get duplicates. It is the reason for spec decisions 4 and 5 (§6).

## 4. Ordering decision

**Ordering is per aggregate (per record), by partitioned relays.**

1. **Key.** `partition = FNV-1a(tenant, collection, recordId) % P`, with P = 16. P is a deploy
   setting. FNV-1a is used because it is stable across processes and Rust versions, unlike
   `DefaultHasher`.
2. **One drainer per partition.** A drain task holds the partition row lock
   (`FOR UPDATE SKIP LOCKED`) for its whole transaction. Relays in any process can run, but
   each partition has exactly one drainer at a time. A crash releases the lock as soon as
   Postgres sees the connection drop: no lease timeout, so failover is immediate.
3. **Stream order.** A partition's batch is published in `seq` order, pipelined on one NATS
   connection, so the server stores it in that order. Only the acked prefix is deleted, so a
   failed row is retried before anything after it.
4. **Why `seq` order is commit order per record.** The outbox insert comes after the business
   `UPDATE` in the same transaction, and that UPDATE holds the row lock. A second writer of the
   same record gets its `seq` only after the first one has committed. Different aggregates in
   one partition can commit out of `seq` order. That is allowed: no order is promised across
   aggregates.
5. **Consumers.** Every message carries `Kelta-Outbox-Seq`, so a consumer that applies state
   (search index, cache) can drop a stale event per record. The only reordering observed (32
   records) came from deliberately exceeding the duplicate window. With 25 % updates on 300 hot
   records, every other run had 0 out-of-order records.

**Rejected alternatives:**

- **Unpartitioned `SKIP LOCKED` across relays.** Two relays can publish two versions of the
  same record out of order.
- **A per-partition `seq` cursor** ("publish `seq > last`"). It **loses events**: a transaction
  with a lower `seq` that commits after a higher one is skipped forever. Delete-on-ack has no
  cursor, so it cannot skip.
- **`Nats-Expected-Last-Subject-Sequence`.** It serializes the whole subject (tenant +
  collection), not the record.

## 5. Database cost

**WAL.** Measured over 60 s at 1k creates/s:

| run | WAL per write |
|---|---|
| business row only | **572 B** (34.3 MB) |
| with outbox + relay | **1,608 B** (96.5 MB) |
| full mix (updates, rollbacks) | 1,601–1,628 B |

The outbox adds **≈1.0 KB of WAL per event (+181 %)**: the outbox row with an ≈0.5 KB event
JSON and its single PK index entry, the relay's DELETE, and the relay's own commits. Measures
that keep this down:

- The partitioned queue has one index (PK `(partition, seq)`), not two.
- The slim rule runs at write time, so a large record does not enter the outbox twice.
- Batching amortizes the relay's commits: about 1 per 1–4 events at 1k/s, about 1 per 500
  during catch-up.

**Vacuum and table size.** The outbox is insert + delete only (never updated), and each table
gets `autovacuum_vacuum_scale_factor = 0`, `autovacuum_vacuum_threshold = 5000` and
`autovacuum_vacuum_cost_delay = 0`, with `naptime` set to 10 s. Over 90 s at 1k/s, autovacuum
ran 8 times. The heap stayed at **816 KB** and the index at **576 KB**, with n_dead_tup at most
about 12k. Rolled-back inserts become dead tuples too (95,400 inserts for 90,633 deletes).

**The real risk is a held-back xmin horizon.** A REPEATABLE READ snapshot held for 60 s
mid-load (`bloat` phase) did this:

| window | lag p50 | lag p99 | outbox heap | index | dead tuples |
|---|---|---|---|---|---|
| before | 0.9 ms | 2.6 ms | 0.5 MB | 0.9 MB | ≤ 12k |
| snapshot held | **15.5 ms** | **140 ms** (fails the target) | **0.5 → 42 MB** | → 2.0 MB | → **58k**, unvacuumable |
| after release | 1.6 ms | 5.2 ms | vacuum truncated it back to 0.9 MB | | |

While the snapshot was held, every claim walked the dead tuples at the head of each partition's
index range. No events were lost, and `verify` passed. Any long transaction anywhere in the
database has this effect: an analytics query, a stuck migration, a replication slot, or a
replica with `hot_standby_feedback`.

**Retention and cleanup.**

- **Delete on ack.** JetStream (`KELTA_RECORDS`, max age 24 h) is the replay log; the outbox is
  only a buffer and is near-empty in steady state.
- **No "mark published, delete later".** It would double the write cost, an UPDATE plus a
  DELETE.
- **Time-partitioned outbox tables** (drop a partition instead of vacuuming) are worth it only
  at sustained rates far above this ceiling.
- **Dead letters** stay in `<q>_dead` until an operator replays or discards them. Alert when it
  is non-empty.

**Guardrails needed against xmin hold-back:**

- `idle_in_transaction_session_timeout` (the relay sets 15 s);
- `statement_timeout`;
- alerts on the age of `pg_stat_activity.backend_xmin` and on replication-slot xmin;
- reporting queries run on a replica **without** `hot_standby_feedback`.

## 6. What the `core-outbox` slice spec must decide

1. **Wake-up.** Never `NOTIFY` inside the business transaction (it caps commits at about
   850/s). Use `NOTIFY` after commit, or an in-process wake when the relay runs in the writing
   pod, plus a poll fallback of at most 100 ms. 250 ms fails the target when notifications are
   lost. `LISTEN` needs a direct connection: PgBouncer transaction mode does not support it.
2. **Ordering contract.** Order is guaranteed per aggregate only. The write path, not the
   caller, must emit the event **after** the row write in the same transaction (that is where
   the row lock comes from). Decide whether `Kelta-Outbox-Seq` becomes part of the public event
   contract.
3. **Partitions.** Choose the partition count P (it bounds relay parallelism). Changing P
   re-maps keys, so drain the outbox before changing it.
4. **Duplicate window.** It must be at least the worst-case delay before re-publish: relay
   restart, NATS outage plus reconnect. The reference's 2 min is fine with two or more relays.
   Consumers must still de-duplicate by `eventId`; §3 shows what an exceeded window does.
5. **Large payloads at write time.** Over the limit, store the slim form. If the slim form is
   still too big, **fail the write**. The reference logs and drops the event instead, which is
   exactly the loss the outbox exists to prevent.
6. **Poison rows.** Decide which publish errors are permanent and go to the dead letter. Here
   only `MaxPayloadExceeded` is; every other error retries forever and blocks only its
   partition. Add alerts on dead-letter count and on the oldest outbox row's age.
7. **Holding mode per family.** The outbox and short steps hold the claim in the transaction
   (2 writes per item, instant failover). Jobs, bulk work and flow steps take a lease (3+
   writes, failover after the lease). Decide whether a lease that expires because a worker
   was killed counts as an attempt. It does here, so a job that crashes its worker 5 times
   dead-letters.
8. **Exactly-once DB effects for jobs.** A job completes inside its own `TenantTx`, fenced by
   its lease token. Settle the lease length and heartbeat (`extend_lease` exists) and the
   handler timeout, which equals the lease.
9. **Vacuum and xmin guardrails, as defaults.** Per-table autovacuum settings, the timeouts
   above, and xmin-age alerts (§5).
10. **Tenancy.** The outbox tables use RLS (`tenant_isolation`, `WITH CHECK`), so a tenant
    cannot enqueue for another tenant. The relay is a `PlatformTx` under the BYPASSRLS role
    (rule 4). Decide whether config events (`kelta.config.*`, keyed by tenant) share this
    outbox; the mechanism is subject-agnostic.
11. **Where relays run.** In every core pod, or as a separate deployment. Decide on metrics:
    depth, oldest-row age, lag histogram, duplicate acks, dead letters.

## 7. Not tested, and caveats

- No `kill -9` of **Postgres** and no Postgres failover. A committed outbox row survives a
  Postgres crash like any committed row, but this was not demonstrated.
- No PgBouncer in the path. Spike (a) covers PgBouncer for `TenantTx`; `LISTEN` would need a
  direct connection (§6.1).
- One NATS server (stream R1), not an R3 cluster. R3 acks add a quorum round trip.
- The in-process wake mode (§6.1) was not measured, and no consumer side was built.
- A network partition, as opposed to a process kill, was not tested.
- The host is shared, so absolute numbers carry noise: see the suite-run stall, and the 2k
  ceiling row's tail.
- `previousData` on UPDATE events carries only `version`. The reference sends the full
  before-image; this spike does not need it.
- The `insert→ack p99` column of the windowed rows in `results/lag.md` (bloat, crash-nats) is
  computed over the whole run, not the window.
