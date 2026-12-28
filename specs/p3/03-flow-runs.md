# P3.03 — Flow runs: the engine, runs and step logs, subflows, the `flow.run` job type

> **Status:** ✅ Built 2026-11-09: kelta-io/kn-protocol#158 and #159; kelta-io/kn-core#174
> (v0.39.0); `kn` is pinned with slice p3/04's pin, kelta-io/kn-dev#449 (kn-core v0.40.0, on
> kn-sdk-rust v0.26.0, which carries this slice). `acceptance/automation/tests/flow-runs.spec.ts` passed 25/25 twice on a local
> all-in-one test stack built from the slice's kn-core branch. Spec reviewed (Craig, 2026-11-08: "i approve them all";
> drafted 2026-11-08). Field errors follow the platform (2026-11-08): `400` at the
> field's pointer with a camelCase constraint code from `errors.yaml` → `constraints` (spec p2/08,
> p2/33, p2/34); `422` stays for checks inside `definition` (like spec p2/29's `VIEW_INVALID`) and
> for action refusals.
> **Repos:** kn-core (the interpreter on slice 01's queue, `flow-runs` and `flow-run-steps`, the
> launch, cancel and retry actions, `flow.invoke` and tenant subflow tools, the `flow.run` job
> type), kn-protocol (as spec text until Craig approves), kn-dev (`acceptance/automation/`) ·
> **Extractor session:** the Phase 3 planner session, 2026-11-08 · **Implementer session:** the
> p3/03 implementer session, 2026-11-08/09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths: `RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/flow/`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`. Terms of specs p3/01 and p3/02 are used as
defined there; [`README.md`](README.md)'s design calls 1, 3, 5 and 6 apply.

## 1. Scope

Inventory rows: `core.flows.engine`, `core.flows.executions`, `core.flows.schedule-triggers`

Today flow runs are the busiest automation path (628,136 run rows; 668 requests in 30 days from 6
tenants): an admin launches a flow, watches its run and its step log, cancels or retries it, and
flows run on schedules. The reference engine runs a whole flow on one worker thread, sleeps on
that thread for retries and short waits, never enforces a timeout, cannot cancel a running flow,
loses sub-flow failures, and gives handler errors no names that Catch can match (reference
findings 1–9). This slice builds the engine once, correctly:

- **The interpreter**: one state per queue job (slice 01), the run state saved between steps,
  RFC 9535 JSONPath, Retry and Catch with named errors, enforced step and run timeouts, limits as
  settings, parallel and map as child contexts.
- **`flow-runs`** and **`flow-run-steps`**: the run and its step log as JSON:API resources;
  launch, cancel and retry as resource writes.
- **Subflows**: the core tool `flow.invoke` and tenant subflow tools (spec p3/02 C11).
- **Schedules**: the `flow.run` job type; a flow's schedule is a `scheduled-jobs` row of it.

Wait states (08), record tools (06) and triggers other than `manual` (07, 09, 14) are later
slices. Its cases are `acceptance/automation/tests/flow-runs.spec.ts` (`forSlice('p3/03')`).

### Terms

| Term | Meaning |
|---|---|
| run | A `flow-runs` row: one execution of one flow version. |
| child run | A run started by a subflow task, a parallel branch or a map item; it has `parentRun`. |
| step | A `flow-run-steps` row: one attempt of one state of a run. |
| run state | The JSON document of a run: `$`. |
| error name | A string like `States.Timeout` or `Flow.Failed` that Retry and Catch match. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An admin launches an active flow with an input and gets the run's id at once; the run proceeds in the background. | `W/controller/FlowExecutionController.java:100-170` |
| R2 | Launching an inactive flow is refused (`FLOW_INACTIVE`, 409), except a test run by an admin. | `FlowExecutionController.java:112-116` |
| R3 | A non-admin cannot launch a flow (`FLOW_NOT_LAUNCHABLE`, 403); member-launchable flows are `later`. **Amended by kn-dev spec p8/19:** a `manual` flow's `launchers` lets a named profile launch it on a record without `MANAGE_WORKFLOWS`, as themself, never a retry or a test run. | `FlowExecutionController.java:118-123` |
| R4 | A run's status is one of running, completed, failed, waiting, cancelled; a final run has its end time, its output or its error. | `flow_execution` |
| R5 | Each step logs the state, its type, status, input and output snapshots, error, attempt, duration, start and end, by the flow's step-logging level: full (every step), errors only, none. | `RC/FlowEngine.java:703-777` |
| R6 | Step snapshots are capped (64 KiB) and marked when truncated. | `W/flow/JdbcFlowStore.java:31-46` |
| R7 | A choice takes the first rule that holds, else its default; none holding and no default fails the run (`States.NoChoiceMatched`). | `RC/ChoiceRuleEvaluator.java` |
| R8 | Retry re-runs a failed task with backoff (interval × rate^(n−1)); Catch sends a matching error to its next state with the error at its result path. | `RC/executor/TaskStateExecutor.java`; `RC/RetryPolicy.java` |
| R9 | A run is limited in steps (500) and subflow depth (10). | `FlowEngine.java:49-70` |
| R10 | An admin cancels a run that is not final; cancelling a final run is refused (400 today). | `FlowExecutionController.java` (cancel) |
| R11 | An admin retries a final run, either from the start or from where it failed, as the original actor. | `FlowExecutionController.java` (retry `mode=full|from-failure`) |
| R12 | A run records who it acts as and why (the caller, the run-as user). | `W/service/FlowActorResolver.java` |
| R13 | A flow with runs that are running or waiting cannot be deleted (`FLOW_HAS_ACTIVE_EXECUTIONS`, 409, with the active runs). | `W/listener/FlowDeletionGuardHook.java` |
| R14 | A scheduled flow runs on its cron in its time zone with fixed input. | `W/listener/FlowScheduleSyncHook.java`; `triggerConfig {cron, timezone, inputData}` |
| R15 | Runs, their steps and the run list of one flow are readable by admins; one tenant never sees another's runs. | `GET /api/flows/executions/{id}`, `/steps`, `/{flowId}/flow-executions` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Launch is `POST /api/flow-runs`** with attribute `input` and relationship `flow` (optionally `test: true`), answering `201` with `Location` and the run (`status: QUEUED`). Reads are `GET /api/flow-runs`, `GET /api/flow-runs/{id}` and the related link `GET /api/flow-runs/{id}/steps` (`flow-run-steps`). `/api/flows/{id}/execute`, `/executions/…`, `/record-executions` and `/{flowId}/flow-executions` go: the list takes `filter[flow]`, `filter[status]`, `filter[record]` (slice 07) and `sort`. A launch may name a `record` (spec p3/12 C8). | yes | rule 2: resources, not RPC |
| C2 | **One run-state shape** (README design call 3): `$` is `{"input": …, "trigger": {"type": …}, "run": {"id", "flow", "version", "startedAt"}}`, plus `"record"` for a record trigger (07). `trigger.type` says how the run started: `launch`, `schedule`, `retry`, `subflow` in this slice; `record`, `event`, `webhook` with slices 07, 09, 14. The launch's `attributes.input` lands at `$.input` once; there is no state override (`FLOW_STATE_OVERRIDE_FORBIDDEN` goes with it). The input is checked against the flow's `inputSchema` when it has one: `400` with the constraint's code at `/data/attributes/input/…` (a field check, spec p2/08). | yes | ROADMAP pitfall ("one boundary shape only") |
| C3 | **A run pins its flow version** (spec p3/02 C4) and records it as `flowVersion`; saving the flow never changes a run in flight. A retry runs the same version. | yes | reproducibility |
| C4 | **Durable between steps** (README design call 5): each state is one queue job that reads the run state, executes the state, writes the step and the new state, and enqueues the next job in one transaction. A crash re-executes at most the state in flight; a tool whose effect is outside the database gets the step's id as its idempotency key. No worker thread sleeps: a retry's backoff is the next job's `runAt`. | no | reference: the whole run on one thread, backoff sleeping on it |
| C5 | **Statuses**: run `QUEUED`, `RUNNING`, `WAITING` (slice 08), `SUCCEEDED`, `FAILED`, `CANCELLED`; step `RUNNING`, `SUCCEEDED`, `FAILED` (slice 08 adds `WAITING` and `CANCELLED`, spec p3/08 C5) (with `caught: true` when a Catch took it, `retrying: true` when a retry follows). A failed run has `error: {name, cause}`; `cause` is text without record values (a validation message names the field, not the value). | yes | the reference never wrote a run's error code (finding 4) |
| C6 | **Named errors reach Retry and Catch.** A tool raises the names its catalog entry lists (`errors`, spec p3/02 C10); the engine raises `States.Timeout`, `States.TaskFailed` (a tool failure without a name), `States.ParametersInvalid` (resolved parameters against the tool's `inputSchema`), `States.PathNotFound`, `States.NoChoiceMatched`, `States.ResultTooLarge`, `States.BranchFailed`, `States.ItemFailed`, `Flow.Failed` (a subflow's uncaught error, its name in `cause`), `Flow.DepthExceeded`, `Flow.StepLimitExceeded`. `States.ALL` matches every name except the run-level ones (C8). | yes | reference finding 5: every handler error arrived as `ActionFailed` |
| C7 | **A missing path fails the step** with `States.PathNotFound` (catchable); a `.$` value never becomes `""` silently. `resultPath: null` discards; bracket paths work in `resultPath` (a singular query). | yes | explicit over silent (reference `StateDataResolver`) |
| C8 | **Timeouts are enforced** (CLAUDE.md rule 8). A task's `timeoutSeconds` (default the tool's, at most its `maxTimeoutSeconds`) cancels the tool and raises `States.Timeout`, which Retry and Catch see. A run's `timeoutSeconds` (the flow's, default `flows.run.default-timeout-seconds`, at most `flows.run.max-timeout-seconds`) ends the run `FAILED` `States.RunTimeout`, which no Catch takes; time spent `WAITING` counts. **Amended by kn-dev spec p6/10 C8:** an `api-operation` task's timeout is the first of the task's, the operation's, the API's and `apis.call.default-timeout-seconds`, clamped to `apis.call.max-timeout-seconds` when the call runs; the step job's lease exceeds it. | yes | reference finding 1 |
| C9 | **Limits are settings and count the whole run tree**: `flows.run.max-steps` (default 500; steps of child runs count toward the root), `flows.run.max-depth` (10), `flows.run.max-state-bytes` (262144; a larger state fails the step `States.ResultTooLarge`), `flows.map.max-items` (1000), `flows.map.max-concurrency` (10), `flows.step-log.max-snapshot-bytes` (65536). | yes | rule 1; today sub-flows reset the step count |
| C10 | **Parallel and map run child contexts on the queue**, never on a shared thread pool (reference finding 6: deadlock). A parallel's output is its branches' outputs in branch order; a branch's uncaught failure cancels its siblings and raises `States.BranchFailed` on the parallel (catchable there). A map item's run state is `{"item": …, "index": n, "context": …}`, where `context` is the map's `itemContext` parameters resolved from the parent state; `toleratedFailures` (default 0) items may fail (output `null` for them) before the map raises `States.ItemFailed`. | yes | reference findings 6 and the map's lost failures |
| C11 | **Subflows**: a task of `flow.invoke` (`parameters: {flow, input}`) or of a tenant subflow tool starts a child run of the named flow's current version as the same actor, waits for it without holding a worker, and takes its output as the task's result; the child's uncaught failure raises `Flow.Failed` on the task. Child runs are readable runs with `parentRun`. Today a sub-flow's failure overwrote the parent's run (finding 6). | yes | one mechanism, visible |
| C12 | **Cancel is `PATCH /api/flow-runs/{id}` with `status: CANCELLED`**, answering `200`; any other status in the request is `400` `enum` at `/data/attributes/status` (the update schema allows only `CANCELLED`). A step in flight finishes but its result is discarded and no next step runs; child runs are cancelled; a waiting run stops at once. A final run answers `409` `FLOW_RUN_FINAL`. Today cancelling a running flow is overwritten by the loop (finding 3). | yes | rule 2; reference bug |
| C13 | **Retry is `POST /api/flow-runs`** with relationship `retryOf` and attribute `mode` (`full` or `from-failure`), answering `201` with a new run (`trigger.type` `retry`). `from-failure` resumes at the failed state with the run state as it was before that state, not at `startAt` with the step's input (today). Only `FAILED` and `CANCELLED` runs: others `409` `FLOW_RUN_NOT_RETRYABLE`. A run whose actor is another user is retried only by a caller whose profile grants include the actor's: `403` `RUN_AS_NOT_PERMITTED` otherwise (spec p3/06 C17, Craig 2026-11-08). | yes | reference bug: from-failure restarted the flow |
| C14 | **Who a run acts as** (README design call 6): a launch acts as its caller; a scheduled run as the scheduled job's `runAs` (`flow.run` is a `runsAs: user` job type, spec p3/01 C16); a retry as the original run's actor; a child run as its parent's. The run shows `actor` (relationship `users`) and `actorSource` (`CALLER`, `RUN_AS`, `ORIGINAL`, `PARENT`; spec p3/07 C5 adds `WRITER`). Tools act with that principal's permissions (slice 06); today the actor was attribution only. | yes | authorization holds inside flows |
| C15 | **Run data is admin-only.** `flow-runs` and `flow-run-steps` are readable with `MANAGE_WORKFLOWS` only: their input, output and snapshots may hold values the reader's field security hides. A record's readers see a run's status on the record timeline, never its data, through the projected record scope of spec p3/12 C6. | yes | field security (spec p2/24) on every read path |
| C16 | **`flow.run` job type** (spec p3/01 C2): `parameters: {flow, input}` (the input checked against the flow's `inputSchema`), `runsAs: user`. The job run is final when its flow run is final, with the same outcome, and holds no worker meanwhile; so `overlap: skip` skips a slot while the previous run is still going. `GET /api/flows/{id}/schedule` and `/runs` go: the flow's schedules are `scheduled-jobs` filtered by `parameters.flow`. Today a schedule's run was "successful" once the flow started. | yes | README design call 2 |
| C17 | **Deleting a flow with runs not final** is `409` `FLOW_HAS_ACTIVE_RUNS` with `meta.activeRuns` (ids). A deleted flow's final runs stay until retention (slice 04), with `flowName` kept and the `flow` relationship `null`. A flow a `flow.run` schedule names (`parameters.flow`, an `x-kn-ref` in the job type's `parametersSchema`) is `409` `IN_USE`: delete or repoint the schedule first. The same reference orders a config apply (spec p2/31 R17) and is a plan's `REFERENCE_UNRESOLVED` when no flow has the name. | yes | history outlives its flow (spec p3/02 C18) |
| C18 | **Test runs** (`test: true`, R2) run an inactive flow's current version as the caller, are marked `test: true`, and are listed only with `filter[test]=true`. | yes | keep the job, make it visible |
| C19 | **A run abandoned by its worker** (its step job exhausted its lease attempts, spec p3/01 C12) is `FAILED` `States.Abandoned`; today's 24-hour "stale running" reaper and its setting go. | yes | one recovery path |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `body.state` envelope override for admins | C2: one input shape | `FlowExecutionController.java:144-155` |
| `$.context.executionId` (a random UUID unrelated to the run) | reference bug; `$.run.id` is the run's id | finding 7 |
| In-thread sleeping for retries and waits ≤ 10 s | C4 | `WaitStateExecutor.java`; `TaskStateExecutor.java` |
| `kelta.flow.stale-running-hours` reaper | C19 | `FlowLogRetentionSweep.java` |
| The schedule status endpoint (`ACTIVE`, `PAUSED`, `UNSYNCED`, `NONE`) | C16: a schedule is a scheduled job, which cannot be "unsynced" | `FlowScheduleStatusController.java` |
| `TRIGGER_FLOW` (start another flow without waiting) | `later` row `core.flows.logic-actions`; `flow.invoke` waits | — |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1.** A run's state is stored as one JSON document per run (overwritten each step), and each
  step row keeps only its snapshots. Retry `from-failure` needs the state before the failed step.
  *As built:* the run row keeps it (`resume_state`, and the state's name in `resume_at`) when the
  run fails, not the step row: the step log's level and snapshot cap then never decide whether a
  run can resume, and the step row stays a capped, display-only record.
- **D2.** Step-logging `none` still writes a step row for a failed step whose error ends the run, so
  a failed run always shows where it failed.

Design calls made while building (2026-11-09):

- **D3.** The engine is its own crate, `core-flow-runs`, above `core-metadata` and `core-jobs`
  (the flows' save rules live in `core-metadata`, which `core-flows` cannot depend on). The
  interpreter stays pure in `core-flows` (`interpret`, `state`, `errors`, `log`); the test names in
  §6 are where the tests are.
- **D4.** Every C8 and C9 limit is a setting of scope platform and tenant (and tier through the
  settings layers); none is "lowered only": the settings service has no such rule, and a tenant
  value above the platform's ceiling is the operator's choice.
- **D5.** `FLOW_NOT_LAUNCHABLE` is not used: a caller without `MANAGE_WORKFLOWS` gets the
  collection's `403 FORBIDDEN` (R3) before any flow is read, as every collection write does.
  **Amended by kn-dev spec p8/19 (C7):** still unused; a caller the flow's `launchers` do not
  name gets the same `403 FORBIDDEN`, after the flow row is read.
- **D6.** A `parallel` branch's run state is the parallel's effective input (after `inputPath` and
  `parameters`), like a state's `$`. A branch's run has `trigger` `{type: branch, index}` and a map
  item's `{type: item, index}` (`flow-run-trigger.v1`), beside `subflow` for a subflow task.
- **D7.** A run's deadline is a queue job due at its timeout; it does nothing once the run ended.
  A step job enqueued by an API write (launch, retry) waits for the workers' poll
  (`jobs.queue.poll-ms`, 1 s by default): the API process's queue handle does not wake another
  process's workers.
- **D8.** The `flow.run` job type's own timeout and retry (60 s, 3 attempts) cover only starting
  the run; the job run then waits, holding no worker, until the flow run ends (C16).
- **D9.** A cancelled child counts as a failed one: it fails its parent's subflow task, its
  parallel and its map item (under `toleratedFailures`).
- **D10.** Retry rules: only a root run is retried (a child run is part of its parent's); a run
  whose flow was deleted, or a `from-failure` retry of a run that failed before any state, is `409
  FLOW_RUN_NOT_RETRYABLE`. A retry sends only `retryOf` and `mode`: `flow`, `input` or `test` is
  `400 immutable` at that attribute; `mode` without `retryOf` is `400 required` at `retryOf`.
- **D11.** C18's list default is the route's: `GET /api/flow-runs` adds `filter[test]=false` when
  the request names no `filter[test]`, with or without an operator (`filter[test][eq]`, spec p3/13
  D29), so its links carry it too. The route hands the list its
  parameters (kn-core `core_api::records::list_with`) and never rewrites the request's URI: the
  edge's `Kn-Assertion` signs the path and query, so a rewritten URI fails authentication.
  `/steps` does the same with `filter[run]`.

## 6. Test map

### Black-box (`acceptance/automation/tests/flow-runs.spec.ts`, `forSlice('p3/03')`)

| Rule | Test |
|---|---|
| R1, C1, C2, R7 | `flow-runs.spec.ts › a launched flow branches on its input and succeeds` |
| R5, C5 | `flow-runs.spec.ts › each state of a run logs one step in order` |
| R5 | `flow-runs.spec.ts › errors-only logging keeps only the failed step` |
| C2 | `flow-runs.spec.ts › input outside the flow's input schema is refused at its pointer` |
| R2 | `flow-runs.spec.ts › an inactive flow is refused with FLOW_INACTIVE` |
| C18 | `flow-runs.spec.ts › a test run runs an inactive flow and is marked test` |
| R3 | `flow-runs.spec.ts › a member cannot launch a flow` |
| C5, C6 | `flow-runs.spec.ts › a fail state fails the run with its error name and cause` |
| R8, C6, C11 | `flow-runs.spec.ts › catch takes a failed subflow's error to its next state` |
| R8, C6 | `flow-runs.spec.ts › retry re-runs a failed subflow before catch` |
| C7 | `flow-runs.spec.ts › a missing path fails the step with States.PathNotFound` |
| C7 | `flow-runs.spec.ts › resultPath null discards and a bracket path writes` |
| C10 | `flow-runs.spec.ts › parallel returns branch outputs in order` |
| C10 | `flow-runs.spec.ts › map runs each item with its context and keeps order` |
| C10 | `flow-runs.spec.ts › a failing map item fails the map unless tolerated` |
| C11, C14 | `flow-runs.spec.ts › a subflow runs as a child run of the same actor` |
| C9, R9 | `flow-runs.spec.ts › a self-calling subflow stops at max depth` |
| C12, R10 | `flow-runs.spec.ts › cancelling a final run is 409 FLOW_RUN_FINAL` |
| C13, R11 | `flow-runs.spec.ts › retry full runs the same version with the same input` |
| C13 | `flow-runs.spec.ts › retry from failure resumes at the failed state` |
| C3 | `flow-runs.spec.ts › a run keeps the version it started with` |
| C14, R12 | `flow-runs.spec.ts › a launched run acts as its caller` |
| C15 | `flow-runs.spec.ts › a member cannot read runs or steps` |
| R15 | `flow-runs.spec.ts › another tenant's runs are invisible` |
| R14, C16 | `flow-runs.spec.ts › a scheduled flow runs as the job's runAs and the job run follows it` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C4 | `kn_core::records_it::flow_runs::crash_between_steps_repeats_at_most_one_state` | kn-core |
| C4 | `kn_core::records_it::flow_runs::backoff_is_the_next_jobs_run_at` | kn-core |
| C8 | `kn_core::records_it::flow_runs::task_timeout_raises_states_timeout`, `…::run_timeout_is_not_catchable` | kn-core |
| C9 | `kn_core::records_it::flow_runs::child_steps_count_toward_the_root_limit` | kn-core |
| C9 | `kn_core::records_it::flow_runs::oversized_state_fails_the_step` | kn-core |
| C10 | `kn_core::records_it::flow_runs::branch_failure_cancels_siblings` | kn-core |
| C12 | `kn_core::records_it::flow_runs::cancel_discards_the_in_flight_result_and_cancels_children` | kn-core |
| C13 | `kn_core::authz_it::flow_runs::another_actors_run_needs_a_superset_of_their_grants` (a member's run retried by a member of another profile is `403`; the same profile and a superset pass) | kn-core |
| C17, R13 | `kn_core::records_it::flow_runs::delete_with_active_runs_is_refused` (the waiting-run case is spec p3/08's `wait-resume.spec.ts › a flow with a waiting run cannot be deleted`) | kn-core |
| C19 | `kn_core::records_it::flow_runs::abandoned_step_fails_the_run` | kn-core |
| C6 | `core_flows::errors::tests::states_all_skips_run_level_errors` | kn-core |
| R6 | `core_flows::log::tests::snapshot_over_the_cap_is_marked_truncated` | kn-core |
| C2 | `core_flows::state::tests::one_shape_per_trigger` | kn-core |

## 7. Contracts touched

kn-protocol (as built, kelta-io/kn-protocol#158): the run and step resources are the
`flow-runs` and `flow-run-steps` collection definitions (kn-core's package) with
`openapi/core/flow-runs.yaml`, not separate `schemas/resources/*.v1` files; the new shapes are
`flows/flow-run-trigger.v1` and `flows/flow-run-error.v1`; `flow-definition.v1`'s map gains
`itemContext` and `toleratedFailures`. `FLOW_NOT_LAUNCHABLE` is not added (D5). The settings are
platform and tenant scope (D4). As drafted:

- `schemas/resources/flow-runs.v1.schema.json`: attributes `status`, `test`, `flowName`,
  `flowDisplayName` (spec p3/12 C7), `flowVersion`, `trigger` (`{type, …}` per `trigger-types.runState`), `input`, `output`, `error`
  (`{name, cause}`), `actorSource`, `queuedAt`, `startedAt`, `finishedAt`, `stepCount`, `mode`
  (retries); relationships `flow`, `actor` (`users`), `parentRun`, `retryOf`, `jobRun`, `steps`
  (to-many, related link).
- `schemas/resources/flow-run-steps.v1.schema.json`: `sequence`, `stateName`, `stateType`, `tool`,
  `status`, `attempt`, `caught`, `retrying`, `input`, `output`, `truncated`, `error`, `startedAt`,
  `finishedAt`, `durationMs`; relationship `run`.
- `flow-tools` core entry `flow.invoke` (input `{flow, input}`, errors `Flow.Failed`,
  `Flow.DepthExceeded`); `job-types` entry `flow.run`.
- `openapi`: `GET|POST /api/flow-runs`, `GET|PATCH /api/flow-runs/{id}`,
  `GET /api/flow-runs/{id}/steps`, `GET /api/flow-run-steps/{id}`.
- `errors.yaml`: `FLOW_INACTIVE` (409), `FLOW_NOT_LAUNCHABLE` (403), `FLOW_RUN_FINAL` (409),
  `FLOW_RUN_NOT_RETRYABLE` (409), `FLOW_HAS_ACTIVE_RUNS` (409); `RUN_AS_NOT_PERMITTED` (403) is spec
  p3/06's (C13). A refused input answers the
  generic constraint codes (C2).
- Settings: C8's two and C9's six keys (platform and tier scope; `flows.run.max-steps` also tenant,
  lowered only).

## 8. Docs to update

kn-core `CLAUDE.md` and `docs/flows.md` (the engine: one state per job, errors, limits;
`docs/runbooks/flows.md` for stuck and abandoned runs); kn-dev `CLAUDE.md` pitfall lines on flow
input and `TimeoutSeconds` (now enforced, with the test that proves it); `inventory/features.yaml`
`core.flows.engine`, `core.flows.executions`, `core.flows.schedule-triggers` (`planned: slice
p3/03`); this status line.
