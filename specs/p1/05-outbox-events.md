# P1.05 — Transactional outbox + `ConfigChanged` broadcast + record-change events

> **Status:** ⚪ Draft
> **Repos:** kn-sdk-rust, kn-core (Q17) · **Extractor session:** subagent of the "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31 · **Implementer session:** —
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
used here as defined there.

## 1. Scope

Inventory rows: `core.events.record-change-events`, `core.events.config-broadcast`,
`core.events.subscription-infra`.

This slice makes every event Kelta Next publishes leave through a transactional outbox, so an
event exists if and only if its write committed. It delivers:

- **`kn-outbox`** (kn-sdk-rust): the outbox tables and migration, `enqueue` from a `TenantTx`
  or (labelled, explicit tenant) from a `PlatformTx`, commit receipts, and the relay that
  drains the outbox to NATS JetStream with de-duplication, per-record order and dead letters.
- **`kn-nats`** (kn-sdk-rust): the NATS connection, the `PlatformEvent<T>` envelope and header
  constants, the stream declarations and their provisioning, the broadcast consumer (every
  process, `reloaded` on a missed event), the work consumer (one process per group, redelivery,
  dead letters, handler timeout), the stale-event filter, and the event metrics.
- **`core-outbox`** (kn-core): `emit_record_changed`, which builds today's record-change event
  from a committed-to-be write inside the write's transaction, including the slim rule.
- **`core-events`** (kn-core): the wiring 03 and 04 use for config broadcast: the
  `ConfigChanged` transport, `local_echo`, and re-exports of the registry types (Q24).

Slice 05 moves no gate journey by itself. Every Phase 1 write path depends on it, and the
`platform/` suite's lost-event check (`ROADMAP.md` → Acceptance suite) is first written here.
The record-change event is a public contract (external consumers read `KELTA_RECORDS`), so it
keeps today's subject, stream, envelope and payload; what changes is that it is never lost,
never duplicated in the stream, ordered per record, and attributed to the acting user.

### Terms

- **Event family.** A kind of message that goes through the outbox: `record` (record-change
  events), `config` (`ConfigChanged`), `inval` (cache invalidations), `kv` (KV bucket writes),
  and later `flow-publish` (the flow `PUBLISH_EVENT` step, Phase 3) and module families.
- **Public subject.** A subject an external client reads or writes (`ROADMAP.md` guiding
  rule 1): `kelta.record.changed.>`, `kelta.event.>`, `kelta.trigger.>`,
  `kelta.availability.event.>`, and the module-owned ones in Appendix A. Public subjects keep
  their names. **Internal subject:** only Kelta processes use it; Kelta Next renames it to
  `kn.*` without a legacy mirror.
- **Outbox row.** One message waiting to be published: subject, headers, payload, partition.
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
| record | `kelta.record.changed.<tenantId>.<collectionName>` (public, kept) | `KELTA_RECORDS` | `PlatformEvent<RecordChanged>` | (tenant, collection, recordId) | this slice; slice 08 write pipeline |
| config | `kn.config.<collection>.changed.<tenantId>` (spec 03) | `KN_CONFIG` | `PlatformEvent<ConfigChanged>` | (tenant, collection, recordId), the same as the write's record event | slices 03, 04, 07 |
| inval | `kn.inval.<cache>.<key>` | `KN_INVAL` | `PlatformEvent<CacheInvalidated>` `{cache, key}` | (cache, key) | slices 09b, 10 (spike h #15) |
| kv | `$KV.<bucket>.<key>` | the bucket's stream | the KV value, no envelope | (bucket, key) | slice 09b revocation (spike h #6) |
| flow-publish | `kelta.event.<tenantId>.<topic>` (public, kept) | `KELTA_EVENTS` | today's flat JSON (R24) | (tenant, collectionId, recordId) | Phase 3 |

One outbox table carries every family (Q5). The relay is subject-agnostic: it publishes the
stored subject, headers and bytes.

### Outbox contract

- **Tables** (one migration, the next free number: `0004` if this slice is built before 03,
  per Q1). Created by `kn_db::queue::create_queue("outbox")` as in spike j:
  - `outbox` (`partition smallint`, `seq bigint` identity, `id uuid`, `tenant_id`, `kind text`
    = the subject, `headers jsonb`, `payload bytea`, `attempts`, `max_attempts`, `run_at`,
    `locked_by`, `locked_until`, `last_error`, `created_at`), primary key `(partition, seq)`
    and no other index;
  - `outbox_dead` (same columns plus `dead_at`, `reason`);
  - `outbox_partition` (`partition smallint` primary key), one row per partition.
  - `headers` is new against the spike: it holds `traceparent`, `tracestate` and, for
    `flow-publish`, `Kelta-Message-Key`.
  - Owned by `kn_platform` (BYPASSRLS); the app role is a grantee. FORCE RLS with spec 02's
    `tenant_isolation` policy **with `WITH CHECK`**, so a `TenantTx` inserts only its own
    tenant's rows. `tenant_id` is the event's tenant, or the system tenant for shared rows.
  - Per-table autovacuum: `autovacuum_vacuum_scale_factor = 0`,
    `autovacuum_vacuum_threshold = 5000`, `autovacuum_vacuum_cost_delay = 0` (spike j §5).
- **`event_dead_letter`** (same migration): `id`, `tenant_id`, `consumer`, `stream`,
  `stream_seq`, `subject`, `event_id` (nullable), `headers jsonb`, `payload bytea`,
  `deliveries`, `last_error`, `created_at`. RLS as above. Written by the work consumer runtime
  through a `PlatformTx` labelled `event-dead-letter`.
- **Enqueue API** (`kn_outbox`):

  ```rust
  pub struct OutboxMessage { pub subject: Subject, pub headers: Headers, pub payload: Bytes, pub key: PartitionKey }
  pub fn enqueue(tx: &mut TenantTx, msg: OutboxMessage) -> Result<PendingReceipt>;
  pub fn enqueue_platform(tx: &mut PlatformTx, tenant: TenantId, label: &'static str, msg: OutboxMessage) -> Result<PendingReceipt>;
  pub async fn commit(tx: TenantTx, pending: Vec<PendingReceipt>) -> Result<Vec<OutboxReceipt>>;
  pub async fn commit_platform(tx: PlatformTx, pending: Vec<PendingReceipt>) -> Result<Vec<OutboxReceipt>>;
  ```

  - `enqueue` takes the tenant from the transaction, never from the message.
  - A `PendingReceipt` carries the id of the transaction that made it. `commit` refuses a
    pending receipt from another transaction (this needs a transaction id from kn-db, Q19).
  - `commit` commits the transaction, then turns each pending receipt into an
    `OutboxReceipt` and wakes the in-process relay for the receipts' partitions.
    `OutboxReceipt` has no public constructor.
  - A transaction that enqueues and is dropped or rolled back leaves no row (C1).
- **Partition.** `partition = FNV-1a(key bytes) mod P`, P = 16, a constant (Q3). The key
  bytes are the key's parts joined by `0x1f`. FNV-1a is stable across processes and Rust
  versions (spike j §4.1).
- **Relay.** Each `kn-core serve` process runs `outbox.relay.tasks` drain tasks (Q4). One drain
  iteration is one `PlatformTx` labelled `outbox-relay`:
  1. claim one partition row with `FOR UPDATE SKIP LOCKED`;
  2. claim up to `outbox.relay.batch-size` rows of it in `seq` order;
  3. publish them pipelined on one connection, with the stored headers plus `Nats-Msg-Id`,
     `X-Tenant-Id` and `Kelta-Outbox-Seq`;
  4. await the acks in order, each within `outbox.relay.ack-timeout-ms`;
  5. delete the acked prefix;
  6. commit.

  A drain task keeps draining a partition until it is empty, then waits for a wake-up or the
  poll interval (`outbox.relay.poll-ms`). The relay transaction sets
  `idle_in_transaction_session_timeout` (`outbox.relay.idle-in-transaction-timeout-ms`) and
  spec 02's platform `statement_timeout`. Drain tasks and consumer loops are critical
  background tasks (spec 01 C18): one that ends starts a graceful shutdown with exit `1`. A
  publish error is not an end; it is retried inside the task.
- **Wake-up.** `commit` wakes the relay tasks of the same process. Rows written by other
  processes (another pod, `migrate`, kn-identity) are found by the poll. There is no `NOTIFY`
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
  that is near-empty in steady state. Dead rows stay until an operator runs
  `kn-core outbox dead replay <id>` or `kn-core outbox dead discard <id>`.

### Envelope contract

Every family except `kv` and `flow-publish` uses the reference envelope, serialized with the
keys in this order (golden in kn-protocol):

```json
{"eventId":"<uuid v7>","eventType":"record.updated","tenantId":"<uuid>","correlationId":"<request id>","userId":"<acting user id or system>","timestamp":"2026-10-31T12:00:00.123456Z","payload":{}}
```

- `timestamp` is RFC 3339 UTC with a `Z` and up to 9 fraction digits.
- `eventType` values: `record.created`, `record.updated`, `record.deleted` (kept),
  `kn.config.changed`, `kn.cache.invalidated` (new).

### Record-change payload contract (public)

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
| `X-Tenant-Id` | the outbox row's tenant | every outbox message |
| `Kelta-Outbox-Seq` | the outbox row's `seq`, decimal | every outbox message (Q2) |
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
| `KELTA_TRIGGERS` | `kelta.trigger.>` | 24 h | 2 min | flow slice | 3 |
| `KELTA_EVENTS` | `kelta.event.>` | 24 h | 2 min | flow slice | 3 |
| `KELTA_AVAILABILITY` | `kelta.availability.>` | 1 h | 2 min | kn-alerting module | 6 |
| `KELTA_VIDEO_SESSION` | `kelta.video.session.>` | 24 h | 2 min | kn-telehealth module | 6 |
| `KELTA_CHAT` | `kelta.chat.message.>`, `kelta.chat.conversation.>` | 24 h | 2 min | kn-telehealth module | 6 (Q13) |
| KV bucket streams | `$KV.<bucket>.>` | per bucket | per bucket | slice 09b | 1 |

A later slice or module adds its streams to the same declaration mechanism; its
`provision-streams` runs in its own migrate job.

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
  group.
  - A new durable starts at "new". An existing one keeps its position; a config change
    updates it in place.
  - The handler runs under `events.consumer.handler-timeout-ms`, which must be below the ack
    wait. Success acks. A handler error or timeout naks with the delay of the consumer's
    backoff list (default: `events.consumer.nak-delay-ms` every time).
  - The last allowed delivery (`events.consumer.max-deliver`) that fails writes an
    `event_dead_letter` row, increments `kn.events.consumer.dead_lettered`, and acks.
  - Handlers must be idempotent by `eventId`; state-applying handlers use the stale filter.
- **Tenant check.** Both consumer kinds compare `X-Tenant-Id` with the envelope `tenantId`. A
  mismatch is acked, discarded and counted. A missing header on `kelta.record.changed.>` or
  `kn.>` is treated the same way. Ingest subjects (`kelta.trigger.>`,
  `kelta.availability.event.>`) carry no envelope; their tenant is the subject's third token.
- **Stale filter** (`kn_nats::StaleFilter`): remembers the highest `Kelta-Outbox-Seq` seen per
  (collection, recordId) for a bounded number of records and drops a message with a lower one.

### `ConfigChanged` transport contract (what this slice gives spec 03)

- Spec 03 emits; this slice transports. Spec 03 stage 12 calls `core_events::emit_config_changed`
  (built on `kn_outbox::enqueue`) and `core_outbox::emit_record_changed` in the write's
  transaction, then `kn_outbox::commit`, then `local_echo(receipt)` for the writing process.
- The payload is spec 03's `ConfigChanged` without the fields the envelope already has (Q20):
  `{collection, recordId, change, version, changedFields, parents}`, inside a
  `PlatformEvent` with `eventType` `kn.config.changed`.
- `ConfigDelivery` is made only by the broadcast dispatcher (for a received message, including
  `reloaded`) and by `local_echo(&OutboxReceipt)`. The local echo and the later NATS delivery
  carry the same `eventId`, so a registry's seen-set applies the change once inside the
  duplicate window; after the window a second apply must be harmless, because `apply`
  re-reads or upserts by id.
- Spec 03 Q13's split stands: this slice owns transport, streams, the dispatcher's recreate
  and the `reloaded` signal; spec 03 owns emission and `ConfigRegistry`.
- Budget: commit to every process's handler within 1 s at p99 (spec 04). Spike j measured the
  outbox-to-stream half (p99 4.1–4.6 ms at 1k writes/s); the consumer half is measured by this
  slice's integration test (Q26).

### Settings

Until slice 04 lands, the defaults below are compiled in (as spec 02 does for `db.*`). Slice 04
then seeds these definitions, all platform scope and exposure `platform`.

| Key | Default | Meaning |
|---|---|---|
| `events.max-payload-bytes` | 0 | slim limit; 0 = server `max_payload` − 65 536 (Q23) |
| `outbox.relay.tasks` | 4 | drain tasks per process |
| `outbox.relay.batch-size` | 500 | rows per drain iteration |
| `outbox.relay.poll-ms` | 100 | poll fallback (Q8) |
| `outbox.relay.ack-timeout-ms` | 5000 | per publish ack |
| `outbox.relay.idle-in-transaction-timeout-ms` | 15000 | relay transaction guard |
| `events.consumer.ack-wait-ms` | 30000 | work consumer ack wait |
| `events.consumer.handler-timeout-ms` | 25000 | must be below the ack wait |
| `events.consumer.max-deliver` | 5 | deliveries before the dead letter |
| `events.consumer.nak-delay-ms` | 2000 | default redelivery delay |
| `events.broadcast.idle-heartbeat-ms` | 5000 | broadcast consumer heartbeat |
| `events.subscribe.retry-ms` | 5000 | retry of a failed subscribe at startup |

The partition count and the stream table are code, not settings (Q3).

### Metrics contract (OpenTelemetry)

- `kn.outbox.depth` (gauge, per partition), `kn.outbox.oldest_age_seconds` (gauge),
  `kn.outbox.lag_seconds` (histogram, commit to ack), `kn.outbox.published`,
  `kn.outbox.duplicates` (acks flagged duplicate), `kn.outbox.transient_errors`,
  `kn.outbox.dead_letters` (counters).
- `kn.events.consumer.lag` (gauge, per durable), `kn.events.consumer.processed`,
  `kn.events.consumer.failed`, `kn.events.consumer.dead_lettered`,
  `kn.events.consumer.discarded` (tenant check), `kn.events.consumer.reloaded` (counters),
  `kn.events.consumer.latency_seconds` (histogram).
- Alerts shipped with the deploy templates: `outbox_dead` non-empty, `event_dead_letter`
  non-empty, oldest outbox row older than 60 s, `pg_stat_activity.backend_xmin` age above
  5 minutes (spike j §5).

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
| R8 | An update or delete that changes no row (unknown id) publishes nothing. | `QE:447` (`updated.ifPresent`), `QE:503-512` (`deleted` and pre-fetched data) |
| R9 | `containsMaskedFields` is `true` when the collection has a field with masking configured; `ownerScoped` is `true` when the collection is owner-scoped. Realtime consumers omit data for masked events and filter owner-scoped ones. | `QE:328-329`; `G/listener/RealtimeBridge.java:66,73` |
| R10 | An event larger than the limit is published slim: `data` and `previousData` removed, `payloadOmitted: true`. The default limit is the server's `max_payload` minus 64 KiB. Consumers re-read by id. | `NATS/NatsEventPublisher.java:65-68,158-185,230-245,252-266`; `NATS/NatsProperties.java:24-31`; `W/listener/SearchIndexListener.java:118-130`; `G/listener/RealtimeBridge.java:79-80,102-103` |
| R11 | Every event carries `Nats-Msg-Id` = `eventId` and `X-Tenant-Id` = `tenantId`, plus W3C trace context when a trace is active. | `NATS/NatsEventPublisher.java:62,187-193` |
| R12 | A consumer compares `X-Tenant-Id` with the body's `tenantId`; on a mismatch the message is acknowledged and discarded, never applied or retried. | `NATS/NatsSubscriptionManager.java:444-476` |
| R13 | `KELTA_RECORDS` holds `kelta.record.changed.>` for 24 h, with a duplicate window of the smaller of 2 minutes and the max age. | `NATS/JetStreamInitializer.java:43-45,101-104` |
| R14 | The other public streams keep their names, subjects and max ages: `KELTA_TRIGGERS` 24 h, `KELTA_EVENTS` 24 h, `KELTA_AVAILABILITY` 1 h, `KELTA_VIDEO_SESSION` 24 h. Each is provisioned by the slice or module that owns it, through this slice's mechanism. | `NATS/JetStreamInitializer.java:51-53,63-65,79-81,85-87` |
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
| C4 | Per-record order is guaranteed across processes: partition by (tenant, collection, recordId), one drainer per partition, publish in `seq` order. A new header `Kelta-Outbox-Seq` lets a consumer drop a stale event per record (Q2). No order across records. | yes: new header; order holds across pods | Spike j §4. Today two pods writing one record can publish out of order. |
| C5 | Record events are emitted only by the write pipeline (slice 08), after the row write, for every write that changes a row, including writes from flows, imports and services that go through the engine. The five hand-built record events are gone; their writes go through the engine (§4). | yes: one shape for all record events | Ordering needs the event after the row lock. Today's hand-built events have other shapes (§4). |
| C6 | The tenant of the event, its subject and `X-Tenant-Id` come from the transaction's tenant, never from a record field and never a literal fallback. | no (except today's fallback case) | Rule 3. Today `QE:872-882` falls back to the literal `default`. |
| C7 | `userId` is the acting principal: the authenticated user, the flow actor, or `system` for platform work. Today an update or delete event carries the record's creator. | yes | Today `QE:887-893` reads `createdBy` before `updatedBy`. Flows started by such an event run as, and stamp, the wrong user (`W/listener/FlowEventListener.java:107,155`; `W/service/FlowActorResolver.java:56-58`). |
| C8 | `correlationId` is the request id of the writing request (the id error bodies carry as `meta.requestId`), or the flow execution's correlation id. Today it is always `null`. | yes | Tracing an event back to its request. |
| C9 | `eventId` is a UUIDv7 (time-ordered) instead of v4. | yes (still a UUID) | Same id rule as spec 03 C25; sortable dead-letter and log searches. |
| C10 | Oversize events: a record event over the limit is stored slim at enqueue time. Any other event over the limit, or a slim record event still over it, fails the write with `500 INTERNAL_ERROR` and rolls it back. | yes: such a write now fails instead of losing its event | Spike j decision 5. Today the event is logged and dropped. |
| C11 | No in-flight publish cap. Back-pressure is the outbox depth, which is measured and alerted. | no | Today the 1000-permit semaphore drops events silently (`NATS/NatsEventPublisher.java:150-157`). |
| C12 | Only `MaxPayloadExceeded` is permanent and moves the row to `outbox_dead`; every other error retries and blocks only its partition. `kn-core outbox dead` (`list`, `replay`, `discard`) manages dead rows. | no | Spike j decision 6. |
| C13 | Relay tasks run in every `kn-core serve` process, are woken in-process by `commit`, and poll every 100 ms for other rows. No `NOTIFY` in the business transaction, no `LISTEN`, no direct database URL. | no | `NOTIFY` in the transaction caps commits at about 850/s; `LISTEN` does not work through PgBouncer transaction mode (spike j decision 1). |
| C14 | Every relay step has a timeout: 5 s per publish ack, `idle_in_transaction_session_timeout` 15 s and the platform `statement_timeout` on the relay transaction; the outbox tables get per-table autovacuum settings; an alert watches `backend_xmin` age. | no | `ROADMAP.md` rule 5; spike j §5 (a held snapshot grew the outbox heap 84-fold). |
| C15 | Streams are provisioned by `kn-core migrate` (`provision-streams`), which creates or updates them to the declared configuration and fails on an immutable mismatch. `serve` creates nothing and is not ready until its streams exist. | no | Today every pod adds missing streams at start, never updates an existing one, and only logs a failure (`NATS/JetStreamInitializer.java:88-117`). |
| C16 | Config broadcast is one generic event per config write on `kn.config.<collection>.changed.<tenantId>` in stream `KN_CONFIG`. It replaces the 16 `kelta.config.*` families, `kelta.cerbos.policies.changed` and stream `KELTA_CONFIG`. No legacy mirror: these subjects are internal (Appendix A). | only to a reader of internal subjects | Spec 03 item 6; one handler per collection instead of one hand-written publisher per resource. |
| C17 | A broadcast consumer recreates itself after a reconnect, two missed heartbeats or a consumer-sequence skip, and its handler first receives a `reloaded` delivery. | no (a process no longer stays stale) | Today broadcast consumers are ephemeral push consumers without a heartbeat (§4); spike h #15 saw the async-nats ordered consumer return only after missed heartbeats. |
| C18 | Work consumers nak on a handler error or timeout instead of swallowing it; the handler timeout is below the ack wait; the last failed delivery goes to `event_dead_letter` with a metric; a new durable starts at "new". | yes: a transient failure is retried | Today handlers catch every exception and ack (`W/listener/FlowEventListener.java:166-169`, `W/listener/SearchIndexListener.java:109-111`), the last nak drops the message with a log line, and a new durable starts at "last". |
| C19 | `kn_nats::StaleFilter` lets a state-applying consumer drop an event older than one it already applied for the same record. | no | Two replicas of a work consumer can apply one record's events out of order today (search index). |
| C20 | A message on `kelta.record.changed.>` or `kn.>` without `X-Tenant-Id` is discarded and counted, like a mismatch (R12). | no (for Kelta's own publishers) | Today a missing header is accepted and the body's tenant is trusted. |
| C21 | Cache invalidations (`kn.inval.<cache>.<key>`, stream `KN_INVAL`) and KV writes (`$KV.<bucket>.<key>`) go through the outbox. The mechanism ships here; slices 09b and 10 are its first users. | no | Spike h #6 and #15: a revocation or invalidation must not be lost or published for a rolled-back write. |
| C22 | Outbox and consumer metrics are OpenTelemetry instruments (names in §1) that actually count, with shipped alerts. | no | Today `kelta.nats.publish.success`, `.failure` and `.dropped` are registered and never incremented (`NATS/NatsEventPublisher.java:128-148`). Spike j decision 11. |
| C23 | Each process names its NATS connection after its binary. An optional credentials file and per-service publish and subscribe permissions are part of the deploy templates (Q12). | no | Today there is no NATS authentication in code; credentials can only come inside the URL (`NATS/NatsConnectionManager.java:26-39`). |
| C24 | The outbox uses `kn_db::queue` in hold-in-transaction mode only. The lease mode (jobs, bulk work, flow steps) is designed by the Phase 3 flow slice on the same tables (Q10). | no | Spike j decisions 7 and 8 belong to the job families. |
| C25 | `PlatformTx` code (`migrate`, platform services) enqueues through `enqueue_platform` with an explicit tenant and a label; a `TenantTx` enqueues only for its own tenant (RLS `WITH CHECK`). `migrate` emits the same events an API write would. | no | Spec 03 has `migrate` emit `ConfigChanged` under a `PlatformTx`; spike j allowed only `TenantTx` (Q21). |
| C26 | An `OutboxReceipt` exists only after the enqueuing transaction has committed, through `kn_outbox::commit`. | no | Spec 03's registry rule: `local_echo` must not compile for an uncommitted write. |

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
| Stream `KELTA_PRESENCE` | presence is ephemeral; slice-owner decision in the edge slice (Phase 2), recommended core NATS | `NATS/JetStreamInitializer.java:56-58`; `G/websocket/PresenceService.java:218-230` |
| Add-if-absent stream creation in every pod at start | replaced by migrate provisioning (C15) | `NATS/JetStreamInitializer.java:93-117` |
| `DeliverPolicy.Last` for a new durable | reference bug: a new durable re-processes one old message | `NATS/NatsSubscriptionManager.java:184` |
| The `queueGroup` string on a subscription | unused by the pull consumer, whose durable name is the subscription name | `EV/EventSubscription.java:30,138-182`; `NATS/NatsSubscriptionManager.java:177-240` |
| Swallow-and-ack in queue handlers | reference bug (C18) | `W/listener/FlowEventListener.java:166-169`; `W/listener/SearchIndexListener.java:109-111` |
| The literal `default` tenant fallback | reference bug (C6) | `QE:872-882` |
| `userId` from `createdBy` before `updatedBy` | reference bug (C7) | `QE:887-893` |
| `kelta.nats.max-inflight-publishes`, `kelta.nats.connection-name` | no in-flight cap (C11); connection named after the binary (C23) | `NATS/NatsProperties.java:16-22` |
| `NatsHealthIndicator` | NATS health is spec 01 R4 | spec 01 |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Slice order: build 05 before 03 and 04.** Spec 03 Q1 asks for it: 03's stage 12 and
  registry rule import 05's types (`OutboxReceipt`, `ConfigDelivery`), and its cross-process
  drafts need the relay. Spec 04 depends on both (its Q16). This slice needs nothing from 03
  or 04: its tunables are compiled defaults until 04 seeds them (as spec 02's are), and
  `ConfigChanged` emission is 03's. *Recommendation:* order 01 → 02 → 05 → 03 → 04; row 03
  depends on "02, 05", row 04 on "03, 05" (row 07 already lists 05). The README is not
  changed by this draft; Craig edits it after review. This also fixes M10 (03 and 04 rows lack
  05).
- **Q2. Is `Kelta-Outbox-Seq` part of the public contract?** *Recommendation:* yes, documented
  as an opaque integer header that increases with commit order for one record. A consumer may
  compare two values for the same record only. It costs nothing and lets external consumers
  drop stale events the way C19 does.
- **Q3. Partition count.** *Recommendation:* a constant `P = 16` in `kn-outbox`, with the
  partition rows created by the outbox migration. A change is a code change plus a migration
  that refuses to run unless the outbox is empty, with all writers stopped. Not a runtime
  setting: two processes with different P would put one record into two partitions and break
  C4.
- **Q4. Where relays run, and kn-identity.** *Recommendation:* every `kn-core serve` process
  runs 4 drain tasks (all-in-one and split). kn-identity embeds `kn-outbox` for its revocation
  writes and runs 2 drain tasks on the same tables if it shares the database; if it gets its
  own database (slice 09a), it gets its own outbox tables from the same migration. No
  separate relay deployment in Phase 1.
- **Q5. One outbox for every family.** *Recommendation:* yes. One table, one relay, one set of
  metrics; the record and config events of one write share a partition and keep their order;
  spike j decision 10 found the mechanism subject-agnostic.
- **Q6. Which publish errors are permanent.** *Recommendation:* only `MaxPayloadExceeded`.
  "No stream matches the subject" is a deploy error (a missing stream): retry and alert on
  oldest-row age rather than dead-letter, so nothing is lost while it is fixed.
- **Q7. The `userId` fix (C7).** *Recommendation:* fix it here. Do not write any acceptance
  test that pins today's creator-as-actor behavior. Report it to today's Kelta as a separate
  fix, since flows started from an update or delete run as the record's creator.
- **Q8. Poll fallback.** *Recommendation:* 100 ms. The in-process wake covers writes in the
  same process; the poll covers `migrate`, other pods and kn-identity. Idle cost: 10 claim
  queries per second per task, 40 per process. Spike j: 250 ms fails the lag target when
  wakes are lost, 20 ms costs 50 queries per second per task. The in-process wake was not
  measured in spike j; this slice's lag test measures it.
- **Q9. Retention of `KN_CONFIG` and `KN_INVAL`.** Broadcast consumers start at "new" and
  reload after a gap, so retention serves debugging and the duplicate window only.
  *Recommendation:* `KN_CONFIG` 24 h (today `KELTA_CONFIG` keeps 7 d), `KN_INVAL` 5 min.
- **Q10. Job-queue families (spike j decisions 7 and 8).** *Recommendation:* defer to the
  Phase 3 flow-engine slice: lease length, heartbeat, whether a killed worker's expired lease
  counts as an attempt, and the handler timeout. Phase 1 ships only the hold-in-transaction
  mode the outbox uses.
- **Q11. Work consumers and `event_dead_letter` in Phase 1.** No Phase 1 slice has a work
  consumer (search is Phase 2, flows Phase 3). *Recommendation:* ship the work consumer and
  the dead-letter table here anyway, tested with an internal test consumer, because this slice
  owns the subscription infrastructure and Phase 2 search needs it first.
- **Q12. NATS authentication and permissions.** Security-relevant. *Recommendation:* add an
  optional bootstrap variable `NATS_CREDS_FILE` to spec 01's table (a spec 01 change, M9) and
  ship a deploy template with per-service permissions: kn-core and kn-identity publish
  `kelta.record.changed.>`, `kn.>` and `$KV.>`; kn-edge only subscribes; external pollers may
  publish only to their ingest subjects. The reviewer bot reviews the template.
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
- **Q16. Writes outside the engine.** Some services write rows with direct SQL (for example
  login timestamps and token tables); today those writes emit no event. *Recommendation:* keep
  that. A slice whose direct write has a consumer must call `core_outbox::emit_record_changed`
  itself and list it in its spec.
- **Q17. Repos for this slice.** The README row says kn-core, but kn-identity needs the outbox
  and kn-edge needs the consumers. *Recommendation:* `kn-outbox` and `kn-nats` live in
  kn-sdk-rust (next to `kn-db`), `core-outbox` and `core-events` in kn-core; the row's repo
  column becomes "kn-sdk-rust, kn-core".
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
  enqueue takes only a `TenantTx`.** *Recommendation:* `enqueue_platform` with an explicit
  tenant and a label (C25). `migrate` uses the system tenant for shared rows and the row's
  tenant otherwise.
- **Q22 (M4). Spec 04 Appendix A keeps `events.publish.max-in-flight` (default 1000).** This
  slice has no in-flight cap (C11). *Recommendation:* drop the key from spec 04; the relay's
  `outbox.relay.batch-size` bounds unacked publishes per task.
- **Q23 (M5). Spec 04 Appendix A describes `events.max-payload-bytes` 0 as "no cap".** In the
  reference 0 means the server's `max_payload` minus 64 KiB (`NATS/NatsProperties.java:24-31`).
  *Recommendation:* keep the reference meaning and fix spec 04's wording.
- **Q24 (M6). Where the registry types and the dispatcher live.** Spec 03 puts
  `ConfigRegistry`, `ConfigDelivery` and the dispatcher in kn-core `core-events`; spec 04 Q21
  puts them in a kn-sdk-rust crate `kn-config-events`, because kn-edge and kn-identity hold
  registries too. *Recommendation:* they live in kn-sdk-rust `kn-nats` (module `config`),
  `local_echo` and `emit_config_changed` live in kn-core `core-events`, and `core-events`
  re-exports the registry types, so spec 03's names `core_events::{ConfigChanged,
  ConfigRegistry, ConfigDelivery, OutboxReceipt, local_echo}` still resolve.
- **Q25 (M8). `ROADMAP.md` says the outbox is "woken by LISTEN/NOTIFY"** and puts
  `core-outbox` and `core-events` in kn-core only. *Recommendation:* change it to "woken in
  process after commit, with a poll fallback" and add `kn-outbox` and `kn-nats` to the
  kn-sdk-rust crate list. Craig edits the ROADMAP after review.
- **Q26 (M11). Spec 04's 1 s propagation budget is end to end;** only the outbox-to-stream half
  is measured. *Recommendation:* this slice's integration test measures commit to handler on a
  second process (p99 at 1k config writes per second over 60 s) and fails above 1 s; the
  number goes into this spec when it is built.

## 6. Test map

Black-box drafts are in `acceptance-drafts/p1-05/`. None has run yet. Those marked "should
pass" check behavior kept from today and must pass on today's stack before kn-acceptance adopts
them; "new-stack only" checks a deliberate change (`SHOW_TODAY=1` shows today's behavior). The
drafts read NATS directly, as an external consumer of the public streams would, so they need the
NATS URL of the stack. On kn the HTTP parts need slices 06, 07, 08, 09a and 10, so they first
run at the Phase 1 gate.

Internal tests use spec 02's `sqlx::test` databases and a NATS server started by the test
harness (`nats-server -js` in a container). "Crash suite" is spike j's `run-suite.sh`
scenarios, ported into kn-sdk-rust `kn-outbox/tests/crash.rs` and run nightly.

| Rule | Test | Where |
|---|---|---|
| R1 | `record-events.spec.ts › create publishes one record.created event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R1 | `record-events.spec.ts › update publishes one record.updated event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R1 | `record-events.spec.ts › delete publishes one record.deleted event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R1 | `core_query::it::system_collection_write_emits_record_event` | kn-core integration (slice 08) |
| R2 | `record-events.spec.ts › refused writes publish nothing` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R2 | `kn_outbox::it::rollback_leaves_no_row` | kn-sdk-rust integration |
| R3 | `record-events.spec.ts › create publishes one record.created event` (envelope keys) | `kn-acceptance` `platform/` (should pass; not yet run) |
| R3 | `core_outbox::tests::envelope_golden` (`insta` JSON snapshot) | kn-core unit |
| R4 | `record-events.spec.ts › create publishes one record.created event` (payload keys) | `kn-acceptance` `platform/` (should pass; not yet run) |
| R4 | `core_outbox::tests::payload_omitted_only_when_true` | kn-core unit |
| R5 | `record-events.spec.ts › create publishes one record.created event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R5 | `core_outbox::tests::created_payload_without_server_only_fields` | kn-core unit |
| R6 | `record-events.spec.ts › update publishes one record.updated event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R6 | `core_outbox::tests::changed_fields_skip_updated_at` | kn-core unit |
| R7 | `record-events.spec.ts › delete publishes one record.deleted event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R8 | `record-events.spec.ts › refused writes publish nothing` (unknown id cases) | `kn-acceptance` `platform/` (should pass; not yet run) |
| R9 | `record-events.spec.ts › create publishes one record.created event` (flags `false` on a plain collection) | `kn-acceptance` `platform/` (should pass; not yet run) |
| R9 | `core_outbox::tests::masked_and_owner_scoped_flags` | kn-core unit |
| R10 | `record-events.spec.ts › an oversized record publishes a slim event` (`LARGE_EVENT=1`) | `kn-acceptance` `platform/` (should pass; not yet run) |
| R10 | `core_outbox::tests::slim_over_limit`, `core_outbox::tests::limit_default_from_server_info` | kn-core unit |
| R11 | `record-events.spec.ts › create publishes one record.created event` (headers) | `kn-acceptance` `platform/` (should pass; not yet run) |
| R11 | `kn_outbox::it::relay_sets_headers` | kn-sdk-rust integration |
| R12 | `kn_nats::consumer::tests::tenant_header_mismatch_is_discarded` | kn-sdk-rust unit |
| R13 | `streams.spec.ts › KELTA_RECORDS keeps its subjects, retention and duplicate window` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R14 | `streams.spec.ts › the other public streams keep their names, subjects and retention` | `kn-acceptance` `platform/` (should pass; not yet run; on kn by `KN_PHASE`) |
| R15 | `kn_nats::it::broadcast_reaches_every_process` | kn-sdk-rust integration |
| R16 | `kn_nats::it::work_consumer_one_process_per_message`, `kn_nats::it::work_consumer_redelivers_after_nak` | kn-sdk-rust integration |
| R17 | `kn_nats::it::durable_config_change_keeps_position` | kn-sdk-rust integration |
| R18 | `kn_nats::it::subscribe_retries_until_stream_exists` | kn-sdk-rust integration |
| R19 | `kn_nats::it::reconnects_after_server_restart` | kn-sdk-rust integration |
| R20 | `kn_core::lifecycle::tests::shutdown_drains_nats_before_db` | kn-core unit (spec 01 harness) |
| R21 | `kn_nats::metrics::tests::consumer_instruments` | kn-sdk-rust unit |
| R22 | `acceptance-drafts/p1-03/config-broadcast.sh` (spec 03 R25–R27), `acceptance-drafts/p1-04/settings-propagation.sh` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R22 | `core_events::it::config_change_reaches_second_process` | kn-core integration |
| R23 | `core_events::it::system_collection_record_event_evicts_cache_on_second_process` | kn-core integration (slice 08 owns the cache) |
| R24 | `kn_outbox::tests::non_envelope_body_is_relayed_unchanged` | kn-sdk-rust unit |
| R24 | Phase 3 flow slice draft `flows/publish-event.spec.ts` | `kn-acceptance` (written by the Phase 3 slice) |
| R25 | `kn_nats::consumer::tests::ingest_tenant_from_subject` | kn-sdk-rust unit |
| R26 | `lost-event.spec.ts › every committed write publishes exactly one event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| R26 | `kn_outbox::it::republish_inside_window_is_dropped` | kn-sdk-rust integration |
| R27 | `record-events.spec.ts › another tenant's filter sees none of these events` (needs tenant B) | `kn-acceptance` `platform/` (should pass; not yet run) |
| R28 | `record-events.spec.ts › sequential updates arrive in order` | `kn-acceptance` `platform/` (should pass; not yet run) |
| C1 | `lost-event.spec.ts › no event is lost or invented when a writer is killed` (new-stack only; `KILL_CMD`) | `kn-acceptance` `platform/` (not yet run) |
| C1 | crash suite: `crash_relay_kill9`, `crash_writer_kill`, `rollback_mix` | kn-sdk-rust integration (nightly) |
| C2 | `lost-event.spec.ts › every committed write publishes exactly one event` (unique `eventId`s) | `kn-acceptance` `platform/` (should pass; not yet run) |
| C2 | crash suite: `crash_between_ack_and_delete` | kn-sdk-rust integration (nightly) |
| C3 | `lost-event.spec.ts › writes during a NATS outage keep their events` (new-stack only; `NATS_KILL_CMD`) | `kn-acceptance` `platform/` (not yet run) |
| C3 | crash suite: `crash_nats_kill` | kn-sdk-rust integration (nightly) |
| C4 | `record-events.spec.ts › Kelta-Outbox-Seq increases per record` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C4 | `kn_outbox::tests::partition_is_stable_fnv1a` (golden values), `kn_outbox::it::one_drainer_per_partition`, `kn_outbox::it::per_record_order_under_concurrent_writers` | kn-sdk-rust unit and integration |
| C5 | `core_query::it::every_write_path_emits_once` | kn-core integration (slice 08) |
| C5 | `lost-event.spec.ts › every committed write publishes exactly one event` | `kn-acceptance` `platform/` (should pass; not yet run) |
| C6 | `core_outbox::tests::tenant_comes_from_tx` | kn-core unit |
| C7 | `record-events.spec.ts › userId is the acting user` (new-stack only; needs `SECOND_TOKEN`) | `kn-acceptance` `platform/` (not yet run) |
| C7 | `core_outbox::tests::user_id_is_actor` | kn-core unit |
| C8 | `record-events.spec.ts › correlationId is set` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C8 | `core_outbox::tests::correlation_id_is_request_id` | kn-core unit |
| C9 | `record-events.spec.ts › eventId is a UUIDv7` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C10 | `record-events.spec.ts › an oversized record publishes a slim event` (`LARGE_EVENT=1`; slim half) | `kn-acceptance` `platform/` (should pass; not yet run) |
| C10 | `core_outbox::tests::non_record_event_over_limit_fails_write`, `core_outbox::tests::slim_still_over_limit_fails_write` | kn-core unit (no black-box way to make a slim event too big) |
| C11 | `kn_outbox::it::ten_thousand_writes_no_drop` (burst above today's cap) | kn-sdk-rust integration |
| C12 | `kn_outbox::it::max_payload_exceeded_dead_letters`, `kn_outbox::it::transient_error_blocks_only_its_partition` | kn-sdk-rust integration |
| C12 | `kn_core::cli::it::outbox_dead_replay_and_discard` | kn-core integration |
| C13 | `kn_outbox::it::commit_wakes_relay_in_process`, `kn_outbox::it::poll_picks_up_rows_from_another_process`, `kn_outbox::it::lag_p99_at_1k_per_second` | kn-sdk-rust integration |
| C14 | `kn_outbox::it::ack_timeout_retries`, `kn_outbox::it::relay_tx_sets_idle_timeout` | kn-sdk-rust integration |
| C14 | `kn_outbox::it::schema_snapshot` (`insta` of the tables, reloptions and policies) | kn-sdk-rust integration |
| C15 | `kn_core::migrate::it::provision_streams_creates_and_updates`, `kn_core::migrate::it::provision_streams_fails_on_immutable_mismatch`, `kn_core::it::serve_not_ready_until_streams_exist` | kn-core integration |
| C15 | `streams.spec.ts › KN_CONFIG and KN_INVAL replace KELTA_CONFIG` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C16 | `config-events.spec.ts › creating a collection publishes one kn.config event with ids only` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C16 | `config-events.spec.ts › adding a field publishes one kn.config event naming its collection` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C16 | `config-events.spec.ts › a refused config write publishes nothing` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C17 | `kn_nats::it::broadcast_recreates_after_nats_restart_and_reloads`, `kn_nats::it::consumer_sequence_skip_delivers_reloaded` | kn-sdk-rust integration |
| C18 | `kn_nats::it::handler_error_naks`, `kn_nats::it::handler_timeout_naks_before_ack_wait`, `kn_nats::it::last_failed_delivery_dead_letters`, `kn_nats::it::new_durable_starts_at_new` | kn-sdk-rust integration |
| C19 | `kn_nats::stale::tests::drops_older_seq_for_same_record` | kn-sdk-rust unit |
| C20 | `kn_nats::consumer::tests::missing_tenant_header_is_discarded` | kn-sdk-rust unit |
| C21 | `kn_outbox::it::inval_and_kv_messages_relay` | kn-sdk-rust integration |
| C21 | `streams.spec.ts › KN_CONFIG and KN_INVAL replace KELTA_CONFIG` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C22 | `kn_outbox::metrics::tests::instruments_count`, `kn_nats::metrics::tests::consumer_instruments` | kn-sdk-rust unit |
| C23 | `kn_nats::tests::connection_name_is_binary_name`; deploy template review (Q12) | kn-sdk-rust unit; reviewer bot |
| C24 | `kn_outbox::it::schema_snapshot` (hold mode only: no lease columns used) | kn-sdk-rust integration |
| C25 | `kn_outbox::it::tenant_tx_cannot_enqueue_for_other_tenant`, `kn_outbox::it::platform_enqueue_takes_explicit_tenant` | kn-sdk-rust integration |
| C25 | `kn_core::migrate::it::package_apply_emits_config_changed` | kn-core integration |
| C26 | `trybuild` `kn_outbox::ui::receipt_needs_commit`, `kn_outbox::tests::commit_refuses_foreign_pending` | kn-sdk-rust unit |
| C26 | spec 03 `trybuild` `local_echo` refuses an uncommitted receipt | kn-core unit (spec 03) |

The lost-event search assertion (`lost-event.spec.ts › the search index sees every committed
create`, `SEARCH_CHECK=1`) maps to no rule of this slice; it runs on kn from `KN_PHASE=2` (Q18).

Totals: 28 rules, 26 changes, 84 test-map rows (34 name a kn-acceptance draft: 32 in
`acceptance-drafts/p1-05/`, one row for the existing p1-03 and p1-04 propagation drafts, one
for a Phase 3 draft; 50 name an internal kn-sdk-rust or kn-core test or a review).

## 7. Contracts touched

- `kn-protocol`:
  - `schemas/events/platform-event.v1.schema.json` (the envelope),
    `schemas/events/record-changed.v1.schema.json` (public payload, with a golden example per
    change type), `schemas/events/cache-invalidated.v1.schema.json`; spec 03's
    `config-changed.v1.schema.json` loses the envelope fields (Q20).
  - `asyncapi/public.v1.yaml`: the public subjects and streams (`kelta.record.changed.>` on
    `KELTA_RECORDS` now; `kelta.trigger.>`, `kelta.event.>` and the module subjects when their
    slices land), the headers table, and the delivery guarantees (exactly once in the stream,
    per-record order, at least once to a consumer).
  - `event-types` catalog entries: `record.created`, `record.updated`, `record.deleted`,
    `kn.cache.invalidated` (spec 03 adds `kn.config.changed`).
  - No OpenAPI change and no new error code (C10 uses `INTERNAL_ERROR`).
- NATS: streams `KELTA_RECORDS`, `KN_CONFIG`, `KN_INVAL` provisioned; subjects
  `kelta.record.changed.<tenantId>.<collectionName>`, `kn.config.<collection>.changed.<tenantId>`,
  `kn.inval.<cache>.<key>`; headers `Nats-Msg-Id`, `X-Tenant-Id`, `Kelta-Outbox-Seq`,
  `traceparent`, `tracestate`.
- Database (kn-sdk-rust `kn-outbox/docs/schema.md`, linked from kn-core `docs/schema.md`): the
  outbox migration (`outbox`, `outbox_dead`, `outbox_partition`, `event_dead_letter`); the
  migrate step list gains `provision-streams` before `load-core-metadata-package`.
- Rust API (rustdoc): `kn_outbox::{OutboxMessage, PartitionKey, PendingReceipt, OutboxReceipt,
  enqueue, enqueue_platform, commit, commit_platform, Relay}`; `kn_nats::{Nats, PlatformEvent,
  headers, StreamDecl, broadcast, work, StaleFilter, config::{ConfigRegistry, ConfigDelivery}}`;
  `core_outbox::emit_record_changed`; `core_events::{ConfigChanged, emit_config_changed,
  local_echo}` plus the re-exports (Q24); kn-db `TenantTx::id`, `PlatformTx::id` (Q19).
- CLI: `kn-core outbox dead list|replay|discard`, `kn-core events dead list|replay|discard`.
- Bootstrap (spec 01): optional `NATS_CREDS_FILE` (Q12).

## 8. Docs to update

- kn-sdk-rust `CLAUDE.md`: how to publish an event (enqueue in the write's transaction, commit
  with `kn_outbox::commit`, never publish to NATS directly), how to add a stream (declare it,
  migrate provisions it), the consumer kinds, and the pitfall entries "publishing outside the
  outbox" and "a core subscription on a stream subject".
- kn-core `CLAUDE.md`: record events come only from the write pipeline; config registries
  mutate only through a `ConfigDelivery`; the `outbox dead` commands.
- kn-core `docs/events.md`: the event families, subjects, streams, headers and guarantees,
  generated in part from the stream declarations by a test that fails when stale.
- kn-core `docs/runbooks/outbox.md`: dead rows, a stuck partition, xmin hold-back.
- `ROADMAP.md`: wake-up wording and crate list (Q25). Craig edits it after review.
- `specs/p1/README.md`: the order and dependencies (Q1) and the repo column (Q17), after
  review; status cell now.
- Spec 02 (Q19), spec 03 (Q20, Q24), spec 04 (Q22, Q23), spec 01 (Q12): one-line follow-ups
  after review.
- `inventory/features.yaml` and `inventory/sources/nats-subjects.json`: Q15; the three rows
  green when the drafts pass on both stacks.
- This status line.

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
| 2 | `kelta.availability.matched` (an `eventType`, carried on `kelta.trigger.<tenantId>.availability`) | `W/listener/AvailabilityEventListener.java:174-176` | `worker-nats-trigger` queue (`WSUB:124`) via `kelta.trigger.>` | `KELTA_TRIGGERS` (inventory says `KELTA_AVAILABILITY`, Q15) | `PlatformEvent<Map>` ids-and-counts summary | public (tenant flows react to it) | moved to kn-alerting (Phase 6), name kept |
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
| 22 | `kelta.event.<tenantId>.<topic>` | `PublishEventActionHandler.java:94-117` via `W/config/FlowConfig.java:276-297` | none in the platform | `KELTA_EVENTS` | flat JSON (R24) | public (egress) | kept (Phase 3), through the outbox |
| 23 | `kelta.presence.<tenantId>` | `G/websocket/PresenceService.java:218-230` (raw publish, no envelope) | `gateway-presence` broadcast (`GSUB:101`) | `KELTA_PRESENCE` | `Map{tenantId, type, resource, user}` | internal | renamed: `kn.presence.<tenantId>` on core NATS, not through the outbox (edge slice, Phase 2) |
| 24 | `kelta.record.changed.<tenantId>.<collectionName>` | `W/event/NatsRecordEventPublisher.java:38-46` (from `QE`) and the five hand-built sites (§4) | `gateway-realtime` (`GSUB:67`), `gateway-record-routes` (`GSUB:71`), `worker-system-collection-cache` (`WSUB:187`) broadcast; `worker-flows` (`WSUB:113`), `worker-search-index` (`WSUB:117`), `worker-svix-records` (`WSUB:226-231`), `worker-module-events` (`W/module/ModuleEventDeliveryListener.java:69-71`) queue | `KELTA_RECORDS` | `PlatformEvent<RecordChangedPayload>` | public | kept, through the outbox (this slice) |
| 25 | `kelta.trigger.<tenantId>.<topic>` | external publishers; `AvailabilityEventListener.java:174-176`; `W/service/LiveKitWebhookService.java:164` | `worker-nats-trigger` queue (`WSUB:124`) | `KELTA_TRIGGERS` | arbitrary JSON, no envelope | public (ingest) | kept (Phase 3) |
| 26 | `kelta.video.session.<tenantId>.<sessionId>` | `W/service/LiveKitWebhookService.java:150-158` | none in the platform (bridged to `kelta.trigger`) | `KELTA_VIDEO_SESSION` | `PlatformEvent<VideoSessionPayload>` | possibly external (Q13) | moved to kn-telehealth (Phase 6), subject kept |
| 27 | `kelta.worker.assignment.changed.<id>` | none | `gateway-config-assignment` broadcast (`GSUB:79`) | `KELTA_CONFIG` | — | internal | dropped (dead) |

### Streams (8)

| # | Stream today | Subjects | Max age | Kelta Next |
|---|---|---|---|---|
| 28 | `KELTA_RECORDS` | `kelta.record.changed.>` | 24 h | kept (this slice) |
| 29 | `KELTA_CONFIG` | `kelta.config.>`, `kelta.cerbos.>`, `kelta.worker.>`, `kelta.data.>` | 7 d | dropped; replaced by `KN_CONFIG` (C16) |
| 30 | `KELTA_TRIGGERS` | `kelta.trigger.>` | 24 h | kept (Phase 3) |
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
The public ones (rows 1, 2, 22, 24, 25) keep their names; rows 21 and 26 keep theirs until Q13
is settled.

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
