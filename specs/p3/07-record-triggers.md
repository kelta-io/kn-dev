# P3.07 — Record triggers: flows started by record changes on `KELTA_RECORDS`

> **Status:** ✅ Built 2026-11-09: kelta-io/kn-protocol#172 and #174; kelta-io/kn-core#191
> (kn-core v0.47.0). `acceptance/automation/tests/record-triggers.spec.ts` passed 10/10 twice on a
> local all-in-one test stack built from the slice's kn-core source, the second time beside
> `event-triggers.spec.ts` (10), `flow-definitions.spec.ts` (16), `flow-runs.spec.ts` (25) and
> `wait-resume.spec.ts` (21), all green, and `record-tools.spec.ts` (16 of 17: its save check of a
> literal collection's flow access, spec p3/06 C12, lands with that slice's part C); no gate
> run is implied. `kn` takes the release with the next platform pin. Spec reviewed (Craig,
> 2026-11-09: "auto approve everything"); drafted 2026-11-09. Field errors follow the platform: `400` at the field's
> pointer with a camelCase constraint code from `errors.yaml` → `constraints` (spec p2/08); `422`
> stays for checks inside `definition` and for action refusals (spec p3/02 D3, D4).
> **Repos:** kn-core (the `record` trigger type and its save checks; the work consumer on
> `KELTA_RECORDS` and the runs it starts; the run state and actor rules; the runs' `record`
> relationship and filter; a launch against a record), kn-protocol (as spec text until Craig
> approves), kn-dev (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session,
> 2026-11-09 · **Implementer session:** the p3/07 implementer session, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths: `FEL` = `kelta-worker/src/main/java/io/kelta/worker/listener/FlowEventListener.java`,
`RT/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `FTE` =
`RT/flow/FlowTriggerEvaluator.java`, `ISB` = `RT/flow/InitialStateBuilder.java`, `DQE` =
`RT/query/DefaultQueryEngine.java`, `NSM` =
`kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsSubscriptionManager.java`,
`FAR` = `kelta-worker/src/main/java/io/kelta/worker/service/FlowActorResolver.java`, `RTF` =
`kelta-ui/app/src/components/flows/RecordTriggerForm.tsx`, `FLD` = `docs/authoring/flows.md`.
Terms of specs p3/01, p3/02, p3/03, p3/06 and p3/09 are used as defined there; [`README.md`](README.md)'s
design calls 1, 3 and 6 apply, and design call 6 is completed here for approvals (spec p3/11 D7).

## 1. Scope

Inventory row: `core.flows.record-triggers`

Today a `RECORD_TRIGGERED` flow names a collection, change types, changed fields and a formula, and
every matching record change starts it after the write commits. 86 flows in 22 tenants use it (48
active, in 19 tenants); of the active ones 34 list trigger fields, 4 have a formula, 1 names no
collection and so fires on every change in its tenant, and 42 write records themselves (41 update
one). The run history retained at extraction (8 days) holds 136 record-triggered runs, all from one
tenant, at most 70 a day. Nothing guards a flow that changes the record that started it; every
failure in the consumer is acknowledged and dropped (reference findings).

This slice makes record triggers a `trigger-types` entry read by a work consumer:

- **The `record` trigger type**: a collection, its change types (required), the changed fields an
  update must touch, and a BOOLEAN condition (spec p2/16), all checked on save.
- **The consumer**: a work consumer (spec p1/05) on `KELTA_RECORDS`, which spec p1/05 fills through
  the outbox in the writing transaction, starting one run per matching active flow and event,
  exactly once, with retries and dead letters instead of silent drops.
- **Who the run acts as**: the user who wrote the record (README design call 6, kelta#2137); the
  flow's run-as user for an approval's change and for a change no active user of the tenant made.
- **The run state**: the record at `$.record` as a resource object, as the actor reads it; the
  change at `$.trigger`.
- **The chain-depth guard** of spec p3/09 C10, so a flow that updates its own record stops.

Its cases are `acceptance/automation/tests/record-triggers.spec.ts` (`forSlice('p3/07')`).

### Terms

| Term | Meaning |
|---|---|
| record event | A `record.created`, `record.updated` or `record.deleted` event on `KELTA_RECORDS` (spec p1/05 R3–R7). |
| record flow | A flow whose `trigger.type` is `record`. |
| record run | A run started by a record event (`trigger.type` `record`). |
| writer | The user the record event's envelope names in `userId` (spec p1/05 R3; spec p3/06 C11, p3/11 C10 for flow and approval writes). |

### Reference findings

1. **Open defaults, nothing checked on save.** `triggerConfig` `{collection, events, triggerFields,
   filterFormula}` is a plain JSON field; no save check reads it (`FTE:48-91`). A missing
   `collection` matches every collection and an empty `events` every change type; the create wizard
   saves a `null` config, which matches every change in the tenant (`FEL:252`; `CreateFlowWizard.tsx:66-69`).
   A wrong type throws at match time and is logged (`FEL:172-175`). The CLI example's `"CREATE"`
   and the MCP hint's `collectionName` never match as written.
2. **After commit, without an outbox.** The write publishes in `afterCommit()` (`DQE:726-740`), so a
   rollback publishes nothing, but a crash between commit and publish loses the event, and a
   publish error or the 1000 in-flight cap drops it with a warning (`DQE:742-750`).
3. **The consumer drops every failure.** One durable `worker-flows` on `kelta.record.changed.>`,
   `DeliverPolicy.Last`, ack wait 30 s, at most 5 deliveries (`NSM:66-68,181-187`); the handler never
   throws, so a bootstrap error, a database error or a failed start is acknowledged
   (`FEL:104,172-182`). Nothing dedupes on `eventId`: a redelivery after a slow batch starts a
   second run.
4. **Cache.** One flow list per tenant, no TTL, dropped by a broadcast that can precede the flow's
   commit; a database error stores an empty list, which silences the tenant's record flows until the
   next flow change (`FEL:244-279`).
5. **Matching.** `triggerFields` applies to updates only, any listed field in `changedFields`
   (`FTE:62-71`); `filterFormula` runs over the new values only, and an error or a non-Boolean
   result means "no match" with a warning (`FTE:73-91`). Runs take the flow's current definition.
6. **Slim events** (over the payload limit) re-read the row; a record gone by then fails any
   formula (`FEL:146-148,186-201`).
7. **Run state.** `{trigger: {type: RECORD_CHANGE, changeType, collectionName, timestamp}, record:
   {id, collectionName, data, previousData, changedFields}, context: {tenantId, userId, flowId,
   executionId}}` (`ISB:33-68`); `executionId` is a random UUID, never the run's id
   (`FEL:153-155`). Formula and rollup values are absent except in a slim re-read; masked fields
   arrive in plain text.
8. **Actor.** The event's user, else `run_as_user_id`, else the flow's creator (`FAR:73-107`); steps
   then write with no caller context, so a flow "writes freely" whatever the docs say.
9. **No loop guard.** Record events carry no depth or correlation (`EventFactory.java:55-66`): a
   flow that updates a record matching its own trigger restarts itself without bound; the authoring
   doc's only advice is to list trigger fields (`FLD:483-484`).
10. **One event per record changed**: bulk jobs, CSV import, merge and package import each publish
    per record, with no suppression flag and no rate limit; a cascade delete publishes only the
    parent's event.
11. **No synchronous flow.** No before-save flow type exists; before-save logic is `BeforeSaveHook`
    code, and `script-triggers`, `BEFORE_TRIGGER` and `FlowEngine.executeSynchronous` have no runtime
    caller.
12. **Test runs** post a hand-made template whose keys differ from the real state
    (`TestFlowDialog.tsx:23-30`).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow starts after a record of its collection is created, updated or deleted, when the change is one of its change types, an update touches one of its listed fields (when it lists any), and its condition holds over the record's new values (when it has one). | `FTE:48-91` |
| R2 | Every active matching flow starts its own run; an inactive flow starts none. | `FEL:68-74,150-176` |
| R3 | The run sees the record after the change (before it, for a delete), its values before an update, and which fields changed. | `ISB:33-68` |
| R4 | The run acts as the user who made the change. | kelta#2137; `FAR:73-107` |
| R5 | A change that is rolled back starts nothing. | `DQE:726-740` |
| R6 | One tenant's change never starts another tenant's flow. | `NSM:247-251,456-476` |
| R7 | Bulk writes, imports and merges start runs for each record they change. | finding 10 |

## 3. Deliberate changes

### The trigger

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The `record` trigger type.** A `trigger-types` entry (core's package): `configSchema` `{collection, changeTypes, fields?, condition?}` with no other member: `collection` (required; `x-kn-ref` `{type: collections, by: key, scope: tenant, onDelete: restrict}`: a collection's catalog key is its name (built: `by: key`, the catalog's one natural key)), `changeTypes` (required, 1–3 unique items of `CREATED`, `UPDATED`, `DELETED`), `fields` (1–100 unique field names of the collection; each item's `x-kn-ref` is `{type: fields, by: key, within: {member: collection}}`, a field of the config's `collection`), `condition` (a BOOLEAN formula over the collection, spec p2/16, at most `formula.max-expression-bytes`). `requiresRunAs: false`: the writer acts (C5); a `runAs`, when set, is checked as every `runAs` (spec p3/02 C7, p3/06 C17). `runState`: `trigger` and `record` as C6, `input` `{}`. | yes | finding 1: nothing fires on "every change" by default |
| C2 | **Checked on save** (spec p3/02 C3), at `/data/attributes/trigger/config/…`: a collection the tenant lacks is `400 reference` at `collection`; a collection whose flow access is `none` (spec p3/06 C12: system and package collections unless their package opens them) is `400 noFlowAccess` there; a field the collection lacks is `400 reference` at `fields/<i>`; `fields` without `UPDATED` in `changeTypes` is `400 fieldsNeedUpdate` at `fields`; a condition that does not parse, is not BOOLEAN or names a field the collection lacks is `400 FORMULA_INVALID` at `condition` with spec p2/16's `meta.diagnostics`, and so is one that reads an encrypted field, directly or through a formula (diagnostic `PROTECTED_FIELD`, as spec p2/21 R7 refuses a validation rule: a record event holds no protected value). A record flow's `inputSchema` is `400 inputSchemaNotAllowed` at `/data/attributes/inputSchema`: a record run has no input (spec p3/13 C10 reads this from the type's `inputSchemaAllowed: false`). Deleting a field a trigger lists, or the collection, is `409 IN_USE` (spec p2/08). | yes | spec p3/02 C3: a flow fails on save, not at 3 a.m.; finding 1 |

### The consumer

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **The consumer** is the work consumer `kn-core-flow-records` on `KELTA_RECORDS` (spec p1/05: the shared `events.consumer.*` settings, as every work consumer of kn-core; backoff, dead letters through `kn events dead`), created by `provision-streams` at the stream's end (no backlog replay) and run by `serve` as the critical task `flow record triggers`. For a record event it opens the event tenant's `TenantTx`, reads the tenant's active record flows that name the event's collection (an indexed query, no cache: rule 3 holds trivially), matches each (C4) and, for each match, inserts a run (`QUEUED`, the flow's current version, spec p3/03 C3) with `triggerEvent` the `eventId` and the `record` relationship, and enqueues its first step; one transaction for every flow of the event. `(flow, triggerEvent)` is unique (spec p3/09 C6), so a redelivered event starts no second run. An event with no tenant, for an unknown tenant, or that no active flow names is acked and counted (`kn_flow_record_events_total{outcome}`: `no_flow`, `no_match`, `started`; built: a malformed event counts `no_flow`, and a redelivered one whose runs exist `no_match`). A failure to start is never acked: it is retried, then dead-lettered. | yes (runs) | findings 2–4: the outbox (spec p1/05 C4) already makes the event exactly once at the source |
| C4 | **Matching.** A flow matches when the event's `changeType` is in `changeTypes`; on `UPDATED` with `fields`, when some listed field is in `changedFields` (an encrypted field counts whenever a write supplies it, spec p1/05 R7a); and with `condition`, when it evaluates to `true` over the event's stored values (`data`: after a create or an update, before a delete), as spec p2/16 evaluates any formula: over the whole record, whoever wrote it; `null`, a runtime error's result included, is not a match. A slim event (spec p1/05 R10) is matched against the record re-read in the consumer's `TenantTx`; a record gone by then is evaluated with every field `null`, and its run's state says `payloadOmitted: true` (C6). | yes | R1; finding 5: a formula error is a null, never a warning nobody reads |

### The run

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **Who the run acts as** (README design call 6; spec p3/11 D7). The writer, when the envelope's `userId` names an active user of the tenant (`actorSource: WRITER`, a new value of spec p3/03 C14's list): a person's write through the API, an import or a bulk job they started, or a flow run's tool write (whose `userId` is that run's actor, spec p3/06 C11). The flow's `runAs` (`actorSource: RUN_AS`) for an approval's change (the event's payload names `approvalRequest`, spec p3/11 C10 and kn-protocol's `record-changed` payload: the approver decided, and usually holds only read on the record) and for a change no active user of the tenant made (a platform write without attribution, a platform admin, a writer deactivated since). When the run needs `runAs` and the flow has none, the run is created `FAILED` with `Flow.RunAsRequired`; when the run-as user is inactive, `FAILED` with `Flow.RunAsInactive` (spec p3/09 C8); neither stores the run state (built: such a run keeps `collection` and `record`, and its `trigger` has an empty `changedFields`; so does a run past the chain depth, C7). Amended by spec [p5/01](../p5/01-delegated-tokens.md) C17, C21: a record event caused by a delegated request carries `via` in its `RecordChanged` payload, and the run it starts records `actorVia` and is decided two-sided for its life. | yes | R4; a refusal is visible, never a silent skip; the owner fallback goes (finding 8) |
| C6 | **The run state** (README design call 3, spec p3/03 C2). `$.record` is the record as a resource object (`type` the collection's name, `id`, `attributes`, `references`: built as spec p3/06 C10's tool resources, since a run's state holds no `relationships` or `links` member) built from the event's values as the actor reads them (spec p3/06 C8): fields the actor's field grants hide are absent (spec p2/24), and so are encrypted values (not in the event) and formula and rollup fields (a `record.get` or `record.query` step reads them). `$.trigger` is `{"type": "record", "change", "changedFields" (only fields the actor can read), "previous" (before an update, `{attributes, references}` as the actor reads them; otherwise `null`), "eventId", "occurredAt" (the envelope's `timestamp`), "payloadOmitted"}` (`payloadOmitted` only when `true`; then `previous` is `null` and `$.record` is the re-read). `$.input` is `{}`; `$.run` as for every run. The run's `trigger` attribute shows `$.trigger` without `previous`. Built: the run keeps `{record, trigger}` in its server-only `recordState`, applied when its first step starts, so the state is what the actor read when the event was consumed; when the collection's flow access is `none` by then, `$.record` is `{type, id}` only. | yes | R3; findings 7: one shape, the run's real id at `$.run.id` |
| C7 | **The chain-depth guard** (spec p3/09 C10): a record event whose envelope's `correlationId` names a run of the tenant starts runs at that run's `chainDepth` plus one; a run past `flows.trigger.max-chain-depth` (default 5) is created `FAILED` with `Flow.ChainDepthExceeded` and no run state, so a flow that keeps updating the record that started it stops after one failed run. A person's write starts runs at depth `0`. | yes | finding 9; spec p3/09 C10 left the black-box case here |
| C8 | **Runs name their record.** A record run has the relationship `record` (polymorphic, `{"type": "<collection>", "id": "<id>"}`, kept when the record is deleted). `GET /api/flow-runs` takes `filter[collection]` and `filter[record]` together (spec p3/03 C1 reserved them; either alone is `400 required`), for the record timeline (slice 12) and the designer (slice 13); a reader of the record without `MANAGE_WORKFLOWS` gets spec p3/12 C6's projected record scope, which takes one `eq` value each. A retry keeps the original's `record` and state (spec p3/03 C13) and gets no `triggerEvent`; built: its `$.record` and `$.trigger` are the original's kept ones in both modes (a launch's record run keeps `$.trigger` `{"type": "retry"}`), and a retry that names `record` is `400 recordNotAllowed`. | yes | today's `GET /api/flows/record-executions` |
| C9 | **A launch against a record** (spec p3/03 C1, a test run included). A launch of a record flow (a `record` trigger, or a `manual` trigger whose config names a `collection`, spec p3/12 C8) may name the relationship `record`, a record of the flow's collection, read through its read gate as the caller (`404` when it is unknown or the caller cannot read it; `400 reference` at `/data/relationships/record` for another collection); the run's `$.record` is that record as the caller reads it, `$.trigger` stays `{"type": "launch"}` and `$.input` is the launch's `input`. Naming `record` in a launch of any other flow is `400 recordNotAllowed` there. Built: the relationship's type is the run's `collection`, so a body that sets the attribute `collection` itself is `400 INVALID_PAYLOAD.relationship_type` at `/data/attributes/collection` (kn-core's polymorphic LOOKUP, `reference.typeField`, shared with spec p3/11 C3); the route reads the record through the record entry as the caller and hands it to the write as an input-only value, never a body member. | yes | finding 12: the designer's test runs the real shape |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A missing `collection`, an empty `events` or a `null` config matching every change | C1: both required; the one active flow without a collection is flagged by the Phase 7 converter, which cannot write "every collection" | finding 1 |
| A formula error or a non-Boolean result as a logged "no match" | C2 types the condition on save; C4 makes a runtime error a `null` | finding 5 |
| `DeliverPolicy.Last`, the per-tenant flow cache, acknowledged failures | C3 | findings 3, 4 |
| `$.context` (`tenantId`, `userId`, `flowId`, a random `executionId`); `trigger.type` `RECORD_CHANGE`; `record.collectionName`, `data`, `previousData` maps | C6: `$.run`, resource objects, `$.trigger.previous` | finding 7 |
| The flow creator as the fallback actor (`OWNER`) | C5: the creator never acted; the flow's `runAs` is the explicit choice | finding 8 |
| Before-save (synchronous) flows | none exist today (finding 11); validation rules (spec p2/26) and approvals' field updates (spec p3/11) do the synchronous jobs; a flow inside the writer's transaction would hold it for the flow's steps | finding 11 |
| `script-triggers`, `BEFORE_TRIGGER`, `executeSynchronous`, `WorkflowRuleData` | dead code | finding 11 |
| `ISCHANGED`, `PRIORVALUE` in conditions | none exist today; `fields` covers "changed", and a `choice` state reads `$.trigger.previous` | finding 5 |
| `GET /api/flows/record-executions` | C8: `filter[collection]` and `filter[record]` | — |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. Asynchronous only, through the outbox, with a consumer of its own.** The outbox (spec p1/05)
  publishes the event exactly once after the write commits, so a rollback starts nothing and a crash
  loses nothing. `KELTA_RECORDS` is a limits stream that search already reads (spec p2/32), so a
  second durable reads every event independently, and `(flow, triggerEvent)` makes the start exactly
  once. A synchronous flow would hold the writer's transaction for its steps; the jobs that need to
  happen in the write are validation rules and approvals' field updates.
- **D2. Collection and change types are required.** An open default fires a flow on every change in
  the tenant, its own writes included (finding 1). Listing them costs the author one click, and the
  designer (slice 13) defaults to the collection the flow is created from.
- **D3. The condition is configuration; the record is the actor's.** The condition is evaluated
  over the whole stored record, like a validation rule, so one change matches or not whoever made
  it; evaluating it over the actor's view would make a flow fire for one writer and not another. The
  run state is the actor's view (spec p3/06 C8), so a hidden value never enters a run that writes as
  someone who cannot read it. A writer can learn at most whether the flow started, through effects its
  author chose.
- **D4. The writer acts; approvals and unattributed changes act as `runAs`; a missing actor fails
  the run.** The writer is who caused the work (kelta#2137). An approval's change is the process's
  decision, not the approver's edit, and the approver usually holds only read on the record, so the
  flow's explicit run-as user acts (spec p3/11 D7). A failed run with a named error tells the admin to
  set `runAs`, where a fallback to the flow's creator would act as someone who did nothing.
- **D5. Record-level access is not checked again at the start.** The writer just changed the record;
  a run-as user is the author's explicit choice, whose rights the author's cover (spec p3/06 C17).
  Every tool still checks the actor's access at each step.
- **D6. No order between runs.** Each run's state holds its own event's values, and runs proceed on
  the job queue independently, as today (finding 3 shows no order was ever kept). A flow that needs
  the latest values reads them with `record.get`.
- **D7. No budget of its own.** Record tool calls spend the tenant's rate admission (spec p3/06 D5),
  runs meet the job queue's per-tenant concurrency (spec p3/01), and the chain guard ends loops (C7).
  An import, a bulk job or a merge starts runs per record changed, as today (R7); `fields` and
  `condition` keep the rest out. A "start no flows" switch on an import joins when a tenant asks.

## 6. Test map

### Black-box (`acceptance/automation/tests/record-triggers.spec.ts`, `forSlice('p3/07')`)

Each case makes its own scratch collection (`support/api.ts`) and finds its runs with
`filter[collection]` and `filter[record]`. A flow's final output is its state, so `$.record` and
`$.trigger` are read from `output`.

| Rule | Test |
|---|---|
| C1 | `record-triggers.spec.ts › the record trigger type names a collection and its change types` |
| C2 | `record-triggers.spec.ts › the trigger is checked on save` |
| R1, R3, R4, C3, C5, C6, C8 | `record-triggers.spec.ts › a created record starts the flow as its writer with the record in the state` |
| R1, R3, C4, C6 | `record-triggers.spec.ts › an update starts the flow only when a listed field changed` |
| R1, C4 | `record-triggers.spec.ts › the condition is checked against the record's new values` |
| R3, C6, C8 | `record-triggers.spec.ts › a deleted record starts the flow with its last values` |
| R2, C3 | `record-triggers.spec.ts › every active flow on the collection starts its own run, an inactive one none` |
| C7 | `record-triggers.spec.ts › a flow that keeps updating its own record stops at the chain depth` |
| C9 | `record-triggers.spec.ts › a launch runs a record flow against a named record` |
| R6 | `record-triggers.spec.ts › another tenant's change starts no run here` |

### Internal

`RT` = `kn_core::authz_it::record_triggers` (kn-core, database and NATS tests through the running
process). As built, several rows share one test.

| Rule | Test | Where |
|---|---|---|
| C2 | `RT::a_record_trigger_is_checked_at_save`, `RT::a_condition_reading_an_encrypted_field_is_refused`, `RT::deleting_a_listed_field_is_in_use`, `core_metadata::record_triggers::tests::only_a_record_trigger_has_a_record_config` | kn-core |
| C3 | `RT::one_transaction_starts_every_flow_of_the_event`, `RT::a_redelivered_event_starts_no_second_run`, `RT::an_event_no_flow_names_is_acked_and_counted`, `RT::a_failed_start_is_retried_then_dead_lettered`, `kn_core::flow_records::tests::subject_header_envelope_and_payload_must_agree` | kn-core |
| C3, R5 | by construction: the event is an outbox row of the write's transaction (spec p1/05 C1–C3 and its crash suite), so a rolled-back write has none | kn-core |
| C4 | `core_metadata::record_triggers::tests::fields_apply_to_updates_only`, `RT::fields_and_the_condition_decide_the_match` (a null condition, listed and unlisted fields, a written encrypted field), `RT::a_slim_event_is_matched_on_the_re_read` | kn-core |
| C5, D4 | `RT::an_approval_or_unattributed_change_runs_as_run_as`, `RT::a_missing_or_inactive_run_as_fails_the_run_without_its_state`, `kn_core::flow_records::tests::an_approval_request_marks_the_change`; a tool write's event names the run's actor as `userId` (spec p3/06 C11), and `RT::one_transaction_starts_every_flow_of_the_event` runs as that writer | kn-core |
| C6, D3 | `RT::the_state_holds_only_what_the_actor_reads` (a hidden field, an encrypted and a formula field absent; `changedFields` and `previous`), `core_flow_runs::records::tests::the_trigger_names_the_change_and_the_event`, `…::the_kept_record_state_sets_record_and_a_record_runs_trigger` | kn-core |
| C7 | `RT::a_record_chain_past_the_limit_fails_once_and_stops` | kn-core |
| C8 | `RT::one_transaction_starts_every_flow_of_the_event` (the list filter), `kn_core::flow_runs::tests::the_record_filters_come_together` | kn-core |
| C9 | `RT::a_launch_runs_against_a_named_record` (a retry keeps the record state; `recordNotAllowed`, `404`, `reference`, the sibling attribute refused), `kn_core::flow_runs::tests::a_launch_names_its_record` | kn-core |
| C3 | `kn_core::migrate::tests::provision_streams_creates_the_flow_records_durable` | kn-core |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `trigger-types` entry `record` (C1).
- `schemas/resources/flow-runs.v1.schema.json`: `trigger` for `record` (`{type, change,
  changedFields, eventId, occurredAt, payloadOmitted?}`), the `record` relationship (C8),
  `actorSource` gains `WRITER` (C5); `filter[collection]` and `filter[record]` on the list (C8);
  `schemas/flows/flow-run-error.v1.schema.json`: `Flow.RunAsRequired`.
- `flow-runs` create: the optional relationship `record` (C9).
- `errors.yaml` constraints: `noFlowAccess`, `fieldsNeedUpdate`, `inputSchemaNotAllowed`,
  `recordNotAllowed`.
- Settings: none new; the consumer reads the shared `events.consumer.*` keys (spec p1/05).
- kn-core's metadata package schema: `reference.typeField`, shared with spec p3/11 C3 (a polymorphic LOOKUP whose type is a sibling STRING field).

## 8. Docs to update

kn-core `CLAUDE.md` and `docs/flows.md` (record flows: the trigger, matching, the actor, the state,
loops), `docs/runbooks/outbox.md` (the consumer's dead letters); kn-dev `CLAUDE.md` (`kn migrate`:
`provision-streams` creates the `kn-core-flow-records` durable; `serve`'s critical task `flow record
triggers`), `inventory/features.yaml` `core.flows.record-triggers` (`planned: slice p3/07`); this
status line.
