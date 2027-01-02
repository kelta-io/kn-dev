# Flows

A flow is a tenant's automation: a trigger, a state machine and how it runs (kn-dev spec p3/02).
This page covers what a save checks, how a run runs (spec p3/03) and how it waits (spec p3/08).
The operator's side is
[`runbooks/flows.md`](runbooks/flows.md).

## Config types

| Type | Table | Who writes | What it is |
|---|---|---|---|
| `flows` | `flow` | `MANAGE_WORKFLOWS` | A flow: `name` (natural key), `displayName`, `description`, `active` (default `false`), `trigger`, `inputSchema`, `outputSchema`, `definition`, `runAs` (a user's email; an access attribute, spec p2/31 R21: a PAT sets or changes it only with the tenant's consent), `trigger` (an access attribute while the old or the new value is a `webhook`, spec p3/14 C1), `stepLogging` (`full`, `errors`, `none`), `timeoutSeconds`, `retentionDays` (1 to 3650), `signals` (`flow-signals.v1`: the signals its waits take, spec p3/08 C7), `layout` (the designer's canvas positions, kn-protocol `flows/flow-layout.v1`: a layout outside it is `400` at `/data/attributes/layout` with the schema's code; never read by the engine, spec p3/13 C5). |
| `flow-tools` | `flow_tool` | packages; a tenant only kind `flow` | What a `task` state calls: `key`, `kind` (`core`, `flow`, `module`; `api-operation` reserved; `script` is gone, kn-dev spec p8/42 C5; spec p3/10's `port` no longer runs, kn-dev spec p4/07 C30), `owner` (`core` on a `core` tool, `module:<id>` on a `module` tool, none on a `flow` tool; else `400 toolOwnerInvalid`, kn-dev spec p3/10 C2), `inputSchema`, `outputSchema`, `errors`, `triggerTypes`, `timeoutSeconds`, `maxTimeoutSeconds`, `retry`, `idempotent`, `configEditor` (a `components` key), `flow` (kind `flow`). |
| `trigger-types` | `trigger_type` | packages only (read-only) | What starts a flow: `key`, `configSchema`, `requiresRunAs`, `inputSchemaAllowed` (whether a flow of the type may declare `inputSchema`, spec p3/13 C10), `runState`. The core package ships `manual` and `webhook` (spec p3/14), both `inputSchemaAllowed: true`, and `event` and `record` (`false`, specs p3/09, p3/07). |
| `flow-runs` | `flow_run` | `MANAGE_WORKFLOWS` (launch, retry, cancel); the engine; a record's readers read its runs through the record scope (below) | A run (log collection): `flow`, `flowName`, `flowDisplayName` (the pinned version's `displayName`, else `flowName`, written once at creation: kn-dev spec p3/12 C7), `flowVersion`, `status`, `test`, `trigger` (`flow-run-trigger.v1`), `input`, `output`, `error` (`flow-run-error.v1`), `actor`, `actorSource`, `queuedAt`, `startedAt`, `finishedAt`, `stepCount`, `waiting` (`{state, step, until, signal}` while `WAITING`, else `null`), `mode` and `retryOf` (a retry), `parentRun`, `jobRun`, `chainDepth` and `triggerEvent` (an event or record run, spec p3/09, p3/07), `triggerDelivery` (a webhook run's verified `webhook-id`, unique per flow), `collection` and `record` (the run's record: a polymorphic reference whose type is `collection`, spec p3/07). |
| `flow-run-steps` | `flow_run_step` | the engine only (read-only) | One attempt of one state: `run`, `sequence`, `stateName`, `stateType`, `tool`, `status` (`RUNNING`, `WAITING`, `SUCCEEDED`, `FAILED`, `CANCELLED`), `attempt`, `caught`, `retrying`, `input`, `output`, `truncated`, `error`, `startedAt`, `finishedAt`, `durationMs`. |
| `flow-signals` | `flow_signal` | `MANAGE_WORKFLOWS` creates; the engine (log collection) | A signal sent to a root run (spec p3/08 C8–C14): `run`, `name`, `key`, `payload`, `status` (`PENDING`, `DELIVERED`, `DISCARDED`), `deliveredTo` (the wait's step), `deliveredAt`, `sentBy`. Never updated or deleted by a client; deleted with its run. |

Every save of a valid flow is a version in the metadata history (diff, revert); there is no
draft or publish step. kn-protocol owns the shapes: `flows/flow-definition.v1`,
`flows/flow-trigger.v1`, `flows/flow-signals.v1`, `catalogs/flow-tools.v1` and
`catalogs/trigger-types.v1`, read in place under
`schemas/` (a link to kn-protocol's `schemas/`, kn-dev spec ops/monorepo D6).

## What a save checks

`core_metadata::flows::Rules` (bound in `wiring.rs` before the reference guards) runs on every
`flows` write:

1. **Field checks, `400`** at the attribute's pointer with a constraint code:
   - `trigger` against `flow-trigger.v1`;
   - `trigger.type` names a `trigger-types` row, else `reference` at `/data/attributes/trigger/type`;
   - `trigger.config` against that row's `configSchema`, each violation at
     `/data/attributes/trigger/config/...`;
   - `inputSchema` on a flow whose trigger type has `inputSchemaAllowed: false` is
     `inputSchemaNotAllowed` (spec p3/13 C10, D6: the trigger supplies `$.input`);
   - `inputSchema` and `outputSchema` are spec p1/04's subset, else `format`;
   - `signals` against `flow-signals.v1` (at most 50, names `^[a-z][a-z0-9-]{0,62}$`), each
     `payloadSchema` spec p1/04's subset, else `format` at `/data/attributes/signals/<name>/payloadSchema`;
   - removing the `inputSchema` of a flow a subflow tool names is `flowInputSchemaMissing`;
   - `runAs` is a user's email: no user of the tenant with it is `reference`; with `active: true`
     and a trigger type that `requiresRunAs`, no `runAs` is `required` and a user that is not
     `ACTIVE` is `runAsInactive`.
   - a trigger type whose `inputSchemaAllowed` is false (`event`) takes no `inputSchema`:
     `inputSchemaNotAllowed` at `/data/attributes/inputSchema` (spec p3/09 C3);
   - each top-level `trigger.config` member whose `configSchema` member carries `x-kn-ref`
     (`{type, by}`) names a row of that catalog: none is `reference` at
     `/data/attributes/trigger/config/<member>`, and a row with `triggerable` not true or scope
     `platform` is `eventNotTriggerable` there (spec p3/09 C3);
   - `core_authz::trigger_permission::TriggerPermission`: a row so named that carries a
     `readPermission` needs the writer's profile to give it (a PAT under an apply: its pinned
     permissions), else `eventNotPermitted` at the member (spec p3/09 C3, D3).
   - a `record` trigger (spec p3/07 C2, `core_metadata::record_triggers`): `collection` and
     `fields` are references (`x-kn-ref` by key, `fields` within the config's `collection`), so a
     missing one is `reference` and deleting a field or collection a flow lists is `409 IN_USE`;
     a collection whose `flowAccess` is `none` is `noFlowAccess`; `fields` without `UPDATED` in
     `changeTypes` is `fieldsNeedUpdate`; a `condition` that is no BOOLEAN formula over the
     collection, or reads an encrypted field directly or through a formula, is `FORMULA_INVALID`
     at `/data/attributes/trigger/config/condition` (diagnostic `PROTECTED_FIELD` for the latter);
   - `core_authz::run_as::RunAsCovered` (spec p3/06 C17 (c)): any write that leaves `runAs` naming
     another user needs the writer's profile to give every system permission, collection action
     and field visibility the target's profile gives in the compiled bundle, else
     `runAsNotPermitted`. The same profile passes; record-level access is not compared. Since the
     flow checks read users' email, status and profile (spec p2/24 §1), a profile that cannot read
     `users` writes no flow.
2. **Definition checks, `422`**, only when every field check passed: `core_flows::validate` with
   the tenant's tools and the `flows.definition.*` limits. Each problem is one error object with
   its `FLOW_*` code, its pointer under `/data/attributes/definition`, all at once, sorted by
   pointer. On an active flow, `core_flows::not_runnable` then refuses a task whose tool's kind has
   no engine yet (`FLOW_NOT_RUNNABLE`; `core`, `port` and `flow` run since p3/03).
3. **Literal templates, `422 FLOW_PARAMETERS_INVALID`** (kn-dev spec p3/10 C7, C8,
   `core_flows::templates`), only when the definition checks passed: a tool member marked
   `x-kn-widget: template-key` names a `message-templates` key, and the member marked
   `template-variables` with `x-kn-template-from` holds its variables (nothing names a tool). For
   a literal key the save reads its variants in the same transaction and refuses a key no variant
   has (`templateUnknown`) or whose variants declare a secret variable (`secretVariable`), both at
   `…/parameters/<key member>`. Against the variant the tenant's default locale chooses
   (`users.locale.default`, its language, then `notify.templates.default-locale`, as a send
   without a locale), it refuses an undeclared variable (`undeclaredVariable` at
   `…/variables/<name>`), a required one given neither as a literal nor as `<name>.$`
   (`required` at `…/variables`) and a literal its schema refuses (its code). A dynamic key, a
   `variables.$`, dynamic values and a key with no variant in that lookup are checked when the
   step runs. A key is not a reference: deleting a template is never refused. Since every flow
   save may read `message-templates` (a declared read, spec p2/24 §1), a profile that cannot read
   it (`VIEW_SETUP`) writes no flow, as for `users`.

`core_metadata::flows::ToolRules` runs on `flow-tools`: an API caller writes or deletes only kind
`flow` (any other is `403 FORBIDDEN`); a tenant-created key starts `tenant.`
(`toolKeyReserved`); a subflow tool sets no schemas (`toolSchemaFromFlow`) and names a flow with an
`inputSchema` (`flowInputSchemaMissing`). The reference guards answer a missing flow (`400
reference`) and keep a flow that a tool names (`409 IN_USE`). A duplicate flow name or tool key is
`400 unique`, like every config type's natural key.

## Setup screens

Spec p3/13 seeds the designer as setup views (core's package, `metadata/system/records/`): the hub
category `automation` and eight `MANAGE_WORKFLOWS` routes, each a view of its name. `core.flows`
(`/flows`) is a `kn.record-list` of `flows`; `core.flows.new` and `core.flows.detail`
(`/flows/:id`) are `kn.flow-designer`; `core.flow-runs` (`/flow-runs`) is the run monitor, a
`kn.record-list` of `flow-runs` filtered by status, live or test and flow name, newest first;
`core.flow-runs.detail` is `kn.flow-run`; `core.scheduled-jobs` lists every scheduled job, and its
`new` and `detail` routes are `kn.config-editor` with `kn.job-runs` under the detail. The blocks
are kn-shell's setup bundle; their catalog entries (`components.json`) and copy
(`ui-messages.en.json`, `core.flows.*`, `core.jobs.*`) are kn-shell's files, copied here.

## Language

`crates/core-flows` is the pure checker; it reads no database. kn-protocol's
`schemas/flows/flow-corpus.v1.json` (vendored) holds valid and invalid documents with their
expected codes and pointers, and `definition_schema_vectors` runs them.

- **Machine**: `startAt`, `states` (names `^[A-Za-z][A-Za-z0-9_-]{0,79}$`), optional `comment`.
  `startAt` must name a state (`FLOW_START_UNKNOWN`); every state must be reachable from it
  (`FLOW_STATE_UNREACHABLE`, checked only when the start exists).
- **States**: `task`, `choice`, `pass`, `wait`, `parallel`, `map`, `succeed`, `fail`. Another
  `type` is `FLOW_STATE_TYPE_UNKNOWN`; no state type is unavailable since p3/08 ran waits. A
  non-terminal state has exactly one of `next` and `end` (`FLOW_STATE_EXIT`); every transition
  (`next`, a choice's rules and `default`, a catcher's `next`) names a state of its own machine
  (`FLOW_TARGET_UNKNOWN`). `parallel` branches and a `map` iterator are machines of their own.
- **Tasks**: `tool` names a `flow-tools` key (`FLOW_TOOL_UNKNOWN`) usable from the flow's trigger
  type (`FLOW_TOOL_NOT_USABLE`). With `parameters`, every required input is present as a literal
  or a `.$` key, no unknown member is sent where the schema closes the object, and each literal
  passes its property's schema (`FLOW_PARAMETERS_INVALID`, with `meta.constraint`). `.$` keys may
  sit at any depth: an object literal holding one is checked member by member against its
  property's schema. A literal the tool's `inputSchema` marks `x-kn-ref` is a reference of the
  flow (`parameters` carries `x-kn-schema-from` to the tool's `/inputSchema`): the reference guards
  answer a missing target `400 reference` at its pointer and keep the target (`409 IN_USE`). `timeoutSeconds`
  above the tool's `maxTimeoutSeconds` is `FLOW_LIMIT_EXCEEDED`.
- **Dynamic values** are keys ending `.$` whose value is one RFC 9535 query. `core_flows::paths`
  is the subset without filter selectors or functions (CTS cases in `src/paths/tests`); a query
  outside it is `FLOW_PATH_INVALID`. `resultPath`, `secondsPath`, `timestampPath`, a choice
  `variable` and `valuePath` must be singular (names and indexes only).
- **Retry and catch**: retriers (`errorEquals`, `maxRetries` default 3, `intervalSeconds` default
  1, `backoffRate` default 2.0, `maxIntervalSeconds`) and catchers (`errorEquals`, `next`,
  `resultPath` default `$.error`). `maxRetries` above `flows.definition.max-retry` is
  `FLOW_LIMIT_EXCEEDED`.
- **Waits** (spec p3/08 C1, C7, C12): exactly one of `seconds`, `secondsPath`, `timestamp`,
  `timestampPath` and `signal`. A literal `seconds` or a signal wait's `timeoutSeconds` above
  `flows.wait.max-seconds` is `FLOW_LIMIT_EXCEEDED`; `timeoutSeconds` and `resultPath` go only
  with `signal`, and a wait has no `retry` (`FLOW_DEFINITION_INVALID`); every wait may `catch`.
  `signal` is `{name, key | keyPath}`: `name` must be a member of the flow's `signals`
  (`FLOW_SIGNAL_UNDECLARED` at `…/signal/name`, also when a save removes a declaration a wait
  names), `keyPath` a singular query.
- **Choice rules**: `and`, `or`, `not`, or `{variable, operator, value | valuePath}` with
  `eq`, `ne`, `lt`, `le`, `gt`, `ge`, `matches`, `in`, `isPresent`, `isNull`.
- **Limits** (settings, platform, tier and tenant scope): `flows.definition.max-states` (200,
  every machine's states), `flows.definition.max-bytes` (262144, compact JSON; over it, nothing
  else is checked), `flows.definition.max-depth` (5, parallel and map nesting),
  `flows.definition.max-retry` (10). Each is `FLOW_LIMIT_EXCEEDED` with `meta.limit` and
  `meta.setting`.
- Anything else `flow-definition.v1` refuses is `FLOW_DEFINITION_INVALID` at the member.

## Runs

`crates/core-flow-runs` is the engine (spec p3/03). It runs on slice p3/01's queue, in the
`job workers` task: one queue job of kind `core.flow-step` per state, the run state saved in the
run's row between states. Nothing waits in memory, so a crash repeats at most the state in
flight, with the same step id (a tool's idempotency key).

- **Launch**: `POST /{slug}/api/flow-runs` with `input` and the relationship `flow` (optionally
  `test: true`) answers `201`, `status: QUEUED`. The run pins the flow's newest version
  (`flowVersion`) and runs it to the end, even after a later save. `input` must pass the flow's
  `inputSchema` (`400` at `/data/attributes/input/…`). An inactive flow is `409 FLOW_INACTIVE`
  unless `test: true`; a test run runs the inactive flow as the caller and is listed only with
  `filter[test]=true` (the static `GET /{slug}/api/flow-runs` adds `filter[test]=false`
  otherwise, `kn_core::flow_runs`).
- **One input shape**: a run's state starts as `{"input": …, "trigger": {"type": …}, "run": {id,
  flow, version, startedAt}}` (`core_flows::state`), so a flow reads `$.input.<key>` whatever
  started it. A map item's run state is `{"item", "index", "context"}`.
- **Steps**: each state's attempt is a `flow-run-steps` row; `GET
  /{slug}/api/flow-runs/{id}/steps` is the run's related link (the run must read, else `404`).
  The flow's `stepLogging` keeps every step (`full`), only failed ones (`errors`) or none;
  snapshots over `flows.step-log.max-snapshot-bytes` are cut and marked `truncated`.
- **Tasks**: a `core` tool runs in its step job, outside the step's transaction, under
  the task's `timeoutSeconds` (else the tool's, at most its `maxTimeoutSeconds`; 300 s by
  default); the result commits in a second transaction unless the run moved on (a cancel).
- **Module tools** (kn-dev spec p4/04 C3, p4/07 C14, C20): a `module` entry is data; the module
  host calls the module's action, natively for a distribution module (`docs/modules.md` → Native
  calls). Spec p3/10's `port` kind, its `POST /internal/flow-tools/calls` and `Port.Unavailable`
  are gone (kn-dev spec p4/07 C30): no engine runs a `kind: port` row, so a flow naming one is
  not runnable. The `flow-tools` schemas drop the kind when kn-notify's seeded port row leaves (C27).
- **The call id** (kn-dev spec p3/10 C3, `flow_run.call_id`, migration `0063_flow_ports.sql`):
  one UUIDv7 per visit of a task state, made by the visit's first attempt, kept across its
  Retry attempts and a crash resume, cleared when the run moves to a state or ends, so a loop, a
  map item, a branch and a retried run each make their own. A module action receives it as
  `visitId` (kn-dev spec p4/07 C20), beside its per-attempt `callId`; a core tool keeps the step id, since its effect commits with the step.
  `flow.invoke` and a tool of kind `flow` start a child run of the named flow's newest version as
  the same actor (`parentRun`), at most `flows.run.max-depth` deep (`Flow.DepthExceeded`). A
  `parallel` runs each branch as a child run; a `map` runs each item as one, at most
  `maxConcurrency` (capped by `flows.map.max-concurrency`) at once, with `toleratedFailures`.
  A child's uncaught failure cancels its siblings (`States.BranchFailed`, `States.ItemFailed`).
- **Errors** (`flow-run-error.v1`: `{name, cause}`): `retry` re-runs the state after its backoff,
  which is the next step job's due time (no worker sleeps); `catch` routes the error to its
  `next` with the error at `resultPath`. Run-level errors are never caught: `States.RunTimeout`
  (the flow's `timeoutSeconds`, else `flows.run.default-timeout-seconds`, at most
  `flows.run.max-timeout-seconds`), `Flow.StepLimitExceeded` (`flows.run.max-steps` across the
  whole run tree), `States.Abandoned` (a step job the queue gave up on).
  `States.ResultTooLarge` is a state that makes the run state larger than
  `flows.run.max-state-bytes`.
- **Time waits** (spec p3/08 C2–C5): the due time is the wait step's start plus `seconds`, or its
  `timestamp`. A due time already past continues in the same job. Otherwise the job writes the
  wait step `WAITING`, sets the run `WAITING` with `waiting` and enqueues a resume job
  (`{runId, wait, resume: true}`) due 100 ms after the due time; one that comes early enqueues
  itself again, so a run never resumes before its due time. `secondsPath` must select an integer
  ≥ 0 and `timestampPath` an RFC 3339 time with an offset, at most `flows.wait.max-seconds` away:
  anything else raises `States.WaitInvalid` (the cause names the rule, never the value); a path
  that selects nothing raises `States.PathNotFound`.
- **Signals** (spec p3/08 C8–C14): `POST /{slug}/api/flow-signals` with `name`, `key`, `payload`
  and the relationship `run` (a root run). The defaults hook `send` locks the root run, then
  checks, in order: the run (`400 reference` at `/data/relationships/run`), the payload's size
  (`400 maxBytes`) and its declaration's `payloadSchema` (`400` at `/data/attributes/payload/…`),
  the name in the run's pinned version (`422 FLOW_SIGNAL_UNDECLARED`), a root run (`422
  FLOW_RUN_NOT_ROOT`), a run not final (`409 FLOW_RUN_FINAL`). The wait of the run tree that
  started waiting first for that name and key (`null` matches only `null`) takes it: `DELIVERED`,
  and the effect hook `deliver` enqueues `{runId, wait, signal}` in the same transaction. Without
  one it is `PENDING`, unless the run holds `flows.signal.max-pending-per-run` already (`409
  FLOW_SIGNAL_BUFFER_FULL`, `meta.limit` and `meta.setting`). A signal wait that starts takes the
  oldest `PENDING` signal of its name and key and continues in the same job. The payload lands at
  the wait's `resultPath`; the resumed run acts as its own actor, and `sentBy` records the sender.
  `timeoutSeconds` enqueues `{runId, wait, timeout: true}`, which raises `States.Timeout` unless a
  signal was delivered first. `GET /{slug}/api/flow-runs/{id}/signals` is the run's related link.
  When a run becomes final its `PENDING` signals become `DISCARDED`.
- **Waits in children**: a wait in a parallel branch or map item makes that child run `WAITING`;
  the parent stays `RUNNING`. A map item that waits keeps its `maxConcurrency` slot. Signals go
  to the root run; `key` or `keyPath` (a string, or an integer as its digits, else
  `States.WaitInvalid`) tells the waits apart.
- **Cancel**: `PATCH` with `status: CANCELLED` (nothing else) cancels the run and its children; a
  tool's late result is discarded, a waiting step is `CANCELLED` and pending signals are
  `DISCARDED`. A final run is `409 FLOW_RUN_FINAL`. The run's timeout counts time spent waiting;
  at the deadline the wait's step is `FAILED`.
- **Retry**: `POST /{slug}/api/flow-runs` with the relationship `retryOf` and `mode` (`full` or
  `from-failure`) on a `FAILED` or `CANCELLED` root run; anything else is `409
  FLOW_RUN_NOT_RETRYABLE`. The retry runs the same version with the same input as the original's
  actor (`actorSource: ORIGINAL`); `from-failure` resumes at the state that failed, with the run
  state from before it (kept on the run row); at a wait it starts the wait anew, without the old
  run's signals. A caller who is not that actor needs a profile that
  covers the actor's (`core_authz::run_as::RetryCovered`, `403 RUN_AS_NOT_PERMITTED`).
- **Who a run acts as**: the caller (`CALLER`), the original's actor (`ORIGINAL`), or a scheduled
  job's `runAs` (`RUN_AS`). A subflow keeps its parent's actor.
- **Scheduled flows**: the job type `flow.run` (parameters `flow`, `input`) starts a run as the
  job's `runAs`; the `job-runs` row stays `RUNNING` until the flow run ends and then ends the same
  way, so `overlap: skip` sees a run in progress. A scheduled job's `parameters.flow` must name a
  flow (`reference`) and its `input` pass the flow's `inputSchema`.
- **Event flows** (spec p3/09): a flow whose trigger is `{"type": "event", "config": {"event":
  <name>}}` starts on each event of that triggerable `event-types` entry. The audit writer copies
  every stored event of a triggerable entry to `KELTA_EVENTS` through the outbox, in the
  transaction that stores its row (a replay or a refused event is not copied). The critical task
  `flow event triggers` (`kn_core::flow_events`, consumer `kn-core-flow-events`) opens the event
  tenant's `TenantTx`, reads its active flows on that type through the index
  `flow_event_trigger` (no cache) and inserts one `QUEUED` run each, as the flow's `runAs`
  (`RUN_AS`), with the payload as `input`, its stored ids converted to wire ids by the annotations of
  the entry's `inputSchema` (`core_flow_runs::wire_input`, spec p10/09 R37), and `trigger` `{type: "event", event, eventId,
  occurredAt}` (`core_flow_runs::events`). `triggerEvent` (the event id) is unique per flow, so a
  redelivery starts nothing. An inactive `runAs` creates the run `FAILED` with
  `Flow.RunAsInactive` and `input` `{}`. `chainDepth` is `0` unless the event's `correlationId`
  names a run, then that run's depth plus one; a retry keeps the original's and a child its
  parent's. Past `flows.trigger.max-chain-depth` (default 5; a tenant may only lower the
  platform's or its tier's) the run is created `FAILED` with `Flow.ChainDepthExceeded`. A launch
  of an event flow checks `input` against the entry's `inputSchema`. Events that start nothing
  are acked and counted in `kn.flow_events.ignored` by `reason` (`malformed`, `no-tenant`,
  `unknown-tenant`, `unknown-type`, `not-triggerable`, `no-flow`); a failed start is retried,
  then dead-lettered (`kn events dead`).
- **Record flows** (spec p3/07): see [Record flows](#record-flows-spec-p307).
- **Deleting a flow** with a run that has not ended is `409 FLOW_HAS_ACTIVE_RUNS` with
  `meta.activeRuns` (at most 50 ids); ended runs stay, their `flow` cleared.
- **Deleting a scheduled flow**, one a `flow.run` schedule's `parameters.flow` names, is `409 IN_USE`
  (`x-kn-ref` in the job type's `parametersSchema`): delete or repoint the schedule first.
- **Limits** (settings, platform and tenant scope, category `flows`):
  `flows.run.default-timeout-seconds` (3600), `flows.run.max-timeout-seconds` (86400),
  `flows.run.max-steps` (500), `flows.run.max-depth` (10), `flows.run.max-state-bytes` (262144),
  `flows.map.max-items` (1000), `flows.map.max-concurrency` (10),
  `flows.step-log.max-snapshot-bytes` (65536); platform and tier scope:
  `flows.wait.max-seconds` (31536000), `flows.signal.max-payload-bytes` (65536),
  `flows.signal.max-pending-per-run` (100); platform, tier and tenant scope:
  `flows.trigger.max-chain-depth` (5).

### Runs at a node (kn-dev spec p9/06)

Every run stores a **node context**: `org_node_id`, `org_assignment_id` (null only for a run at
the root that acts through no assignment) and `bound_at`, the instant a check last saw that
context alive (`flow_run_context_check`: no assignment only at the root). The API serves them as
`orgNode`, `orgAssignment` and `boundAt` (read-only). `flow-runs`, `flow-run-steps` and
`flow-signals` are `treeScope: node`, `treeReads: down` (migration `0137_p9_06_work_context.sql`
installs `kn_db`'s policy text): a caller bound at node N lists and reads the runs of N's subtree.

- **Where a run binds.** A launch (and a retry's new run) binds the caller's node, as the caller's
  assignment there (`core_org_tree::hop::caller_context`; an ended context is
  `403 ORG_CONTEXT_ENDED`). A record run binds the record's node after the write (the envelope's
  `orgNodeId`), as the writer's assignment (`actorOrgAssignment`, `actorBoundAt`), else as `runAs`.
  An event run binds the event's node, a webhook run and a schedule without a fan-out the root,
  each as `runAs`. `runAs` acts through its live assignment nearest above the run's node
  (`hop::covering`); none is `Flow.RunAsOutOfReach` (`details.node`, `details.reason`), a run
  created `FAILED`. `flows.runAt: root` binds a record or event run at the root (it needs `runAs`
  with a live root assignment: `runAsRequired`, `runAsNotAtRoot`; on a manual or webhook flow
  `notApplicable`). Subflows, branches and map items copy their parent's context.
- **Every hop checks it.** Each `core.flow-step` job carries the run's context; the worker runs
  `hop::check` (node exists, not suspended, `boundAt` after every cutoff, assignment live, the
  actor's, and above the node) before the engine runs. A failed check ends the run for good with
  `Flow.OrgContextEnded` (`details.reason`: `node-deleted`, `node-suspended`, `assignment-ended`,
  `out-of-reach`, `mismatch`), run-level, so no Retry or Catch sees it; resuming the node later
  revives nothing. A step job whose context differs from its run's is `mismatch`, logged as a
  defect.
- **Tools act at the node.** Record tools read and write in the step's node-bound transaction as
  the run's assignment (`RecordGate::bound_run_identity`); a `root` collection (`users`, …) below
  the root is `Record.Forbidden` with `details.reason` `root-collection`. A `kind: module` task
  in a run below the root is `Flow.ModuleTaskAtNode` before any call.
- **Fan-out schedules.** `scheduled-jobs.fanOut: {nodeType}` (job types whose entry says
  `fanOut: true`: `flow.run`) starts one run per active node of the type, each at its node as
  `runAs`'s covering assignment, in batches of `jobs.fan-out.batch-size` (200) root-labelled
  `fan-out` transactions. The tick's job run is not detached; its output is
  `{started, skipped: {suspended, outOfReach}}`; `flow_run_fan_out` keeps a retried batch from
  starting a second run at a node. The root's type is `rootTypeNotAllowed`, any other job type
  `fanOutNotSupported`; deleting a type a fan-out names is `409 IN_USE`.
- **Signals and deletes.** A signal sits at its run's node, and its run is read under the
  sender's binding (a run outside reach is `400 reference`). A node with an unfinished run or
  bulk job is not deleted (`409 IN_USE` naming `flow-runs`, `bulk-jobs`); finished runs keep the
  node id with no foreign key.

## Record tools (spec p3/06)

A flow reads and writes records only through the record entry the API uses, as the run's actor.
The five tools are `record.create`, `.update`, `.delete`, `.query` and `.aggregate`: kn-core's
`record_tools`, `flow-tools` rows of kind `core` (category `records`), step tools of the engine
of spec p3/03. `record.transaction` (kn-dev spec p10/02 R25, `record_tools/transaction.rs`) writes up to
`atomic.max-operations` records in the step's own transaction through the engine of
`POST /api/operations` (`core_api::atomic`): operations `{op: add | update | remove, collection, id?, lid?,
attributes?, references?}` run in order, a `lid` resolves in a later operation, the registered group checks
run once after the last, and a failure is the first error's `Record.*` name with every failed operation in
`details` (pointers `/operations/<i>/…`); nothing of the group stays. `ledger.post` and `ledger.reverse` (kn-dev spec p10/04 R10, R16-R19, `record_tools/posting.rs`) are the same step in the ledger's terms: `ledger.post` takes `{collection, postingKey, entries}`, stamps each entry as `POST /api/{ledger}/_postings` does (`core_api::atomic::ledger::prepare`), answers a replay of the same key and content with `replayed: true` and writes nothing (`replay`), and runs the group's checks once; `ledger.reverse` takes `{collection, group, postingKey, effectiveDate?, reason?}` and posts the contra entries (`contra_entries`) once (`Ledger.AlreadyReversed`). Errors: `Ledger.Unbalanced`, `Ledger.Invalid`, `Ledger.KeyConflict`, `Ledger.AlreadyReversed`, `Ledger.Busy`; `details` pointers are into `entries` (`/entries/<i>/…`). `money.convert` (kn-dev spec p10/03 R22, `money_tools.rs`) takes `{amount, to, asOf, mode?, source?}` and answers the converted money object with its evidence `{base, quote, rate, inverse, rateSource, rateDate}`, from the tenant's `fx-rates` and `currencies` as they stand at the step (`core_formula::convert_amount`, the same resolution as the formula `CONVERT`); errors `Money.RateNotFound`, `Money.SourceRequired`, `Money.Invalid`. The documents tool `document.generate` (kn-dev spec p6/12 C29,
`record_tools/documents.rs`, `docs/documents.md`) is a step tool of the same module.

- **The run identity** (C2): `RecordGate::run_identity(tenant, actor)` is the one constructor of a
  run's record identity: the actor in a routable tenant, never a platform admin, a guest or
  `Actor::Platform`; no `amr` (every rule that asks counts it as a PAT), no client, no
  credential, no prepared slot or view ceilings, no view. The record entry reads the actor at each
  call: an `ACTIVE` user of the tenant, else `401`. A source scan (`core-authz::run_identity`)
  pins its callers.
- **The record entry, split at the transaction** (C3): `core_api::records::tool_ready` runs
  before the step's transaction (the authorization convergence check, never waiting:
  `503 DATABASE_BUSY` at once; the tenant's settings and formula context);
  `core_api::records::tool_call` runs a route's own stages (lock the caller, read it, resolve the
  collection, read-only and flow access, access, field admissions, the fence, perform, the
  definition check, the projection) in a nested savepoint of the step's `TenantTx`, and returns
  the document and the pending events without committing. A stale definition is read again from
  the database once. HTTP runs the same `within` in its own transaction and keeps its body, its
  deadline, its convergence wait, its retry loop, the commit and the answer.
- **Flow access** (C12): `collections.flowAccess` (`write`, `read`, `none`; an access attribute)
  says which tools may use a collection's records: `write` for a user collection by default,
  `none` for a system or package collection unless its package sets it (kn-core sets `users` to
  `read`). The write tools need `write`, the read tools `read` or `write`; otherwise
  `403 FLOW_ACCESS_DENIED`, before the access stage. A tool never reaches the security
  preparation, the export guard or the metadata locks of `Gate::begin_write`
  (`Gate::borrows`).
- **The `WORKFLOW` lift** (C5): a tool's write is `Request::workflow` (scan-pinned to core-api):
  stage 4 takes a value of a system-maintained field of the user collection the task names, set
  by the tenant and no computed kind, only for a name the task writes literally. Every other
  stage, field security included, runs as for the actor.
- **History and events** (C11): the write's versions have `changeSource: WORKFLOW`, `changedBy`
  the actor and `data_record_version.flow_run` (the `flowRun` relationship of a version); the
  record event has `userId` the actor, `correlationId` the root run and the payload's `flowRun`.
- **Acting as another user** (C17): `MANAGE_WORKFLOWS` is admin-grade, and the seeded Solution
  Manager no longer holds it.
- **A step tool** (C3, C7, C13): `core_flow_runs::StepTool::prepare` runs before the step's
  transaction opens (the run identity, `tool_ready`), so a step holds one connection;
  `Prepared::call` runs in a savepoint of the step's `TenantTx` with every statement bounded by
  what is left of the task's budget (`TenantTx::bound_statements`). The engine then locks the
  run's tree and rechecks it: a cancel meanwhile, a failed result check, the tool's error or a
  timeout rolls the savepoint back before the outcome is recorded, so Retry and Catch never
  follow a half-done step; a kept result releases it and the tool's events commit with the step.
- **Parameters** (C1, C9, C10): each tool builds the matching route's request.
  `attributes` are the record's attributes; to-one references go under `references` as resource
  identifiers (`{"owner": {"type": "users", "id": …}}`, `null` clears one), never
  `relationships`: a run's state, its step logs and the flow's definition are JSON:API attribute
  values, which hold no `relationships` or `links` member. `record.query` sends the list grammar
  (`filter`, `sort`, `fields`, `pageSize`, `page`); its page defaults to
  `flows.record-query.page-size` and is at most `query.page-size.max-internal` (a larger one is
  served at it, as on the API), and it reads one row past the page for `hasMore`, with no count.
  `record.aggregate` sends the aggregate parameters and answers the `record-aggregates`
  attributes.
- **Reads open no value** (C8): a tool's projection is `Projection::withholding`: each encrypted
  value, and each served formula over one, is left out and named in `meta.protectedFields`.
- **`approval.submit`** (kn-dev spec p3/11 C15, category `approvals`): one more step tool of
  `record_tools`. It needs `write` flow access to the record's collection (else
  `Record.Forbidden`), resolves the optional `process` name to its id (none:
  `Approval.NotApplicable`) and posts the `approval-requests` create document through the same
  entry, as the actor. A submit that applies to nothing, finds the record pending or meets an
  unavailable approver is `Approval.NotApplicable`; a refused `submit` field update is
  `Approval.OutcomeRefused`; the rest map as below. A locked record's update or delete by a
  record tool is `Record.Conflict` (`RECORD_LOCKED`).
- **Named errors** (C6): `record_tools::refusal` maps the route's answer to `Record.NotFound`,
  `.Forbidden`, `.Invalid`, `.RuleFailed`, `.Conflict`, `.QuotaExceeded`, `.QueryInvalid`,
  `.Busy` or `.ActorUnavailable`, a statement timeout to `States.Timeout`. The cause lists codes
  and pointers, never a value; `details` (`code`, `pointer` or `parameter`, `rule`) let a choice
  branch on a code. A flow error's `retry_after` is Retry's least delay.
- **Admission** (D5): with a finite budget, each call takes one unit of the tenant's admission as
  the actor, before the step's transaction opens: `admission::ledger::spend` is `admit`'s tenant
  path without the edge's context, sequence and receipt (the gate's guards, the policy under
  them, the actor's bundle, the heads, one clock sample, the debit, in its own short
  `TenantTx`). The tool asks only when the tenant's settings view says the budget is finite; an
  unlimited one needs no authority or clock provider. An exhausted key is `Record.Busy` with
  `retry_after`, so the next attempt waits for the budget; a zero budget and an authority that
  cannot answer are `Record.Busy` too.
- **Literal names on save** (C12): the validator `record-tool-literals` on `flows`, after the
  definition rules, reads each record tool task's literal `collection` (its `collections` row and
  its definition as the record API resolves it) and answers `422 FLOW_PARAMETERS_INVALID` at a
  collection without the tool's flow access and at each literal name under `attributes`,
  `references`, `filter` (field and operator), `sort`, `fields`, `groupBy` and the measures that
  the collection lacks. Its names are the API's: `id`, the audit fields and the resolved fields,
  companions included (a `GEOLOCATION`-style companion field gives its own column; a `MONEY` field is one value `{amount, currency}`). A key
  with a dynamic value (`"amount.$"`) still names its field; a dynamic member is checked when the
  step runs. A literal that names no collection is the reference walker's `400 reference`.

## Report tools (kn-dev spec p11/07 R15–R18)

`reports/report_tools.rs`. Both act as the run's person, at the run's node and in their time zone, on a report **of the
workspace**, by name. They write no row into the person's history.

- **`report.run`** `{report, parameters?, datasets?}` answers `{ranAt, datasets: {<key>: {status, total, groups, more,
  previousTotal, hidden}}}`. A number is a JSON number and an amount `{amount, currency, number}`, so a Choice can
  compare them: `{"variable": "$.figures.datasets.late.total.count", "operator": "gt", "value": 0}`. At most
  `reports.flow.max-groups` groups per data set, 64 KB in all. A list of records is `status: notReturned`. A data set
  the person may not read, one that is too large and one that ran out of time are errors, never a part of an answer. The
  figures stay in the flow's run.
- **`report.send`** `{report, recipients, parameters?, data?, channels?, attach?, summary?}` begins one run of the report
  deliveries in the step's commit, so a retried step sends once, and answers `{run}`. It never says who got it. `data:
  own` (default) gives each person their own figures; `copy` sends the run's person's, who needs `SEND_REPORT_COPIES`
  and must be the flow's `runAs`.
- A literal `report` is a reference: the save checks it, and the report cannot be deleted, renamed or taken back while a
  flow names it. Both need flow access `read` on each collection whose fields the report reads, at the save and at every
  run. A group by a reference to a collection flows may not read (`users` is one) has its id and no name, as with
  `record.query`.
- Errors: `Report.NotFound`, `Report.Forbidden`, `Report.Invalid`, `Report.ParametersInvalid`, `Report.TooLarge`,
  `Report.TimedOut`, `Report.Busy` (retried by default), `Report.LimitReached` (`reports.flow.max-sends-per-day`), and
  `Record.ActorUnavailable` for a run with no person.

## Org node tools (kn-dev spec p9/12 R20, R21)

Four step tools act on the org tree: `org-node.provision`, `org-node.suspend`, `org-node.resume`
and `org-node.offboard` (`flow-tools` rows of kind `core`, owner `core`, category `org-tree`;
kn-core `org_lifecycle::tools`, a security path). Each runs in its step's transaction at the run's
node as the run's identity (p9/06 R18) and makes the decision its HTTP operation makes for that
binding; each commits with its step (`idempotent: true`).

- `org-node.provision` (`template` the `org-node-templates` key, an `x-kn-ref` `onDelete:
  restrict`; `parent`, `name`, `description`, `externalKey`, `admin`) is
  `POST /api/org-node-provisions`' `provision_in` (R7–R15), output `{orgNode, seedCount,
  settingCount, invitation}`. A run has no signed-in caller, so a step that names `admin` fails
  `OrgNode.Forbidden` at `/data/attributes/admin` (an invitation needs a person's session).
- `org-node.suspend` and `org-node.resume` (`node`) are a status `PATCH` of `org-nodes` through
  the record entry (`core_api::records::composed_update`), with 01's, 02's and 07's rules (07
  R11's stamp is the run's node), output `{orgNode, status}`.
- `org-node.offboard` (`node`) is `POST /api/org-node-offboardings`' start (R22, R23), output
  `{offboarding}`, only in a run bound at the root and never in a run tree whose root acts as its
  flow's `runAs` (`flow_run.actor_source` `RUN_AS`): both `OrgNode.Forbidden`. It hands out and
  erases nothing; the export, the confirmation and the purge need a signed-in person (R58).
- **Errors** (R21): `OrgNode.Forbidden` (403), `OrgNode.NotFound` (404, or a `reference` /
  `orgNodeNotInReach` refusal), `OrgNode.Conflict` (409), `OrgNode.Invalid` (400, 422),
  `OrgNode.Busy` (429, 503), each with `details` `code` and `pointer`. p9/06 R18's
  `root-collection` refusal does not apply: these are not record tools. A tree lock not granted
  within `org-tree.lock-timeout-ms` poisons the step's transaction (kn-db `lock_org_tree`): the
  tool answers `OrgNode.Busy`, and the engine, which can only roll that transaction back, retries
  the step's job, so the step runs again once the lock is free (DB test
  `authz_it::org_node_tools::busy_is_retryable`).

## Webhook flows (spec p3/14)

A flow whose trigger is `{"type": "webhook", "config": {"secret": "<credential>"}}` is started by
signed deliveries to `POST <platform.public-base-url>/<slug>/hooks/<flow name>`, its computed
attribute `webhookUrl` (`null` for another trigger and while `platform.public-base-url` is blank).
The sender signs with [Standard Webhooks](https://www.standardwebhooks.com/) v1; Svix-based
senders do this already.

- **The secret** is a `webhook-secret` credential (`docs/vault.md`): `properties.flow` the flow's
  name, `secret.key` the sender's `whsec_…` (base64 of 24 to 64 bytes, else `400 format` at
  `secret/key`). Paste the sender's secret, or make one (`echo "whsec_$(openssl rand -base64 32)"`)
  and give it to the sender. Every vault rule holds: write-only, sealed, bound to `flow`, PAT
  consent to set it.
- **Saving the flow** (`vault::webhook`): the secret must exist and be a `webhook-secret`
  (`400 reference` at `/data/attributes/trigger/config/secret`); an active flow needs it active,
  set and bound to the flow (`webhookSecretUnavailable` there). The trigger needs a `runAs`.
- **Who may act as the run-as user** (C4): whoever holds the secret starts runs as the flow's
  `runAs`. Setting a secret or changing its `flow` needs the writer's profile to cover the bound
  flow's run-as user (`400 runAsNotPermitted` at `/data/attributes/secret` or
  `/data/attributes/properties/flow`); activating a webhook flow, changing its `runAs` or naming
  another secret needs the secret's setter (`secretUpdatedBy`) to cover it (`runAsNotPermitted`
  at `/data/attributes/trigger/config/secret`). An admin who changes the run-as user re-sets the
  secret.
- **While an active webhook flow names it**, a credential is not deactivated, cleared or rebound
  (`409 IN_USE`); replacing the secret is allowed. It is not deleted while any webhook flow names
  it (`409 IN_USE`).
- **Rotation is led by the sender**: a Standard Webhooks sender signs with the old and the new
  secret for a while (several `v1` entries), so paste the new one any time inside that window.
  Replacing the secret before the sender has it refuses deliveries until it does.

The receiver (`kn_core::webhooks`) answers, in this order, without reading a flow or a secret
before step 4:

1. `413` for a declared `Content-Length` over the cap: the smaller of
   `flows.webhook.max-body-bytes` (131072) and `flows.run.max-state-bytes` less 4096. `415` for
   a `Content-Type` other than
   `application/json` or `application/*+json`, or any `Content-Encoding` but `identity`: the
   signature covers the octets as sent, so nothing is decompressed.
2. `401` for headers outside Standard Webhooks: `webhook-id` (`^[A-Za-z0-9_-]{1,256}$`),
   `webhook-timestamp` (within `flows.webhook.tolerance-seconds`, 300, either way) and
   `webhook-signature` (at most 16 `<version>,<base64>` entries), each exactly once.
3. `503` with `Retry-After: 1` when the tenant has `flows.webhook.max-concurrent-verifications`
   (16) deliveries in flight on this replica. The cap is per replica (N replicas admit up to N
   times it), and a delivery holds its slot from before its body is read, so a slow upload
   counts. A body without a `Content-Length` that passes the cap is `413` here.
4. `401` for a name that is no active webhook flow (from memory: the registry follows
   `ConfigChanged` on `flows`), a path that does not decode, or no `v1` entry that matches in
   constant time. The receiver verifies with the credential the registry names, and the run
   starts only while the flow's row, locked, still names that credential: a registry behind a
   change of the flow answers `401`, never a run as a run-as user the secret's setter was not
   checked against.
5. `400` for a body that is no I-JSON object (`errors: [{pointer: "", code: "type"}]`) or is
   outside the flow's `inputSchema` (each problem at its pointer into the body). `503` with
   `Retry-After` half the tolerance while the run-as user is inactive or the flow has
   `flows.webhook.max-queued-runs` (1000) runs `QUEUED`. Else `202`, no body: one `QUEUED` run
   whose `$.input` is the body and `$.trigger` `{type: "webhook", webhookId, sentAt,
   receivedAt}`, as the run-as user (`actorSource: RUN_AS`). A delivery whose id already started
   a run of the flow answers `202` and starts nothing; a retry of the run does not copy the id.

Every answer but `202` is an RFC 9457 problem document with only `type` (`about:blank`), `title`
(the reason phrase; `413` is `Content Too Large`) and `status`, plus a `400`'s `errors`; a `401`
carries `WWW-Authenticate: StandardWebhooks`. Each status answers the same headers and body,
whatever the reason, so a caller learns nothing about the flow or the secret. The four
`flows.webhook.*` settings are platform and tier settings a tenant may only lower.

## Record flows (spec p3/07)

A flow whose trigger is `{"type": "record", "config": {collection, changeTypes, fields?,
condition?}}` starts on record changes of that collection. `changeTypes` lists `CREATED`,
`UPDATED` and `DELETED`; `fields` limits updates to those that touch a listed field; `condition`
is a BOOLEAN formula over the collection.

- **The consumer**: the critical task `flow record triggers` (`kn_core::flow_records`, consumer
  `kn-core-flow-records` on `KELTA_RECORDS`, subjects `kelta.record.changed.>`, created by
  `migrate` at the stream's end) opens the event tenant's `TenantTx`, reads its active flows on
  the event's collection (no cache: a save is seen by the next event), matches each and starts
  one `QUEUED` run per match, all in one transaction, then acks. `triggerEvent` is unique per
  flow, so a redelivery starts nothing twice. A failure to start is retried, then dead-lettered
  (`kn events dead`; the shared `events.consumer.*` settings). Every event is counted in `kn.flow_record_events` by `outcome`:
  `no_flow` (no active flow names the collection, or a malformed or unknown-tenant event),
  `no_match`, `started`.
- **Matching** (C4): the change type is one of `changeTypes`; an update touched a field of
  `fields` (none listed: every update); the `condition` is `true` over the record's stored values
  as they are after the change (a delete: before it), whoever wrote it. `false`, `null` and a
  runtime error are no match. A slim event (`payloadOmitted`) is matched on the record read again
  in the consumer's transaction; a record gone by then has every field `null`.
- **Who a run acts as** (C5): the event's writer (`actorSource: WRITER`) when `userId` is an
  active user of the tenant and the change is no approval's (`approvalRequest`); otherwise the
  flow's `runAs` (`RUN_AS`). With no `runAs` the run is created `FAILED` with
  `Flow.RunAsRequired`, with an inactive one `Flow.RunAsInactive`; such a run keeps `collection`
  and `record` but holds no record state.
- **The state** (C6): the run's state adds `$.record` (`{type, id, attributes, references?}`, as
  the record tools' resources) and `$.trigger` (`{type: "record", change, changedFields,
  previous, eventId, occurredAt, payloadOmitted?}`), both as the actor reads them
  (`record_tools::projection`): only the fields the actor's read scope admits, no encrypted value
  and no formula, `changedFields` limited to the readable fields, `previous` (an update's values
  before it) the same. A collection whose flow access became `none` leaves `$.record` as `{type,
  id}`. `$.input` is `{}`. Both are kept in the run's `recordState` (server-only), so a retry
  runs on what the first run read; a launch with a record (below) keeps only `record`.
- **Loops** (C7): a record written by a run carries the root run as `correlationId`, so its event's
  runs get that run's `chainDepth` plus one; past `flows.trigger.max-chain-depth` the run is
  created `FAILED` with `Flow.ChainDepthExceeded` and nothing further starts.
- **A launch with a record** (C9): `POST /{slug}/api/flow-runs` with the relationship `record`
  (`{"type": <collection>, "id": …}`) runs a `record` flow, or a `manual` flow whose config names
  a `collection` (kn-dev spec p3/12 C8: the `manual` entry's optional `configSchema.collection` is
  an `x-kn-ref` graph edge, so deleting the collection is `409 IN_USE`, and a collection whose
  flow access is `none` is `400 noFlowAccess` at save, as for a record trigger), on that record as
  the caller reads it: the route reads it through the record
  entry (an unknown or unreadable record is `404`), the run's `$.record` is that resource,
  `$.trigger` stays `{"type": "launch"}` and `$.input` is the launch's `input`. A record of another collection is `400 reference` at
  `/data/relationships/record`; a flow with no collection, or a retry, is `400
  recordNotAllowed`. `filter[collection]` and `filter[record]` on the admin's run list come
  together, else `400 required` for the missing one (checked after the access stage, so a member
  naming one is refused as the list is).

### The record scope of runs (kn-dev spec p3/12 C6)

A signed-in user without `MANAGE_WORKFLOWS` reads one record's runs, projected, through
`GET /{slug}/api/flow-runs` or `/_aggregate` with exactly one `filter[collection]` (or `[eq]`) and
exactly one `filter[record]` (or `[eq]`), each one value. Another operator, a repeat or a list is
`400 INVALID_QUERY` at that parameter before any read; a query without both stays `403`, and a
guest gets the uniform `401` (spec p2/25). core-api's `record_scope` reads the request
(`Gate::record_scope_of` names the pair), runs the record's read gate as the caller (an unknown
collection, an id that is none or a record they cannot read is an empty page), then core-authz
`read_scope::run_record_scope` makes the scope (`run_scope.rs` holds its parts):

- **Rows**: the record's runs that are not `test` and have no `parentRun`, less each run whose
  pinned version's `record` trigger names, in `fields` or its condition's closure
  (`record_triggers::reads`), a field the reader does not read. A pinned version whose snapshot is
  gone (pruned history, or a deleted flow whose name matches no snapshot) is left out too.
- **Fields**: `status`, `flowName`, `flowDisplayName`, `trigger` reduced to `{"type"}`,
  `queuedAt`, `startedAt`, `finishedAt`, `actor` and `record` (data only); every other name is a
  p2/24 hidden field (dropped from `fields`, `403` in `filter`, `sort`, `groupBy`, a measure or
  `include`, so `filter[test]` too). `trigger` is also `403` to name: its stored value holds more.
- The route's `filter[test]=false` default is the admin's: the record scope reads the request's own
  parameters, and its page links keep the two filters.
- `GET /flow-runs/{id}` of another user's run, its steps and a realtime subscription stay
  `MANAGE_WORKFLOWS`-only; a launcher reads their own run by id (kn-dev spec p8/19 R19, below).

### Member launches (kn-dev spec p8/19)

A flow's author opens a `manual` flow to members by naming profiles in its trigger config:
`trigger.config.launchers` `{profiles, recordAccess}` (R1). `profiles` (1–50 profile names, each a
restricting `x-kn-ref` by key, so deleting a named profile is `409 IN_USE`) is sorted on write
(the normalize hook `launchers-sorted`, `record_triggers::sort_launchers`); `recordAccess` is
`edit` (the default) or `read`. `launchers` needs the trigger's `collection` (`400 required` at
`trigger/config/collection`, `record_triggers::manual_checks`).

**The launch** (R5–R13). `POST /{slug}/api/flow-runs` by a user whom the bundle refuses the create
of `flow-runs` reaches the member launch instead of the collection's `403`: core-authz
`read_scope::cedar_access` admits that one create at the access stage (its scope reads no row),
and `records::CedarPermission` judges it in the write with `flow_launch::decide`, in order:

1. a guest is `401` (the access stage);
2. `retryOf`, `mode` or `test: true` is `403 FORBIDDEN` (R6);
3. a delegated request whose delegation side does not hold `MANAGE_WORKFLOWS` is `403` (R8);
4. the flow's row, read `FOR SHARE` in the launch's transaction, must be active, `manual`, hold
   `launchers` and name the caller's profile: an unknown, inactive, other-type or not-naming flow
   is one `403 FORBIDDEN` with no `meta` (R7, `flow_launch::launchable`, the one rule);
5. a flow without `inputSchema` admits only `{}`: `400 inputNotAllowed` at `input` (R9);
6. `record` is required (`400 required` at `/data/relationships/record`); another collection's is
   `400 reference`; one the caller cannot read is `404` (R10);
7. `recordAccess: edit` needs the record's update admission as the caller (the empty `PATCH`
   decision, `record_tools::identity_record_access`, which kn-core's launch route computes and
   hands over as the input-only `launchRecordEditable`): else `403 FORBIDDEN` `meta.reason`
   `recordAccess` (R11);
8. the caller's runs that are not final (`QUEUED`, `RUNNING`, `WAITING`), counted under a per-user
   advisory lock (index `flow_run_active_launches`, migration `0123`), are fewer than
   `flows.launch.max-active-per-user` (default 10): else `429 FLOW_LAUNCH_LIMIT` with `meta.limit`
   and no `Retry-After` (`WriteError::Capped`) (R12). The count takes every root, non-test run the
   caller launched (`actor` the caller, `actorSource` `CALLER`), including any launched while they
   held `MANAGE_WORKFLOWS`: a run row does not record which path admitted it.

The run then goes through `launch-or-retry` as any launch: `actor` the caller, `actorSource`
`CALLER`, `actorVia` for a delegated request; `runAs` never applies (R13). A `MANAGE_WORKFLOWS`
holder's launch is unchanged.

**Reads** (R14, R15, R18, R19). `GET /{slug}/api/launchable-flows` and `…/{id}` (core-authz
`flow_launch::list`, `one`) serve the flows the caller may launch now: every active flow for a
`MANAGE_WORKFLOWS` holder, R7's flows for anyone else (`flow_launch::reach`). Five attributes
(`name`, `displayName`, `description`, `collection`, `inputSchema`), `links.self`, nothing else;
`filter[name][eq]`, `sort` by `name` or `displayName`, cursor pages (`page[size]` 1–200) and
`fields[launchable-flows]`; any other parameter is `400`; an unknown or not-launchable id is one
`404`; every answer `private, no-store`. A launcher's `201` and `GET /flow-runs/{id}` of their own
run are projected as the record scope projects a run (core-api `Gate::own_scope`, asked only after
the access stage refused a read by id or a create's answer; core-authz
`read_scope::own_run_scope`, the scope's third maker): rows whose `actor` is the caller,
`actorSource` `CALLER`, not `test`, no `parentRun`; another run is `404`. Steps, signals, `PATCH`
and the run list stay `MANAGE_WORKFLOWS`-only.

## The script tool (kn-dev spec p8/42)

`script.run` `{source, input}` runs the JavaScript written in the step and returns what its default
export returns. kn-core `scripts`, `script_tool` and `script_evaluations` (security paths) over
core-wasm `script` ([`wasm.md`](../.claude/docs/wasm.md) → Flow scripts).

```js
export default function (state) {
  const lines = state.input.lines;
  return { total: lines.reduce((sum, line) => sum + line.amount, 0) };
}
```

- **The source** is one module with a default export: a function, or an async function, of one
  argument. It is always written in the flow: a tool property marked `x-kn-literal` refuses `.$` at
  any depth above it (`literalOnly`). At most `wasm.script.max-source-bytes` (32 KiB).
- **The argument** is `input` as the step resolved it, and nothing else. `"input.$": "$"` hands it the
  whole state.
- **The result** is the value as `JSON.stringify` writes it; nothing returned is `null`. Without a
  `resultPath` it replaces the state, as on any task.
- **It computes only.** No `import`, `fetch`, `require`, timers, `Intl`, records, files or secrets.
  `console`, `Date` (UTC) and `Math.random` are there. Read records in a step before it.
- **Errors**, each catchable by name: `Script.Failed` (it threw, its default export is no function,
  or the source no longer compiles; the cause is the error and its place, `TypeError: … (line 3,
  column 21)`), `Script.InvalidResult` (no JSON form, or a promise that never settles),
  `Script.LimitExceeded` (the cause names the limit) and `Script.Disabled` (`wasm.script.enabled` is
  `false`). Its deadline, or the task's, is `States.Timeout`. An author's error text is readable with
  the run, by `MANAGE_WORKFLOWS`: it should hold no personal data.
- **No free place** defers the step 1 to 3 s and spends no attempt.
- **Every save checks every script** whose flow's definition changed, whoever writes: the API, a
  config plan or apply, a package, Git, a revert. `422 FLOW_PARAMETERS_INVALID` at
  `…/parameters/source` with `scriptSyntax` (`meta.line`, `meta.column`), `scriptExport` or
  `maxBytes`. A save that leaves the definition alone is not checked, so a flow can always be
  renamed or switched off.
- **Trying one:** `POST /{slug}/api/flow-script-evaluations` `{source, input?}` (`MANAGE_WORKFLOWS`,
  root only) checks the source, and with `input` runs it once. It stores nothing. A script that
  fails is a `201` that says so; no free place is `503 SCRIPT_BUSY`.

## Reference data tools (kn-dev spec p10/05 R28)

`decision.evaluate` `{table, inputs}` evaluates a decision table and `lookup.evaluate` `{table, field,
asOf?, keys}` reads one row of a dated reference collection, each in the step's transaction with the same
evaluator as `DECIDE` and `LOOKUP`. Both are idempotent core tools. `lookup.evaluate` answers `{found,
value, record}`; a refusal is a catchable error named as the formula diagnostic (`LOOKUP_TABLE_SCOPE`,
`LOOKUP_KEY_MISMATCH`, `LOOKUP_AMBIGUOUS`, `LOOKUP_TIMEOUT`).

## Syncing extra nodes from a relationship table (kn-dev spec p10/10 D5)

The platform runs no sync. A tenant keeps `org-assignment-nodes` rows in step with its own
relationship collection with a record-triggered flow on that collection: on create or update, find
the assignment of the user at the subject's node and write the `org-assignment-nodes` row
(`access: read`, `source` naming the flow, `expiresAt` from the relationship's end date); on delete,
delete the row. No flow, no grant: nothing else writes these rows.
