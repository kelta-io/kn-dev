# P1.05 — Transactional outbox + `ConfigChanged` broadcast + record-change events

> **Status:** ✅ Built (kelta-io/kn-protocol#2, kelta-io/kn-sdk-rust#4 and #5 `v0.4.0`,
> kelta-io/kn-core#5 `v0.4.0`, kelta-io/kn-acceptance#6, kelta-io/kn-dev#32) on 2026-11-01. Where
> the build departs from the text, §9 "As built" says so and the text is marked "(build
> 2026-11-01)". The black-box cases that need slice 03, 07 or 08 have not run yet; the three
> inventory rows stay open until they pass. Spec reviewed 2026-11-01 by the main Claude session
> under Craig's delegation ("use your best judgement"): every §5 recommendation accepted, amended
> by "Review decisions" below.
> Revised 2026-11-01 for spec 02's new database and schema conventions
> (no system tenant, no shared rows, tenant and platform tables, `uuid` ids, each slice's own
> migration), and for Craig's principles of the same day: do today's jobs with the simpler
> design where one exists, and make data of what an operator could want different. Text
> changed by the review is marked "(review 2026-11-01)".
> **Repos:** kn-sdk-rust, kn-core (Q17) · **Extractor session:** subagent of the "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31 · **Implementer session:** Claude Code session in kn-dev (p1/05
> implementer), 2026-11-01
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`R/` = `kelta-platform/runtime/`,
`NATS/` = `R/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/`,
`EV/` = `R/runtime-events/src/main/java/io/kelta/runtime/event/`,
`QE` = `R/runtime-core/src/main/java/io/kelta/runtime/query/DefaultQueryEngine.java`,
`WSUB` = `W/config/NatsSubscriptionConfig.java`, `GSUB` = `G/config/NatsSubscriptionConfig.java`.
"Spike j" is `spikes/j-outbox/RESULT.md`, "spike h" is `spikes/h-no-redis/RESULT.md`, "spike a"
is `spikes/a-tenant-tx/RESULT.md`. "Spec 01" to "spec 04" are the other Phase 1 specs in this
folder; their types (`TenantTx`, `PlatformTx`, `TenantId`, `ConfigRegistry`, settings keys) are
used here as defined there. Every table here follows spec 02's schema conventions and policy
contract; "tenant table" and "platform table" are spec 02's terms (revised 2026-11-01).

## 1. Scope

Inventory rows: `core.events.record-change-events`, `core.events.config-broadcast`,
`core.events.subscription-infra`.

This slice makes every event Kelta Next publishes leave through a transactional outbox, so an
event exists if and only if its write committed. It delivers:

- **`kn-outbox`** (kn-sdk-rust): the outbox table definitions (applied by a kn-core
  migration), `enqueue` from a `TenantTx` or (labelled, with an explicit tenant or as a
  platform event) from a `PlatformTx`, commit receipts, and the relay that drains the outbox to
  NATS JetStream with de-duplication, per-record order and dead letters (revised 2026-11-01).
- **`kn-nats`** (kn-sdk-rust): the NATS connection, the `PlatformEvent<T>` envelope and header
  constants, the stream declarations and their provisioning, the broadcast consumer (every
  process, `reloaded` on a missed event), the stale-event filter, the event metrics, and
  (review 2026-11-01, Q24) the `config` module: `ConfigChanged`, `ConfigRegistry`,
  `ConfigDelivery`, the dispatcher that creates deliveries, and `local_echo`. The
  work consumer (one process per group, redelivery, dead letters, handler timeout) is specified
  here and built with its first user (Q11, revised 2026-11-01).
- **`core-outbox`** (kn-core): `emit_record_changed`, which builds today's record-change event
  from a committed-to-be write inside the write's transaction, including the slim rule.
- **`core-events`** (kn-core): the wiring 03 and 04 use for config broadcast:
  `emit_config_changed`, and re-exports of `kn_nats::config`'s types and `local_echo` (Q24;
  review 2026-11-01).

Slice 05 moves no gate journey by itself. Every Phase 1 write path depends on it, and the
Kelta Next suite's lost-event check (`ROADMAP.md` → Acceptance suite; `acceptance/platform/`, review 2026-11-01) is first written here. (review 2026-11-01) The record-change
subject, its stream and the `Kelta-Outbox-Seq` header are internal: Kelta Next adds no public
NATS subject (Q32). The record-change event still keeps today's subject, stream, envelope and
payload: kn-edge's realtime bridge forwards it to clients, and those realtime events are
contract (`edge.realtime`). What changes is that it is never lost, never duplicated in the
stream, ordered per record, and attributed to the acting user.

### Terms

- **Event family.** A kind of message that goes through the outbox: `record` (record-change
  events), `config` (`ConfigChanged`), `inval` (cache invalidations), `kv` (KV bucket writes),
  and later `flow-publish` (the flow `PUBLISH_EVENT` step, Phase 3) and module families.
- **Public subject.** A subject an external client reads or writes (`ROADMAP.md` guiding
  rule 1). (review 2026-11-01, Q32) Only `kelta.availability.event.>` (external pollers publish
  to it), plus any module-owned subject its module's slice keeps public (Appendix A, Q13).
  **Internal subject:** only Kelta processes use it. `kelta.record.changed.>`, `kelta.event.>`
  and `kelta.trigger.>` are internal but keep their names; every other internal subject is
  renamed to `kn.*` without a legacy mirror. Kelta Next adds no public NATS subject.
- **Outbox row.** One message waiting to be published: subject, headers, payload, partition.
- **Platform resource** (review 2026-11-01). A platform table that spec 03 declares as a
  `ConfigChanged` resource (spec 03 Terms). Its platform events use the resource name, not the
  table name: `kn.config.tiers.changed` for the table `tier`.
- **Tenant event, platform event** (revised 2026-11-01). A tenant event belongs to one tenant:
  its envelope `tenantId` and its `X-Tenant-Id` header name that tenant. A platform event
  reports a change to a platform table and has no tenant: `tenantId` is `null` and it has no
  `X-Tenant-Id`. No event carries a system or sentinel tenant (C27).
- **Tenant queue, platform queue** (revised 2026-11-01). `outbox` (a tenant table) holds tenant
  events; `platform_outbox` (a platform table) holds platform events. One relay drains both.
- **Relay / drain task.** A task that claims one partition, publishes its rows in order,
  awaits the acks and deletes the acked rows, in one `PlatformTx`.
- **Partition key.** The value hashed to pick a row's partition. Messages with one key are
  published in commit order.
- **Receipt.** `PendingReceipt` is returned by `enqueue`; `OutboxReceipt` is what
  `kn_outbox::commit` turns it into after the transaction commits. Only an `OutboxReceipt`
  can create a local-echo `ConfigDelivery` (spec 03 registry rule).
- **Broadcast consumer.** Every process of a service receives every message (cache and
  registry refresh). **Work consumer.** Each message goes to one process of a consumer group
  (flows, search index, webhooks).
- **Lost event.** A committed write whose event never reaches the stream. **Duplicate
  event.** Two stream messages with one `eventId`. **Phantom event.** A stream message for a
  write that did not commit.

### Event families contract

| Family | Subject | Stream | Body | Partition key | First user |
|---|---|---|---|---|---|
| record | `kelta.record.changed.<tenantId>.<collectionName>` (internal, name kept; review 2026-11-01) | `KELTA_RECORDS` | `PlatformEvent<RecordChanged>` | (tenant, collection, recordId) | this slice; slice 08 write pipeline |
| config | `kn.config.<collection>.changed.<tenantId>` (spec 03) | `KN_CONFIG` | `PlatformEvent<ConfigChanged>` | (tenant, collection, recordId), the same as the write's record event | slices 03, 04, 07 |
| inval | `kn.inval.<cache>.<key>` | `KN_INVAL` | `PlatformEvent<CacheInvalidated>` `{cache, key}` | (cache, key) | slices 09b, 10 (spike h #15) |
| kv | `$KV.<bucket>.<key>` | the bucket's stream | the KV value, no envelope | (bucket, key) | slice 09b revocation (spike h #6) |
| flow-publish | `kelta.event.<tenantId>.<topic>` (internal, name kept; review 2026-11-01) | `KELTA_EVENTS` | today's flat JSON (R24) | (tenant, collectionId, recordId) | Phase 3 |

One outbox carries every family (Q5). The relay is subject-agnostic: it publishes the stored
subject, headers and bytes.

Tenant and platform events (revised 2026-11-01, C27, Q28): `record` and `flow-publish` events
are always tenant events. `config`, `inval` and `kv` events are tenant events or platform
events, by the scope they are enqueued with. A platform `config` event uses the subject
`kn.config.<resource>.changed` (no tenant token; review 2026-11-01: the platform resource
name) and the partition key (resource, recordId). A platform `inval` or `kv` event keeps its
subject, which has no tenant token.

### Outbox contract

- **Tables** (revised 2026-11-01). Each follows spec 02's conventions.

  | Table | Tenancy (spec 02) | Written by | Read by | Today's equivalent (Phase 7 converter) |
  |---|---|---|---|---|
  | `outbox` | tenant table | `enqueue` (`TenantTx`, own tenant); `enqueue_platform` with `EventScope::Tenant` | relay (`PlatformTx`) | none: today publishes straight to NATS |
  | `outbox_dead` | tenant table | relay (moves a row from `outbox`) | `kn-core outbox dead` (`PlatformTx`) | none |
  | `platform_outbox` | platform table | `enqueue_platform` with `EventScope::Platform` | relay | none |
  | `platform_outbox_dead` | platform table | relay | `kn-core outbox dead` | none |
  | `outbox_partition` | platform table | the migration (one row per partition) | relay (claims) | none |
  | `event_dead_letter` | decided by the Phase 2 slice that builds it (Q30; review 2026-11-01) | work consumer runtime | `kn-core events dead` | none. Today's `module_event_dead_letter` (`kelta-worker/src/main/resources/db/migration/V222__module_event_dead_letter.sql`) holds failed HTTP deliveries to external modules; it belongs to module event delivery (module host), not to this table |

  Outbox tables hold operational state, not tenant data, so the converter writes none of them.

- **Migration** (revised 2026-11-01). One kn-core migration, numbered in build order: the next
  free number when this slice is built (`0002` with Q1's order; numbers are never reserved).
  `outbox` references `tenant`, which spec 02's `0001` creates. The file holds the DDL that
  `kn_db::queue` generates for the two queues, written out once: sqlx migrations are SQL, and an
  applied file never changes (spec 02 R17). `kn_outbox::testing::check_queue_tables` checks a
  migrated database against what the running `kn-outbox` expects (columns, keys, reloptions,
  policies). (review 2026-11-01) The migration also inserts the `outbox_partition` rows, which
  fix the partition count (Partition, Q3). In Phase 1 only kn-core applies it: kn-identity
  writes no core table, the outbox included, until slice 09a decides (Q4).
- **Columns** (revised 2026-11-01).
  - `outbox`: `partition smallint`, `seq bigint` identity, `id uuid` (the message id, sent as
    `Nats-Msg-Id`), `tenant_id uuid NOT NULL REFERENCES tenant(id)`, `kind text` = the subject,
    `headers jsonb`, `payload bytea`, `created_at timestamptz NOT NULL DEFAULT now()`. Primary
    key `(partition, seq)` and no other index (Q29). Rows are inserted and deleted, never
    updated, so there is no `updated_at`. Spike j's lease columns (`attempts`, `max_attempts`,
    `run_at`, `locked_by`, `locked_until`, `last_error`) are not created: hold mode never
    writes them, and the job queues that need them come with Phase 3 (C24, Q10).
  - `outbox_dead`: the same columns plus `dead_at`, `reason`.
  - `platform_outbox`, `platform_outbox_dead`: the same columns as `outbox` and `outbox_dead`
    without `tenant_id`.
  - `outbox_partition`: `partition smallint` primary key, one row per partition. Both queues
    share it (see Relay).
  - `headers` is new against the spike: it holds `traceparent`, `tracestate` and, for
    `flow-publish`, `Kelta-Message-Key`.
- **Access** (revised 2026-11-01). Owned by `kn_platform`; the app role has DML through spec
  02's default privileges.
  - `outbox` and `outbox_dead` carry spec 02's `tenant_isolation` policy, so a `TenantTx`
    inserts and sees only its own tenant's rows (`WITH CHECK`).
  - The platform tables have RLS enabled and forced and no policy, so only a `PlatformTx` reads
    or writes them.
  - A pinned role (spec 02 Q3) gets no privilege on any outbox table: a row names its own
    subject, so only Kelta code may write one.
  - The tenant foreign key is `ON DELETE RESTRICT` (spec 02 Q11): the tenant-deletion job
    waits until the tenant's `outbox` rows are drained and deletes its `outbox_dead` rows.
- Per-table autovacuum on `outbox` and `platform_outbox`: `autovacuum_vacuum_scale_factor = 0`,
  `autovacuum_vacuum_threshold = 5000`, `autovacuum_vacuum_cost_delay = 0` (spike j §5).
- **`event_dead_letter`** (revised 2026-11-01; built with the first work consumer, Q11; review
  2026-11-01: its tenancy, likely split like `outbox` / `platform_outbox`, is decided by that
  slice, Q30). A sketch of its columns: `id uuid` (UUIDv7) primary key, `consumer text`, `stream
  text`, `stream_seq bigint`, `subject text`, `event_id uuid` (nullable: an ingest message may
  have none), `headers jsonb` (the message's own, including `X-Tenant-Id` when it had one),
  `payload bytea`, `deliveries integer`, `last_error text`, `created_at`. `UNIQUE (consumer,
  stream, stream_seq)`, and the insert is `ON CONFLICT DO NOTHING`, so a last delivery that is
  redelivered (the ack lost after the insert) writes one row. Written by the work consumer
  runtime. *Revised 2026-12-27:* a row is identified by the message's `fingerprint`, not its stream
  position, and counts `attempts` (spec p2/11 → Durable transfer, stream and writer); a module
  delivery's row (spec p4/05) keeps the stream position.
- **Enqueue API** (`kn_outbox`):

  ```rust
  pub struct OutboxMessage { pub subject: Subject, pub headers: Headers, pub payload: Bytes, pub key: PartitionKey }
  pub enum EventScope { Tenant(TenantId), Platform }
  pub fn enqueue(tx: &mut TenantTx, msg: OutboxMessage) -> Result<PendingReceipt>;
  pub fn enqueue_platform(tx: &mut PlatformTx, scope: EventScope, label: &'static str, msg: OutboxMessage) -> Result<PendingReceipt>;
  pub async fn commit(tx: TenantTx, pending: Vec<PendingReceipt>) -> Result<Vec<OutboxReceipt>>;
  pub async fn commit_platform(tx: PlatformTx, pending: Vec<PendingReceipt>) -> Result<Vec<OutboxReceipt>>;
  ```

  - `enqueue` takes the tenant from the transaction, never from the message, and writes
    `outbox`. A `TenantTx` cannot enqueue a platform event.
  - `enqueue_platform` (revised 2026-11-01) writes `EventScope::Tenant(t)` to `outbox` with
    tenant `t`, and `EventScope::Platform` to `platform_outbox`. A platform event has no tenant
    at all; there is no system or sentinel tenant to pass (C27, Q28).
  - A `PendingReceipt` carries the id of the transaction that made it. `commit` refuses a
    pending receipt from another transaction (this needs a transaction id from kn-db, Q19).
  - `commit` commits the transaction, then turns each pending receipt into an
    `OutboxReceipt` and wakes the in-process relay for the receipts' partitions.
    `OutboxReceipt` has no public constructor.
  - A transaction that enqueues and is dropped or rolled back leaves no row (C1).
- **Partition.** `partition = FNV-1a(key bytes) mod P`. (review 2026-11-01, Q3) P is the
  number of `outbox_partition` rows, read once at startup; the rows must be exactly `0` to
  `P - 1`, else the process refuses to start. The outbox migration inserts 16 rows; no constant
  in code repeats the number. The key bytes are the key's parts joined by `0x1f`. FNV-1a is
  stable across processes and Rust versions (spike j §4.1).
- **Relay.** Each `kn-core serve` process runs `events.outbox.relay.tasks` drain tasks (Q4). One
  drain iteration is one `PlatformTx` labelled `outbox-relay`:
  1. claim one partition row with `FOR UPDATE SKIP LOCKED`;
  2. claim up to `events.outbox.relay.batch-size` rows of that partition in total, in `seq` order
     from `outbox`, then from `platform_outbox`;
  3. publish them pipelined on one connection, with the stored headers plus `Nats-Msg-Id`,
     `X-Tenant-Id` (from the row's `tenant_id`; tenant events only) and `Kelta-Outbox-Seq`;
  4. await the acks in order, each within `events.outbox.relay.ack-timeout-ms`;
  5. delete the acked prefix;
  6. commit.

  (Revised 2026-11-01.) The relay is a platform path: one `PlatformTx` reads every tenant's
  rows of the claimed partition, and it does not loop tenants (Q27). Its SQL is `kn_db::queue`'s
  and touches only the outbox tables. The two queues share `outbox_partition`. A partition key
  lives in one queue only, so per-key order holds, and the idle cost stays one claim per poll.

  A drain task keeps draining a partition until it is empty, then waits for a wake-up or the
  poll interval (`events.outbox.relay.poll-ms`). The poll is the relay's, not each task's: one
  idle task at a time takes it, and wakes the others when it finds rows (spec
  [ops/db-query-load-2](../ops/db-query-load-2.md) Part A, 2026-12-29). The relay transaction sets
  `idle_in_transaction_session_timeout` (`events.outbox.relay.idle-in-transaction-timeout-ms`) and
  spec 02's platform `statement_timeout`. Drain tasks and consumer loops are critical
  background tasks (spec 01 C18): one that ends starts a graceful shutdown with exit `1`. A
  publish error is not an end; it is retried inside the task.
- **Wake-up.** `commit` wakes the relay tasks of the same process. Rows written by other
  processes (another pod, `migrate`) are found by the poll. There is no `NOTIFY`
  in the business transaction and no `LISTEN` (C13).
- **Errors.** `MaxPayloadExceeded` is the only permanent error: the row moves to
  `outbox_dead` with the reason. Every other error (timeout, no responders, disconnect, no
  stream for the subject) rolls the iteration back and retries the partition after a backoff;
  it blocks only that partition (Q6).
- **De-duplication.** `Nats-Msg-Id` is the `eventId`. Every stream that takes outbox messages
  has a duplicate window of 2 minutes, or its max age if shorter (R13). A crash between the
  ack and the delete re-publishes inside the window, and the server drops the copy.
- **Ordering.** Messages with one partition key reach their stream in commit order. Nothing is
  promised across keys. The write path emits the event **after** the row write in the same
  transaction; the row lock is what makes `seq` order equal commit order for one record
  (spike j §4.4).
- **Retention.** Rows are deleted on ack. JetStream is the replay log; the outbox is a buffer
  that is near-empty in steady state. Dead rows (in either queue) stay until an operator runs
  `kn-core outbox dead replay <id>` or `kn-core outbox dead discard <id>`.

### Envelope contract

Every family except `kv` and `flow-publish` uses the reference envelope, serialized with the
keys in this order (golden in kn-protocol):

```json
{"eventId":"<uuid v7>","eventType":"record.updated","tenantId":"<uuid, or null>","correlationId":"<request id>","userId":"<acting principal's uuid, or null>","timestamp":"2026-10-31T12:00:00.123456Z","payload":{}}
```

- `tenantId` is `null` only on a platform event; a record event always has one (revised
  2026-11-01, C27).
- `userId` is `null` when no principal acts, never the literal `system` (revised 2026-11-01,
  C7, Q31).
- `timestamp` is RFC 3339 UTC with a `Z` and up to 9 fraction digits.
- `eventType` values: `record.created`, `record.updated`, `record.deleted` (kept),
  `kn.config.changed`, `kn.cache.invalidated` (new).

### Record-change payload contract (kept; review 2026-11-01: internal, Q32)

Keys, in order: `collectionName`, `recordId`, `changeType`, `data`, `previousData`,
`changedFields`, `containsMaskedFields`, `ownerScoped`, and `payloadOmitted` only when it is
`true`.

| changeType | `data` | `previousData` | `changedFields` |
|---|---|---|---|
| `CREATED` | the created record without server-only fields | `null` | `[]` |
| `UPDATED` | the record after the write without server-only fields | the record before the write without server-only fields | the written fields whose value changed, without `updatedAt` |
| `DELETED` | the record before the delete without server-only fields | `null` | `[]` |

**Slim rule.** When the serialized event is larger than the limit, `data` and `previousData`
are removed and `payloadOmitted: true` is added; consumers re-read the record by id. The limit
is `events.max-payload-bytes`; `0` means the server's `max_payload` minus 65 536 bytes, and
983 040 (1 MiB − 64 KiB) until the process has connected once. The rule runs at enqueue time
(C10).

### Headers contract

| Header | Value | On |
|---|---|---|
| `Nats-Msg-Id` | the `eventId` (for `kv`, a UUIDv7 made at enqueue) | every outbox message |
| `X-Tenant-Id` | the outbox row's tenant | every tenant event; absent on a platform event (revised 2026-11-01) |
| `Kelta-Outbox-Seq` | the outbox row's `seq`, decimal | every outbox message; internal (Q2; review 2026-11-01) |
| `traceparent`, `tracestate` | the writing request's trace context | when a trace is active |
| `Kelta-Message-Key` | `<tenantId>:<collectionId>` | `flow-publish` only (R24) |

### Streams contract

Declared in `kn-nats` (one list), provisioned by the `kn-core migrate` step `provision-streams`
(it runs before spec 03's `load-core-metadata-package`). The step creates a missing stream and
updates the mutable fields of an existing one (subjects, max age, duplicate window); a
mismatch in an immutable field (storage, retention) fails the step with the stream name and
both values. `serve` creates nothing: at startup it checks that every declared stream exists
with its declared subjects and stays not ready until then (spec 01 C10).

| Stream | Subjects | Max age | Duplicate window | Owner | Phase |
|---|---|---|---|---|---|
| `KELTA_RECORDS` | `kelta.record.changed.>` | 24 h | 2 min | this slice | 1 |
| `KN_CONFIG` | `kn.config.>` | 24 h (Q9) | 2 min | this slice | 1 |
| `KN_INVAL` | `kn.inval.>` | 5 min (Q9) | 2 min | this slice | 1 (first user 09b/10) |
| `KELTA_TRIGGERS` | `kelta.trigger.>` | — | — | dropped (spec p3/09 C4) | — |
| `KELTA_EVENTS` | `kelta.event.>` | 24 h | 2 min | flow slice | 3 |
| `KELTA_AVAILABILITY` | `kelta.availability.>` | 1 h | 2 min | kn-alerting module | 6 |
| `KELTA_VIDEO_SESSION` | `kelta.video.session.>` | 24 h | 2 min | kn-telehealth module | 6 |
| `KELTA_CHAT` | `kelta.chat.message.>`, `kelta.chat.conversation.>` | 24 h | 2 min | kn-telehealth module | 6 (Q13) |
| KV bucket streams | `$KV.<bucket>.>` | per bucket | per bucket | slice 09b | 1 |
| `KN_REVOCATIONS` (KV) | `$KV.KN_REVOCATIONS.>` | 86520 s, fixed in code (no setting; `provision-streams` and `streams sync` set a differing value back) | 2 min | slice 09b (X4) | 1 |

A later slice or module adds its streams to the same declaration mechanism; its
`provision-streams` runs in its own migrate job.

(Revised 2026-11-01, Q33.) A declaration names the stream, its subject patterns and, for each
pattern, its tenancy: `envelope` (tenant events, platform events, or both) or `ingest` (no
envelope; the tenant is the subject token the declaration names). The consumers' tenant check
reads it. The max age and duplicate window in the table are the seeded defaults of the platform
settings `events.stream.<slug>.max-age-ms` and `events.stream.<slug>.duplicate-window-ms`.
(review 2026-11-01) `<slug>` is the stream name in lower case with `-` for `_`
(`events.stream.kelta-records.max-age-ms`). A module's streams take the same two keys in the
module's own setting namespace.
`provision-streams` applies the current values, and `kn-core streams sync` runs it alone, so an
operator change takes effect without a deploy. A duplicate window below 2 minutes (or below the
max age, when that is shorter) is refused (R13, C2).

### Consumer contract

- **Broadcast consumer** (`kn_nats::broadcast`): an ordered consumer on a stream with a subject
  filter, starting at "new", with an idle heartbeat of `events.broadcast.idle-heartbeat-ms`.
  - Start: the caller subscribes, then loads its state, then runs the handler; messages that
    arrive during the load are buffered and handed over after it (spec 03 Startup).
  - It recreates itself from the last delivered stream sequence + 1 when the connection
    reconnects, when two heartbeats are missed, or when the consumer sequence skips. After a
    recreate the handler first receives a `reloaded` delivery, then the messages after the
    last one it saw.
  - It never uses a core NATS subscription on a stream subject (spike h: re-published
    duplicates reach core subscribers).
- **Work consumer** (`kn_nats::work`): a durable pull consumer, explicit ack, one per consumer
  group. Built by the first slice that has a work consumer, from this contract (Q11, revised
  2026-11-01).
  - A new durable starts at "new". An existing one keeps its position; a config change
    updates it in place.
  - The handler runs under `events.consumer.handler-timeout-ms`, which must be below the ack
    wait. Success acks. A handler error or timeout naks with the delay of the consumer's
    backoff list (default: `events.consumer.nak-delay-ms` every time).
  - The last allowed delivery (`events.consumer.max-deliver`) that fails writes an
    `event_dead_letter` row, increments `kn.events.consumer.dead_lettered`, and acks.
  - Handlers must be idempotent by `eventId`; state-applying handlers use the stale filter.
- **Tenant check** (revised 2026-11-01). Both consumer kinds check each message against the
  tenancy its stream declaration gives the subject (Q33):
  - `envelope` subjects (`kelta.record.changed.>`, `kn.>`): `X-Tenant-Id` and the envelope
    `tenantId` must be equal (a tenant event), or both absent on a pattern declared to take
    platform events (`kn.config.*.changed`, `kn.inval.>`). Anything else (a mismatch, one side
    only, or no tenant on a tenant-only pattern such as `kelta.record.changed.>`) is acked,
    discarded and counted.
  - `ingest` subjects (`kelta.trigger.>`, `kelta.availability.event.>`) carry no envelope; their
    tenant is the subject token the declaration names (the third, as today).
- **Stale filter** (`kn_nats::StaleFilter`): remembers the highest `Kelta-Outbox-Seq` seen per
  (collection, recordId) for at most `events.stale-filter.max-records` records (revised
  2026-11-01, Q33) and drops a message with a lower one.

### `ConfigChanged` transport contract (what this slice gives spec 03)

- Spec 03 emits; this slice transports. Spec 03 stage 12 calls `core_events::emit_config_changed`
  (built on `kn_outbox::enqueue`) and `core_outbox::emit_record_changed` in the write's
  transaction, then `kn_outbox::commit`, then `local_echo(receipt)` for the writing process.
- The payload is spec 03's `ConfigChanged`, which no longer repeats the envelope's fields
  (Q20; review 2026-11-01): `{collection, recordId, change, version, changedFields, parents}`,
  inside a `PlatformEvent` with `eventType` `kn.config.changed`.
- (Revised 2026-11-01.) A write to a tenant's config rows emits a tenant event on
  `kn.config.<collection>.changed.<tenantId>`; a write to a platform resource (for example
  spec 04's platform and tier values) emits one platform event on
  `kn.config.<resource>.changed` (C27, Q28; review 2026-11-01). There is one `ConfigChanged`
  type for both, and a subscriber uses `kn.config.<resource>.>`. Nothing is emitted under a
  system tenant.
- `ConfigDelivery` is made only by the broadcast dispatcher (for a received message, including
  `reloaded`) and by `local_echo(&OutboxReceipt)`. The local echo and the later NATS delivery
  carry the same `eventId`, so a registry's seen-set applies the change once inside the
  duplicate window; after the window a second apply must be harmless, because `apply`
  re-reads or upserts by id.
- Spec 03 Q13's split stands, with Q24's home (review 2026-11-01): this slice owns transport,
  streams, the dispatcher's recreate, the `reloaded` signal and the `kn_nats::config` types;
  spec 03 owns emission and the registry rule its handlers follow.
- Budget: commit to every process's handler within 1 s at p99 (spec 04). Spike j measured the
  outbox-to-stream half (p99 4.1–4.6 ms at 1k writes/s); the consumer half is measured by this
  slice's integration test (Q26).

### Settings

Until slice 04 lands, the defaults below are compiled in (as spec 02 does for `db.*`). Slice 04
then seeds these definitions, all platform scope and exposure `platform` (spec 04 Seeded
definitions and A.8; review 2026-11-01).

| Key | Default | Meaning |
|---|---|---|
| `events.max-payload-bytes` | 0 | slim limit; 0 = server `max_payload` − 65 536 (Q23) |
| `events.outbox.relay.tasks` | 4 | drain tasks per process |
| `events.outbox.relay.batch-size` | 500 | rows per drain iteration |
| `events.outbox.relay.poll-ms` | 100 | poll fallback (Q8) |
| `events.outbox.relay.ack-timeout-ms` | 5000 | per publish ack |
| `events.outbox.relay.idle-in-transaction-timeout-ms` | 15000 | relay transaction guard |
| `events.consumer.ack-wait-ms` | 30000 | work consumer ack wait (with the work consumer, Q11) |
| `events.consumer.handler-timeout-ms` | 25000 | must be below the ack wait (with the work consumer) |
| `events.consumer.max-deliver` | 5 | deliveries before the dead letter (with the work consumer) |
| `events.consumer.nak-delay-ms` | 2000 | default redelivery delay (with the work consumer) |
| `events.broadcast.idle-heartbeat-ms` | 5000 | broadcast consumer heartbeat |
| `events.subscribe.retry-ms` | 5000 | retry of a failed subscribe at startup |
| `events.stale-filter.max-records` | 100000 | records a `StaleFilter` remembers (revised 2026-11-01, Q33) |
| `events.stream.<slug>.max-age-ms` | the declared max age | one per declared stream, `<slug>` as in Streams (revised 2026-11-01, Q33; review 2026-11-01) |
| `events.stream.<slug>.duplicate-window-ms` | the declared duplicate window | one per declared stream; at least 2 min or the max age (revised 2026-11-01, Q33; review 2026-11-01) |

(review 2026-11-01) The relay keys were `outbox.relay.*` in the first draft; they sit under
`events.` with every other key of this slice. The stream names and subjects are code, not
settings (Q33). The partition count is not a setting either: it is the row count of
`outbox_partition`, changed only by a migration (Q3).

### Metrics contract (OpenTelemetry)

- `kn.outbox.depth` (gauge, per queue and partition; revised 2026-11-01),
  `kn.outbox.oldest_age_seconds` (gauge, per queue),
  `kn.outbox.lag_seconds` (histogram, commit to ack), `kn.outbox.published`,
  `kn.outbox.duplicates` (acks flagged duplicate), `kn.outbox.transient_errors`,
  `kn.outbox.dead_letters` (counters).
- `kn.events.consumer.lag` (gauge, per durable), `kn.events.consumer.processed`,
  `kn.events.consumer.failed`, `kn.events.consumer.dead_lettered`,
  `kn.events.consumer.discarded` (tenant check), `kn.events.consumer.reloaded` (counters),
  `kn.events.consumer.latency_seconds` (histogram).
- Alerts shipped with the deploy templates: `outbox_dead` or `platform_outbox_dead` non-empty,
  `event_dead_letter` non-empty (with the work consumer), oldest row of either queue older than
  60 s, `pg_stat_activity.backend_xmin` age above 5 minutes (spike j §5; revised 2026-11-01).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Every committed create, update and delete of a record through the generic record path, in a user or a system collection, publishes exactly one event on `kelta.record.changed.<tenantId>.<collectionName>`, where `collectionName` is the collection's `name`. | `W/event/NatsRecordEventPublisher.java:30,38-46`; `QE:314-331,438-466,474-518` |
| R2 | A write that is refused (validation error, permission, conflict) or rolled back publishes nothing. | `QE:300-301` (validation throws before the storage write), `QE:711-744` (publish after commit when a transaction is active) |
| R3 | The envelope has the keys `eventId`, `eventType`, `tenantId`, `correlationId`, `userId`, `timestamp`, `payload`. `eventType` is `record.created`, `record.updated` or `record.deleted`; `timestamp` is an ISO-8601 UTC string; `eventId` is a UUID. | `EV/PlatformEvent.java:22-30`; `EV/EventFactory.java:55-67`; `QE:325,457,513` |
| R4 | The payload has the keys `collectionName`, `recordId`, `changeType` (`CREATED`, `UPDATED`, `DELETED`), `data`, `previousData`, `changedFields`, `containsMaskedFields`, `ownerScoped`; `payloadOmitted` appears only when it is `true`. | `EV/RecordChangedPayload.java:19-52`; `EV/ChangeType.java:8-23` |
| R5 | `CREATED`: `data` is the created record without server-only fields, `previousData` is `null`, `changedFields` is empty. | `QE:320-331`; `EV/RecordChangedPayload.java:77-81` |
| R6 | `UPDATED`: `data` is the record after the write (before-image merged with the written fields, after hooks), `previousData` is the full before-image, both without server-only fields; `changedFields` lists the written fields whose value changed, never `updatedAt`. | `QE:438-466,752-767`; `EV/RecordChangedPayload.java:86-92` |
| R7 | `DELETED`: `data` is the record before the delete without server-only fields, `previousData` is `null`, `changedFields` is empty. | `QE:500-518`; `EV/RecordChangedPayload.java:97-101` |
| R7a | Spec p2/21 R7, C6: encrypted fields leave `data` and `previousData` like server-only ones (`RecordWrite.withheld`). On `UPDATED` `changedFields` lists every supplied encrypted field, never compared, so an update of only such fields still emits; `CREATED` and `DELETED` keep it empty. | spec p2/21 |
| R8 | An update or delete that changes no row (unknown id) publishes nothing. | `QE:447` (`updated.ifPresent`), `QE:503-512` (`deleted` and pre-fetched data) |
| R9 | `containsMaskedFields` is `true` when the collection has a field with masking configured; `ownerScoped` is `true` when the collection is owner-scoped. Realtime consumers omit data for masked events and filter owner-scoped ones. | `QE:328-329`; `G/listener/RealtimeBridge.java:66,73` |
| R10 | An event larger than the limit is published slim: `data` and `previousData` removed, `payloadOmitted: true`. The default limit is the server's `max_payload` minus 64 KiB. Consumers re-read by id. | `NATS/NatsEventPublisher.java:65-68,158-185,230-245,252-266`; `NATS/NatsProperties.java:24-31`; `W/listener/SearchIndexListener.java:118-130`; `G/listener/RealtimeBridge.java:79-80,102-103` |
| R11 | Every event carries `Nats-Msg-Id` = `eventId` and `X-Tenant-Id` = `tenantId`, plus W3C trace context when a trace is active. | `NATS/NatsEventPublisher.java:62,187-193` |
| R12 | A consumer compares `X-Tenant-Id` with the body's `tenantId`; on a mismatch the message is acknowledged and discarded, never applied or retried. | `NATS/NatsSubscriptionManager.java:444-476` |
| R13 | `KELTA_RECORDS` holds `kelta.record.changed.>` for 24 h, with a duplicate window of the smaller of 2 minutes and the max age. | `NATS/JetStreamInitializer.java:43-45,101-104` |
| R14 | The other streams kept from today (review 2026-11-01: internal except `KELTA_AVAILABILITY`'s ingest subject, Q32) keep their names, subjects and max ages: `KELTA_EVENTS` 24 h (`KELTA_TRIGGERS` is dropped: spec p3/09 C4), `KELTA_AVAILABILITY` 1 h, `KELTA_VIDEO_SESSION` 24 h. Each is provisioned by the slice or module that owns it, through this slice's mechanism. | `NATS/JetStreamInitializer.java:51-53,63-65,79-81,85-87` |
| R15 | A broadcast subscription delivers every message to every running process of the service, starting from the subscription's start (no backlog replay). | `NATS/NatsSubscriptionManager.java:371-407` (`DeliverPolicy.New` at 377) |
| R16 | A work subscription delivers each message to one process of its group; it is acked after the handler succeeds; a failure is redelivered after a 2 s delay or the subscription's backoff list, up to 5 deliveries; the ack wait is 30 s. | `NATS/NatsSubscriptionManager.java:57-68,177-263,305-339`; `EV/EventSubscription.java:85-101,182` |
| R17 | A durable work consumer keeps its position across restarts and across a change of its configuration. | `NATS/NatsSubscriptionManager.java:265-303` |
| R18 | Streams exist before any subscription starts; a subscription that fails at startup is retried every 5 s until it succeeds. | `NATS/JetStreamInitializer.java:38-40`; `NATS/NatsSubscriptionManager.java:121-139,160-175` |
| R19 | The NATS connection reconnects forever, waiting 2 s between attempts. | `NATS/NatsConnectionManager.java:26-39` |
| R20 | Shutdown drains the subscriptions (up to 5 s), then the connection (up to 10 s), before the database closes. | `NATS/NatsSubscriptionManager.java:512-524`; `NATS/NatsConnectionManager.java:53-63`; spec 01 R14 |
| R21 | Each consumer reports its lag, processed and failed counts and handler latency. | `NATS/NatsSubscriptionManager.java:409-442,478-510` |
| R22 | A config write on one process reaches every other process of every service that caches it, without a restart, and the writing process sees its own write at once. | `W/listener/CollectionConfigEventPublisher.java:68-80,125-137`; `WSUB:129-199`; `GSUB:75-95` |
| R23 | A record change in a cached system collection evicts that collection's cache entry on every process. | `W/listener/SystemCollectionCacheInvalidationListener.java:46-71`; `WSUB:187` |
| R24 | The flow `PUBLISH_EVENT` step publishes to `kelta.event.<tenantId>.<topic>` a flat JSON body (no envelope) with `eventId`, `eventType` (default `workflow.custom.event`), `tenantId`, `collectionId`, `collectionName`, `recordId`, `workflowRuleId`, `timestamp`, `data` (when set) and `recordData`, headers `Nats-Msg-Id`, `X-Tenant-Id` and `Kelta-Message-Key` = `<tenantId>:<collectionId>`; a failed publish fails the step. Phase 3 builds it; this slice carries it. | `R/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration/handlers/PublishEventActionHandler.java:54,94-117`; `W/config/FlowConfig.java:276-297` |
| R25 | Ingest subjects take arbitrary JSON with no envelope, and the tenant comes from the subject: `kelta.trigger.<tenantId>.<topic>` and `kelta.availability.event.<tenantId>.<source>`. Phases 3 and 6 build the consumers; this slice's consumer must accept them. | `W/listener/NatsTriggerFlowListener.java:42`; `W/listener/AvailabilityEventListener.java:186-189` |
| R26 | Delivery to consumers is at least once; consumers de-duplicate by `eventId`, and the stream drops a re-publish with the same `Nats-Msg-Id` inside the duplicate window. | `NATS/NatsEventPublisher.java:187-193`; `NATS/JetStreamInitializer.java:101-104` |
| R27 | A tenant's events are published only under its own tenant token, so a consumer filtered to one tenant never sees another tenant's events. | `W/event/NatsRecordEventPublisher.java:38-46` |
| R28 | Sequential writes to one record (each sent after the previous one answered) appear on the stream in write order. Today this holds per process and is best effort across processes; C4 makes it a guarantee. | `QE:711-744` (publish issued before the response returns) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Every event is written to the outbox in the write's transaction and relayed after commit. A committed write's event is never lost (process crash, NATS outage, overload); a rolled-back write's event is never published. | yes: no lost events | Today the publish happens after commit, outside the transaction, and is lost on a crash, a full in-flight queue or a failed async publish (§4; spike j). `ROADMAP.md` rule 8. |
| C2 | Exactly once in the stream: `Nats-Msg-Id` = `eventId` and a duplicate window longer than the worst re-publish delay. Consumers still de-duplicate by `eventId`. | yes: no duplicate messages | Spike j §3: zero lost and zero duplicated across 32 relay kills, 110 ack-to-delete exits, writer and NATS kills. |
| C3 | Writes never depend on NATS. While NATS is down, writes succeed and their events wait in the outbox; after recovery they are delivered in per-record order. The process stays ready meanwhile (spec 01 R3: readiness is one-way; R4 reports the outage only in `/actuator/health`). | yes | Today writes succeed but their events are dropped once the client's buffer or the in-flight cap is full. |
| C4 | Per-record order is guaranteed across processes: partition by (tenant, collection, recordId), one drainer per partition, publish in `seq` order. A new internal header `Kelta-Outbox-Seq` lets a Kelta consumer drop a stale event per record (Q2; review 2026-11-01). No order across records. | yes: order holds across pods (the header is internal) | Spike j §4. Today two pods writing one record can publish out of order. |
| C5 | Record events are emitted only by the write pipeline (slice 08), after the row write, for every write that changes a row, including writes from flows, imports and services that go through the engine. The five hand-built record events are gone; their writes go through the engine (§4). | yes: one shape for all record events | Ordering needs the event after the row lock. Today's hand-built events have other shapes (§4). |
| C6 | The tenant of the event, its subject and `X-Tenant-Id` come from the transaction's tenant, never from a record field and never a literal fallback. | no (except today's fallback case) | Rule 3. Today `QE:872-882` falls back to the literal `default`. |
| C7 | (Revised 2026-11-01.) `userId` is the acting principal's id: the authenticated user or the flow actor. It is `null` when no principal acts (platform work such as `migrate`), never the literal `system`: non-UUID ids do not exist (spec 02 C10, Q31). Today an update or delete event carries the record's creator, and an event with neither `createdBy` nor `updatedBy` carries `system`. | yes | Today `QE:887-893` reads `createdBy` before `updatedBy` and falls back to `"system"`. Flows started by such an event run as, and stamp, the wrong user (`W/listener/FlowEventListener.java:107,155`; `W/service/FlowActorResolver.java:56-58`). |
| C8 | `correlationId` is the request id of the writing request (the id error bodies carry as `meta.requestId`), or the flow execution's correlation id. Today it is always `null`. | yes | Tracing an event back to its request. |
| C9 | `eventId` is a UUIDv7 (time-ordered) instead of v4. | yes (still a UUID) | Same id rule as spec 03 C25; sortable dead-letter and log searches. |
| C10 | Oversize events: a record event over the limit is stored slim at enqueue time. Any other event over the limit, or a slim record event still over it, fails the write with `500 INTERNAL_ERROR` and rolls it back. | yes: such a write now fails instead of losing its event | Spike j decision 5. Today the event is logged and dropped. |
| C11 | No in-flight publish cap: today's `kelta.nats.max-inflight-publishes` (1000) has no successor (review 2026-11-01: no `events.publish.max-in-flight` setting). Each drain task has at most `events.outbox.relay.batch-size` unacked publishes, and back-pressure is the outbox depth, which is measured and alerted. This is not the payload limit: `events.max-payload-bytes` `0` means the server's `max_payload` minus 65 536 bytes, never "no limit" (Q23). | no | Today the 1000-permit semaphore drops events silently (`NATS/NatsEventPublisher.java:150-157`). |
| C12 | Only `MaxPayloadExceeded` is permanent and moves the row to `outbox_dead`; every other error retries and blocks only its partition. `kn-core outbox dead` (`list`, `replay`, `discard`) manages dead rows. | no | Spike j decision 6. |
| C13 | Relay tasks run in every `kn-core serve` process, are woken in-process by `commit`, and one idle task per relay polls every 100 ms for other rows (ops/db-query-load-2 A1). No `NOTIFY` in the business transaction, no `LISTEN`, no direct database URL. | no | `NOTIFY` in the transaction caps commits at about 850/s; `LISTEN` does not work through PgBouncer transaction mode (spike j decision 1). |
| C14 | Every relay step has a timeout: 5 s per publish ack, `idle_in_transaction_session_timeout` 15 s and the platform `statement_timeout` on the relay transaction; the outbox tables get per-table autovacuum settings; an alert watches `backend_xmin` age. | no | `ROADMAP.md` rule 5; spike j §5 (a held snapshot grew the outbox heap 84-fold). |
| C15 | Streams are provisioned by `kn-core migrate` (`provision-streams`), which creates or updates them to the declared configuration and fails on an immutable mismatch. `serve` creates nothing and is not ready until its streams exist. | no | Today every pod adds missing streams at start, never updates an existing one, and only logs a failure (`NATS/JetStreamInitializer.java:88-117`). |
| C16 | Config broadcast is one generic event per config write on `kn.config.<collection>.changed.<tenantId>` in stream `KN_CONFIG`. It replaces the 16 `kelta.config.*` families, `kelta.cerbos.policies.changed` and stream `KELTA_CONFIG`. No legacy mirror: these subjects are internal (Appendix A). | only to a reader of internal subjects | Spec 03 item 6; one handler per collection instead of one hand-written publisher per resource. |
| C17 | A broadcast consumer recreates itself after a reconnect, two missed heartbeats or a consumer-sequence skip, and its handler first receives a `reloaded` delivery. | no (a process no longer stays stale) | Today broadcast consumers are ephemeral push consumers without a heartbeat (§4); spike h #15 saw the async-nats ordered consumer return only after missed heartbeats. |
| C18 | Work consumers nak on a handler error or timeout instead of swallowing it; the handler timeout is below the ack wait; the last failed delivery goes to `event_dead_letter` with a metric; a new durable starts at "new". | yes: a transient failure is retried | Today handlers catch every exception and ack (`W/listener/FlowEventListener.java:166-169`, `W/listener/SearchIndexListener.java:109-111`), the last nak drops the message with a log line, and a new durable starts at "last". |
| C19 | `kn_nats::StaleFilter` lets a state-applying consumer drop an event older than one it already applied for the same record. | no | Two replicas of a work consumer can apply one record's events out of order today (search index). |
| C20 | (Revised 2026-11-01.) An envelope message whose `X-Tenant-Id` and `tenantId` are not equal is discarded and counted, like a mismatch (R12). Both may be absent only on a subject pattern declared to take platform events (C27); a tenant-only subject such as `kelta.record.changed.>` without `X-Tenant-Id` is discarded. The tenancy of each subject comes from its stream declaration (Q33). | no (for Kelta's own publishers) | Today a missing header is accepted and the body's tenant is trusted. |
| C21 | Cache invalidations (`kn.inval.<cache>.<key>`, stream `KN_INVAL`) and KV writes (`$KV.<bucket>.<key>`) go through the outbox. The mechanism ships here; slices 09b and 10 are its first users. | no | Spike h #6 and #15: a revocation or invalidation must not be lost or published for a rolled-back write. |
| C22 | Outbox and consumer metrics are OpenTelemetry instruments (names in §1) that actually count, with shipped alerts. | no | Today `kelta.nats.publish.success`, `.failure` and `.dropped` are registered and never incremented (`NATS/NatsEventPublisher.java:128-148`). Spike j decision 11. |
| C23 | Each process names its NATS connection after its binary. An optional credentials file and per-service publish and subscribe permissions are part of the deploy templates (Q12). | no | Today there is no NATS authentication in code; credentials can only come inside the URL (`NATS/NatsConnectionManager.java:26-39`). |
| C24 | (Revised 2026-11-01.) The outbox uses `kn_db::queue` in hold-in-transaction mode only, and its tables have only the columns that mode uses. The lease mode (jobs, bulk work, flow steps) and its columns are designed by the Phase 3 flow slice on its own queue tables, built with the same `kn_db::queue` code (Q10). | no | Spike j decisions 7 and 8 belong to the job families. |
| C25 | (Revised 2026-11-01.) `PlatformTx` code (`migrate`, platform services) enqueues through `enqueue_platform` with an explicit `EventScope` and a label; a `TenantTx` enqueues only for its own tenant (RLS `WITH CHECK`). `migrate` emits the same events an API write would: one tenant event per tenant whose rows it wrote, and one platform event per platform-table change (C27). (revised 2026-12-29, spec [ops/tenant-provisioning](../ops/tenant-provisioning.md) Part C) A tenant's creation is the exception: its package rows emit no events. | no | Spec 03 has `migrate` emit `ConfigChanged` under a `PlatformTx`; spike j allowed only `TenantTx` (Q21). |
| C26 | An `OutboxReceipt` exists only after the enqueuing transaction has committed, through `kn_outbox::commit`. | no | Spec 03's registry rule: `local_echo` must not compile for an uncommitted write. |
| C27 | (New 2026-11-01.) No event carries a system or sentinel tenant. A change to one tenant's rows is a tenant event of that tenant, so package content installed into every tenant emits one event per tenant. A change to a platform table is one platform event: `tenantId` `null`, no `X-Tenant-Id`, a subject without a tenant token (`kn.config.<resource>.changed`, the platform resource name; review 2026-11-01), stored in `platform_outbox`. There is one `ConfigChanged` type for tenant and platform events. Record events are always tenant events. | only to readers of internal subjects | Spec 02 C12 and Q9: no system tenant and no shared rows in storage. Today a change to a system-tenant row is published under that tenant or with no tenant at all (`W/listener/FieldConfigEventPublisher.java:116-140`; spec 03 C16). Q28. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Publish after commit outside the transaction (`afterCommit` + `publishAsync`, failures logged) | replaced by the outbox (C1) | `QE:711-744`; `NATS/NatsEventPublisher.java:201-223` |
| The in-flight publish semaphore and its silent drop | replaced by the outbox (C11) | `NATS/NatsEventPublisher.java:150-157` |
| Micrometer publish counters that are never incremented | reference bug; replaced (C22) | `NATS/NatsEventPublisher.java:128-148` against 150-224 |
| Hand-built record events with their own shapes (`eventType` `kelta.record.changed`, `data` null, `previousData` `{}`, `userId` null) | reference bug; one emitter (C5) | `W/service/MigrationExecutionService.java:252-260`; `W/service/ModuleServicePrincipalService.java:453-464`; `W/controller/GovernorLimitsController.java:263-283`; `W/controller/TenantDomainController.java:255-278`; `W/runner/BaselineIdentityProviderReconciler.java:150-166` |
| The `kelta.worker.assignment.changed.*` subscription | dead: nothing publishes it (inventory `core.events.worker-assignment`, drop) | `GSUB:79` |
| Config subjects nothing subscribes to: `kelta.config.api-spec.changed`, `.page.changed`, `.environment.changed`, `.promotion.executed` | dead; `kn.config.*` covers a future consumer | inventory row `core.events.config-broadcast` findings |
| One payload record and one publisher class per config resource (about 20 publishers) | replaced by one `ConfigChanged` (C16) | Appendix A |
| Stream `KELTA_CONFIG` and its `kelta.cerbos.>`, `kelta.worker.>`, `kelta.data.>` subjects | replaced by `KN_CONFIG`; `kelta.data.export.completed` moves with its module | `NATS/JetStreamInitializer.java:46-48` |
| Stream `KELTA_PRESENCE` | dropped: presence is ephemeral and moves to core NATS (`kn.presence.<tenantId>`) in the edge slice (Phase 2), as Appendix A rows 23 and 31 say (follow-up 2026-11-01) | `NATS/JetStreamInitializer.java:56-58`; `G/websocket/PresenceService.java:218-230` |
| Add-if-absent stream creation in every pod at start | replaced by migrate provisioning (C15) | `NATS/JetStreamInitializer.java:93-117` |
| `DeliverPolicy.Last` for a new durable | reference bug: a new durable re-processes one old message | `NATS/NatsSubscriptionManager.java:184` |
| The `queueGroup` string on a subscription | unused by the pull consumer, whose durable name is the subscription name | `EV/EventSubscription.java:30,138-182`; `NATS/NatsSubscriptionManager.java:177-240` |
| Swallow-and-ack in queue handlers | reference bug (C18) | `W/listener/FlowEventListener.java:166-169`; `W/listener/SearchIndexListener.java:109-111` |
| The literal `default` tenant fallback | reference bug (C6) | `QE:872-882` |
| `userId` from `createdBy` before `updatedBy`, and the literal `system` when neither is set (revised 2026-11-01) | reference bug; non-UUID id (C7) | `QE:887-893` |
| `kelta.nats.max-inflight-publishes`, `kelta.nats.connection-name` | no in-flight cap (C11); connection named after the binary (C23) | `NATS/NatsProperties.java:16-22` |
| `NatsHealthIndicator` | NATS health is spec 01 R4 | spec 01 |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

**Review decisions (2026-11-01).** Every recommendation below is accepted, amended by these
decisions of the cross-check of specs 03–05. The body above already follows them.

- **Platform events.** One `ConfigChanged` type. A platform-resource change is a platform event
  on `kn.config.<resource>.changed` (C27); tenant events stay on
  `kn.config.<resource>.changed.<tenantId>`; subscribers use `kn.config.<resource>.>`. Specs 03
  and 04 follow this.
- **Outbox settings.** `outbox.relay.*` is renamed `events.outbox.relay.*`; spec 04 seeds every
  Phase 1 key; `events.publish.max-in-flight` is dropped (C11, Q22, Q23).
- **Registry home.** Q24 is adopted: `kn_nats::config` owns `ConfigChanged`, `ConfigRegistry`,
  `ConfigDelivery`, the dispatcher and `local_echo`.
- **Payload.** Q20's `{collection, recordId, change, version, changedFields, parents}`; spec 03
  now defines it so.
- **Stream keys.** `events.stream.<slug>.*` with a lower-case slug; a module's streams use the
  module's own namespace (Streams, Q33).
- **Test location.** Kelta Next tests live in `acceptance/platform/` (§6).
- **Cross-slice tests.** Rows that need slice 03, 04, 07 or 08 stay here, marked "runs when
  … lands" (§6).
- **kn-identity.** kn-identity writes no core table, the outbox included, until slice 09a
  decides (Q4, Q8, Q12, Q17).
- **Partition count.** P is read from `outbox_partition` at startup; a mismatch refuses to
  start; no second constant (Q3).
- **`event_dead_letter`.** Split by spec p2/11, which built it (Q30): `event_dead_letter` for tenant
  events, `platform_event_dead_letter` for platform events and any message whose tenant cannot be
  trusted.
- **No new public NATS subject.** `kelta.record.changed.>`, `kelta.event.>`, `kelta.trigger.>`
  and `Kelta-Outbox-Seq` are internal, with their names kept. The contract keeps realtime
  record-change events to clients and `kelta.availability.event.*` (Terms, Q2, Q32, §7,
  Appendix A).
- **Agent guide rule 4.** Now reads: "Cross-tenant work loops tenants, one `TenantTx` each;
  only platform infrastructure (`migrate`, the outbox relay) runs across tenants in one
  labelled `PlatformTx`" (Q27).
- **Spec 02 follow-ups.** Stated in §8; spec 02's text is the p1/02 build session's.

**Revised 2026-11-01** for spec 02's new database and schema conventions (accepted by Craig
that day) and for his principles of the same day (simpler design where it does the same job;
data, not hardcoded values): Q4, Q5, Q9, Q10, Q11 and Q21 are updated in place; Q27–Q33 are
new.

- **Q1. Slice order: build 05 before 03 and 04.** Spec 03 Q1 asks for it: 03's stage 12 and
  registry rule import 05's types (`OutboxReceipt`, `ConfigDelivery`), and its cross-process
  drafts need the relay. Spec 04 depends on both (its Q16). This slice needs nothing from 03
  or 04: its tunables are compiled defaults until 04 seeds them (as spec 02's are), and
  `ConfigChanged` emission is 03's. *Recommendation:* order 01 → 02 → 05 → 03 → 04; row 03
  depends on "02, 05", row 04 on "03, 05" (row 07 already lists 05). The README is not
  changed by this draft; Craig edits it after review. This also fixes M10 (03 and 04 rows lack
  05). (review 2026-11-01) Done in the README.
- **Q2. Is `Kelta-Outbox-Seq` part of the public contract?** *Recommendation* (first draft):
  yes, documented as an opaque integer header that increases with commit order for one record.
  *Decided* (review 2026-11-01): no. It is an internal header, like the subject it rides on
  (Q32). Kelta's own consumers use it through `StaleFilter` (C19); it is documented in the
  internal AsyncAPI file, with the same rule: compare two values for the same record only.
- **Q3. Partition count.** *Recommendation* (first draft): a constant `P = 16` in `kn-outbox`,
  with the partition rows created by the outbox migration. Not a runtime setting: two
  processes with different P would put one record into two partitions and break C4.
  *Decided* (review 2026-11-01): the `outbox_partition` rows are the only source. The outbox
  migration inserts 16. Each process reads P once at startup and refuses to start when the
  rows are not exactly `0` to `P - 1`; there is no second constant to drift. A change is a
  migration that refuses to run unless both queues are empty, with all writers stopped.
- **Q4. Where relays run, and kn-identity.** *Recommendation:* every `kn-core serve` process
  runs 4 drain tasks (all-in-one and split). No separate relay deployment in Phase 1. The
  first draft also had kn-identity embed `kn-outbox` for its revocation writes, on core's
  tables or on its own database. *Decided* (review 2026-11-01): defer to slice 09a. Until 09a
  decides how kn-identity reaches core's data, kn-identity writes no core table, the outbox
  included, and runs no relay; spec 04 states the same rule for settings.
  (spec 09b build 2026-11-01, its X3) Decided by spec 09b as O2: kn-identity runs its own
  outbox, spec 05's queue tables in schema `identity`, and its own relay, through `kn-outbox`'s
  queue schema parameter (`QueueSchema::named`, kn-sdk-rust `v0.11.0`). It still writes no core
  table. A module may hold the same queue tables in its own schema; its relay publishes only the
  subjects its NATS permissions allow (kn-identity: `$KV.KN_REVOCATIONS.j.>`).
- **Q5. One outbox for every family.** *Recommendation:* yes. One outbox, one relay, one set of
  metrics; the record and config events of one write share a partition and keep their order;
  spike j decision 10 found the mechanism subject-agnostic. (Revised 2026-11-01.) The outbox is
  two queues on shared partitions, a tenant queue and a platform queue (C27, Q28), because a
  tenant table cannot hold a row without a tenant.
- **Q6. Which publish errors are permanent.** *Recommendation:* only `MaxPayloadExceeded`.
  "No stream matches the subject" is a deploy error (a missing stream): retry and alert on
  oldest-row age rather than dead-letter, so nothing is lost while it is fixed.
- **Q7. The `userId` fix (C7).** *Recommendation:* fix it here. Do not write any acceptance
  test that pins today's creator-as-actor behavior. Report it to today's Kelta as a separate
  fix, since flows started from an update or delete run as the record's creator.
- **Q8. Poll fallback.** *Recommendation:* 100 ms. The in-process wake covers writes in the
  same process; the poll covers `migrate` and other pods. Idle cost: 10 claim
  queries per second per relay (ops/db-query-load-2 A1; it was per task, 40 per process). Spike j: 250 ms fails the lag target when
  wakes are lost, 20 ms costs 50 queries per second per task. The in-process wake was not
  measured in spike j; this slice's lag test measures it.
- **Q9. Retention of `KN_CONFIG` and `KN_INVAL`.** Broadcast consumers start at "new" and
  reload after a gap, so retention serves debugging and the duplicate window only.
  *Recommendation:* `KN_CONFIG` 24 h (today `KELTA_CONFIG` keeps 7 d), `KN_INVAL` 5 min.
  (Revised 2026-11-01.) These become the seeded defaults of the per-stream settings (Q33).
- **Q10. Job-queue families (spike j decisions 7 and 8).** *Recommendation:* defer to the
  Phase 3 flow-engine slice: lease length, heartbeat, whether a killed worker's expired lease
  counts as an attempt, and the handler timeout. Phase 1 ships only the hold-in-transaction
  mode the outbox uses. (Revised 2026-11-01.) The lease columns come with those queues: the
  outbox tables do not carry them.
- **Q11. Work consumers and `event_dead_letter` in Phase 1.** *Built by spec p2/11, the first user
  (`kn_nats::work`, `kn-core-audit-writer`).* No Phase 1 slice has a work
  consumer (search is Phase 2, flows Phase 3). *Recommendation (revised 2026-11-01):* build
  the work consumer, `event_dead_letter`, the `events.consumer.*` settings and their tests with
  their first user, the Phase 2 search slice, from the contract in this spec. Spec 02 brings
  each table with the slice that first uses it (its C9 and Q7), and a consumer with no handler
  could be tested only against a test double. This slice keeps what Phase 1 uses: the
  connection, envelope, streams, broadcast consumer, stale filter and outbox (slices 03, 04,
  09b and 10). The first draft shipped the work consumer here; R16, R17 and C18 stay in this
  spec as its contract.
- **Q12. NATS authentication and permissions.** Security-relevant. *Recommendation:* add an
  optional bootstrap variable `NATS_CREDS_FILE` to spec 01's table (a spec 01 change, M9) and
  ship a deploy template with per-service permissions: kn-core publishes
  `kelta.record.changed.>`, `kn.>` and `$KV.>`; kn-edge only subscribes; external pollers may
  publish only to their ingest subjects. (review 2026-11-01) kn-identity's permissions follow
  slice 09a (Q4). The reviewer bot reviews the template.
- **Q13. Module-owned subjects.** `kelta.data.export.completed` and `kelta.video.session.>` have
  no platform subscriber, `KELTA_CHAT` feeds only the gateway. *Recommendation:* each module
  keeps today's subject names and streams until usage evidence shows no external consumer;
  the module's slice decides, not this one.
- **Q14. Fixes in today's Kelta.** *Recommendation:* file separate issues for the reference
  findings that are cheap to fix there: the actor in update and delete events, swallow-and-ack
  in queue handlers, the unused publish counters, and the stream update at start. The lost
  event itself has no cheap fix without an outbox.
- **Q15. Inventory corrections.** *Recommendation:* in `inventory/sources/nats-subjects.json`,
  `kelta.availability.matched` is an `eventType` on `kelta.trigger.<tenantId>.availability`, so
  its stream is `KELTA_TRIGGERS`, not `KELTA_AVAILABILITY`. Add a `disposition` field to each
  of the 35 items from Appendix A, and move the module-owned subjects to their module rows.
  (follow-up 2026-11-01) The generated file gets no `disposition` field, because the next
  regeneration would wipe it; Appendix A already records each subject's disposition.
- **Q16. Writes outside the engine.** Some services write rows with direct SQL (for example
  login timestamps and token tables); today those writes emit no event. *Recommendation:* keep
  that. A slice whose direct write has a consumer must call `core_outbox::emit_record_changed`
  itself and list it in its spec.
- **Q17. Repos for this slice.** The README row says kn-core, but kn-edge needs the consumers
  (and kn-identity may need the outbox, once slice 09a decides, Q4; review 2026-11-01).
  *Recommendation:* `kn-outbox` and `kn-nats` live in kn-sdk-rust (next to `kn-db`),
  `core-outbox` and `core-events` in kn-core; the row's repo column becomes "kn-sdk-rust,
  kn-core".
- **Q18. Lost-event check by phase.** `ROADMAP.md` says the check proves "the flow and search
  index still see the change". *Recommendation:* the Phase 1 check proves the stream (exactly
  one event per committed write, none for an uncommitted one); the search assertion turns on
  at Phase 2 and the flow assertion at Phase 3, in the same draft.

### Mismatches with specs 03 and 04

- **Q19 (M1). Spec 03 needs an `OutboxReceipt` from the commit; spec 02's `commit()` returns
  nothing.** *Recommendation:* `kn_outbox::commit(tx, pending)` wraps `commit()` and returns
  the receipts. kn-db adds `TenantTx::id()` and `PlatformTx::id()` (a per-process counter) so
  `commit` can refuse a pending receipt from another transaction. Spec 02 gets a one-line
  addition.
- **Q20 (M2). Spec 03's `ConfigChanged` payload repeats envelope fields** (`eventId`,
  `tenantId`, `userId`, `correlationId`, `occurredAt`). *Recommendation:* every event uses the
  one `PlatformEvent` envelope (one parser for consumers); spec 03's schema keeps
  `collection`, `recordId`, `change`, `version`, `changedFields`, `parents`, and `occurredAt`
  becomes the envelope's `timestamp`.
- **Q21 (M3). Spec 03 has `migrate` emit `ConfigChanged` under a `PlatformTx`; spike j's
  enqueue takes only a `TenantTx`.** *Recommendation (revised 2026-11-01):* `enqueue_platform`
  with an explicit `EventScope` and a label (C25). There are no shared rows and no system
  tenant (spec 02 C12): `migrate` enqueues one tenant event per tenant whose rows it wrote (a
  package installed into every tenant emits one event per tenant) and one platform event per
  platform-table change (C27, Q28).
- **Q22 (M4). Spec 04 Appendix A keeps `events.publish.max-in-flight` (default 1000).** This
  slice has no in-flight cap (C11). *Recommendation:* drop the key from spec 04; the relay's
  `events.outbox.relay.batch-size` bounds unacked publishes per task. (review 2026-11-01) Done
  in spec 04 (A.5, A.8).
- **Q23 (M5). Spec 04 Appendix A describes `events.max-payload-bytes` 0 as "no cap".** In the
  reference 0 means the server's `max_payload` minus 64 KiB (`NATS/NatsProperties.java:24-31`).
  *Recommendation:* keep the reference meaning and fix spec 04's wording. (review 2026-11-01)
  Done in spec 04 (A.5, Seeded definitions) and in C11 here.
- **Q24 (M6). Where the registry types and the dispatcher live.** Spec 03 puts `ConfigRegistry`,
  `ConfigDelivery` and the dispatcher in kn-core `core-events`; spec 04 Q21 puts them in a
  kn-sdk-rust crate `kn-config-events`, because kn-edge and kn-identity hold registries too.
  *Recommendation:* they live in kn-sdk-rust `kn-nats` (module `config`), `local_echo` and
  `emit_config_changed` live in kn-core `core-events`, and `core-events` re-exports the registry
  types, so spec 03's names `core_events::{ConfigChanged, ConfigRegistry, ConfigDelivery,
  OutboxReceipt, local_echo}` still resolve. *Decided* (review 2026-11-01): `kn_nats::config`
  owns `ConfigChanged`, `ConfigRegistry`, `ConfigDelivery`, the dispatcher and `local_echo`,
  because `ConfigDelivery` has no public constructor and only that module may make one;
  `core-events` keeps `emit_config_changed` and re-exports the rest, and spec 03's names still
  resolve. Crate graph: `local_echo(&OutboxReceipt)` makes kn-nats depend on kn-outbox, and
  kn-outbox's relay publishes through kn-nats. The implementer breaks that cycle without
  changing these paths: for example, the relay's publish goes through a small trait that kn-nats
  implements, or `OutboxReceipt` moves to a crate both depend on.
- **Q25 (M8). `ROADMAP.md` says the outbox is "woken by LISTEN/NOTIFY"** and puts
  `core-outbox` and `core-events` in kn-core only. *Recommendation:* change it to "woken in
  process after commit, with a poll fallback" and add `kn-outbox` and `kn-nats` to the
  kn-sdk-rust crate list. Craig edits the ROADMAP after review.
- **Q26 (M11). Spec 04's 1 s propagation budget is end to end;** only the outbox-to-stream half
  is measured. *Recommendation:* this slice's integration test measures commit to handler on a
  second process (p99 at 1k config writes per second over 60 s) and fails above 1 s; the
  number goes into this spec when it is built. (build 2026-11-01) Measured by
  `core_events::it::config_propagation_p99_under_one_second`: p99 6.7 ms at 1000 config writes
  per second, 60 000 events over 60 s, on a developer machine.

### New database and Craig's principles (added 2026-11-01)

- **Q27. The relay reads every tenant's rows through one `PlatformTx`; it does not loop
  tenants.** Agent guide rule 4 says cross-tenant work loops tenants explicitly; spec 02 R8
  lets platform paths see every tenant's rows. *Recommendation:* `PlatformTx`. The relay is a
  platform path over a queue: it reads only the outbox tables, never reads tenant data, and
  never interprets a payload. Its unit of work is a partition, which mixes tenants. A tenant
  loop would multiply the idle claim queries by the tenant count and make one tenant's backlog
  wait for every other tenant's turn. Isolation still holds where it matters: a `TenantTx`
  writes only its own tenant's rows (`WITH CHECK`), and the relay takes `X-Tenant-Id` from the
  row's `tenant_id`. If Craig agrees, rule 4's wording could say "cross-tenant work on tenant
  data" (a guide edit after review). (review 2026-11-01) Done: rule 4 now reads "Cross-tenant
  work loops tenants, one `TenantTx` each; only platform infrastructure (`migrate`, the outbox
  relay) runs across tenants in one labelled `PlatformTx`".
- **Q28. Events with no tenant.** Spec 02 removes the system tenant (its C12), so a change to a
  platform table, such as spec 04's platform and tier values, has no tenant to publish under.
  Options: (a) one platform event with no tenant; (b) one event per tenant. *Recommendation:*
  (a), as C27: `tenantId` `null`, no `X-Tenant-Id`, a subject with no tenant token
  (`kn.config.<resource>.changed`; `kn.inval.<cache>.<key>` already has none), stored in
  `platform_outbox`, a platform table that only a `PlatformTx` writes. The two queues share
  `outbox_partition`, so the relay's idle cost stays one claim per poll. (b) would write one
  row per tenant for one change, and every process would apply the same change once per
  tenant. Changes to a tenant's own rows stay tenant events, one per tenant, including package
  content installed into every tenant (C25). Knock-on: spec 03's subject rule ("a system-tenant
  row carries the system tenant id") and spec 04's `<system tenant id>` subjects take this form.
  (review 2026-11-01) Done in specs 03 and 04, which drop spec 04's separate
  `PlatformConfigChanged`.
- **Q29. The queue tables' primary key.** Spec 02 convention 1 makes every primary key `uuid`,
  so `check_catalog` would fail `(partition, seq)`, `seq` (the `_dead` tables) and `partition`
  (`outbox_partition`). Spike j built the queue on `(partition, seq)` as the only index:
  insert and delete touch one B-tree, and `seq` gives commit order within a partition. A `uuid`
  key would add a second index to every insert and delete on the busiest table.
  *Recommendation:* keep the queue keys. Every message row still has a `uuid` `id` (the message
  id). `check_catalog` accepts the exception only for the tables `kn_db::queue` declares (an
  explicit list exported by the crate, not a name pattern). Spec 02 gets a one-line exception.
- **Q30. `event_dead_letter` is a platform table.** *Decided by spec p2/11:* split, a tenant table and
  `platform_event_dead_letter`. *Recommendation* (first draft): yes.
  *Decided* (review 2026-11-01): not decided here. The Phase 2 slice that builds the first
  work consumer decides its tenancy, likely split like `outbox` and `platform_outbox` (a tenant
  table for tenant events, a platform table for platform events). The first draft's case for
  one platform table, kept as input for that slice:
  - Only platform paths touch it: the consumer runtime writes it, operators list, replay and
    discard. It holds platform events as well as tenant events.
  - With no foreign key to `tenant`, a dead-letter write never fails on a deleted tenant, and
    a dead letter never blocks a tenant's deletion. The deletion job removes the tenant's rows
    by `headers->>'X-Tenant-Id'`.
  - The tenant stays visible in the stored headers.
  - A later slice that shows dead letters to tenant admins adds its own tenant table, as
    today's `module_event_dead_letter` does for module delivery.
  - `outbox_dead` stays a tenant table: its rows are one tenant's events that never left, and
    a replay moves them back to `outbox` unchanged.
- **Q31. `userId` when no principal acts.** Today an event whose record has neither
  `createdBy` nor `updatedBy` carries `"system"` (`QE:887-893`), a non-UUID id that spec 02 C10
  removes. *Recommendation:* `null` (C7). Consumers already see `null` from today's hand-built
  events (§4). A service principal with its own UUID would bring back a system user in
  storage.
- **Q32. No `@contract` tests in this slice.** The first draft marked 22 test-map rows "should
  pass" on today's stack. Under the contract gate (ROADMAP → Acceptance) only a test of a Guiding
  rule 1 item is `@contract`. This slice's three inventory rows are not `contract: true`. The
  contract items it serves have their own `@contract` tests in their own slices:
  `edge.realtime` (the realtime websocket, which carries record changes) and
  `alerting.availability-matcher` (the ingest subject, Phase 6). *Recommendation:* no test here
  is `@contract`, and every draft runs on Kelta Next only. `kelta.record.changed.>` keeps its name, stream, envelope
  and payload anyway: kn-edge's realtime bridge and module event delivery read them, and
  keeping them costs nothing. It joins the contract only if Craig adds it. *Decided* (review
  2026-11-01): no new public NATS subject. `kelta.record.changed.>`, `kelta.event.>`,
  `kelta.trigger.>` and the `Kelta-Outbox-Seq` header are internal, with their names kept. The
  contract keeps the realtime record-change events kn-edge sends to clients (`edge.realtime`)
  and the ingest subject `kelta.availability.event.*` (`alerting.availability-matcher`).
- **Q33. Values fixed in code that become data** (Craig, 2026-11-01: no hard coding where an
  operator or a tenant could want a value different). *Recommendation:*
  - Stream max age and duplicate window become platform settings,
    `events.stream.<slug>.max-age-ms` and `.duplicate-window-ms`, seeded from each
    declaration (Q9's values). (review 2026-11-01) `<slug>` is the stream name in lower case
    with `-` for `_` (`kelta-records`); a module's streams use keys in the module's own
    namespace. `provision-streams` applies them at `migrate`, and
    `kn-core streams sync` applies a change without a deploy. A duplicate window below
    2 minutes (or the max age) is refused. Stream names and subjects stay in code: they are
    what the code publishes and reads.
  - Each subject pattern's tenancy (`envelope`, with or without platform events, or `ingest`
    with its tenant token) is part of its stream declaration. The tenant check reads it, so a
    module adds an ingest subject without changing `kn-nats`.
  - The stale filter's capacity becomes `events.stale-filter.max-records` (default 100 000).
  - These stay code: the event families' subjects and envelope (the contract, or the code
    that emits them), and the tenant check itself (security). (review 2026-11-01) The
    partition count is migration data, the `outbox_partition` rows (Q3: every process must
    agree on it).

## 6. Test map

(build 2026-11-01) The black-box drafts are now `acceptance/platform/`
(kelta-io/kn-acceptance#6): `streams.spec.ts` passes; the others have not run yet. No
test here is `@contract` (Q32): every draft is a Kelta Next suite test in `acceptance/platform/` and runs on Kelta Next only (review 2026-11-01: not the reference `platform/`
folder, whose untagged tests are reference tests). The first draft's "should pass" and
"new-stack only" labels are gone from every row below. The drafts read NATS
directly, as an external consumer would (review 2026-11-01: the streams are internal, Q32), so
they need the NATS URL of the stack. On kn the HTTP parts need slices 06, 07, 08, 09a and 10, so
they first run at the Phase 1 gate. The drafts were written against the first draft and are
rewritten for this revision before review: their stack labels, the README's system-tenant note,
C7's `null` `userId`, C27's platform events. (review 2026-11-01) Rows that need another slice
stay here and say "runs when … lands": slice 03 (config emission, package apply), 04 (settings
propagation), 07 (collection and field writes) or 08 (the write pipeline and its record events).

Internal tests use spec 02's `sqlx::test` databases and a NATS server started by the test
harness (`nats-server -js` in a container: `kn_nats::testing::NatsServer`, one per test, or, since
2026-11-06, `SharedNats`: one container per host with 128 JetStream accounts, one leased per test
and emptied at the lease, so streams keep their real names; `Nats::connect` authenticates with a
`nats://user:password@host` URL's userinfo when there is no `NATS_CREDS_FILE`, which only the
test server uses). "Crash suite" is spike j's `run-suite.sh`
scenarios, ported into kn-sdk-rust `kn-outbox/tests/crash.rs` and run nightly.

| Rule | Test | Where |
|---|---|---|
| R1 | `record-events.spec.ts › create publishes one record.created event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R1 | `record-events.spec.ts › update publishes one record.updated event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R1 | `record-events.spec.ts › delete publishes one record.deleted event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R1 | `core_query::it::system_collection_write_emits_record_event` | kn-core integration (runs when 08 lands) |
| R2 | `record-events.spec.ts › refused writes publish nothing` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R2 | `kn_outbox::it::rollback_leaves_no_row` | kn-sdk-rust integration |
| R3 | `record-events.spec.ts › create publishes one record.created event` (envelope keys) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R3 | `core_outbox::tests::envelope_golden` (`insta` JSON snapshot) | kn-core unit |
| R4 | `record-events.spec.ts › create publishes one record.created event` (payload keys) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R4 | `core_outbox::tests::payload_omitted_only_when_true` | kn-core unit |
| R5 | `record-events.spec.ts › create publishes one record.created event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R5 | `core_outbox::tests::created_payload_without_server_only_fields` | kn-core unit |
| R6 | `record-events.spec.ts › update publishes one record.updated event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R6 | `core_outbox::tests::changed_fields_skip_updated_at` | kn-core unit |
| R7 | `record-events.spec.ts › delete publishes one record.deleted event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R8 | `record-events.spec.ts › refused writes publish nothing` (unknown id cases) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R9 | `record-events.spec.ts › create publishes one record.created event` (flags `false` on a plain collection) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R9 | `core_outbox::tests::masked_and_owner_scoped_flags` | kn-core unit |
| R10 | `record-events.spec.ts › an oversized record publishes a slim event` (`LARGE_EVENT=1`) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R10 | `core_outbox::tests::slim_over_limit`, `core_outbox::tests::limit_default_from_server_info` | kn-core unit |
| R11 | `record-events.spec.ts › create publishes one record.created event` (headers) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R11 | `kn_outbox::it::relay_sets_headers` | kn-sdk-rust integration |
| R12 | `kn_nats::consumer::tests::tenant_header_mismatch_is_discarded` | kn-sdk-rust unit |
| R13 | `streams.spec.ts › KELTA_RECORDS keeps its subjects, retention and duplicate window` | `acceptance/platform/` (passes; build 2026-11-01) |
| R14 | `streams.spec.ts › the other kept streams keep their names, subjects and retention` | `acceptance/platform/` (not yet run; on kn by `KN_PHASE`) |
| R15 | `kn_nats::it::broadcast_reaches_every_process` | kn-sdk-rust integration |
| R16 | `kn_nats::it::work_consumer_one_process_per_message`, `kn_nats::it::work_consumer_redelivers_after_nak` | kn-sdk-rust integration, with the first work consumer (Q11; revised 2026-11-01) |
| R17 | `kn_nats::it::durable_config_change_keeps_position` | kn-sdk-rust integration, with the first work consumer (Q11; revised 2026-11-01) |
| R18 | `kn_nats::it::subscribe_retries_until_stream_exists` | kn-sdk-rust integration |
| R19 | `kn_nats::it::reconnects_after_server_restart` | kn-sdk-rust integration |
| R20 | `kn_core::lifecycle::tests::shutdown_drains_nats_before_db` | kn-core unit (spec 01 harness) |
| R21 | `kn_nats::metrics::tests::consumer_instruments` | kn-sdk-rust unit |
| R22 | `acceptance-drafts/p1-03/kn/platform/config-broadcast.sh` (spec 03 R25–R27), `acceptance/platform/settings-propagation.sh` (build 2026-11-01: moved there by kelta-io/kn-acceptance#11) | `acceptance/platform/` (not yet run; runs when 03 / 04 land) |
| R22 | `core_events::it::config_change_reaches_second_process` | kn-core integration (build 2026-11-01: runs now, as a transport test of `emit_config_changed` to a second process's `ConfigDispatcher`; spec 03's emission tests wait for 03) |
| R23 | `core_events::it::system_collection_record_event_evicts_cache_on_second_process` | kn-core integration (runs when 08 lands; slice 08 owns the cache) |
| R24 | `kn_outbox::tests::non_envelope_body_is_relayed_unchanged` | kn-sdk-rust unit |
| R24 | Phase 3 flow slice draft `flows/publish-event.spec.ts` | `kn-acceptance` (written by the Phase 3 slice) |
| R25 | `kn_nats::consumer::tests::ingest_tenant_from_subject` | kn-sdk-rust unit |
| R26 | `lost-event.spec.ts › every committed write publishes exactly one event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R26 | `kn_outbox::it::republish_inside_window_is_dropped` | kn-sdk-rust integration |
| R27 | `record-events.spec.ts › another tenant's filter sees none of these events` (needs tenant B) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| R28 | `record-events.spec.ts › sequential updates arrive in order` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C1 | `lost-event.spec.ts › no event is lost or invented when a writer is killed` (`KILL_CMD`) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C1 | crash suite: `crash_relay_kill9`, `crash_writer_kill`, `rollback_mix` | kn-sdk-rust integration (nightly) |
| C2 | `lost-event.spec.ts › every committed write publishes exactly one event` (unique `eventId`s) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C2 | crash suite: `crash_between_ack_and_delete` | kn-sdk-rust integration (nightly) |
| C3 | `lost-event.spec.ts › writes during a NATS outage keep their events` (`NATS_KILL_CMD`) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C3 | crash suite: `crash_nats_kill` | kn-sdk-rust integration (nightly) |
| C4 | `record-events.spec.ts › Kelta-Outbox-Seq increases per record` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C4 | `kn_outbox::tests::partition_is_stable_fnv1a` (golden values), `kn_outbox::it::one_drainer_per_partition`, `kn_outbox::it::per_record_order_under_concurrent_writers` | kn-sdk-rust unit and integration |
| C5 | `core_query::it::every_write_path_emits_once` | kn-core integration (runs when 08 lands) |
| C5 | `lost-event.spec.ts › every committed write publishes exactly one event` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C6 | `core_outbox::tests::tenant_comes_from_tx` | kn-core unit |
| C7 | `record-events.spec.ts › userId is the acting user` (needs `SECOND_TOKEN`) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C7 | `core_outbox::tests::user_id_is_actor`, `core_outbox::tests::user_id_null_without_principal` (revised 2026-11-01) | kn-core unit |
| C8 | `record-events.spec.ts › correlationId is set` (black-box checks only that it is set: a successful response exposes no request id; the unit test below checks the match) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C8 | `core_outbox::tests::correlation_id_is_request_id` | kn-core unit |
| C9 | `record-events.spec.ts › eventId is a UUIDv7` | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C10 | `record-events.spec.ts › an oversized record publishes a slim event` (`LARGE_EVENT=1`; slim half) | `acceptance/platform/` (not yet run; runs when 08 lands) |
| C10 | `core_outbox::tests::non_record_event_over_limit_fails_write`, `core_outbox::tests::slim_still_over_limit_fails_write` | kn-core unit (no black-box way to make a slim event too big) |
| C11 | `kn_outbox::it::ten_thousand_writes_no_drop` (burst above today's cap) | kn-sdk-rust integration |
| C12 | `kn_outbox::it::max_payload_exceeded_dead_letters`, `kn_outbox::it::transient_error_blocks_only_its_partition` | kn-sdk-rust integration |
| C12 | `kn_core::cli::tests::outbox_dead_replay_and_discard` (build 2026-11-01) | kn-core integration |
| C13 | `kn_outbox::it::commit_wakes_relay_in_process`, `kn_outbox::it::poll_picks_up_rows_from_another_process`, `kn_outbox::it::lag_p99_at_1k_per_second` | kn-sdk-rust integration |
| C14 | `kn_outbox::it::ack_timeout_retries`, `kn_outbox::it::relay_tx_sets_idle_timeout` | kn-sdk-rust integration |
| C14 | `kn_outbox::it::schema_snapshot` (`insta` of the six tables, reloptions and policies) (revised 2026-11-01) | kn-sdk-rust integration |
| C15 | `kn_core::migrate::tests::provision_streams_creates_and_updates`, `kn_core::migrate::tests::provision_streams_fails_on_immutable_mismatch`, `kn_core::startup::tests::serve_not_ready_until_streams_exist` (build 2026-11-01) | kn-core integration |
| C15 | `streams.spec.ts › KN_CONFIG and KN_INVAL replace KELTA_CONFIG` | `acceptance/platform/` (passes; build 2026-11-01) |
| C15 | `kn_core::migrate::tests::provision_streams_applies_stream_settings` (runs when 04 lands: until then the values are the declared defaults), `kn_core::cli::tests::streams_sync_applies_changed_max_age`, `kn_nats::streams::tests::duplicate_window_below_floor_is_refused` (Q33) (revised 2026-11-01; build 2026-11-01) | kn-core integration; kn-sdk-rust unit |
| C16 | `config-events.spec.ts › creating a collection publishes one kn.config event with ids only` | `acceptance/platform/` (not yet run; runs when 03 / 07 land) |
| C16 | `config-events.spec.ts › adding a field publishes one kn.config event naming its collection` | `acceptance/platform/` (not yet run; runs when 03 / 07 land) |
| C16 | `config-events.spec.ts › a refused config write publishes nothing` | `acceptance/platform/` (not yet run; runs when 03 / 07 land) |
| C17 | `kn_nats::it::broadcast_recreates_after_nats_restart_and_reloads`, `kn_nats::broadcast::tests::consumer_sequence_skip_delivers_reloaded`, `kn_nats::it::handler_error_delivers_reloaded_next` (build 2026-11-01) | kn-sdk-rust integration and unit |
| C18 | `kn_nats::it::handler_error_naks`, `kn_nats::it::handler_timeout_naks_before_ack_wait`, `kn_nats::it::last_failed_delivery_dead_letters`, `kn_nats::it::redelivered_last_delivery_dead_letters_once`, `kn_nats::it::new_durable_starts_at_new` (revised 2026-11-01) | kn-sdk-rust integration, with the first work consumer (Q11) |
| C19 | `kn_nats::stale::tests::drops_older_seq_for_same_record`, `kn_nats::stale::tests::capacity_from_setting` (Q33) (revised 2026-11-01) | kn-sdk-rust unit |
| C20 | `kn_nats::consumer::tests::missing_tenant_header_is_discarded`, `kn_nats::consumer::tests::platform_event_only_on_declared_pattern`, `kn_nats::consumer::tests::tenant_on_one_side_only_is_discarded`, `kn_nats::consumer::tests::tenancy_comes_from_stream_declaration` (revised 2026-11-01) | kn-sdk-rust unit |
| C21 | `kn_outbox::it::inval_and_kv_messages_relay` | kn-sdk-rust integration |
| C21 | `streams.spec.ts › KN_CONFIG and KN_INVAL replace KELTA_CONFIG` | `acceptance/platform/` (passes; build 2026-11-01) |
| C22 | `kn_outbox::metrics::tests::instruments_count`, `kn_nats::metrics::tests::consumer_instruments` | kn-sdk-rust unit |
| C23 | `kn_nats::tests::connection_name_is_binary_name`; deploy template review (Q12) | kn-sdk-rust unit; reviewer bot |
| C24 | `kn_outbox::it::schema_snapshot` (hold mode only: no lease columns) (revised 2026-11-01) | kn-sdk-rust integration |
| C25 | `kn_outbox::it::tenant_tx_cannot_enqueue_for_other_tenant`, `kn_outbox::it::platform_enqueue_takes_explicit_scope` (revised 2026-11-01) | kn-sdk-rust integration |
| C25 | `kn_core::migrate::it::package_apply_emits_one_config_event_per_tenant` (revised 2026-11-01) | kn-core integration (runs when 03 lands) |
| C26 | `trybuild` `kn_outbox::ui::receipt_needs_commit`, `kn_outbox::it::commit_refuses_foreign_pending` (build 2026-11-01) | kn-sdk-rust compile-fail and integration |
| C26 | `trybuild` `kn_nats::config::ui::local_echo_needs_committed_receipt` (spec 03 C17; review 2026-11-01: moved with `local_echo`, Q24) | kn-sdk-rust compile-fail |
| C27 | `kn_outbox::it::platform_event_has_no_tenant` (relayed with no `X-Tenant-Id` and `tenantId` `null`), `kn_outbox::it::tenant_tx_cannot_reach_platform_queue`, `kn_outbox::it::relay_drains_both_queues_per_partition`, `kn_outbox::it::pinned_role_has_no_outbox_privilege` (new 2026-11-01) | kn-sdk-rust integration |
| C27 | `kn_core::schema::tests::catalog_follows_conventions` (outbox tables: tenant tables with `tenant_isolation`, platform tables with no policy); `kn_outbox::it::catalog_accepts_only_declared_queue_tables` (Q29) (new 2026-11-01; build 2026-11-01: the list is `kn_outbox::testing::catalog_exceptions`, there is no `kn_db::queue`) | kn-core integration; kn-sdk-rust integration |
| C27 | `core_events::it::platform_config_change_reaches_second_process` (`kn.config.<resource>.changed`) (new 2026-11-01; review 2026-11-01) | kn-core integration |

The lost-event search assertion (`lost-event.spec.ts › the search index sees every committed
create`, `SEARCH_CHECK=1`) maps to no rule of this slice; it runs on kn from `KN_PHASE=2` (Q18).

Totals (revised 2026-11-01): 28 rules, 27 changes, 88 test-map rows (34 name a kn-acceptance
draft: 32 in `acceptance-drafts/p1-05/`, now `acceptance/platform/` (build 2026-11-01), one row for the existing p1-03 and p1-04 propagation
drafts, one for a Phase 3 draft; 54 name an internal kn-sdk-rust or kn-core test or a review).
None is `@contract` (Q32). The R16, R17 and C18 rows are built with the first work consumer
(Q11). (review 2026-11-01) The black-box rows run in `acceptance/platform/`; 34 rows
(29 of them black-box) wait for slice 03, 04, 07 or 08 and say so. (follow-up 2026-11-01)
Every case that writes records waits for 08, since it writes through 08's pipeline on a
collection from 07. C3's case writes through kn-edge while NATS is down, so it also assumes
the edge authenticates without NATS on the request path (spike h keeps sessions and
revocation in NATS KV). Slices 09a and 10 decide that behavior and say it in their specs;
until they do, the crash-suite test `crash_nats_kill` is C3's gate.

Also built, beyond the map (build 2026-11-01): kn-core `schema::tests::outbox_tables_match_kn_outbox`
(the migration equals `kn-outbox/sql/outbox.sql`), `startup::tests::partition_gap_keeps_process_not_ready`,
`migrate::tests::needs_only_database_and_nats_values`, `cli::tests::operator_subcommands_parse`,
`tests/events_doc.rs › events_doc_streams_table_is_current` (the generated table in
`docs/events.md`), `core_events::it::config_propagation_p99_under_one_second` (Q26); kn
`tests/process.rs` and `tests/listeners.rs` with a real NATS (`kn migrate` provisions the
streams, `kn serve` is ready only after it).

## 7. Contracts touched

- `kn-protocol`:
  - `schemas/events/platform-event.v1.schema.json` (the envelope),
    `schemas/events/record-changed.v1.schema.json` (the payload kn-edge's realtime bridge
    forwards to clients, with a golden example per change type),
    `schemas/events/cache-invalidated.v1.schema.json`; spec 03's
    `config-changed.v1.schema.json` without the envelope fields (Q20; done in spec 03).
  - (review 2026-11-01, Q32) `asyncapi/public.v1.yaml`: only the ingest subject
    `kelta.availability.event.>` (with kn-alerting, Phase 6) and any module subject its module
    keeps public. `asyncapi/internal.v1.yaml`: `kelta.record.changed.>` on `KELTA_RECORDS` now;
    `kelta.trigger.>`, `kelta.event.>` when their slices land; the `kn.*` subjects; the headers
    table, `Kelta-Outbox-Seq` included; and the delivery guarantees (exactly once in the
    stream, per-record order, at least once to a consumer).
  - `event-types` catalog entries: `record.created`, `record.updated`, `record.deleted`,
    `kn.cache.invalidated` (spec 03 adds `kn.config.changed`).
  - No OpenAPI change and no new error code (C10 uses `INTERNAL_ERROR`).
- NATS: streams `KELTA_RECORDS`, `KN_CONFIG`, `KN_INVAL` provisioned; subjects
  `kelta.record.changed.<tenantId>.<collectionName>`, `kn.config.<collection>.changed.<tenantId>`,
  `kn.config.<resource>.changed` (platform events, revised 2026-11-01; review 2026-11-01: the
  platform resource name), `kn.inval.<cache>.<key>`;
  headers `Nats-Msg-Id`, `X-Tenant-Id`, `Kelta-Outbox-Seq`, `traceparent`, `tracestate`.
- Database (kn-sdk-rust `kn-outbox/docs/schema.md`, linked from kn-core `docs/schema.md`;
  revised 2026-11-01): one kn-core migration with `outbox`, `outbox_dead` (tenant tables),
  `platform_outbox`, `platform_outbox_dead`, `outbox_partition` (platform tables); the table
  list and their tenancy go into kn-core `docs/schema.md`. `event_dead_letter` comes with the
  first work consumer, which decides its tenancy (Q11, Q30). The migrate step list gains
  `provision-streams` before `load-core-metadata-package`. (build 2026-11-01) There is no
  `kn-outbox/docs/schema.md`: the DDL is `kn-outbox/sql/outbox.sql`, copied into kn-core
  `migrations/0002_outbox.sql`, and kn-core `docs/schema.md` lists the tables.
- Rust API (rustdoc): `kn_outbox::{OutboxMessage, PartitionKey, EventScope, PendingReceipt,
  OutboxReceipt, enqueue, enqueue_platform, commit, commit_platform, Relay, testing}`;
  `kn_nats::{Nats, PlatformEvent, headers, StreamDecl, broadcast, work, StaleFilter,
  config::{ConfigChanged, ConfigRegistry, ConfigDelivery, local_echo}}` (review 2026-11-01,
  Q24); `core_outbox::emit_record_changed`; `core_events::emit_config_changed` plus the
  re-exports (Q24);
  kn-db `TenantTx::id`, `PlatformTx::id` (Q19), the `queue` module and its table list for
  `check_catalog` (Q29) (revised 2026-11-01). (build 2026-11-01) As built, in kn-sdk-rust and
  kn-core v0.4.0: `kn_outbox::Outbox` with the methods `enqueue`, `enqueue_platform`, `commit`,
  `commit_platform`, plus `Relay`, `RelaySettings`, `dead` and `testing::{TestOutbox,
  check_queue_tables, catalog_exceptions}`; kn-db `TxId` only (no `queue` module);
  `core_outbox::Emitter::{emit_record_changed, emit, emit_platform}`;
  `core_events::{emit_config_changed, emit_platform_config_changed}`;
  `kn_core::service(&Bootstrap, binary, migrate_command)`; `kn_core::migrate::{steps(nats,
  binary), database_steps, provision, run, main}`; `kn_nats::streams::check(nats, decls,
  migrate_command)`. See §9.
- CLI: `kn-core outbox dead list|replay|discard` (both queues), `kn-core events dead
  list|replay|discard` (with the work consumer), `kn-core streams sync` (Q33) (revised
  2026-11-01). The all-in-one `kn` runs the same `outbox dead` and `streams sync` (§9 item 10).
- Settings (revised 2026-11-01; review 2026-11-01): every key of Settings, seeded by spec 04
  (its Seeded definitions and A.8): `events.max-payload-bytes`, `events.outbox.relay.*`,
  `events.broadcast.idle-heartbeat-ms`, `events.subscribe.retry-ms`,
  `events.stale-filter.max-records` and the per-stream `events.stream.<slug>.*` keys (Q33);
  `events.consumer.*` with the first work consumer (Q11). (build 2026-11-01) Plus
  `events.outbox.stats-interval-ms` (§9).
- Bootstrap (spec 01): optional `NATS_CREDS_FILE` (Q12).

## 8. Docs to update

- kn-sdk-rust `CLAUDE.md`: how to publish an event (enqueue in the write's transaction, commit
  with `kn_outbox::commit`, never publish to NATS directly), how to add a stream (declare it,
  migrate provisions it), the consumer kinds, and the pitfall entries "publishing outside the
  outbox" and "a core subscription on a stream subject". Done (kelta-io/kn-sdk-rust#4).
- kn-core `CLAUDE.md`: record events come only from the write pipeline; config registries
  mutate only through a `ConfigDelivery`; the `outbox dead` commands. Done (kelta-io/kn-core#5).
- kn-core `docs/events.md`: the event families, subjects, streams, headers and guarantees,
  generated in part from the stream declarations by a test that fails when stale.
- kn-core `docs/runbooks/outbox.md`: dead rows, a stuck partition, xmin hold-back. Both done
  (kelta-io/kn-core#5).
- `ROADMAP.md`: wake-up wording and crate list (Q25). Done (kelta-io/kn-dev#20).
- `specs/p1/README.md`: the order and dependencies (Q1), the repo column (Q17) and the status
  cell. Done at review (2026-11-01).
- Spec 03 (Q20, Q24, and Q28's platform subject) and spec 04 (Q22, Q23, and Q28 for platform
  and tier values): done at review (2026-11-01). Spec 01 (Q12): done (kelta-io/kn-dev#19).
- (review 2026-11-01) Spec 02, needs for the p1/02 build session (this review does not edit
  spec 02):
  - kn-db adds `TenantTx::id()` and `PlatformTx::id()`, so `kn_outbox::commit` can refuse a
    pending receipt from another transaction (Q19).
  - `check_catalog` accepts non-`uuid` primary keys only on the queue tables that `kn_db::queue`
    declares in an explicit list (Q29).
  - R7 ("Cross-tenant work loops tenants, one transaction each") matches the agent guide's new
    rule 4: platform infrastructure (`migrate`, the outbox relay) runs across tenants in one
    labelled `PlatformTx` (Q27).
- Agent guide rule 4 wording (Q27): done at review (2026-11-01).
- `acceptance-drafts/p1-05/`: rewritten for this revision (Q32, C7, C27) (revised 2026-11-01;
  done in kelta-io/kn-dev#21). (build 2026-11-01) Moved to `acceptance/platform/`
  (kelta-io/kn-acceptance#6); the folder keeps a pointer.
- `inventory/features.yaml` and `inventory/sources/nats-subjects.json`: Q15; the three rows
  green when this slice's tests pass on Kelta Next (revised 2026-11-01: none is `@contract`,
  Q32). `core.events.subscription-infra` turns green for the work-consumer part with its first
  user (Q11). (build 2026-11-01) The rows record the build and stay open.
- This status line. Done (build 2026-11-01).
- (build 2026-11-01) kn-dev `CLAUDE.md` and `compose.yaml`: NATS with JetStream in the dev
  stack, `kn migrate` reads `NATS_*`.

## 9. As built (build 2026-11-01)

Built in kn-sdk-rust v0.4.0 (`kn-outbox`, `kn-nats`, kn-db `TxId`, `NATS_CREDS_FILE`), kn-core
v0.4.0 (`core-outbox`, `core-events`, the relay, startup checks, `provision-streams`, the
operator commands) and kn-dev (`kn` pinned to both, compose NATS). Where the build differs from
the text above:

1. **The outbox is a handle.** `kn_outbox::Outbox` holds the partition count (read once:
   `Outbox::new()` then `load(&db)`, or `Outbox::connect(&db)`) and the in-process wake-up, so
   `enqueue`, `enqueue_platform`, `commit` and `commit_platform` are its methods, not free
   functions. `enqueue_platform` takes no `label`: the label is the `PlatformTx`'s own
   (`begin_platform(label)`). `OutboxMessage` also carries its `id` (UUIDv7, sent as
   `Nats-Msg-Id`; `with_id` sets it when the caller needs it first, as the envelope's `eventId`).
2. **No `kn_db::queue`.** The queue DDL is `kn-outbox/sql/outbox.sql`, copied verbatim into
   kn-core `migrations/0002_outbox.sql`; `kn_outbox::testing::check_queue_tables` compares a
   database with it, and `kn_outbox::testing::catalog_exceptions()` is the explicit list of
   non-`uuid` keys `check_catalog` accepts (Q29). kn-db gained only `TxId` (Q19).
3. **`core_outbox::Emitter`.** `Emitter::new(outbox, server_max_payload)` (with
   `with_max_payload_setting` for `events.max-payload-bytes`) has `emit_record_changed` (slim
   rule and size check, R10, C10), `emit` and `emit_platform`. `core_events` adds
   `emit_platform_config_changed` for platform resources (C27).
4. **`migrate` reads `NATS_*`.** `provision-streams` needs the server, so `kn-core migrate` reads
   `DATABASE_*` and `NATS_*`; a bad or missing value of either exits `78` and names every
   problem. `kn_core::migrate::run(binary, migrations, steps)` is the job; kn-dev's `kn migrate`
   calls it with every service's migrations and `kn::steps(nats)`. Compose's `kn-migrate` gets
   `NATS_URL` and waits for a healthy NATS (JetStream on a volume).
5. **Names in messages.** `kn_core::service(bootstrap, binary, migrate_command)`: `binary` names
   the NATS connection (C23; `kn` in the all-in-one binary). `kn_nats::streams::check(nats,
   decls, migrate_command)` names the binary's own migrate command when a stream is missing.
   `Nats::connect` returns at once and connects in the background (retry on the initial
   connect), like `Db::connect`; `wait_connected` waits.
6. **One more setting and gauge.** `events.outbox.stats-interval-ms` (default 15 000): how often
   the relay reads the depth, oldest-age and dead-row gauges. `kn.outbox.dead_rows` (per queue)
   feeds the dead-row alert of the runbook. The relay and broadcast settings are compiled
   defaults until slice 04 serves them.
7. **A failed broadcast handler reloads.** The spec did not say what a broadcast handler error
   does. As built it is logged and counted, and after `events.subscribe.retry-ms` the handler's
   next delivery is `reloaded`, so a failed apply never leaves a registry stale
   (`kn_nats::it::handler_error_delivers_reloaded_next`).
8. **Test locations.** §6 names the built tests; the paths that moved are marked there.
   kn-core's NATS health check and shutdown steps live in a `lifecycle` module (R20). The
   kn-outbox relay tests that need a real server use kn-nats as a dev-dependency (a dev-only
   cycle Cargo allows). R22's transport test runs now; `provision_streams_applies_stream_settings`
   waits for slice 04.
9. **Measured.** Q26: p99 6.7 ms (§5). C13: `kn_outbox::it::lag_p99_at_1k_per_second` measured
   p99 16–52 ms locally and up to 199 ms on a shared CI runner beside other tests; it runs alone
   (`.config/nextest.toml`) and asserts half of the 1 s budget (500 ms), not spike j's 5 ms.
10. **Built after: the crash suite's nightly run and `kn`'s operator commands; the rest is not
    built here.** The crash suite (`kn-outbox/tests/crash.rs`) is `#[ignore]`d, so pull requests
    skip it. kn-sdk-rust's `.github/workflows/nightly.yml` (added 2026-11-01) runs it every night
    and on demand: the org template with `run-ignored: only`, each scenario alone
    (`.config/nextest.toml`). The all-in-one `kn` gained `outbox dead` and `streams sync` after
    the build (kelta-io/kn-core#11 `v0.9.0`, kelta-io/kn-dev#52): kn-core's clap types
    (`kn_core::cli::{OutboxCommand, DeadCommand, StreamsCommand}`) and runners
    (`kn_core::cli::{outbox, streams, dead, sync_streams}`) are public, and `kn`'s command line
    embeds the types and calls `outbox(command)` and `streams("kn", command)`. One
    implementation serves both binaries; `kn`'s connects to NATS as `kn` (C23). The deploy
    template's per-service NATS permissions and the alerts (Q12, C22) come with the homelab-argo
    deployment of Kelta Next.

## Appendix A — every NATS subject and stream today

The inventory lists 35 NATS items: 27 subject families and 8 streams
(`inventory/sources/nats-subjects.json`). Every one is below. "Broadcast" and "queue" are the
reference delivery modes (`WSUB`, `GSUB`). Dispositions: **kept** (same name in Kelta Next),
**renamed** (to `kn.*`; no legacy mirror is needed for any internal subject), **dropped**,
**moved** (to the module or later slice named). Publishers and subscribers in the worker are
under `W/`, in the gateway under `G/`.

### Subject families (27)

| # | Subject today | Publisher | Subscribers | Stream | Payload | Public? | Kelta Next |
|---|---|---|---|---|---|---|---|
| 1 | `kelta.availability.event.<tenantId>.<source>` | external pollers (outside the repo) | `worker-availability` queue (`WSUB:207`) | `KELTA_AVAILABILITY` | poller JSON, no envelope | public (ingest) | moved to kn-alerting (Phase 6), subject kept |
| 2 | `kelta.availability.matched` (an `eventType`, carried on `kelta.trigger.<tenantId>.availability`) | `W/listener/AvailabilityEventListener.java:174-176` | `worker-nats-trigger` queue (`WSUB:124`) via `kelta.trigger.>` | `KELTA_TRIGGERS` (inventory says `KELTA_AVAILABILITY`, Q15) | `PlatformEvent<Map>` ids-and-counts summary | internal, name kept (review 2026-11-01, Q32; tenant flows react to it) | moved to kn-alerting (Phase 6), name kept |
| 3 | `kelta.cerbos.policies.changed.<tenantId>` | `W/service/CerbosPolicySyncService.java:434-445` | `worker-cerbos` broadcast (`WSUB:137`), `gateway-cerbos-cache` broadcast (`GSUB:83`) | `KELTA_CONFIG` | `PlatformEvent<Map{tenantId, syncedAt}>` | internal | dropped: Cedar policy collections broadcast `kn.config.*` (Phase 2 `core.authz.policy-sync`) |
| 4 | `kelta.chat.conversation.<tenantId>.<conversationId>` | `W/listener/ChatConversationHook.java:54-62` | `gateway-chat-conversations` broadcast (`GSUB:111`) | `KELTA_CHAT` | `PlatformEvent`, ids and state only | internal | moved to kn-telehealth (Phase 6) |
| 5 | `kelta.chat.message.<tenantId>.<conversationId>` | `W/listener/ChatMessageHook.java:104-112` | `gateway-chat-messages` broadcast (`GSUB:107`) | `KELTA_CHAT` | `PlatformEvent`, ids, sender and kind only | internal | moved to kn-telehealth (Phase 6) |
| 6 | `kelta.config.api-spec.changed.<id>` | `W/listener/ApiSpecConfigHook.java:70-72` | none | `KELTA_CONFIG` | `PlatformEvent` | internal | dropped (no subscriber); `kn.config.<collection>.changed` if one appears |
| 7 | `kelta.config.collection.changed.<collectionId>` | `W/listener/CollectionConfigEventPublisher.java:125-137`, `FieldConfigEventPublisher.java:129-139`, `ValidationRuleRefreshHook.java:130-141`, `PicklistValueRefreshHook.java:147-157`, `ApprovalProcessConfigHook.java:96-107`, `W/service/MigrationExecutionService.java:262-274` | `worker-schema` broadcast (`WSUB:129`), `gateway-config` broadcast (`GSUB:75`), `worker-superset` queue (`WSUB:212-217`), `worker-svix` queue (`WSUB:219-224`) | `KELTA_CONFIG` | `PlatformEvent<CollectionChangedPayload>` | internal | renamed: `kn.config.collections.changed`, `kn.config.fields.changed`, `kn.config.validation-rules.changed`, `kn.config.picklist-values.changed`, `kn.config.approval-processes.changed` (each when its collection's slice lands) |
| 8 | `kelta.config.credential.changed.<credentialId>` | `W/listener/CredentialEventPublisher.java:48-74` | `worker-credential-cache` broadcast (`WSUB:146`), `worker-tenant-email-credential` broadcast (`WSUB:244-252`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.credentials.changed` |
| 9 | `kelta.config.domain.changed.<domainId>` | `W/listener/CustomDomainEventPublisher.java:54-61` (from `TenantDomainController`) | `worker-domain-cache` broadcast (`WSUB:168`), `gateway-domain-cache` broadcast (`GSUB:87`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.<custom-domain collection>.changed` (edge slice) |
| 10 | `kelta.config.environment.changed.<tenantId>.<envId>` | `W/service/SandboxEnvironmentService.java:163-164`, `W/service/SandboxProvisioningService.java:632` | none | `KELTA_CONFIG` | `PlatformEvent` | internal | dropped (no subscriber); the environments slice decides |
| 11 | `kelta.config.feature.changed.<tenantId>` | `W/listener/SystemFeatureEventPublisher.java:50-57` (from `GovernorLimitsController`) | `worker-feature-cache` broadcast (`WSUB:174`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.setting-values.changed` (spec 04) |
| 12 | `kelta.config.flow.changed.<tenantId>` | `W/listener/FlowConfigEventPublisher.java:57-89` | `worker-flow-cache` broadcast (`WSUB:156`), `worker-nats-trigger-cache` broadcast (`WSUB:162`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.flows.changed` (Phase 3) |
| 13 | `kelta.config.layout.changed.<layoutId>` | `W/listener/PageLayoutConfigEventPublisher.java:27`, `LayoutFieldRefreshHook.java:30`, `LayoutRelatedListRefreshHook.java:29`, `LayoutRuleRefreshHook.java:32`, `LayoutSectionRefreshHook.java:27` | `worker-layout-cache` broadcast (`WSUB:178`), `gateway-layout-cache` broadcast (`GSUB:91`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.page-layouts.changed` and one subject per layout child collection |
| 14 | `kelta.config.menu.changed.<tenantId>` | `W/listener/MenuConfigEventPublisher.java:52-87` (`ui-menus`, `ui-menu-items`) | `worker-menu-cache` broadcast (`WSUB:193`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.ui-menus.changed`, `kn.config.ui-menu-items.changed` |
| 15 | `kelta.config.module.changed.<tenantId>.<moduleId>` | `W/module/ModuleConfigEventPublisher.java:39-50` (from `ModuleController`) | `worker-modules` broadcast (`WSUB:133`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.tenant-modules.changed` (Phase 4) |
| 16 | `kelta.config.page.changed.<pageId>` | `W/listener/UIPageConfigEventPublisher.java:71-80` | none | `KELTA_CONFIG` | `PlatformEvent` | internal | dropped (no subscriber) |
| 17 | `kelta.config.promotion.executed.<tenantId>.<promotionId>` | `W/service/MetadataPromotionService.java:568-571` | none | `KELTA_CONFIG` | `PlatformEvent` | internal | dropped (no subscriber); the environments slice decides |
| 18 | `kelta.config.tenant.email.changed.<tenantId>` | `W/listener/TenantEmailConfigEventPublisher.java:72-76` | `worker-tenant-email` broadcast (`WSUB:244-252`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.tenants.changed` or the notify slice's collection |
| 19 | `kelta.config.tenant.ip-allowlist.changed.<tenantId>` | `W/listener/TenantIpAllowlistConfigEventPublisher.java:113-117` | `gateway-ip-allowlist-cache` broadcast (`GSUB:95`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.tenants.changed` or `kn.config.setting-values.changed` (edge slice) |
| 20 | `kelta.config.translation.changed.<tenantId>` | `W/listener/TranslationConfigEventPublisher.java:77-86` | `worker-translation-cache` broadcast (`WSUB:199`) | `KELTA_CONFIG` | `PlatformEvent` | internal | renamed: `kn.config.ui-translations.changed` |
| 21 | `kelta.data.export.completed.<tenantId>.<exportId>` | `W/service/DataExportService.java:452-455` | none | `KELTA_CONFIG` | `PlatformEvent`, `eventType` `data.export.completed` | possibly external (Q13) | moved to kn-dataops (Phase 6), subject kept until usage is known |
| 22 | `kelta.event.<tenantId>.<topic>` | `PublishEventActionHandler.java:94-117` via `W/config/FlowConfig.java:276-297` | none in the platform | `KELTA_EVENTS` | flat JSON (R24) | internal, name kept (review 2026-11-01, Q32) | kept (Phase 3), through the outbox |
| 23 | `kelta.presence.<tenantId>` | `G/websocket/PresenceService.java:218-230` (raw publish, no envelope) | `gateway-presence` broadcast (`GSUB:101`) | `KELTA_PRESENCE` | `Map{tenantId, type, resource, user}` | internal | renamed: `kn.presence.<tenantId>` on core NATS, not through the outbox (edge slice, Phase 2) |
| 24 | `kelta.record.changed.<tenantId>.<collectionName>` | `W/event/NatsRecordEventPublisher.java:38-46` (from `QE`) and the five hand-built sites (§4) | `gateway-realtime` (`GSUB:67`), `gateway-record-routes` (`GSUB:71`), `worker-system-collection-cache` (`WSUB:187`) broadcast; `worker-flows` (`WSUB:113`), `worker-search-index` (`WSUB:117`), `worker-svix-records` (`WSUB:226-231`), `worker-module-events` (`W/module/ModuleEventDeliveryListener.java:69-71`) queue | `KELTA_RECORDS` | `PlatformEvent<RecordChangedPayload>` | internal, name kept (review 2026-11-01, Q32; realtime clients get it through kn-edge) | kept, through the outbox (this slice) |
| 25 | `kelta.trigger.<tenantId>.<topic>` | external publishers; `AvailabilityEventListener.java:174-176`; `W/service/LiveKitWebhookService.java:164` | `worker-nats-trigger` queue (`WSUB:124`) | `KELTA_TRIGGERS` | arbitrary JSON, no envelope | internal, name kept (review 2026-11-01, Q32) | kept (Phase 3) |
| 26 | `kelta.video.session.<tenantId>.<sessionId>` | `W/service/LiveKitWebhookService.java:150-158` | none in the platform (bridged to `kelta.trigger`) | `KELTA_VIDEO_SESSION` | `PlatformEvent<VideoSessionPayload>` | possibly external (Q13) | moved to kn-telehealth (Phase 6), subject kept |
| 27 | `kelta.worker.assignment.changed.<id>` | none | `gateway-config-assignment` broadcast (`GSUB:79`) | `KELTA_CONFIG` | — | internal | dropped (dead) |

### Streams (8)

| # | Stream today | Subjects | Max age | Kelta Next |
|---|---|---|---|---|
| 28 | `KELTA_RECORDS` | `kelta.record.changed.>` | 24 h | kept (this slice) |
| 29 | `KELTA_CONFIG` | `kelta.config.>`, `kelta.cerbos.>`, `kelta.worker.>`, `kelta.data.>` | 7 d | dropped; replaced by `KN_CONFIG` (C16) |
| 30 | `KELTA_TRIGGERS` | `kelta.trigger.>` | 24 h | dropped (spec p3/09 C4: event triggers read `KELTA_EVENTS`) |
| 31 | `KELTA_PRESENCE` | `kelta.presence.>` | 1 min | dropped (presence on core NATS, edge slice) |
| 32 | `KELTA_VIDEO_SESSION` | `kelta.video.session.>` | 24 h | moved to kn-telehealth, name kept |
| 33 | `KELTA_CHAT` | `kelta.chat.message.>`, `kelta.chat.conversation.>` | 24 h | moved to kn-telehealth |
| 34 | `KELTA_AVAILABILITY` | `kelta.availability.>` | 1 h | moved to kn-alerting, name kept |
| 35 | `KELTA_EVENTS` | `kelta.event.>` | 24 h | kept (Phase 3) |

New in Kelta Next: `KN_CONFIG` (`kn.config.>`), `KN_INVAL` (`kn.inval.>`), and the KV bucket
streams (slice 09b).

Totals: 35 items (27 subject families, 8 streams).

| Disposition | Count | Rows |
|---|---|---|
| kept | 6 | 22, 24, 25, 28, 30, 35 |
| renamed to `kn.*` | 12 | 7, 8, 9, 11, 12, 13, 14, 15, 18, 19, 20, 23 |
| dropped | 8 | 3, 6, 10, 16, 17, 27, 29, 31 |
| moved to a module or later slice | 9 | 1, 2, 4, 5, 21, 26, 32, 33, 34 |

No internal subject needs a legacy mirror: every renamed subject has only Kelta subscribers.
(review 2026-11-01, Q32) Row 1 is the only public subject. Rows 2, 22, 24 and 25 are internal
but keep their names; rows 21 and 26 keep theirs until Q13 is settled.

### Reference findings

Found while extracting; listed here neutrally, with detail in the extractor's report.

- Events can be lost between commit and publish, when the in-flight cap is full, and when an
  async publish fails (`QE:711-744`; `NATS/NatsEventPublisher.java:150-157,201-223`).
- The publish counters are never incremented (`NATS/NatsEventPublisher.java:128-148`).
- Update and delete events name the record's creator as `userId` (`QE:887-893`).
- Queue handlers ack on error, and the last failed delivery is dropped without a dead letter
  (`W/listener/FlowEventListener.java:166-169`; `W/listener/SearchIndexListener.java:109-111`;
  `NATS/NatsSubscriptionManager.java:305-339`).
- Config hooks inside a `@Transactional` controller publish before the commit
  (`W/controller/MenuTreeController.java:76-87`; `W/service/MenuTreeService.java:349-357`).
- Broadcast consumers have no idle heartbeat (`NATS/NatsSubscriptionManager.java:371-407`);
  not verified at run time.
- Existing streams are never updated, and creation failures are only logged
  (`NATS/JetStreamInitializer.java:88-117`).
- No NATS authentication in code (`NATS/NatsConnectionManager.java:26-39`); depends on the
  deployment.
