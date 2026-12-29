# P3.09 — Event triggers: flows started by catalog events on `KELTA_EVENTS`

> **Status:** ✅ Built (2026-11-09). Released in kn-core v0.43.0; `kn` pins it at kn-dev [#459](https://github.com/kelta-io/kn-dev/pull/459). PRs: kn-core [#180](https://github.com/kelta-io/kn-core/pull/180); kn-sdk-rust [#71](https://github.com/kelta-io/kn-sdk-rust/pull/71) (v0.27.0); kn-protocol [#166](https://github.com/kelta-io/kn-protocol/pull/166). The 10 `@p3-09` cases and `streams.spec.ts` (`KELTA_EVENTS`) passed with `KN_PHASE=3` on a local all-in-one test stack of that pin. Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09. Field errors follow the platform: `400` at the field's
> pointer with a camelCase constraint code from `errors.yaml` → `constraints` (spec p2/08); `422`
> stays for checks inside `definition` and for action refusals (spec p3/02 D3, D4).
> **Repos:** kn-core (the `event` trigger type; `triggerable`, `readPermission` and `inputSchema` on
> `event-types`; the audit writer's copy to `KELTA_EVENTS`; the stream, its work consumer and the
> runs it starts; the chain-depth guard), kn-protocol (as spec text until Craig approves), kn-dev
> (`acceptance/automation/`, `acceptance/platform/tests/streams.spec.ts`) · **Extractor
> session:** the Phase 3 planner session, 2026-11-09 · **Implementer session:** the p3/09
> implementer session, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

> **Amended by [p10/09](../p10/09-wire-ids.md) (R35, R37, 2026-12-29):** the payload on `KELTA_EVENTS` keeps stored UUIDs; the run's `input`, `$.input` and `$.trigger.eventId` hold wire ids, converted when the run starts.

> **Amended by [p10/01](../p10/01-lifecycles.md) (R20, 2026-12-16):** a transition firing publishes `record.transitioned` (no `reason` in the payload) beside the record's own `record.updated`, whose `changedFields` names the bound field. `record.transitioned` is not `triggerable`: a flow reacts through a record trigger on `record.updated` `changedFields`.

Reference paths: `W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `NTL` =
`W/listener/NatsTriggerFlowListener.java`, `NSC` = `W/config/NatsSubscriptionConfig.java`, `JSI` =
`kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/JetStreamInitializer.java`,
`PEH` =
`kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration/handlers/PublishEventActionHandler.java`.
Terms of specs p3/01, p3/02 and p3/03 are used as defined there; [`README.md`](README.md)'s design
calls 1, 3, 6 and 9 apply.

## 1. Scope

Inventory row: `core.flows.nats-triggers`

Today a `NATS_TRIGGERED` flow names a free-text topic, and any message on
`kelta.trigger.<tenantId>.<topic>` starts it with the message body as input. 14 flows in 6 tenants
use it (8 active, in 4 tenants), on 6 distinct topics; 9,111 runs in 30 days came from 2 tenants.
The publishers are two platform bridges (slot availability and video session status, both modules
in Kelta Next's Phase 6) and outside systems that hold NATS credentials (a health poller, a proof of
concept, a retired billing bridge). Nothing authenticates a publisher, no catalog says what a topic
carries, and a failed start or a database error drops the message silently (reference findings).

README design call 9 settles the shape: NATS subjects are not a tenant contract. This slice makes
a flow start on an entry of the `event-types` catalog (spec p2/11):

- **The `event` trigger type**: a flow names a triggerable `event-types` entry; the entry's input
  schema types `$.input`, and the designer reads it there (slice 13).
- **`KELTA_EVENTS`**: the stream that carries triggerable events, one subject per tenant and type,
  written through the outbox in the transaction that commits the event.
- **The consumer**: a work consumer (spec p1/05) that starts one run per active flow and event,
  exactly once, as the flow's run-as user, with retries and dead letters instead of silent drops.
- **The chain-depth guard**, which record triggers (slice 07) share.

Outside publishers move to the launch API with a PAT (spec p3/03) or to inbound webhooks (slice
14); the two bridges become triggerable entries of their Phase 6 modules. Events as a source of
wait signals (spec p3/08 D2) are `later` (D5). Its cases are
`acceptance/automation/tests/event-triggers.spec.ts` (`forSlice('p3/09')`).

### Terms

| Term | Meaning |
|---|---|
| event | A `PlatformEvent` envelope (spec p1/05) whose `eventType` is an `event-types` name. |
| triggerable entry | An `event-types` entry with `triggerable: true`: a flow may start on its events. |
| event flow | A flow whose `trigger.type` is `event`. |
| event run | A run started by an event (`trigger.type` `event`). |
| chain depth | How many runs led to a run through the events they caused: `0` when no run did. |

### Reference findings

1. **The trigger is a free topic.** `triggerConfig {topic}` is never checked on save; the create
   wizard requires it, the edit sheet saves an empty or untrimmed one, and a flow with a blank topic
   never matches (`NTL:175-200`).
2. **Matching is by subject.** The tenant is the subject's third token, the topic the rest, dots
   included; every active flow whose topic equals it starts, on the flow's current `definition`, not
   its published version (`NTL:82-129`).
3. **Input.** The body is `$.input`; a body that is not JSON becomes `{"raw": "<text>"}`
   (`NTL:155-170`). The trigger state is `{type: NATS_MESSAGE, subject, topic}`; no header reaches
   the flow. The run acts as `run_as_user_id`, else the flow's creator.
4. **Bridges.** Both platform publishers send a `PlatformEvent` with `tenantId` null, so flows read
   `$.input.payload.*`; the availability payload is `{targetId, targetName, source, slotKey,
   windowStart, windowEnd, matchedWatches, synthetic}`, the video one `{sessionId, appointmentId,
   conversationId, status, durationSeconds}`. Modules cannot publish to NATS.
5. **Consumer.** One pull durable `worker-nats-trigger` on `kelta.trigger.>` (`NSC:125`):
   `DeliverPolicy.Last`, ack wait 30 s, at most 5 deliveries, nak delay 2 s, no dead letter.
6. **Silent drops.** A database error caches an empty flow list for the tenant until the next flow
   change (`NTL:201-203`); a message for a topic no flow names is acked without a log; a failed start
   is logged and acked (`NTL:131`).
7. **Duplicates.** A batch handled sequentially can outlast the ack wait, and a new durable replays
   the last message; nothing dedupes, so either starts a second run.
8. **Config cache.** Per tenant, unbounded, dropped by `kelta.config.flow.changed.>`, which is
   published before the flow's transaction commits (`NSC:163`).
9. **`PUBLISH_EVENT`** writes `kelta.event.<tenantId>.<topic>` on `KELTA_EVENTS` (`JSI:85`, `PEH`),
   a stream with no consumer, so a flow can never start another this way; each retry mints a new
   event id. No flow uses it.
10. **Streams.** `KELTA_TRIGGERS` (`kelta.trigger.>`, `JSI:51`) and `KELTA_EVENTS` (`kelta.event.>`):
    24 h, duplicate window 2 min. No test reaches either from a harness.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow starts when a named event happens in its tenant; every active flow that names it starts its own run. | `NTL:110-129` |
| R2 | The event's data is the run's input. | `NTL:155-170` |
| R3 | An event run acts as the flow's run-as user. | `W/service/FlowActorResolver.java` |
| R4 | An inactive flow starts no run. | `NTL:58` (active flows only) |
| R5 | One tenant's event never starts another tenant's flow. | `NTL:90-101` (tenant from the subject) |
| R6 | An outside system can start a tenant's flow. | `kelta.trigger` publishers (finding 4) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The `event` trigger type.** A `trigger-types` entry (core's package): `configSchema` `{event}` (required; `x-kn-ref` to `event-types`, no other member), `requiresRunAs: true`, `runState` `trigger` `{type: "event", event, eventId, occurredAt}` and `input` the entry's `inputSchema` (C2). `NATS_TRIGGERED` and its `topic` go (spec p3/02 C6). | yes | catalogs, not free topics (finding 1) |
| C2 | **`event-types` gains three fields.** `triggerable` (`BOOLEAN`, default `false`); `readPermission` (`STRING`, a system permission name or `null`): who may build a flow on it; `inputSchema` (`JSON`, required when `triggerable`, else `null`): the JSON Schema of `$.input` for its event runs, which is the payload schema with `details` replaced by the entry's `detailsSchema` and every id in its wire form (spec p10/09). kn-protocol's `event-types.v1.yaml` stays the one list; kn-core's generated package records carry the fields, and the unit test that compares them fails on drift. Phase 3 marks eight tenant entries triggerable (D2), each with `readPermission` `MANAGE_USERS` (the audit log's, spec p2/11): `user.profile-changed`, `user.status-changed`, `account.locked`, `token.reuse-detected`, `pat.created`, `pat.revoked`, `vault-credential.created`, `vault-credential.deleted`. | yes (`/api/event-types`) | data, not code (rule 1); the designer reads the schema (slice 13) |
| C3 | **Checked on save** (spec p3/02 C3, field checks at their pointer): `trigger.config.event` naming no entry is `400 reference`, a non-triggerable or platform-scope entry `400 eventNotTriggerable`, both at `/data/attributes/trigger/config/event`. Any write that leaves the trigger naming an entry whose `readPermission` the writer's profile lacks is `400 eventNotPermitted` there (D3). An event flow's input schema is the entry's: a set `inputSchema` is `400 inputSchemaNotAllowed` at `/data/attributes/inputSchema` (the `event` type's `inputSchemaAllowed: false`, spec p3/13 C10; spec p3/07 C2's code). Activation needs `runAs` (spec p3/02 C7: `400 required` at `/data/attributes/runAs`). | yes | today a bad topic never matches, silently (finding 1) |
| C4 | **`KELTA_EVENTS`** carries triggerable events: subjects `kelta.event.>`, max age 24 h, duplicate window 2 min (settings `events.stream.kelta-events.max-age-ms` and `.duplicate-window-ms`, spec p1/05 Q33). The subject is `kelta.event.<tenantId>.<eventType>`; the message is the `PlatformEvent` envelope with the entry's payload, `Nats-Msg-Id` its `eventId`. `kn migrate`'s `provision-streams` creates it and the consumer's durable (C6) at "new". `KELTA_TRIGGERS` is not provisioned (README design call 9); `streams.spec.ts` drops it from the kept streams. | yes (operators) | one stream for flows, written only through the outbox |
| C5 | **Producers write through the outbox.** An event of a triggerable entry is published on `KELTA_EVENTS` from the outbox, in the transaction that commits it (CLAUDE.md rule 8). For audit entries the producer of that copy is kn-core's audit writer: in the `TenantTx` that stores the audit row it enqueues the copy with the same `eventId` (D1). An event the audit log does not store (a duplicate by receipt, one refused for capacity, spec p2/11) is not copied. A triggerable entry that is not an audit entry names `KELTA_EVENTS` as its `stream` and its producer publishes it there directly; Phase 3 has none, and Phase 4 module packages add them. | no | `KN_AUDIT` is a work queue (D1); a crash cannot lose or invent a start |
| C6 | **The consumer** is the work consumer `kn-core-flow-events` on `KELTA_EVENTS` (spec p1/05: `events.consumer.kn-core-flow-events.*` settings, backoff, dead letters through `kn events dead`), run by `serve` as the critical task `flow event triggers`. For an event of a triggerable tenant entry it opens the event tenant's `TenantTx`, reads the tenant's active event flows that name the type (an indexed query, no cache: rule 3 holds trivially) and, for each, inserts a run (`QUEUED`, the flow's current version, spec p3/03 C3) with `triggerEvent` the `eventId`, and enqueues its first step; one transaction for every flow of the event. `(flow, triggerEvent)` is unique, so a redelivered event starts no second run. An event of an unknown or non-triggerable type, with no tenant, or for an unknown tenant, is acked and counted (`kn_flow_events_ignored_total{reason}`). A failure to start is never acked: it is retried, then dead-lettered. | yes (runs) | findings 6 and 7 |
| C7 | **The run state** (README design call 3, spec p3/03 C2): `$.input` is the event's payload, once, its ids as wire ids (spec p10/09 R37); `$.trigger` is `{"type": "event", "event": <name>, "eventId", "occurredAt"}` (the envelope's `timestamp`); `$.run` as for every run. The run's `trigger` attribute shows the same object. | yes | one shape (finding 3's `{raw}` and `payload` nesting go) |
| C8 | **An event run acts as the flow's `runAs`** (`actorSource: RUN_AS`, spec p3/03 C14). When the run-as user is inactive at the event, the run is created `FAILED` with `error` `{name: "Flow.RunAsInactive"}` and no `input` stored (D6). | yes | R3; a refusal is visible |
| C9 | **Launching an event flow** (spec p3/03 C1, a test run included) checks `input` against the entry's `inputSchema`: `400` with the constraint's code at `/data/attributes/input/…`. Its `trigger.type` stays `launch`. | yes | one input contract per flow |
| C10 | **The chain-depth guard.** A run has `chainDepth`: `0` for a launch, a schedule or an event no run caused; the original's for a retry; the parent's for a child run. An event whose envelope's `correlationId` names a run of the tenant (a flow's writes carry the root run's id, spec p3/06 C11) starts runs at that run's depth plus one. A run past `flows.trigger.max-chain-depth` (default 5; platform and tier, tenant lowered only) is created `FAILED` with `Flow.ChainDepthExceeded` and no `input`: a loop ends after one failed run. Record triggers (slice 07) apply the same rule; none of Phase 3's triggerable entries can be caused by a flow (spec p3/06 C12: `users` is `read`, no tool writes PATs or credentials), so its black-box case comes with slice 07. | yes | the reference has no guard on triggered chains |
| C11 | **Outside publishers and bridges.** The `kelta.trigger` subject goes. An outside system starts a flow through the launch API with a PAT (spec p3/03) or an inbound webhook (slice 14); the availability and video-session bridges become triggerable entries of their Phase 6 modules on `KELTA_EVENTS`. The Phase 7 converter maps a `NATS_TRIGGERED` flow to `event` when its topic has a catalog replacement, else to `manual` with its client ported (CLAUDE.md rule 2). | yes | README design call 9 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Free topics on `kelta.trigger.<tenantId>.<topic>`, `KELTA_TRIGGERS` | C1, C11: catalog entries; README design call 9 | finding 1 |
| `{"raw": …}` for a body that is not JSON | events are typed JSON (C2) | finding 3 |
| `trigger.subject` and `trigger.topic` in the run state | C7 | finding 3 |
| `DeliverPolicy.Last`; the per-tenant flow cache | C4 (durable at "new" from migrate), C6 (indexed query) | findings 5, 8 |
| `PUBLISH_EVENT` (tenant topics) | `later` row `core.flows.publish-event`, 0 flows; tenant `event-types` entries on `KELTA_EVENTS` are its seam, and C10 guards their loops | finding 9 |
| Events as a source of wait signals (`EventName`) | D5: 0 flows; nothing ever resumed one | spec p3/08 finding 1 |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. A stream of its own, filled by the audit writer.** `KN_AUDIT` is a work-queue stream (spec
  p2/11), so a second consumer cannot read it, and a flow must not hold up the audit log. The audit
  writer already validates, dedupes and stores every audit event in a `TenantTx`; enqueuing the copy
  there makes it exactly once with no new mechanism. Every event of a triggerable entry is copied,
  whether or not a flow names it: the stream keeps 24 h, and no registry of interested flows is
  needed. A non-triggerable entry is never copied.
- **D2. A small first set.** Phase 3 has no module events, so its triggerable entries are the tenant
  audit entries an admin would automate around: a user's profile or status change (on- and
  off-boarding), a lockout and a refresh-token reuse (alerting), PATs and vault credentials created
  or removed (security review). High-volume entries stay out (sign-ins, session ends, access
  denials, credential reads): one run per sign-in would turn an attack into flow load. Marking
  another entry is a package change, not code.
- **D3. `readPermission` binds the writer.** The audit log's readers hold `MANAGE_USERS`; a flow
  built on an audit entry puts the entry's payload (client address and agent included) in its runs.
  The writer decides what the flow does with it, so the writer must hold the permission. Run data is
  already admin-only (spec p3/03 C15), and `MANAGE_WORKFLOWS` is admin-grade and needs a superset of
  the run-as user's rights (spec p3/06 C17), so the run-as user is not checked again.
- **D4. No condition on the trigger.** Today's topics had none; a `choice` state does the job inside
  the flow. A `condition` member can join the type's `configSchema` when a tenant needs to keep
  unwanted runs out of the monitor.
- **D5. Events as wait signals are `later`.** No flow waits on an event today, and nothing ever
  resumed one (spec p3/08 finding 1); waiting on an approval is slice 11's (spec p3/08 D3) and a
  third party's callback is slice 14's. Doing it right needs a lookback store so that an event
  arriving between a flow's check and its wait still ends the wait (spec p3/08 D2), which is worth
  building when a tenant asks. The seam: an event source writes `flow-signals` rows like the API
  (spec p3/08 C9). Spec p3/08 D2 and README row 09 say so.
- **D6. A run-as user who is inactive at the event fails the run**, as a scheduled job with an
  inactive target records a `FAILED` run (spec p3/01 R8): the monitor shows it, and nothing is
  skipped silently. The input is not stored because no active principal may read it.

Design calls made while building (2026-11-09):

- **D7. `inputSchemaAllowed` is data now.** `trigger-types` gains it with this slice
  (`trigger_type.input_schema_allowed`, default `true`; `manual` true, `event` false), and the
  `inputSchemaNotAllowed` check reads it, so spec p3/07's `record` and spec p3/14's `webhook` types
  set it in their package rows with no code.
- **D8. A trigger config's `x-kn-ref` is checked generically.** Any top-level member of a trigger
  type's `configSchema` that carries `x-kn-ref` (`{type, by}`) must name a row of that catalog
  (`reference` at `/data/attributes/trigger/config/<member>`); a row whose `triggerable` is set and
  not true, or whose `scope` is `platform`, is `eventNotTriggerable` there. The permission check
  (D9) reads the same annotation and the row's `readPermission`. A later trigger type that names a
  catalog row needs no code.
- **D9. The permission check is core-authz's `trigger_permission`** (a security path), a validator
  on `flows` bound after `RunAsCovered`. The writer's permissions are their profile's system
  permissions in the tenant's compiled bundle; a PAT applying a plan is checked against its pinned
  permissions (spec p2/31 R37); a package write is not checked. A bundle that is converging answers
  `503 DATABASE_BUSY`, as the other authz hooks do.
- **D10. The chain-depth ceiling is applied at use.** The settings service has no "lowered only"
  rule (spec p3/03 D4), so `RunLimits` takes the first non-tenant value of the chain (tier, else
  platform) and the tenant's own only when it is smaller.
- **D11. A refused run** (C8, C10) stores `input` `{}` (the column is required), `actorSource`
  `RUN_AS` and no actor, and enqueues no step; `finishedAt` is its creation time.
- **D12. `triggerEvent` is text** (the event id's 36-character form): collections have no UUID
  field type. A partial unique index `(tenant_id, flow_id, trigger_event)` makes a redelivery start
  nothing, and the consumer also checks before inserting, so a redelivery is not an error.
- **D13. The audit writer reads `triggerable` from the tenant's `event_type` row** in the storing
  transaction, not from the embedded catalog: the flag stays package data. The copy is the
  `KN_AUDIT` envelope as received, on core's own outbox (partition key: tenant and type).
- **D14. The consumer checks what it trusts.** The subject's tenant, `X-Tenant-Id` and the
  envelope's `tenantId` must agree (`no-tenant`), and `Nats-Msg-Id` and the subject's type must
  match the envelope (`malformed`). Ignored reasons are `malformed`, `no-tenant`,
  `unknown-tenant`, `unknown-type`, `not-triggerable` and `no-flow` (the common case: every
  triggerable event is copied, D1). Its dead letters go to `event_dead_letter` under the event's
  tenant when it agrees and exists, else to `platform_event_dead_letter`, through the audit
  writer's filing code.
- **D15. `KELTA_EVENTS` is declared in kn-core** (`kn_core::streams`), beside kn-sdk-rust's
  `CORE_STREAMS`: only kn-core provisions and reads it in Phase 3. A Phase 4 producer needs only
  the subject, through its outbox.
- **D16. Where the tests are.** The engine part is `core_flow_runs::events`; the consumer is
  `kn_core::flow_events`, and its rules are tested on the core process's harness
  (`kn_core::authz_it::event_triggers`), so the §6 names point there.

## 6. Test map

### Black-box (`acceptance/automation/tests/event-triggers.spec.ts`, `forSlice('p3/09')`)

The cases cause `vault-credential.created` by creating a credential (slice 05). Other cases of the
suite may create credentials at the same time, so each case matches runs by the credential's id in
`$.input.target.id` (a wire id).

| Rule | Test |
|---|---|
| C1 | `event-triggers.spec.ts › the event trigger type needs a run-as user and names an event type` |
| C2 | `event-triggers.spec.ts › triggerable event types carry an input schema and a read permission` |
| R1, R2, R3, C6, C7, C8, C10 | `event-triggers.spec.ts › an event starts an active flow once with its payload as input` |
| R1, R4, C6 | `event-triggers.spec.ts › every active flow on the event starts its own run, an inactive one none` |
| C3 | `event-triggers.spec.ts › an unknown event type is refused at its pointer` |
| C3 | `event-triggers.spec.ts › an event type that is not triggerable is refused` |
| C3 | `event-triggers.spec.ts › an event flow cannot declare its own input schema` |
| C3 | `event-triggers.spec.ts › an event flow cannot be activated without runAs` |
| C9 | `event-triggers.spec.ts › a launch of an event flow is checked against the event's input schema` |
| R5 | `event-triggers.spec.ts › another tenant's event starts no run here` |
| C4 | `acceptance/platform/tests/streams.spec.ts › the other kept streams keep their names, subjects and retention` (`KELTA_EVENTS` at `KN_PHASE=3`) |

### Internal

| Rule | Test | Where |
|---|---|---|
| C5, D1, D13 | `kn_core::audit_writer::it::a_triggerable_event_is_copied_in_the_storing_transaction`, `…::a_duplicate_or_refused_event_is_not_copied`, `…::an_entry_that_is_not_triggerable_is_not_copied` | kn-core |
| C6 | `kn_core::authz_it::event_triggers::a_redelivered_event_starts_no_second_run` | kn-core |
| C6 | `kn_core::authz_it::event_triggers::a_failed_start_is_retried_then_dead_lettered` | kn-core |
| C6, D14 | `kn_core::authz_it::event_triggers::an_event_no_flow_names_is_acked_and_counted`, `kn_core::flow_events::tests::subject_header_and_envelope_must_name_one_tenant` | kn-core |
| C8, D6, D11 | `kn_core::authz_it::event_triggers::an_inactive_run_as_fails_the_run_without_its_input` | kn-core |
| C10 | `kn_core::authz_it::event_triggers::a_chain_past_the_limit_fails_once_and_stops`, `…::retries_and_children_keep_the_depth` | kn-core |
| C2 | `core_catalogs::event_types::tests::input_schema_is_the_payload_with_its_details` and the drift test `package_records_match_protocol_catalog` with the new fields | kn-core |
| C3, D3, D8, D9 | `kn_core::authz_it::event_triggers::an_event_trigger_needs_the_entrys_read_permission`, `…::an_event_trigger_is_checked_at_save` | kn-core |
| C4 | `kn_core::migrate::tests::provision_streams_creates_kelta_events_and_the_flow_events_durable` | kn-core |
| C1, C2, C7, C8 | `scripts/flow-contract.test.mjs` (the event trigger type, the event run, the eight triggerable entries); `validate.mjs` (each `inputSchema` equals `scripts/event-input-schema.mjs`'s derivation) | kn-protocol |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `schemas/events/event-types.v1.schema.json`: `triggerable`, `readPermission`, `inputSchema` (C2);
  `event-types.v1.yaml`: the eight entries of C2 with `triggerable: true`, `readPermission:
  MANAGE_USERS` and their `inputSchema`.
- `trigger-types` entry `event` (core's package, C1).
- `schemas/resources/flow-runs.v1.schema.json`: `trigger` for `event` (`{type, event, eventId,
  occurredAt}`), `chainDepth`, `triggerEvent`; `schemas/flows/flow-run-error.v1.schema.json`:
  `Flow.RunAsInactive`, `Flow.ChainDepthExceeded`.
- `asyncapi`: channel `kelta.event.{tenantId}.{eventType}` on `KELTA_EVENTS`, message `PlatformEvent`
  with the entry's payload.
- `errors.yaml` constraints: `eventNotTriggerable`, `eventNotPermitted` (`inputSchemaNotAllowed` is spec p3/07's).
- Settings (core's package): `flows.trigger.max-chain-depth`;
  `events.stream.kelta-events.max-age-ms`, `.duplicate-window-ms`;
  `events.consumer.kn-core-flow-events.*` (spec p1/05's consumer keys).

## 8. Docs to update

kn-core `CLAUDE.md` and `docs/flows.md` (event triggers, the copy, the guard),
`docs/runbooks/outbox.md` (the consumer's dead letters); kn-dev `CLAUDE.md` (`kn migrate`:
`provision-streams` creates `KELTA_EVENTS` and the `kn-core-flow-events` durable; `serve`'s critical
task), `acceptance/platform/README.md` (`streams.spec.ts` row: phase 3 is `KELTA_EVENTS` only),
`inventory/features.yaml` `core.flows.nats-triggers` (`planned: slice p3/09`); this status line.
