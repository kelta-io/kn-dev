# Runbook: the transactional outbox

Every event leaves through `outbox` (tenant events) or `platform_outbox` (platform events). The
relay in each `kn-core serve` process (or `kn serve`, the all-in-one binary) drains them to NATS
JetStream: one `PlatformTx` labelled `outbox-relay` per iteration, which claims one
`outbox_partition` row with `FOR UPDATE SKIP LOCKED`, publishes up to
`events.outbox.relay.batch-size` rows in `seq` order, awaits the acks and deletes them. Background: [`../events.md`](../events.md); contract: spec p1/05.

In steady state both queues are near-empty. Run the queries below as `kn_platform` (or a
superuser) on the primary; the app role sees nothing outside a transaction that binds it.

The commands below are `kn-core`'s. On an all-in-one install run the same ones with `kn`
(`kn outbox dead list`, `kn streams sync`): same arguments, same config, same exit codes. `kn`
also accepts the `KN_*` variables of the other services it runs (kn-identity's), and its
`outbox dead` also covers their own outboxes (kn-identity's `identity.outbox_dead` and
`identity.platform_outbox_dead`, spec p1/09b).

## Alerts

| Alert | Means | Go to |
|---|---|---|
| `outbox_dead` or `platform_outbox_dead` non-empty (`kn.outbox.dead_rows` > 0) | a message was larger than NATS accepts | [Dead rows](#dead-rows) |
| oldest row older than 60 s (`kn.outbox.oldest_age_seconds`) | the relay is not keeping up, or a partition is stuck | [Stuck partition](#stuck-partition) |
| `event_dead_letter` or `platform_event_dead_letter` non-empty | the audit writer refused an event | [Audit queues and dead letters](#audit-queues-and-dead-letters) |
| `backend_xmin` age above 5 minutes | a long transaction holds back vacuum; the outbox heap grows | [xmin hold-back](#xmin-hold-back) |

## Dead rows

The relay moves a row to `outbox_dead` / `platform_outbox_dead` only on `MaxPayloadExceeded`:
the body plus headers is above the server's `max_payload`. Every other error is retried.

1. List them (both queues of every outbox, oldest first, at most `--limit` in all):

   ```bash
   kn-core outbox dead list --limit 50
   ```

   Columns: id (the `Nats-Msg-Id`), schema (`public` for kn-core's outbox; on `kn`, `identity`
   for kn-identity's), queue, tenant, subject, body bytes, when it died, reason.
2. Decide:
   - **The server limit is too low** (a legitimate event): raise `max_payload` in the NATS server
     config and restart NATS, then replay each row. A replay puts the row back into its queue
     with its original partition and `seq`, so it is published next in its partition:

     ```bash
     kn-core outbox dead replay <id>
     ```

   - **The event should not exist at that size** (a bug in an emitter: the size check at enqueue
     should have refused it): discard it and file the bug with the subject and size:

     ```bash
     kn-core outbox dead discard <id>
     ```

   `replay` and `discard` take the id alone: it names one row in one outbox. Exit `0`: done.
   Exit `1`: no dead row with that id (or an error, printed on stderr).
3. `kn.outbox.dead_rows` returns to 0 within `events.outbox.stats-interval-ms`.

A tenant cannot be deleted while it has `outbox` rows (`ON DELETE RESTRICT`); the tenant
deletion job waits for them to drain and deletes its `outbox_dead` rows.

## Audit queues and dead letters

Audit events use their own queue, schema `audit_queue` (`identity_audit_queue` for kn-identity), with
their own relay. `kn-core outbox dead list` covers these queues too, and its `schema` column names
them; a stuck audit partition is handled as [below](#stuck-partition), on that schema's tables. A full
`KN_AUDIT` stalls these relays and nothing else: see
[`audit-capacity.md`](audit-capacity.md).

The writer's refusals are a different thing: an event that reached `KN_AUDIT` and could not be stored
(unknown type, wrong producer, tenants that disagree). They wait in `event_dead_letter` and
`platform_event_dead_letter`:

```bash
kn-core events dead list --limit 50
kn-core events dead replay <id>    # publish it unchanged, delete the row, log a `security` line
kn-core events dead discard <id>   # delete the row, log a `security` line
```

Replay only once the cause is fixed. A row whose tenant did not agree is evidence of a producer bug
or a forged message: read it before you discard it. The pending record stays at its source until a
receipt exists, so a discarded event that was genuine is published again by the pending pass.

A refused event is re-published every `audit.pending.republish-seconds` and keeps its one row:
`attempts` counts the refusals and `last_attempt_at` is the newest. Once the cause is fixed the pending
pass stores the event by itself; the row stays until you replay (a no-op by then) or discard it. A
replayed or discarded row that was refused again meanwhile is kept, and the command says so.
Rows from before migration `0439` are one per refusal, so an old event may have many.

### Flow event triggers

The audit writer also copies every stored event of a triggerable `event-types` entry to
`KELTA_EVENTS` through core's own outbox (`kind` `kelta.event.<tenantId>.<eventType>`), in the
transaction that stores the audit row (kn-dev spec p3/09 C5): a stuck core partition holds those
copies back with everything else. The consumer `kn-core-flow-events` (critical task `flow event
triggers`) files a start it could not make, after its retries, in `event_dead_letter` under the
event's tenant; `kn-core events dead list` shows it with that consumer. Replay it once the cause is
fixed: a flow run already started for that event is not started twice. Events that start no run
are acked and counted in `kn_flow_events_ignored_total{reason}`; a rise in `malformed` or
`no-tenant` is a producer bug.

### Flow record triggers

The consumer `kn-core-flow-records` (critical task `flow record triggers`, kn-dev spec p3/07) reads
the record events on `KELTA_RECORDS` and starts the record flows they match, in the event tenant's
transaction. `migrate` creates its durable at the stream's end, so a new install replays no
backlog. A start it could not make is retried, then filed in `event_dead_letter` under the event's
tenant; `kn-core events dead list` shows it with that consumer. Replay it once the cause is fixed:
a run already started for that event and flow is not started twice. Every event is counted in
`kn_flow_record_events_total{outcome}` (`no_flow`, `no_match`, `started`); `no_flow` includes
malformed and unknown-tenant events, so a rise in it with record flows active is worth a look.

### Module deliveries

The module fan-out (`kn-core-module-records`, `kn-core-module-events`, kn-dev spec p4/05) copies
subscribed events to `KN_MODULE_DELIVERIES`; each install's consumer `kn-module-<installId>` files
a delivery it could not make in `event_dead_letter` with the install, subscription and event type.
`kn-core events dead list` shows those rows with their consumer, and `replay` re-enqueues the
stored delivery through core's outbox in the transaction that deletes the row (new
`Nats-Msg-Id`, same `Kn-Delivery-Id`), so it reaches that install only. The admin API's replay
(`tenant-module-dead-letter-replays`) is the same function; runbook [`modules.md`](modules.md) →
Module event deliveries.

## Stuck partition

Symptoms: `kn.outbox.oldest_age_seconds` grows, `kn.outbox.depth` grows for one partition,
`kn.outbox.transient_errors` rises, and the relay logs `outbox relay iteration failed;
retrying`. A transient error (NATS down, no stream for the subject, ack timeout) blocks only its
partition; the others keep draining.

1. Which partitions hold rows, and how old:

   ```sql
   SELECT 'tenant' AS queue, partition, count(*), min(created_at) FROM outbox GROUP BY partition
   UNION ALL
   SELECT 'platform', partition, count(*), min(created_at) FROM platform_outbox GROUP BY partition
   ORDER BY 4;
   ```

2. The oldest row's subject: `SELECT kind FROM outbox WHERE partition = <p> ORDER BY seq LIMIT 1;`
   - **No stream captures the subject** (`no responders` / `no stream` in the relay log): the
     streams are missing or changed. Run `kn-core streams sync` (or `kn-core migrate`; `kn
     streams sync` or `kn migrate` on an all-in-one install), and check
     the subject against [`../events.md`](../events.md) → Streams.
   - **NATS unreachable**: `/actuator/health` reports `nats` down on every pod. Fix NATS; the
     backlog drains in per-record order once it is back. Writes keep succeeding meanwhile.
   - **Ack timeouts** (`events.outbox.relay.ack-timeout-ms`): JetStream is slow (disk, cluster
     quorum). Check the NATS server, not the relay.
3. Is a relay transaction holding the partition? Each claim is one short transaction:

   ```sql
   SELECT pid, application_name, state, xact_start, wait_event
   FROM pg_stat_activity WHERE query LIKE '%outbox_partition%' ORDER BY xact_start;
   ```

   A relay transaction older than `events.outbox.relay.idle-in-transaction-timeout-ms` is ended by
   Postgres itself; one older than the platform `statement_timeout` is cancelled. A partition row
   held for minutes means something else locked it: find the holder in `pg_locks` and end it.
4. Never delete rows from `outbox` by hand: their events would be lost. To drop an event, wait
   for it to fail into the dead table, or fix the cause.

## xmin hold-back

A transaction (or a replication slot) that stays open keeps every dead tuple Postgres would
vacuum, and the outbox, which inserts and deletes constantly, grows fast (spike j: an 84-fold
heap growth under a held snapshot). The outbox tables have their own autovacuum settings
(`autovacuum_vacuum_scale_factor = 0`, `threshold = 5000`, `cost_delay = 0`), but they cannot
vacuum past the oldest snapshot.

1. Find the holder:

   ```sql
   SELECT pid, usename, application_name, state, xact_start, age(backend_xmin) AS xmin_age
   FROM pg_stat_activity WHERE backend_xmin IS NOT NULL ORDER BY age(backend_xmin) DESC LIMIT 5;
   SELECT slot_name, active, age(xmin), age(catalog_xmin) FROM pg_replication_slots;
   ```

2. End it if it is a stray session (`SELECT pg_terminate_backend(<pid>)`), or fix the slot's
   consumer. Kelta's own transactions all carry statement and idle-in-transaction timeouts.
3. Check the outbox heap afterwards; vacuum it if autovacuum has not caught up:

   ```sql
   SELECT relname, n_live_tup, n_dead_tup, last_autovacuum FROM pg_stat_user_tables
   WHERE relname IN ('outbox', 'platform_outbox');
   VACUUM (VERBOSE) outbox;
   ```

## Partition count

The partition count is the row count of `outbox_partition` (16), read by every process at
startup; rows that are not exactly `0` to `P - 1` keep a process not ready. Changing it is a core
migration that runs with both queues empty and every writer stopped, then a restart of every
process: a process that started with another count stops loading the outbox.

## Cached config after a SQL change

Settings, tenants, user collection definitions, quotas, Cedar bundles and the edge's tables have
registries fed by config events (spec p2/41 → Direct database updates). A row changed by SQL
emits no event, so a pod sees it only at the next event on that type, at the registry's backstop
reload (settings: `cache.backstop-ttl-seconds`) or at a restart. To make every pod rebuild now:

```bash
kn-core config refresh <tenant-slug> --type <config-type>   # one tenant's rows (kn config refresh … in kn)
kn-core config refresh --platform --type <config-type>      # a platform resource, or every tenant
```

It reads only `DATABASE_*` and enqueues one `kn.config.reload` through the outbox; the relay
publishes it like any event. In the same transaction it advances the heads the type feeds
(`authz_revision` for an authorization input, the view-input heads C, L or G), so authorization
and open views re-admit. Each pod rebuilds the type's whole registry, even for one tenant: it is
an operator's tool, not a routine step. An unknown type or tenant, or a platform resource named
for one tenant, exits `1` and enqueues nothing. A pod older than kn-sdk-rust 0.22.2 does not
subscribe to the event and picks the change up at its backstop or restart. Set `updated_at` in
the SQL as well (see kn-dev spec p2/41).
