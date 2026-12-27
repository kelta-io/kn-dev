# P4.05 — Events to and from modules: subscriptions, deliveries, dead letters, published events

> **Status:** ✅ Built (2026-11-13). PRs: kn-protocol [#199](https://github.com/kelta-io/kn-protocol/pull/199) and [#200](https://github.com/kelta-io/kn-protocol/pull/200),
> kn-sdk-rust [#80](https://github.com/kelta-io/kn-sdk-rust/pull/80) (v0.31.0), kn-core
> [#236](https://github.com/kelta-io/kn-core/pull/236) and [#239](https://github.com/kelta-io/kn-core/pull/239).
> Its black-box cases run in the Phase 5 gate's `kn-modules` entry (`acceptance/gate/p5.yaml`).
> §9's nine internal integration tests were written on 2026-12-06 (kn-dev [#995](https://github.com/kelta-io/kn-dev/pull/995)), and C12's
> four projection tests on 2026-12-08 (kn-dev [#1000](https://github.com/kelta-io/kn-dev/pull/1000)). Nothing in §9 is left unbuilt or
> unverified.
> Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-12).
> Not a security slice in the README's list, but its code PRs touch security paths: kn-core
> `crates/core-modules/` (the `subscriptions` contributor, the fan-out, the delivery handler, the
> publish route) and the record projection it calls for the principal (kn-core authz paths). They
> merge on green under rule 10's Phase 4 exception, and each PR body names the security paths it
> touches.
> **Repos:** kn-protocol, kn-core, kn-sdk-rust (`kn-nats` work consumers with owned names and a
> backoff list; `kn-audit` catalog entries), kn-dev (`acceptance/modules/`) · **Extractor
> session:** the p4/05 extractor session, 2026-11-12 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `a80f13e`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`. Short names: `EDL` =
`W/module/ModuleEventDeliveryListener.java`, `DLS` = `W/module/ModuleEventDeadLetterStore.java`,
`V222` = `kelta-worker/src/main/resources/db/migration/V222__module_event_dead_letter.sql`, `REG` =
`W/module/ExternalModuleRegistry.java`, `MP` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/module/ModuleManifestParser.java`,
`DOC9` = `.claude/docs/specs/module-platform/9-external-modules.md`, `IT` =
`kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/ExternalModuleInstallScenarioTest.java`.
Other slices' terms are used as defined there: installs, their `status`, the plan, consent,
contributors and `moduleWrite` (spec p4/03); the module call client, its headers and the principal
token (spec p4/02); admission, the breaker, counted failures and resolved settings (spec p4/04);
work consumers and `event_dead_letter` (specs p1/05, p2/11); `KELTA_EVENTS`, triggerable entries
and event flows (spec p3/09); record events (spec p1/05) and the record a reader sees in one (spec
p3/07 C6). The README's design calls 1, 3 and 5 apply; this spec changes one detail of call 5 (D1).

## 1. Scope

Inventory row: `core.modules.event-delivery`.

Today an installed module receives the record changes it subscribed to, signed, retried with a
backoff, and a delivery that never gets through is written to a table nobody can list or replay
(the row's finding). A module cannot publish an event: the two platform bridges that start tenant
flows do it for their modules with NATS credentials (spec p3/09 finding 4). Kelta Next keeps both
jobs on the engines Phases 2 and 3 built, and closes the gaps: a dead letter is listed and
replayed, a module's `4xx` is a refusal and not five retries, a subscription can name any catalog
event and not only record changes, and a module publishes its own events through the API as its
principal.

This slice builds:

- **Subscriptions.** A manifest `subscriptions[]` entry names `event-types` entries, and
  collections for the record events. The `subscriptions` contributor checks it at plan time against
  the catalog and the consent, and stores it as rows the fan-out reads.
- **The fan-out.** Two work consumers of core, on `KELTA_RECORDS` and `KELTA_EVENTS`, copy each
  event to one delivery message per subscribed active install on the stream
  `KN_MODULE_DELIVERIES`.
- **Deliveries.** A work consumer per install on that stream sends each delivery as a signed call
  to `POST {baseUrl}/events/{key}`, with the record as the install's principal reads it, behind
  spec p4/04's admission and breaker, retried on the platform's backoff list.
- **Dead letters.** A delivery that is refused or runs out of attempts is a row of
  `event_dead_letter`, the platform's one dead-letter table. `kn events dead` lists, replays and
  discards it, and so can the tenant's admin through the API.
- **Published events.** A module's package adds `event-types` entries it owns. The module
  publishes one with `POST /api/module-events` as its principal; it goes through the outbox to
  `KELTA_EVENTS`, so event flows start on it (spec p3/09) and other installs may subscribe to it.

It lifts spec p4/03 C10's `MODULE_CAPABILITY_UNSUPPORTED` blocker for `subscriptions`, and sets
`moduleWrite: host` on `event-types` (spec p4/03 C7). It moves no gate suite. Its black-box cases
are `acceptance/modules/tests/module-events.spec.ts` (`forSlice('p4/05')`), which the Phase 4 gate
runs (slice 15).

Out of scope: `runtime: wasm` subscriptions (spec p4/11 defines no world for one); external event
ingest (README → Not in Phase 4; D1 keeps its seam); realtime channels from modules; events as a
source of wait signals (spec p3/09 D5, still `later`).

### Terms

| Term | Meaning |
|---|---|
| subscription | One manifest `subscriptions[]` entry of an installed version, and its `tenant_module_subscription` rows (C4). |
| record entry | One of the `event-types` entries `record.created`, `record.updated`, `record.deleted`. |
| catalog event | An event of any other entry that reaches `KELTA_EVENTS`. |
| subscribable entry | A record entry, or a tenant-scope entry that reaches `KELTA_EVENTS`: a triggerable entry (spec p3/09 C2) or a module's entry (C20). |
| delivery | One message of `KN_MODULE_DELIVERIES`: one event for one subscription of one install (C6). Its id is the delivery id. |
| attempt | One signed call for a delivery. Every attempt has the same `Idempotency-Key`. |
| module entry | An `event-types` row a module's package added, owned by `module:<id>` (C20). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An installed module receives the record changes it subscribed to, by collection and change type, after the write committed. Delivery never holds a write. | `EDL:39-64`, `:155-197`; `MP:354-366`; `IT:373-381` |
| R2 | A delivery is signed by the platform, names the tenant and the install, and carries a short-lived token for the install's principal. | `EDL:221-224`; `IT:380-381` |
| R3 | The module sees the record as its principal may: server-only fields are never sent, fields hidden from its profile are absent, and the list of changed fields is filtered the same way. | `EDL:242-264`; `DOC9` §3.4 |
| R4 | Delivery is at least once. An attempt the module did not accept is retried with a backoff (5 s, 30 s, 2 min, 10 min, 1 h), every attempt carries the same event id, and the module dedupes on it. | `EDL:54-60`, `:118-142`; `IT:383-387` |
| R5 | After the last attempt the delivery is kept as a dead letter, once per install and event, with how often it was tried and why it failed. | `EDL:266-286`; `DLS`; `V222`; `IT:389-399` |
| R6 | One slow or failing module does not hold up another install's deliveries: at most 8 are in flight per install. | `EDL:75`, `:210-215`; `DOC9` §8 "Event delivery load" |
| R7 | An install that is disabled or failed gets nothing, and its events are not kept for later. | `EDL:59-60`; `REG:142-158` |
| R8 | The plan shows the subscriptions. One on a collection the module may not read is refused at plan time. | `DOC9` §3.2 ("A hook or event on a collection…"); `IT:350` |
| R9 | An event too large for the stream is delivered without its data, and says so. The module reads the record with its token. | `EDL:254-258` |
| R10 | Every attempt has an enforced deadline. | `EDL:73`, `:221-222` |
| R11 | Order across deliveries is not promised. The event's time lets a module drop a stale one. | `DOC9` §3.6.1 |
| R12 | An install's dead letters go with it at uninstall. | `V222` (`ON DELETE CASCADE`); `IT:424-425` |
| R13 | One tenant's event never reaches another tenant's install. | `REG:142-146` |
| R14 | Something that happens in a module can start a tenant's flow. | spec p3/09 finding 4 (the availability and video-session bridges) |

## 3. Deliberate changes

### Subscriptions

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A subscription names catalog entries.** `subscriptions[]` (spec p4/01 Annex A): `key`, `runtime` (`http` or `native`), `timeoutMs` (1–30000, default 10000), `eventTypes` (1–50 `event-types` names) and `collections` (collection names; this slice adds `maxItems: 50`). `collections` is required when `eventTypes` holds a record entry and applies to the record entries only; without a record entry it must be absent. The manifest holds at most 50 subscriptions, with unique keys. The reference's `events[] {collection, types}` and its three type words go. | yes (module authors) | README design call 5; spec p4/01 C3. One list covers record changes and every other catalog event, so a module needs no NATS access to react to a sign-in lock or another module's event |
| C2 | **Which entries a tenant install may name.** A record entry, or a tenant-scope entry that reaches `KELTA_EVENTS`: a `triggerable` entry (spec p3/09 C2) or a module entry (C20), whether or not that one is triggerable. A name with no entry in the tenant's catalog or the package is the blocker `EVENT_TYPE_UNKNOWN`; a platform-scope entry or one that never reaches `KELTA_EVENTS` is `EVENT_TYPE_NOT_SUBSCRIBABLE`; both at `/subscriptions/<n>/eventTypes/<m>`. No new flag on `event-types`: what a flow may start on is what a module may be told. | yes | Rule 1. One meaning of "this event leaves the audit log" (spec p3/09 D1) |
| C3 | **The consent bounds a subscription.** For a record entry, the consent's object grants must hold `read` on each named collection, else `SUBSCRIPTION_NOT_READABLE` at `/subscriptions/<n>/collections/<m>`; a collection in neither the tenant's catalog nor the package is `COLLECTION_UNKNOWN` there. For a catalog entry with a `readPermission`, the consent's system grants must hold it, else `SUBSCRIPTION_NOT_PERMITTED` at the event type's pointer. `collections` present or absent against C1 is `MODULE_SUBSCRIPTION_INVALID` (`meta.member`). The consent lists each subscription: `{kind: "subscription", key, runtime, eventTypes, collections, timeoutMs}` (`tenant-module-plan.v1`'s `capability.kind` gains `subscription`). An upgrade that adds an event type or a collection to a subscription widens the consent (spec p4/03 C24), since the module is told more. | yes | R8. The principal's grants are the consent (README design call 4): a module is never sent what its principal could not read through the API |
| C4 | **Subscriptions are rows the fan-out reads.** The contributor's apply hook writes `tenant_module_subscription` (tenant-scoped, RLS forced): `tenant_module_id` (`ON DELETE CASCADE`), `key`, `event_type`, `collection` (the name, `''` for a catalog entry), `timeout_ms`; primary key `(tenant_id, tenant_module_id, key, event_type, collection)`, index `(tenant_id, event_type, collection)`. Only `http` subscriptions get rows. Install and upgrade replace the install's rows in the apply's transaction; uninstall deletes them. Disable and enable leave them: the fan-out reads the install's `status` with them. The install also gets `deliveries_from timestamptz`, set to the transaction's time by install and by every enable (C8). | no | An indexed read per event, no registry and no cache (rule 3 holds trivially), as spec p3/07 C3 matches flows |
| C5 | **`runtime: native` subscriptions** (the distribution's modules, spec p4/01 C7) are stored in the manifest and get no rows: kn-notify and kn-identity consume their streams themselves. | no | Spec p4/04 C9, the same call |

### The fan-out

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **Two work consumers copy events to deliveries.** `kn-core-module-records` on `KELTA_RECORDS` and `kn-core-module-events` on `KELTA_EVENTS` (spec p1/05: the shared `events.consumer.*` settings, dead letters through `kn events dead`), created by `provision-streams` at "new" and run by `serve` as the critical tasks `module record events` and `module catalog events`. For an event with a known tenant, the handler opens that tenant's `TenantTx`, reads the subscription rows that match (the envelope's `eventType`; for a record event also the payload's `collectionName`) of installs whose `status` is `active`, and commits. For each match it publishes one delivery to `KN_MODULE_DELIVERIES` on `kn.module.delivery.<tenantId>.<installId>.<key>`: the source message's body unchanged, its headers, plus `Kn-Delivery-Id` and `Nats-Msg-Id`, both the delivery id, a UUIDv5 of the event id, the install id and the subscription key. It acks the source after every publish is acknowledged, each under the publish timeout (rule 8). An event with no tenant, for an unknown tenant, or that no row matches is acked and counted (`kn_module_fanout_total{stream, outcome}`: `no_subscription`, `enqueued`, `ignored`). A failure is never acked: it is retried, then dead-lettered under the fan-out consumer's name. | no | README design call 5, with D1's one change. The body is copied, not projected: what the module may see is decided when the delivery is sent (C11), under the grants and settings of that moment |
| C7 | **An install is not told about its own writes.** A match whose event's `userId` is the install's own principal is skipped (`outcome` `own_write`). This holds for record events and for the module's own published events. | yes (module authors) | A module that writes on a record event it subscribed to would loop on every write. The reference had no guard. A loop through two different modules is bounded by the rate limits on a principal's writes (spec p2/18) and nothing else (D5) |
| C8 | **Events from before the install was last activated are never delivered.** The delivery handler drops a delivery whose event `timestamp` is earlier than the install's `deliveries_from` (`outcome` `stale`). Together with C6 reading `status`, an install that is `disabled`, `failed` or `pending` gets nothing and nothing is kept for it; a delivery enqueued just before a disable is dropped after the next enable. An upgrade does not move `deliveries_from`. | yes | R7, made exact without a purge that two replicas could race on |
| C9 | **`KN_MODULE_DELIVERIES`**: subjects `kn.module.delivery.>`, work-queue retention (an acknowledged delivery is removed), max age and duplicate window from the settings `events.stream.kn-module-deliveries.max-age-ms` (default 7 days) and `.duplicate-window-ms` (default 2 min) (spec p1/05 Q33). `provision-streams` creates it. Only core publishes to it: the fan-out and a replay (C18). | yes (operators) | D1. A stream of deliveries gives each install its own queue, a replay that reaches one install only, and no gap between an install's commit and its consumer |

### Deliveries

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **A work consumer per install.** The durable `kn-module-<installId>` on `KN_MODULE_DELIVERIES`, filter `kn.module.delivery.<tenantId>.<installId>.>`, starting at the first message (a work-queue stream's messages are the work), `max_ack_pending` = `modules.events.max-in-flight`, ack wait and handler timeout from `events.consumer.kn-module-deliveries.*`. Each core replica runs the critical task `module deliveries`: a supervisor that holds one pull loop per install that is `active` and has a subscription row. It loads that set at startup (a startup task, `module delivery consumers`) and changes it only in its `ConfigChanged` handler for `kn.config.tenant-modules.changed.<tenantId>` (spec p4/03 C19; rule 3). For an install that becomes active it creates the durable, or updates it in place, and starts the loop; for one that stops being active it stops the loop and keeps the durable; for an uninstalled one it deletes the durable and purges the install's subject. At startup it also deletes every `kn-module-*` durable whose install no longer exists. These NATS writes are idempotent, so every replica may make them. A change to the settings above updates the durables in place. kn-sdk-rust's `kn_nats::work` gains owned consumer and filter names, a backoff list, `max_ack_pending` and a durable delete for it. | no | R6: the in-flight cap is the broker's, shared by every replica, and no delivery is spent waiting for a slot. The reference kept a semaphore per pod and failed the attempt when it was full (`EDL:210-215`) |
| C11 | **The delivery call** (kn-protocol `module/openapi.yaml`, Annex A). The handler reads, in one short `TenantTx`, the install, its version's subscription entry and base URL, its last apply's consent, its principal and its resolved settings (spec p4/04 C21), builds the body, and commits. Then admission (spec p4/04 C27), then `POST {baseUrl}/events/{key}` through spec p4/02 C11's client with `CallKind::EventDelivery`: the assertion, `Kn-Access-Token`, `Content-Type: application/json`, `traceparent`, and `Idempotency-Key` = the delivery id, the same on every attempt and on a replay. No `caller`: an event is not a user's request. Body (`schemas/modules/event-delivery.v1`): `deliveryId`, `subscription`, `attempt` (the broker's delivery number, from 1), `event`, `settings`, `timeoutMs`. `event` is `{id, type, occurredAt, userId}` (the envelope's `eventId`, `eventType`, `timestamp` and `userId`) plus, for a record event, `record`, `change`, `changedFields`, `previous` and `payloadOmitted` (C12), and for a catalog event `payload`: the envelope's payload, which the entry's `inputSchema` describes. The tenant and the install are the assertion's `tenant_id` and `sub`, never repeated in the body. The deadline is the subscription's `timeoutMs`, sent as `timeoutMs` and enforced by `kn_egress::Limits` and an outer timer. The answer's body is not read. | yes (module authors) | R1, R2, R10. One path and one body for every event; the reference's single `/kelta/v1/events` made the module route by collection, and gave events no declared timeout (`EDL:72-73`) |
| C12 | **A record event carries the record as the principal reads it now.** `record` is spec p3/07 C6's resource object (`type`, `id`, `attributes`, `references`) built from the event's values with the install's principal as the reader, at the time of the attempt: fields its field grants hide are absent and a masked field is as the API serves it to the principal (spec p2/24), and so are encrypted values (never in the event) and formula and rollup fields. `change` is `created`, `updated` or `deleted`; `changedFields` holds only fields the principal reads; `previous` is `{attributes, references}` before an update, else `null`. For a slim event (spec p1/05 R10) `payloadOmitted` is `true`, `record` is `{type, id}`, `previous` is `null`, and the module reads the record with its token. Before building it, core checks that the principal may read this record, over the event's stored values (spec p2/14's record authorization and spec p2/25's owner scope, as a read through the API would): if not, the delivery is acked and dropped (`outcome` `not_readable`). A change type the subscription's `eventTypes` no longer names, or an install with no such subscription key (after an upgrade), is dropped the same way (`no_subscription`). | yes (module authors) | R3, R9. One projection for every reader of a record event, the one flows use. The reference filtered when the event was consumed and stored that body in its dead letter, so a replay could send what a later grant change had hidden |
| C13 | **What an answer means.** Any `2xx` acks the delivery. `408`, `425`, `429`, any `5xx`, the deadline, a connection or TLS failure, no principal token, and an admission refusal `Degraded` are transient: the attempt is nak'd with the delay for its number from `modules.events.backoff-seconds` (for `Degraded`, the later of that and the breaker's `retry_at`), and the module is not called while admission refuses. Any other status, a redirect included, and a blocked destination are a refusal: the delivery is dead-lettered at once (C16). An admission refusal `NotActive` acks and drops it (`not_active`). After the last attempt (the list's length plus one) fails, the delivery is dead-lettered. The delivery outcome counts against the breaker as spec p4/04 C29 says: the deadline, a transport failure and a `5xx` count; a `4xx` does not. These classes are the lifecycle notice's (spec p4/03 C22). | yes (module authors) | R4. The reference retried a `400` for an hour (`EDL:233-239`); a refusal is now visible at once and replayable after a fix |
| C14 | **Order.** Deliveries of one install run up to `modules.events.max-in-flight` at a time, and a retried one comes back later, so order is not promised. `event.occurredAt` and the delivery's `Idempotency-Key` are what a module orders and dedupes by. A module that needs strict order sets nothing: an operator sets `modules.events.max-in-flight` to 1 for the platform (D4). | yes (module authors) | R11 |
| C15 | **What is logged.** A delivery's log line and span carry the delivery id, the install, the subscription, the event type and id, the attempt and the outcome's code, never the body, the token or the module's answer. Metrics: `kn_module_deliveries_total{outcome}` (`delivered`, `retried`, `dead_lettered`, `stale`, `not_readable`, `no_subscription`, `not_active`; no module or tenant label) and `kn_module_delivery_duration_seconds`. | no | Rule 5; a module's answer is untrusted text |

### Dead letters

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C16 | **A dead letter is an `event_dead_letter` row**, written by the delivery handler in the install's `TenantTx` before the ack: `consumer` `kn-module-<installId>`, the stream, sequence and subject of the delivery, `event_id` the source event's id, the delivery's headers and body, `deliveries`, and `last_error` a code: `MODULE_STATUS_<status>`, `MODULE_TIMEOUT`, `MODULE_UNREACHABLE`, `MODULE_DEGRADED`, `MODULE_TOKEN_UNAVAILABLE` or `DESTINATION_BLOCKED`, never response text. `(tenant_id, consumer, stream, stream_seq)` is unique among rows without a `fingerprint`, as these are (spec p2/11), so a final attempt redelivered after a lost ack writes one row. There is no module dead-letter table. The stored body is the event as the stream carried it, not what was sent: a replay is projected again (C12). | no | README → Cut or merged ("Module dead-letter table → `kn events dead`"). R5 |
| C17 | **The tenant's admin reads them.** `tenant-module-dead-letters` is a system collection of core's package (`readOnly: true`, `kind: log`, `readPermission: [VIEW_SETUP]`) over the rows whose `consumer` is an install's: attributes `subscription`, `eventType`, `eventId`, `deliveries`, `lastError`, `createdAt`; relationship `tenantModule`. The generic routes read it (`filter[tenantModule]`, `filter[subscription]`, oldest first). The body and headers are never an attribute. `tenant-modules` gains the read-only attribute `deadLetters`: the install's count. | yes | The row's finding: "dead letters are neither listed nor replayable today". Slice 09's module detail lists them |
| C18 | **Replay and discard**, by the operator and by the admin, through one pair of functions in core. `kn events dead list|replay <id>|discard <id>` covers these rows like any consumer's: the row's subject names the install and the subscription. A replay publishes the stored delivery to its subject again, so only that install's consumer gets it, with `Kn-Delivery-Id` kept, a new `Nats-Msg-Id` (the stream's duplicate window must not swallow a replay made soon after the original) and `Kn-Replayed-At`, then deletes the row. The replayed delivery starts at attempt 1 with the same `Idempotency-Key`. Through the API (dedicated routes of `core-api/src/modules/`, rule 7; both need `MANAGE_MODULES`, a PAT may): `POST /api/tenant-module-dead-letter-replays` with relationship `deadLetter` answers `201` (no `Location`, not stored) with `deliveryId`; `DELETE /api/tenant-module-dead-letters/{id}` answers `204`. Unknown, another tenant's and a row of a consumer that is not an install are `404 NOT_FOUND`. A replay for an install that is not `active` is `409 MODULE_NOT_ACTIVE` and keeps the row. Each audits `tenant-module.dead-letter-replayed` or `.dead-letter-discarded` (the install, subscription, event type and event id); the command keeps its `security` log lines. | yes | A tenant admin of a hosted platform has no shell. Rule 2: a created replay and a deleted row, not `POST …/replay` |
| C19 | **They go with the install.** The uninstall's apply hook deletes the install's `event_dead_letter` rows and its subscription rows in the apply's transaction; the supervisor then removes the durable and purges the subject (C10). The uninstall plan's `destructive` section counts the dead letters. Disable keeps them. A replay after an enable is delivered: the admin asked for it, so C8's check compares `Kn-Replayed-At` when the delivery carries it. | yes | R12 |

### Published events

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C20 | **A module's events are `event-types` rows it owns.** `event-types` gets `moduleWrite: host` (spec p4/03 C7) and the attribute `owner` (`module:<id>`; absent on the distribution's rows), so the row is written as `PlatformWriter::MODULE_HOST` and is read-only to the tenant. A package's `records/event-types.json` holds at most 50 rows, each with: `name` starting `<moduleId>.` (a module id has no dot, so the first segment is the module's namespace); `owner: module:<moduleId>`; `producers: ["module:<moduleId>"]`; `category` the module id; `scope: tenant`; `stream: KELTA_EVENTS`; `audit: false` with no `severity`, `lane`, `detailsSchema` or `payloadSchema`; `inputSchema`, required, an object schema of spec p1/04's JSON Schema subset, at most 16384 bytes; `triggerable`, the author's choice; `readPermission`, optional, a permission of the tenant's catalog or of the package (else `PERMISSION_UNKNOWN`). Anything else is the blocker `MODULE_EVENT_TYPE_INVALID` (`meta.file`, `meta.key`, `meta.member`). The manifest has no list of them: an event type is data the designer and other modules read. | yes | README design calls 1 and 5; spec p3/09 C5 ("Phase 4 module packages add them"). A module cannot add an audit entry: the audit log records what the platform did |
| C21 | **A module entry behaves as any triggerable entry.** A triggerable one starts event flows (spec p3/09 C1–C10), with `readPermission` deciding who may build a flow on it and `inputSchema` typing `$.input`. Any module entry is subscribable by another install (C2), bounded by `readPermission` (C3). | yes | R14. One catalog |
| C22 | **Publishing.** `POST /api/module-events` (JSON:API; a dedicated route of `core-api/src/modules/`) as the install's principal: `data.id` (optional, a UUID the module made: the event id), attributes `eventType`, `payload`, and optional `occurredAt`; optional relationship `run` (a `flow-runs` id, C23). Checks, in order: (1) the caller is the `SERVICE` principal of an install, else `403 FORBIDDEN`; (2) the install is `active`, else `403 MODULE_NOT_ACTIVE`; (3) `eventType` names an entry of the tenant's catalog whose `owner` is the install's module, else `403 EVENT_TYPE_NOT_OWNED` (the same answer for an unknown name); (4) the body: an `id` that is not a UUID is `400 format` at `/data/id`, an `occurredAt` more than 5 minutes ahead is `400` at its pointer, a serialized `payload` over `modules.events.max-payload-bytes` is `400 maxBytes`, a payload outside the entry's `inputSchema` is `422 EVENT_PAYLOAD_INVALID` with the constraint in `meta`; (5) the install's publish rate, `modules.events.publish-max-per-minute`, else `429`. Then, in one `TenantTx`, core enqueues the event in the outbox for `kelta.event.<tenantId>.<eventType>` (rule 8): `eventId` the given id or a new UUIDv7, `userId` the principal, `correlationId` per C23, `timestamp` `occurredAt` or now. The answer is `201` (no `Location`; nothing is stored beyond the outbox) with `eventType` and `occurredAt`, and the event id as the resource's id. A repeat with the same id publishes the same event id again: the stream drops it inside its duplicate window, an event flow starts once per `(flow, triggerEvent)` (spec p3/09 C6), and a subscriber's delivery id is the same (C6), so a module may retry a lost answer. | yes (module authors) | No module reaches NATS (README → Definition of done). The principal token is the authority, as for every API call a module makes. The reference had no publish: bridges held NATS credentials (spec p3/09 finding 4) |
| C23 | **A publish may name the run that caused it.** With relationship `run`, the run must be one of the tenant's (`400 reference` at `/data/relationships/run`), and the event's `correlationId` is that run's root run id, so spec p3/09 C10's chain depth counts flows started by it. Without it the `correlationId` is the request's id and the depth starts at 0. `kn-module` (slice 10) passes the action call's `runId` by default. | yes (module authors) | A flow that calls a module's action, which publishes the event the flow starts on, would loop forever. The module is trusted only to protect itself here: leaving `run` out lifts no limit but its own loop guard, and C22's rate bounds a runaway |
| C24 | **An event type in use cannot be removed.** The uninstall plan, and an upgrade plan whose package drops a module entry, show the blocker `EVENT_TYPE_IN_USE` (`meta.key`: the entry's name; `meta.flows`: the count) while a flow of the tenant names it in its trigger. The admin changes or deletes those flows first. Another install's subscription to it does not block: that subscription stops matching, and its next plan shows `EVENT_TYPE_UNKNOWN`. | yes | Deleting or switching off a tenant's flows is the tenant's act, not a side effect of an uninstall (spec p4/03 C7's reasoning for flows) |
| C25 | **Settings** (core's package, platform scope, each a guard setting with its range): `modules.events.backoff-seconds` (an array of 1–10 integers, each 1–86400; default `[5, 30, 120, 600, 3600]`), `modules.events.max-in-flight` (1–256, default 8), `modules.events.max-payload-bytes` (1024–1048576, default 65536; at most `events.max-payload-bytes`, cross-checked on write), `modules.events.publish-max-per-minute` (1–60000, default 600), `events.stream.kn-module-deliveries.max-age-ms` and `.duplicate-window-ms` (as every stream's), `events.consumer.kn-module-deliveries.ack-wait-ms` (default 45000) and `.handler-timeout-ms` (default 40000; above the largest `timeoutMs`, below the ack wait). Spec p1/04's planned "event retry backoff" is `modules.events.backoff-seconds`. | yes (operators) | Rule 1. The reference's backoff was a property and its deadline, in-flight cap and ack wait were constants (`EDL:73-80`) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Manifest `events[] {collection, types}` with `created`, `updated`, `deleted` | C1: `subscriptions[]` naming `event-types` entries | `MP:354-366` |
| `POST {baseUrl}/kelta/v1/events`, one path for every event, and its body (`tenantId`, `collection`, `recordId`, `data`, `previousData`) | C11, C12, Annex A; Guiding rule 1 | `EDL:242-264` |
| One consumer for every install (`worker-module-events`), redelivering to every subscriber when one fails | C6, C10: a delivery per install | `EDL:54-60`, `:179-196` |
| The per-pod in-flight semaphore, and an attempt failed for want of a slot | C10: the broker's `max_ack_pending` | `EDL:100`, `:210-215` |
| `module_event_dead_letter`, its stored filtered body and `last_status` column | C16: `event_dead_letter`; the status is in `last_error` | `V222`; `DLS` |
| The module's answer snippet in logs and in the dead letter | C15, C16: a code only | `EDL:237-238`; `W/module/ModuleHttpClient.java` (`snippet`) |
| `kelta.modules.external.event-backoff` as a property | C25 | `EDL:118-142` |
| The per-pod subscriber registry and its first-reconcile wait | C4, C6: rows read per event | `REG:142-158`; `EDL:167-168` |
| A module publishing to NATS, or a platform bridge publishing for it | C22 | spec p3/09 finding 4 |
| A liveness timeout on a waiting delivery, per-install backoff, a wildcard collection | no module uses one; each is one setting or one schema value when a module needs it | prod: 0 dead letters, 0 tenants using event delivery (inventory `usage`) |

Reference bugs fixed here, each a behavior change for the parity report: a `4xx` retried for an
hour (C13); a failing subscriber causing redelivery to every other subscriber (C6); a dead letter
that could not be listed or replayed (C17, C18); a dead letter lost when its insert failed on the
last attempt (C16: the row is written before the ack, and a failed write naks); a stored dead
letter holding what an earlier grant allowed (C12, C16).

## 5. Open questions

None for Craig: no product decision is open. Design notes the implementer may revisit, with the
reason in this spec:

- **D1. A stream of deliveries, not a consumer per install on the source streams.** README design
  call 5 puts each install's work consumer on `KELTA_RECORDS` and `KELTA_EVENTS`. This spec puts
  it on `KN_MODULE_DELIVERIES`, fed from those two by core's fan-out (C6, C9, C10). Three reasons.
  A replay of a dead letter republishes it to its subject (`kn events dead replay`, spec p2/11):
  on a source stream that redelivers the event to every consumer, search, realtime, flows and
  every other install included; on the delivery stream it reaches one install. A durable created
  on a source stream after the install commits misses the events in between, or needs a start
  time; a delivery waits in its stream until the consumer exists. And an install then has one
  durable, not one per source stream. The cost is one publish per subscribed install and event.
  README → Not in Phase 4 already names this seam for ingest ("05's work consumer per install, fed
  by a mapped subject").
- **D2. The fan-out publishes directly, not through the outbox.** It has no state of its own to
  commit: the source message is acked only after the broker acknowledged every delivery, a crash
  before that redelivers the source, and the delivery id as `Nats-Msg-Id` drops the repeat. Rule
  8's outbox is for an event born of a commit (C22 uses it). If the implementer finds a path where
  a delivery can be lost between the publish and the ack, the fan-out moves to an outbox write in
  the tenant's transaction; the subjects and ids stay.
- **D3. One pull loop per active install per replica.** Right for tens or hundreds of installs
  (prod: 5). If installs reach thousands, the loops become one multiplexed fetch over the
  durables; the durables, the stream and the wire stay.
- **D4. Strict order is a platform setting, not a subscription's.** No module needs it today. A
  per-subscription `ordered` flag would need a durable per subscription; it is one slice when a
  module needs it.
- **D5. No chain guard between modules.** Two modules that each write on the other's record event
  loop until an admin disables one. C7 stops the one-module loop, C23 the flow loop. A hop count
  carried on a principal's writes is the fix if it ever happens; the rate limits bound it until
  then.
- **D6. No event when a delivery is dead-lettered.** The count is on the install (C17) and in the
  metrics (C15). A triggerable `tenant-module.delivery-dead-lettered` entry, coalesced per
  install, is one catalog row and one enqueue when an admin asks to be told.

Hand-offs to other slices:

- **X1. Slice 04** provides admission (C27), the breaker's counting (C29) and `resolve` (C21);
  this slice's code PR lands after it.
- **X2. Slice 07** moves kn-notify to a manifest: its `native` subscriptions (C5) stay its own
  consumers.
- **X3. Slice 09** shows `deadLetters` and the `tenant-module-dead-letters` list on the module
  detail view, with replay and discard actions, and the module's event types.
- **X4. Slice 10** gives `kn-module` a typed handler for `/events/{key}` (dedupe on
  `Idempotency-Key`, the record and catalog event shapes) and a `publish` call that passes the
  action's `runId` (C23); `kn-conformance` adds the checks of §6's last paragraph.
- **X5. Slice 12** (kn-billing) subscribes to its own collections' record events and publishes its
  subscription changes as module entries.
- **X6. Phase 6 ingest** feeds a mapped external subject into an install's delivery subject (D1).

## 6. Test map

Black-box: `acceptance/modules/tests/module-events.spec.ts` (kn-dev, `forSlice('p4/05')`). Each
case installs a fixture module by URL, so it also needs slices 01–04.

| Rule | Case |
|---|---|
| C1, C3; p4/03 C10 | `the plan lists subscriptions, and the module installs` |
| C2 | `a subscription to an unknown or a platform event type blocks the plan` |
| R8, C3 | `a record subscription without a read grant on its collection blocks the plan` |
| C3 | `a subscription to an event type whose permission the consent lacks blocks the plan` |
| C1, C3 | `a record subscription without collections blocks the plan` |
| C20 | `a packaged event type outside the module's namespace blocks the plan` |
| R1–R3, C6, C11, C12 | `a record change is delivered once, signed, as the principal reads it` |
| C12 | `an update carries the changed fields and the previous values, and a delete the last ones` |
| C1, C6 | `a change type or a collection the subscription does not name is not delivered` |
| R4, C13 | `a 503 is retried with the same idempotency key and the next attempt number` |
| R10, C11, C13 | `a slow module is cut off at the subscription's timeoutMs and the delivery is retried` |
| R5, C13, C16–C18 | `a refused delivery is dead-lettered at once, listed, and its replay delivers it again` |
| C18 | `a discarded dead letter is gone and is never delivered` |
| C17, C18 | `a member can neither read nor replay nor discard dead letters` |
| R7, C6, C8 | `a disabled install gets nothing, and what happened meanwhile is not kept` |
| C7 | `the module's own write is not delivered back to it` |
| R13 | `another tenant's change is never delivered` |
| R12, C19 | `uninstall removes the install's dead letters` |
| R14, C20–C22 | `a module publishes its event and a flow starts on it` |
| C22 | `a repeated publish with the same id starts no second run` |
| C22 | `a user, another module's event type and a payload outside the schema are refused` |
| C2, C11, C21 | `one module's event is delivered to another module's subscription` |
| C24 | `an uninstall is blocked while a flow starts on the module's event type` |

Internal rules, as unit and integration tests in the repos:

| Rule | Test | Where |
|---|---|---|
| C1–C3, C20 | `core_modules::contributors::subscriptions::*`, `::event_types::*` (each blocker at its pointer; a mixed subscription; a widened upgrade asks again) | kn-core |
| C4, C5 | `core_modules::contributors::subscriptions::tests::apply_replaces_the_rows`, `::native_gets_no_rows`, `::enable_moves_deliveries_from_and_upgrade_does_not` | kn-core integration |
| C6, C7 | `kn_core::module_fanout::tests::the_delivery_id_is_stable_across_redelivery`; `kn_core::authz_it::module_installs::deliveries::a_failed_publish_is_never_acked`, `::an_event_no_row_names_is_acked_and_counted`; one delivery per install and own writes skipped: `…::publish::one_modules_event_is_delivered_to_another_and_not_back` | kn-core integration |
| C6, C9 | `kn_core::migrate::tests::provision_streams_creates_the_delivery_stream_and_the_fanout_durables` | kn-core |
| C8 | `core_modules::deliveries::tests::an_event_older_than_deliveries_from_is_dropped` | kn-core integration |
| C10 | `kn_core::authz_it::module_installs::deliveries::the_supervisor_changes_only_on_config_changed`, `::two_replicas_share_one_durable`, `::uninstall_deletes_the_durable_and_purges`, `::startup_deletes_orphan_durables`, `::a_settings_change_updates_durables_in_place` | kn-core integration |
| C10 | `kn_nats::work::it::owned_names_and_backoff_list`, `::max_ack_pending_bounds_in_flight`, `::delete_removes_the_durable` | kn-sdk-rust integration |
| C11 | `core_modules::deliveries::tests::the_body_matches_event_delivery_v1`, `::no_caller_claim`, `::the_deadline_is_the_subscriptions` | kn-core |
| C12 | `kn_core::authz_it::module_installs::deliveries::a_hidden_field_is_absent_from_record_previous_and_changed_fields`, `::an_unreadable_record_is_dropped` (owner scope), `::a_slim_event_carries_type_and_id`, `::a_replay_is_projected_under_the_grants_of_now` | kn-core integration |
| C13 | `core_modules::deliveries::tests::answer_mapping` (every class of C13), `::degraded_waits_for_retry_at_without_calling`, `::the_last_attempt_dead_letters`; `…::what_counts_against_the_breaker` | kn-core |
| C16 | `kn_core::authz_it::module_installs::deliveries::a_redelivered_last_attempt_writes_one_row`, `::a_failed_dead_letter_write_naks`; `last_error_is_a_code` is `::a_refused_delivery_is_dead_lettered_at_once_with_a_code` | kn-core integration |
| C17–C19 | `kn_core::cli::tests::events_dead_covers_module_deliveries`, `::a_replay_reaches_one_install_with_a_new_message_id`, `core_modules::dead::tests::routes_and_cli_share_the_functions`, `::uninstall_deletes_the_rows` | kn-core integration |
| C22, C23 | `core_modules::publish::tests::checks_run_in_order`, `::the_outbox_row_commits_with_the_answer`, `::a_named_run_sets_the_correlation_id`; `kn_core::authz_it::module_installs::publish::a_module_event_past_the_chain_depth_fails_the_run` | kn-core integration |
| C24 | `core_modules::contributors::event_types::tests::in_use_blocks_uninstall_and_a_dropping_upgrade` | kn-core |
| C25 | `kn_core::tests::module_event_settings_definitions` (each key, range, default, guard, the two cross-checks) | kn-core |
| C18, C20 | `kn_audit::catalog::tests::module_dead_letter_entries` | kn-sdk-rust |
| rule 7 | the route-table snapshot gains `POST /api/module-events`, `POST /api/tenant-module-dead-letter-replays`, `DELETE /api/tenant-module-dead-letters/{id}` | kn-core |

Conformance checks slice 10 adds (X4): `/events/{key}` answers `2xx` to a delivery and to its
repeat with the same `Idempotency-Key`, with no second effect; a delivery failing M1–M12 gets
`401`; an unknown subscription key gets `404`, never `2xx`.

## 7. Contracts touched

kn-protocol:

- `schemas/module/manifest.v2.schema.json`: `subscriptions` `maxItems: 50`, `collections`
  `maxItems: 50`, and the text of C1 (which entries, when `collections` is required). Still
  `2.0.0-draft`.
- `module/openapi.yaml`: `POST /events/{key}`.
- New `schemas/modules/`: `event-delivery.v1`, `module-event.v1` (the publish request and answer),
  `tenant-module-dead-letter.v1`, `tenant-module-dead-letter-replay.v1`.
- `schemas/modules/tenant-module.v1` (`deadLetters`), `tenant-module-plan.v1` (`capability.kind`
  `subscription`, the new blocker codes, the uninstall plan's dead-letter count).
- `schemas/config/types/event-types.v1` and `schemas/events/event-types.v1.schema.json`: `owner`.
  `schemas/events/event-types.v1.yaml`: the `KN_MODULE_DELIVERIES` stream in its header text, and
  the audit entries `tenant-module.dead-letter-replayed`, `.dead-letter-discarded`.
- `openapi/core/modules.yaml`: the three routes of C18 and C22, and the `tenant-module-dead-letters`
  reads.
- `errors.yaml`: `EVENT_TYPE_NOT_OWNED`, `EVENT_PAYLOAD_INVALID`, and the plan codes of C2, C3,
  C20 and C24.
- `asyncapi/`: the stream `KN_MODULE_DELIVERIES` and its subject (internal: only core publishes
  and consumes).

kn-sdk-rust: `kn_nats::work` (owned consumer and filter names, a backoff list, `max_ack_pending`,
durable delete; a subject purge on `kn_nats::streams`); the `StreamDecl` of `KN_MODULE_DELIVERIES`;
`kn-audit` catalog entries of C18.

## 8. Docs to update

- kn-core `CLAUDE.md` and `.claude/docs/modules.md` (subscriptions, the fan-out, deliveries,
  publishing), `settings.md` (C25), `docs/runbooks/modules.md` (a module that misses events: the
  install's `deadLetters`, `kn events dead list`, replay after the fix; a stuck fan-out),
  `docs/runbooks/outbox.md` (`kn events dead` covers module deliveries; a replay reaches one
  install), `docs/schema.md` (`tenant_module_subscription`, `tenant_module.deliveries_from`).
- kn-dev `CLAUDE.md`: `provision-streams` creates `KN_MODULE_DELIVERIES` and the two fan-out
  durables; `serve`'s tasks `module record events`, `module catalog events` and `module
  deliveries`; `kn events dead` covers module deliveries.
- kn-dev test stacks: the Phase 4 fixtures (`acceptance/gate/fixtures.sh`, `scripts/stack-origin.sh`
  with `KN_PHASE=4`) may shorten `modules.events.backoff-seconds`; the cases pass on the default
  (their retry case waits the first 5 s step).
- README design call 5 carries D1's note since this spec's PR. Spec p1/04's "event retry backoff"
  line (C25), in this slice's kn-dev PR.
- `inventory/features.yaml`: `core.modules.event-delivery` gets `built: slice p4/05`.
  `specs/p4/README.md`'s slice table and this status line.

## 9. As built

What the build changed or left, each with its reason (2026-11-12).

Built and verified late:

- **The black-box cases** were written with this spec, before any code. They now run in the Phase
  5 gate's `kn-modules` entry (`acceptance/gate/p5.yaml`, `acceptance/modules/`).
- **C12's four projection tests, written 2026-12-08** in kn-core
  `authz_it::module_installs::deliveries`, each checked by breaking its rule once. The projection
  is `record_tools::principal_projection` (spec p3/06's `reader_projection` without the flow
  check), and `ToolProjection::admits` drops a record the principal's row scope excludes. The
  version they install (`projected`) has an invoice collection with `amount`, `secret` and `note`
  and an owner-scoped collection beside it (`ownerField` `createdBy`, `ownerScope` `ALL`, reads
  scoped):
  - `a_hidden_field_is_absent_from_record_previous_and_changed_fields`: with `secret` `HIDDEN` in
    the manifest's field grants, a create and an update by the admin are delivered with `amount`
    in `record`, `previous` and `changedFields`, and `secret` in none of them, nor its values
    anywhere in the event. Broken by projecting every field that is not server-only.
  - `an_unreadable_record_is_dropped`: a record the admin created in the owner-scoped collection
    is acked (no redelivery, no dead letter) and not delivered; a readable record created after
    it is. Broken by skipping the `admits` check.
  - `a_slim_event_carries_type_and_id`: with `events.max-payload-bytes` 2000, a create with a
    3000-byte `note` is delivered with `payloadOmitted` `true`, `record` `{type, id}` and
    `previous` `null`. Broken by projecting a slim event's re-read record.
  - `a_replay_is_projected_under_the_grants_of_now`: a delivery refused with `400` is
    dead-lettered with `secret` in its record; an upgrade then hides `secret`, and the replay,
    with the same `Idempotency-Key` and event id, carries `amount` without `secret`. Broken by
    keeping the first attempt's projection for the delivery id.
- **The nine internal tests §9 listed as not written, written 2026-12-06** in kn-core
  `authz_it::module_installs::deliveries` and `::publish`, each checked by breaking its rule once:
  - C10 `the_supervisor_changes_only_on_config_changed`: an install failed by SQL, with no event,
    keeps its loop (a delivery on its subject is taken); after the install's `ConfigChanged` the loop
    stops, the durable stays, and the next delivery waits. Broken by a timed reconcile.
  - C10 `two_replicas_share_one_durable`: a second core process runs its loop on the one durable
    (two waiting pulls), four deliveries arrive once each, and a replica's shutdown keeps the
    durable. Broken by a durable name per replica.
  - C10 `startup_deletes_orphan_durables`: a replica's startup deletes a `kn-module-*` durable whose
    install is gone and one that names no install, and keeps a disabled install's and another
    consumer's.
  - C10 `a_settings_change_updates_durables_in_place`: `modules.events.max-in-flight` and the ack
    wait set through the settings API change the durable's `max_ack_pending` and `ack_wait`, with
    its creation time and position kept. Broken by ignoring the settings event.
  - C16 `a_redelivered_last_attempt_writes_one_row`: with a 2 s ack wait (set straight in the
    database, below the setting's range) and a dead letter write slowed to 3 s, the last attempt is
    redelivered to the other replica, which writes it again: one row. Broken by a row key per
    attempt.
  - C16 `a_failed_dead_letter_write_naks`: a trigger that refuses the insert makes the delivery
    come back (attempt 2, the same key) with no row; once it is dropped, one row. Broken by acking
    a failed write.
  - C6 `a_failed_publish_is_never_acked`: `KN_MODULE_DELIVERIES` with a 16-byte message limit
    refuses the fan-out's publish; the source event is redelivered and stays unacked, then is
    delivered once when the limit is restored. Broken by ignoring the publish error.
  - C6 `an_event_no_row_names_is_acked_and_counted`: a `record.created` event the install's
    `record.updated` subscription does not name is acked, makes no delivery and no fan-out dead
    letter, and `ModuleFanout::fan_out` gives it `Outcome::NoSubscription` (label
    `no_subscription`, the counter's). The counter itself is not read: kn-core tests have no
    metrics reader. Broken by failing an unmatched event.
  - C23 `a_module_event_past_the_chain_depth_fails_the_run` (`publish`, not `records_it`: it needs
    an installed module): with `flows.trigger.max-chain-depth` 1, three published events, each
    naming the run the previous one started, start runs at depths 0, 1 and 2; the third is
    `FAILED` `Flow.ChainDepthExceeded`. Broken by ignoring the named run.
- **A defect the tests found, fixed (2026-12-06).** Startup tasks run together, so `module delivery
  consumers` could run before `settings load` filled the tenant registry. It then saw no tenant,
  and its orphan sweep deleted every `kn-module-*` durable on each replica's start: a disabled
  install's durable (C10 keeps it) and the durables other replicas were consuming. `Supervisor::load`
  now fails, and the startup task retries, until the registry is loaded
  (`startup_deletes_orphan_durables` failed before the fix).
- **Test names and places.** The integration cases are in kn-core
  `authz_it::module_installs::{subscriptions, deliveries, publish}` (the harness that installs a
  module): `a_record_change_is_delivered_once_with_its_idempotency_key`,
  `a_503_is_retried_with_the_same_idempotency_key`,
  `a_refused_delivery_is_dead_lettered_at_once_with_a_code` (also `last_error_is_a_code`),
  `a_disabled_install_gets_nothing_and_an_enable_drops_older_events`,
  `uninstall_deletes_the_durable_and_purges`,
  `a_dead_letter_is_replayed_with_its_delivery_id_or_discarded` (C17, C18: the principal refused,
  `404`, the replay at attempt 1 with the same key, `409` on a failed install, the discard),
  `events_dead_covers_module_deliveries` (the CLI's list and replay through the same function),
  `a_publish_is_checked_in_order_and_reaches_the_stream`, `a_named_run_sets_the_correlation_id`
  and `one_modules_event_is_delivered_to_another_and_not_back` (C2, C7, C21), the nine above and
  C12's four.
  The unit tests keep
  the map's names in `core_modules::{deliveries, dead, publish}` and `kn_core::module_fanout`.

Changed from the text above:

- **C13.** A breaker that refuses with `Degraded` naks until the later of the backoff step and the
  breaker's `retryAt`, and never calls the module; the outcome labels of
  `kn.module.deliveries{outcome}` are `delivered`, `retried`, `dead_lettered`, `not_active`,
  `stale`, `not_readable`, `no_subscription`.
- **C8, C19.** An event exactly at `deliveries_from` is delivered: only an older one is stale
  (`at < deliveries_from`).
- **C17.** `tenant-module-dead-letters` reads the `security_invoker` view
  `tenant_module_dead_letter` over `event_dead_letter` (migration 0077), not a table of its own;
  the view has no `INSERT`, `UPDATE` or `DELETE` grant, and the catalog check accepts a view only
  for a read-only collection.
- **C18.** A replay is an outbox row in the transaction that deletes the dead letter (rule 8), not
  a direct publish: the stored body on the stored subject, `Kn-Delivery-Id` kept, `Kn-Replayed-At`
  set and the outbox row's id as the new `Nats-Msg-Id`. `kn events dead replay` and the route call
  `core_modules::dead::replay`; `discard` likewise.
- **C20.** A module's entry must have `stream: KELTA_EVENTS` and `subject:
  kelta.event.<tenantId>.<name>` (`MODULE_EVENT_TYPE_INVALID` at `stream` or `subject`), and the
  `event-types` schema's `payloadSchema` is optional, since a module entry has none.
- **C22.** A publish for an install that is not `active` is `409 MODULE_NOT_ACTIVE`, as
  kn-protocol's contract says (this spec's text said `403`). A bad `occurredAt` is `400 format`, one
  more than 5 minutes ahead `400 maxValue`. The publish rate is `tenant_module_budget`'s
  `events_published` window (migration 0078), shared by replicas as slice 04's budgets.
- **C25.** `modules.events.max-payload-bytes` is cross-checked at use: a publish's cap is the lower
  of it and a set `events.max-payload-bytes` (`publish::payload_limit`). Spec p1/04's unit rule
  accepts a list of integers for a key that ends in a unit (`backoff-seconds`).

## Annex A — The delivery call

```http
POST /events/orders-changed HTTP/1.1
Host: module.example
Authorization: Bearer <kn-module-call+jwt>
Kn-Access-Token: <principal token>
Content-Type: application/json
Idempotency-Key: 7d0e7c0a-3b1f-5c58-9a44-0c8f6c1f2b10
traceparent: 00-…

{
  "deliveryId": "7d0e7c0a-3b1f-5c58-9a44-0c8f6c1f2b10",
  "subscription": "orders-changed",
  "attempt": 1,
  "event": {
    "id": "0193f5a2-7c1e-7b3a-9f10-2d4c5e6f7a8b",
    "type": "record.updated",
    "occurredAt": "2026-11-12T10:00:00.123Z",
    "userId": "0193f59f-…",
    "record": { "type": "orders", "id": "0193f59f-…",
      "attributes": { "status": "paid", "total": "42.00" }, "references": {} },
    "change": "updated",
    "changedFields": ["status"],
    "previous": { "attributes": { "status": "open", "total": "42.00" }, "references": {} }
  },
  "settings": { "region": "eu" },
  "timeoutMs": 10000
}
```

A catalog event's `event` is `{id, type, occurredAt, userId, payload}`:

```json
{ "id": "0193f5a3-…", "type": "acc-billing.invoice-paid", "occurredAt": "2026-11-12T10:00:01Z",
  "userId": "0193f5a0-…", "payload": { "invoice": "INV-17", "amount": "42.00" } }
```

Answers: any `2xx` accepts the delivery (the body is not read); `408`, `425`, `429` and `5xx` ask
for a retry; any other status refuses it, and it becomes a dead letter. The module verifies the
call as spec p4/02 M1–M13 says and treats a repeated `Idempotency-Key` as the same delivery.

## Annex B — Publishing an event

```http
POST /acme/api/module-events HTTP/1.1
Authorization: Bearer <principal token>
Content-Type: application/vnd.api+json

{ "data": { "type": "module-events", "id": "0193f5a3-1111-7222-8333-444455556666",
    "attributes": { "eventType": "acc-billing.invoice-paid",
      "payload": { "invoice": "INV-17", "amount": "42.00" } },
    "relationships": { "run": { "data": { "type": "flow-runs", "id": "0193f5a2-…" } } } } }
```

`201` with `{"data": {"type": "module-events", "id": "0193f5a3-1111-…", "attributes": {"eventType":
"acc-billing.invoice-paid", "occurredAt": "2026-11-12T10:00:01Z"}}}`.

## Annex C — Replaying a dead letter

```http
POST /acme/api/tenant-module-dead-letter-replays HTTP/1.1
Authorization: Bearer <admin token>
Content-Type: application/vnd.api+json

{ "data": { "type": "tenant-module-dead-letter-replays",
    "relationships": { "deadLetter": { "data": { "type": "tenant-module-dead-letters", "id": "…" } } } } }
```

`201` with `deliveryId`. The operator's form: `kn events dead replay <id>`.
