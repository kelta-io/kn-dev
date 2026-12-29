# Events

Every event Kelta Next publishes leaves through the transactional outbox: it is written in the
write's transaction and relayed to NATS JetStream after commit, so an event exists if and only
if its write committed. Contract: `kn-dev/specs/p1/05-outbox-events.md`; schemas in
`kn-protocol/schemas/events/` and `kn-protocol/asyncapi/internal.v1.yaml`. Every subject below is
internal: the external contract is the realtime record-change events kn-edge forwards to
clients.

## Families

| Family | Subject | Stream | Body | Partition key | Emitted by |
|---|---|---|---|---|---|
| record | `kelta.record.changed.<tenantId>.<collectionName>` | `KELTA_RECORDS` | `PlatformEvent<RecordChanged>` | (tenant, collection, recordId) | `core_outbox::Emitter::emit_record_changed`, from the write pipeline only (slice p1/08) |
| config | `kn.config.<collection>.changed.<tenantId>` (tenant) or `kn.config.<resource>.changed` (platform) | `KN_CONFIG` | `PlatformEvent<ConfigChanged>` | (tenant, collection, recordId) or (resource, recordId) | `core_events::emit_config_changed`, `emit_platform_config_changed` (slices p1/03, p1/04) |
| config reload | `kn.config.reload` (tenant or platform) | `KN_CONFIG` | `PlatformEvent<ConfigReload>` `{collection, tenantId}` (`tenantId` null: every tenant) | (tenant, collection) | `kn-core config refresh` (kn-sdk-rust `enqueue_reload`, `enqueue_platform_reload`; spec p2/41). Handlers get it as a `reloaded` delivery of that collection only. `KN_CONFIG`'s `kn.config.>` already holds the subject: no `streams sync` is needed |
| inval | `kn.inval.<cache>.<key>` | `KN_INVAL` | `PlatformEvent<CacheInvalidated>` | (cache, key) | slices p1/09b, p1/10 |
| kv | `$KV.<bucket>.<key>` | the bucket's stream | the value, no envelope | (bucket, key) | slice p1/09b |

The envelope (`kn_nats::PlatformEvent`) has, in order: `eventId` (UUIDv7, also `Nats-Msg-Id`),
`eventType`, `tenantId` (`null` only on a platform event), `correlationId` (the writing request's
id), `userId` (the acting principal, `null` when none acts), `timestamp` (RFC 3339 UTC),
`payload`.

**Record payload**: `collectionName`, `recordId`, `changeType` (`CREATED`, `UPDATED`,
`DELETED`), `data`, `previousData`, `changedFields`, `containsMaskedFields`, `ownerScoped`, and
`payloadOmitted` only when `true`. Server-only fields never appear. An event over
`events.max-payload-bytes` (`0`: the server's `max_payload` minus 64 KiB) is stored slim:
`data` and `previousData` removed, `payloadOmitted: true`; consumers re-read the record. Any
other event over the limit, or a slim one still over it, fails the write (`500 INTERNAL_ERROR`).

A ledger entry (kn-dev spec p10/04 R19) emits `record.created` in its posting's transaction, entries of a group in `line` order; a replay emits nothing and no other ledger event type exists. A `MONEY` value is the object `{amount, currency}` in `data`, `previousData` and `changedFields` (one entry, a change of currency alone included; kn-dev spec p10/03 R31).

A rollup write (spec p2/27) emits `record.updated` for the parent, in the child's transaction, and
only when the value changed. It makes no record version, and `updatedAt` stays.

## Headers

| Header | Value | On |
|---|---|---|
| `Nats-Msg-Id` | the `eventId` | every message |
| `X-Tenant-Id` | the outbox row's tenant | tenant events; absent on platform events |
| `X-Org-Node-Id` | the outbox row's `org_node_id`: the envelope's `orgNodeId` (kn-dev spec p9/06 R36, R37), the tenant's root (its id) for an event about no node | tenant events; absent on platform events |
| `Kelta-Outbox-Seq` | the outbox row's `seq` | every message; consumers drop a stale event per record with `kn_nats::StaleFilter` |
| `traceparent`, `tracestate` | the writing request's trace context | when a trace is active |

## Streams

Declared in `kn_nats::streams` and provisioned by `kn-core migrate` (`provision-streams`) or
`kn-core streams sync` (`kn migrate`, `kn streams sync` in the all-in-one binary); `serve` only
checks them and stays not ready until they exist. The same step and command then provision the
KV buckets of `kn_nats::buckets::CORE_BUCKETS` (`KN_REVOCATIONS`, spec p1/10: max age, history
and per-key TTL fixed in code, not settings). The max age and duplicate window are the
seeded defaults of the settings named in the last column (compiled defaults until slice p1/04
serves them). A duplicate window below 2 minutes (or the
max age, when shorter) is refused.

<!-- generated: streams (crates/kn-core/tests/events_doc.rs) -->
| Stream | Subjects | Tenancy per pattern | Max age | Duplicate window | Settings |
|---|---|---|---|---|---|
| `KELTA_RECORDS` | `kelta.record.changed.>`, `kelta.record.purged.>`, `kelta.record.erased.>`, `kelta.record.transitioned.>` | `kelta.record.changed.>`: tenant; `kelta.record.purged.>`: tenant; `kelta.record.erased.>`: tenant; `kelta.record.transitioned.>`: tenant | 24 h | 2 min | `events.stream.kelta-records.max-age-ms`, `events.stream.kelta-records.duplicate-window-ms` |
| `KN_CONFIG` | `kn.config.>` | `kn.config.*.changed.*`: tenant; `kn.config.*.changed`: platform; `kn.config.reload`: tenant or platform | 24 h | 2 min | `events.stream.kn-config.max-age-ms`, `events.stream.kn-config.duplicate-window-ms` |
| `KN_INVAL` | `kn.inval.>` | `kn.inval.>`: tenant or platform | 5 min | 2 min | `events.stream.kn-inval.max-age-ms`, `events.stream.kn-inval.duplicate-window-ms` |
| `KELTA_EVENTS` | `kelta.event.>` | `kelta.event.>`: tenant | 24 h | 2 min | `events.stream.kelta-events.max-age-ms`, `events.stream.kelta-events.duplicate-window-ms` |
<!-- end generated: streams -->

## Guarantees

- **Exactly once in the stream.** A crash between the ack and the delete re-publishes inside the
  duplicate window, and the server drops the copy (`Nats-Msg-Id`).
- **Per-record order.** Messages with one partition key reach their stream in commit order: one
  drainer per partition, publish in `seq` order. Nothing is promised across keys.
- **At least once to a consumer.** Consumers de-duplicate by `eventId`; state-applying ones also
  drop stale events with `Kelta-Outbox-Seq`.
- **Writes never depend on NATS.** While NATS is down, writes succeed and their events wait in
  the outbox; the process stays ready, `/actuator/health` reports the outage.
- **Tenant check.** Consumers discard (ack, count) a message whose `X-Tenant-Id` and envelope
  `tenantId` differ, or whose tenancy does not match its pattern above.
- **Node check** (kn-dev spec p9/06 R37). Consumers discard a message whose `X-Org-Node-Id` and
  envelope `orgNodeId` differ, and a platform event that names a node. An emitter that names a
  node sets both: `kn_nats::EventContext.org_node` and `OutboxMessage::with_org_node`.

## Event nodes (kn-dev spec p9/06 R36–R40)

- **Every tenant event names a node**, `orgNodeId`: a record event the record's node after the
  write (a delete the node it had; a move adds `previousOrgNodeId` to the payload), an org-node
  event its node, kn-identity's and kn-notify's events the caller's bound node (`nid`), and the
  tenant's root (its id) for an event about no node or a record of an unplaced collection.
- **The emitter checks reach** (R38): `core_outbox::Emitter` refuses (`EmitError::OutOfReach`) an
  event naming a node outside the write's transaction's reach, by the closure's point probe; a
  root-bound transaction reaches every node. A platform event is not probed.
- **The writer's binding** (R11): a record event's payload carries `actorOrgAssignment` (the
  writer's nearest live assignment covering the transaction's node, `core_org_tree::hop::Writers`)
  and `actorBoundAt` (when the write saw it alive); both are null for a system writer. A record
  trigger acts as the writer only through that assignment; null runs as `runAs`.
- **A deleted node** (R39): the record and event trigger consumers ack an event whose node no
  longer exists without a run, counted `node-deleted`.
- **Module deliveries** (R40) carry `event.orgNodeId`.

A record event carries no value of an encrypted field (spec p2/21 R7): `data` and `previousData`
leave it out, and on `UPDATED` `changedFields` names every supplied encrypted field without
comparing it, so an update of only such fields still emits, and a resend is no equality oracle.
Consumers re-read.

## Consuming

- **Config** (every process): register a handler per collection or platform resource on a
  `core_events::ConfigDispatcher`, subscribe before the registry's initial load, run the
  subscription as a critical background task. Registries change only through
  `ConfigRegistry::apply` with a `ConfigDelivery`; a `reloaded` delivery means "rebuild from the
  database". The writing process applies its own write with `ConfigDispatcher::echo(&receipt)`
  after commit; the broadcast copy has the same `eventId` and is skipped.
- **Broadcast** (every process): `kn_nats::Broadcast`, an ordered consumer starting at "new",
  recreated after a reconnect, two missed heartbeats or a sequence skip.
- **Work** (one process per group, redelivery, dead letters): `kn_nats::work` (spec p1/05). Its
  first user is search (spec p2/32): the durable `kn-core-search-indexer` on `KELTA_RECORDS`
  (`kelta.record.changed.>`, start "new"), created by `migrate`'s `provision`; `serve` runs it as
  the critical task `search indexer`. A message only names a record, so slim events, replays
  and reordering end on the latest row. Exhausted deliveries become `search_retry` rows of ids
  and an error class; a message with no usable tenant is counted and acked.

## Audit (spec p2/11)

`KN_AUDIT` is a stream apart: `WorkQueue` retention, no max age, `DiscardNew` at
`audit.queue.max-bytes`, one durable consumer, `kn-core-audit-writer`, that stores from the first
message. Nothing else reads it. Events reach it only through the audit queue (schema `audit_queue`
in core, `identity_audit_queue` in kn-identity) and that queue's own relay, so a full `KN_AUDIT`
stalls audit delivery alone: `KN_CONFIG`, `KN_INVAL` and kn-identity's revocation markers keep
flowing.

- **Catalog.** `event-types` (a read-only system collection, kn-protocol
  `schemas/events/event-types.v1.yaml`) lists every event; the `audit: true` entries add `severity`,
  `lane` and `detailsSchema`. `core_catalogs::event_types` checks the package records against
  `kn_audit::catalog`, the closed list the writer accepts.
- **Producers.** An action commits its audit event with it: `kn_audit::enqueue` writes the pending
  record and the queue row in the action's transaction, or the action does not commit. Edge reports
  come through `POST /internal/audit-events` (`audit::intake`).
- **Writer** (`audit_writer`). It checks the entry, the producer, the tenant, the schema version and
  the details; files anything it refuses as a dead letter (`event_dead_letter`, or
  `platform_event_dead_letter` when the tenant cannot be trusted), never acks one away. A copy refused again raises the
  `attempts` of its one row. It writes the
  platform row of a platform admin's action first, then the tenant row and the receipt: a receipt
  therefore implies both rows.
- **Pending pass** (`audit::pending`). Reads receipts through `POST /internal/audit-receipts/lookup`,
  deletes a pending record only on `STORED`, republishes after `audit.pending.republish-seconds`,
  and refreshes each tenant's lanes from its own `TenantTx`. It republishes nothing while a queue
  head is old or its probe fails.

Runbook: [`runbooks/audit-capacity.md`](runbooks/audit-capacity.md).

### Definition sets (kn-dev spec p10/11 R29)

`field-definition-set.created`, `.published`, `.retired` and `field-definition.created`, `.updated`,
`.deleted` (ordinary lane, `config`): the audit hook `field-definition-audit`
(`core_metadata::defined_sets::Audit`) enqueues each in the write's transaction. Details name the
set's field id, selector and version (none until published); an item's also name the set and the key.
No value. A published set and its items never change, so the trail of a definition is its sets.

### Audit store (kn-dev spec p10/19)

Every audit row stores `actor.kind` (`person`, `token`, `app`, `service`, `delegated`, `agent`,
`platform-admin`, `operator`, `system`, `anonymous`) and, for a module install acting for a user,
`actor.via.module` and `via.kind`. Rows are sealed into signed blocks by `core.audit.seal`, and each
sealed block enqueues the non-audit event `audit.block-sealed` on `KELTA_EVENTS`
(`kelta.event.<tenantId>.audit.block-sealed`; payload `{class, blockNo, blockHash, root, leafCount,
sealedAt, signerKid}`, no row data). A module's `events` subscription is the route to an external
anchor. See [`audit.md`](audit.md).

## Operating

The relay runs in every `serve` process (`events.outbox.relay.*`). Runbook:
[`runbooks/outbox.md`](runbooks/outbox.md). Metrics: `kn.outbox.depth`,
`kn.outbox.oldest_age_seconds`, `kn.outbox.lag_seconds`, `kn.outbox.published`,
`kn.outbox.duplicates`, `kn.outbox.transient_errors`, `kn.outbox.dead_letters`,
`kn.outbox.dead_rows`, and the `kn.events.consumer.*` instruments.

### Key events (kn-dev spec p10/18)

Audit entries `data-key.created`, `.rotated`, `.revoked`, `.restored`, `.destroyed`, `.rewrapped`
and `.provider-denied` (tenant stream) and the platform entries `key-provider.unavailable` and
`.recovered` carry ids, purposes and KEK references only, never key bytes. A state change also
broadcasts `kn.inval.data-key.<tenantId|platform>` on `KN_INVAL`
(`CacheInvalidated {cache: "data-key", key: <owner>}`) so every pod drops the owner's cached keys.
Emitted today: all but the provider-denied, unavailable and recovered entries (catalog only).

## Wire ids in outward events (kn-dev spec p10/09 R35, R36)

NATS payloads between kn services stay UUIDs. The publishers that send a tenant's client or module
something convert at the boundary: a module delivery's `event.id` (`evt_…`), `userId` (`usr_…`),
`orgNodeId` (`org_…`) and a record's id; a realtime `record.changed` frame's `recordId`
(`Engine::wire_id`, the registries as they are now); a flow run's `$.trigger.eventId`,
`$.record.id` and an event run's `$.input` (`core_flow_runs::wire_input`). `core_model::prefixes::REGISTER` is `kn-protocol/ids.yaml` (a unit test keeps them
equal). Not converted yet: the public webhook sender and `events`-type queries.
