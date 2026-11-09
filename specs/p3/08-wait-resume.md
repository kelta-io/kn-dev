# P3.08 — Wait and resume: time waits, signals, waits in parallel and map, cancel while waiting

> **Status:** ✅ Built 2026-11-09: kelta-io/kn-protocol#167 and #169; kelta-io/kn-core#178
> (v0.42.0, after slice p3/06's v0.41.0). `acceptance/automation/tests/wait-resume.spec.ts` passed
> 21/21 twice on a local all-in-one test stack built from the slice's kn-core branch, with
> `flow-definitions.spec.ts` (16, its wait case now saving), `flow-runs.spec.ts` and
> `scheduled-jobs.spec.ts` green beside it; no gate run is implied. `kn` takes v0.42.0 with the
> next platform pin. Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09. Field errors follow the platform: `400` at the field's
> pointer with a camelCase constraint code from `errors.yaml` → `constraints` (spec p2/08); `422`
> stays for checks inside `definition` and for action refusals (spec p3/02 D3, D4).
> **Repos:** kn-core (the wait state in the engine, resume jobs on slice 01's queue, `flow-signals`,
> the `signals` member of `flows`), kn-protocol (as spec text until Craig approves), kn-dev
> (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-09 ·
> **Implementer session:** the p3/03 implementer session, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths: `RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/flow/`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`. Terms of specs p3/01, p3/02 and p3/03 are used
as defined there; [`README.md`](README.md)'s design calls 1, 3 and 5 apply.

## 1. Scope

Inventory row: `core.flows.wait-resume`

Today 3 of 171 flows (3 of 25 tenants) use a wait, every one a number of seconds; no flow waits for
a time or an event. At extraction 6 runs of one tenant were waiting on due times. The reference
sleeps on the engine thread for waits of 10 s or less, parks longer ones in `flow_pending_resume`
for a 10-second poller, and offers a wait on a named event (`EventName`) that nothing ever resumes:
there is no resume endpoint, listener or hook (reference findings below). A wait in a parallel
branch or a map item corrupts the run, and a cancel can be overwritten by a resume. This slice
makes waiting part of the engine of slice 03:

- **Time waits**: `seconds`, `secondsPath`, `timestamp`, `timestampPath`; the run is `WAITING` and
  a resume job on slice 01's queue continues it at the due time. No thread sleeps, ever.
- **Signals**: a flow declares the signals it waits for (name, optional payload schema); a wait
  names one, optionally with a key; `POST /api/flow-signals` sends one to a run, buffered when the
  run is not waiting for it yet; its payload is the wait's result; a signal wait may time out into
  its `catch`.
- **Waits inside parallel and map**: each waits in its own child run, addressed by its key.
- **Cancel and run timeout** end a waiting run at once; a flow with a waiting run cannot be
  deleted.

Signals sent by events (`later`, spec p3/09 D5), a flow waiting on an approval decision (slice 11) and a third
party's callback (slice 14) are decided in §5. Its cases are
`acceptance/automation/tests/wait-resume.spec.ts` (`forSlice('p3/08')`).

### Terms

| Term | Meaning |
|---|---|
| wait | A `wait` state of a flow definition. |
| time wait | A wait with `seconds`, `secondsPath`, `timestamp` or `timestampPath`. |
| signal wait | A wait with `signal`. |
| due time | When a time wait ends: its start plus `seconds`, or its `timestamp`. |
| waiting run | A run with status `WAITING`: its current state is a wait that has not ended. |
| signal | A `flow-signals` row: a name, an optional key and a payload sent to a root run. |
| signal declaration | A member of a flow's `signals`: the name, a description and an optional payload schema. |
| key | A string that tells apart waits for the same signal in one run tree (a map item's id). |
| resume job | The queue job (spec p3/01) that continues a waiting run at its due time, on its signal or at its timeout. |

### Reference findings

Paths: `WSE` = `RC/executor/WaitStateExecutor.java`, `FE` = `RC/FlowEngine.java`, `ATO` =
`RC/AwaitedTaskOutcomes.java`, `JFS` = `W/flow/JdbcFlowStore.java`, `POL` =
`W/config/FlowResumePollerConfig.java`, `FXC` = `W/controller/FlowExecutionController.java`.

1. **`EventName` waits never resume.** They park with `resume_at NULL`; the only caller of
   `claimPendingResumeByEvent` is the module task path (`FE:392`, `ModuleTaskService.java:150`).
   `status.md:41`: "event-based Wait publisher hook still TODO". The designer suggests
   `approval_received`, a dead end (`WaitProperties.tsx`).
2. **Cancel races a resume.** Cancel only sets `CANCELLED`; the pending row stays, and a resume
   that claims it sets the run `RUNNING` again (`FE:371-376`, `JFS:357-369`).
3. **A crash between consuming the row and setting `RUNNING`** leaves the run `WAITING` forever
   (`JFS:357-369`; `architecture.md:2600`: a waiting run is unblocked "only by cancel").
4. **A failed write of the pending row is only logged**; the run waits forever (`FE:449-466`).
5. **Resume resets `stepCount` and `invokeDepth`**, so a loop through a wait escapes `MAX_STEPS`
   (`FE:349-360`).
6. **Resume loads the flow's current definition**, not the version the run started with (`FE:349`).
7. **Waits in parallel branches and map items corrupt the run**: the branch reports success with
   partial data, the parent is set `RUNNING`, and pending rows stay behind (`FE:535-592, 831`).
8. **Values are not checked.** A `"11"` string becomes `null` and the wait passes through
   (`FlowDefinitionParser.java:378-381`, `WSE:63-67`); negative seconds make `Thread.sleep` throw
   (`WSE:70-75`); a missing path, an unparsable time or an epoch number resolve to now
   (`FE:478-491`); there is no upper bound (`FE:476`); the designer's `min=1` is an HTML hint.
9. **Waits of 10 s or less hold the engine thread**, swallowing an interrupt (`WSE:24, 44-50, 73-74`).
10. **A wait that ends the flow (`End: true`) writes no step row**, and the step log leaves every
    wait's row `WAITING` after the run resumes.
11. **No payload enters the run** on resume (`FE:349-351, 360`); `findWaitingExecutions` is dead code.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A wait of a number of seconds pauses the run; then the run continues at the wait's `next` with the wait's input as its output. | `WSE:43-50`; `FE:449-466`; `FE:349-351` |
| R2 | A wait until a time, literal or read from the run state, continues at that time; a time already past continues at once. | `WSE:59-67`; `FE:476-491` |
| R3 | A long wait holds no thread: the run is waiting, its resume is stored, and any worker resumes it, also after a restart. | `FE:788-793`; `JFS:309-369`; `POL` (every 10 s, 25 rows, 300 s lease) |
| R4 | A waiting run is listed as waiting, and an admin can cancel it. | `flow_execution.status`; `FXC` cancel |
| R5 | A flow with a waiting run cannot be deleted. | `W/listener/FlowDeletionGuardHook.java` (spec p3/03 R13) |
| R6 | A wait may wait for something named rather than for a time (`EventName`). Today nothing resumes it (finding 1); C7–C14 give the job a working design. | `WSE:37`; `StateDefinition.java:119-128` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The wait state lands.** Spec p3/02 C17's refusal ends: a flow with a wait saves (no state type is unavailable after this slice; `FLOW_STATE_TYPE_UNAVAILABLE` stays in `errors.yaml` for the next one). A wait has exactly one of `seconds`, `secondsPath`, `timestamp`, `timestampPath` and `signal`. A literal `seconds` above `flows.wait.max-seconds`, and a signal wait's `timeoutSeconds` above it, are `422 FLOW_LIMIT_EXCEEDED` at the member (spec p3/02 C12, with `meta.limit` and `meta.setting`). `timeoutSeconds` and `resultPath` are allowed only with `signal`, and a wait has no `retry`: `422 FLOW_DEFINITION_INVALID` at the member otherwise. Every wait may have `catch` (C3, C11). | yes | the language's last state type joins its engine |
| C2 | **No thread sleeps, whatever the duration.** A time wait's due time is the wait step's start plus `seconds`, or its `timestamp` (RFC 3339 with an offset). A due time at or before now continues in the same job: the step is `SUCCEEDED` and the run never shows `WAITING`. Otherwise the run waits (C4) and resumes at or after the due time, never before. | no | finding 9; spec p3/03 C4 |
| C3 | **Values read from the run state are checked, never coerced.** `secondsPath` must select an integer ≥ 0 (a JSON number without a fraction; a string is not converted); `timestampPath` a date-time string with an offset; and the due time may be at most `flows.wait.max-seconds` from now. Otherwise the wait raises `States.WaitInvalid` (its `cause` says which rule, never the value). A path that selects nothing raises `States.PathNotFound` (spec p3/03 C7). The wait's `catch` takes either; without a match the run fails. | yes | finding 8 |
| C4 | **Waiting is durable, and a resume is a queue job.** In one transaction the wait's job writes the wait step (`WAITING`), sets the run `WAITING` with `waiting` (C5), and enqueues the resume job: `runAt` the due time (a time wait), the timeout (a signal wait with `timeoutSeconds`), or none until a signal arrives (C9). The resume job names the run and the wait step, and acts only when, under the run's row lock, the run is still `WAITING` on that step; otherwise it does nothing. It continues with the run's pinned version, its run state as it was, and the run tree's step count and depth (spec p3/03 C3, C9). | no | findings 2–6 |
| C5 | **The run and its step log show the wait.** A waiting run has `waiting`: `{state, step, until, signal: {name, key}}` (`until` for a time wait or a timeout, `signal` for a signal wait), `null` when the run is not waiting; `filter[status]=WAITING` lists waiting runs. Step statuses gain `WAITING` and `CANCELLED`: the wait's step is `WAITING` while it waits, then `SUCCEEDED` with `finishedAt`, `durationMs` (the time waited) and its output, `FAILED` with the error that ended it, or `CANCELLED`. A wait with `end: true` writes its step like any other. | yes | finding 10 |
| C6 | **Cancel and the run's timeout end a waiting run at once.** `PATCH /api/flow-runs/{id}` with `status: CANCELLED` (spec p3/03 C12) makes a waiting run `CANCELLED` in the request's transaction: its wait step is `CANCELLED`, its `PENDING` signals are `DISCARDED` (C13), its child runs are cancelled, and its resume job does nothing (C4). The run's `timeoutSeconds` counts time spent waiting (spec p3/03 C8): at the deadline a waiting run is `FAILED` `States.RunTimeout`, which no `catch` takes, and its wait step is `FAILED`. | yes | finding 2; `architecture.md:2600` |
| C7 | **A flow declares its signals.** `flows` gains `signals`: an object whose member names are signal names (`^[a-z][a-z0-9-]{0,62}$`) and whose values are `{description?, payloadSchema?}`; `payloadSchema` is a JSON Schema, checked on save as `inputSchema` is (spec p3/02). A signal wait's `signal.name`, in the definition or in any branch or iterator, must name a declared signal: `422 FLOW_SIGNAL_UNDECLARED` at `/data/attributes/definition/…/signal/name` otherwise, also when a save removes a declaration a wait still names. A run uses the declarations of its pinned version. | yes | a signal is part of the flow's contract, like its input |
| C8 | **A signal is sent with `POST /api/flow-signals`**: attributes `name`, `key` (optional, 1–200 characters), `payload` (optional JSON, default `null`) and relationship `run`; it answers `201` with `Location` and the row. A caller without `MANAGE_WORKFLOWS` is `403 FORBIDDEN` (C14). Field checks (`400`): `run` naming no run the caller can see is `400 reference` at `/data/relationships/run`; a payload over `flows.signal.max-payload-bytes` is `400 maxBytes` at `/data/attributes/payload`; a payload outside the declaration's `payloadSchema` is `400` with the constraint's code at `/data/attributes/payload/…`. Then: a name the run's version does not declare is `422 FLOW_SIGNAL_UNDECLARED` at `/data/attributes/name`; a run with a parent is `422 FLOW_RUN_NOT_ROOT` (C12); a final run is `409 FLOW_RUN_FINAL`; a run already holding `flows.signal.max-pending-per-run` pending signals is `409 FLOW_SIGNAL_BUFFER_FULL` (with `meta.limit` and `meta.setting`). A refused signal writes nothing. | yes | rule 2: a resource, not an RPC; finding 1 |
| C9 | **Delivery is exact and never lost.** The insert locks the root run's row. If a wait in the run tree is waiting for that name and that key (`null` matches only `null`), the one that started waiting first takes the signal (`DELIVERED`, `deliveredTo` its step) and its resume job is enqueued at once, in the same transaction; otherwise the signal is `PENDING`. A wait that starts takes, under the same lock, the oldest `PENDING` signal with its name and key and continues in the same job. One signal ends one wait; one wait takes one signal. | yes | a signal sent before the run reaches its wait still counts |
| C10 | **The payload is the wait's result.** A signal wait's `resultPath` writes the payload into the run state (`$.answer`); without `resultPath`, or with `null`, the wait passes its input through as a time wait does. The resumed run acts as its own actor (spec p3/03 C14); the sender is recorded on the signal (`sentBy`) and acts on nothing. | yes | a signal is data, not authority |
| C11 | **A signal wait may time out.** Its `timeoutSeconds` (1 up to `flows.wait.max-seconds`) raises `States.Timeout` when no signal arrives in time, which its `catch` takes; without a match the run fails. Without `timeoutSeconds` the wait lasts until the run's own timeout (C6). | yes | rule 8: every wait is bounded |
| C12 | **Waits inside parallel and map wait in their child run.** A wait in a parallel branch or a map item makes that child run `WAITING`; its siblings go on, and the parent stays `RUNNING` until every child is final (spec p3/03 C10). Signals address the root run, and the key tells waits apart: `keyPath` (a singular query, resolved when the wait starts: a string, or an integer taken as its decimal digits; anything else raises `States.WaitInvalid`) or a literal `key`, at most one of the two. A map item that waits keeps its slot of `maxConcurrency`. A branch's uncaught failure cancels its waiting siblings (spec p3/03 C10). | yes | finding 7; a map item's run state has no run id to address (spec p3/03 C10) |
| C13 | **Signals are rows of their run.** `flow-signals` is readable with `MANAGE_WORKFLOWS` only (spec p3/03 C15): attributes `name`, `key`, `payload`, `status` (`PENDING`, `DELIVERED`, `DISCARDED`), `createdAt`, `deliveredAt`; relationships `run` (the root run), `deliveredTo` (`flow-run-steps`) and `sentBy` (`users`). `GET /api/flow-signals` takes `filter[run]` and `filter[status]`; `GET /api/flow-runs/{id}/signals` is the run's related link. A signal is never updated or deleted by a client. When a run becomes final, its `PENDING` signals become `DISCARDED`. They go with their run's retention (spec p3/04 C9). | yes | what was sent, when and by whom is visible |
| C14 | **Who may send a signal**: a holder of `MANAGE_WORKFLOWS` (admin-grade, spec p3/06 C17), with a session or a PAT, like launching (spec p3/03 R3). A member is `403 FORBIDDEN`; another tenant's run is not visible (C8: `400 reference`). | yes | resuming a run steers what it does as its actor |
| C15 | **No poller and no pending-resume table.** Resumes are slice 01's queue jobs (C4): the 10-second poll, its batch of 25 and its 300-second lease go, and so does `flow_pending_resume`. A resume job's lease and attempts are the queue's; one that exhausts them fails the run `States.Abandoned` (spec p3/03 C19). | no | README design call 1 |
| C16 | **A flow with a waiting run cannot be deleted**: `409 FLOW_HAS_ACTIVE_RUNS` with the run in `meta.activeRuns` (spec p3/03 C17); the black-box case lands here. | yes | R5 |
| C17 | **Retrying from a wait starts it anew.** A `from-failure` retry (spec p3/03 C13) of a run that failed or was cancelled at a wait starts that wait again: `seconds` count from the retry, a `timestamp` stays as written, and the old run's signals are not carried over. | yes | a retry is a new run |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `flow_pending_resume` and `FlowResumePollerConfig.pollAndResume` | C4, C15: queue jobs | `V1__baseline.sql`; `POL`; `JFS:309-369` |
| In-thread sleeping for waits of 10 s or less | C2 | `WSE:24, 44-50` |
| `EventName` | C7–C14: declared signals; no flow uses it, and nothing resumed one | finding 1; 0 of 171 flows |
| Coercions: `"11"` to no wait, an epoch number or an unparsable time to now, negative seconds to an exception | C3 | finding 8 |
| Module awaited tasks (`AwaitedTaskOutcomes`, `awaiting(resumeKey, expiresAt)`, `POST /api/modules/self/tasks/complete`) | Phase 4 module tools: a module tool whose task waits for its outcome as a subflow task waits for its child run (spec p3/03 C11), with the task's `timeoutSeconds`, `retry` and `catch` | `ATO`; `FE:392, 429-434`; `ModuleTaskService.java:150` |
| `findWaitingExecutions` | dead code | finding 11 |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. Signals address the root run, with a key.** The id an outside system knows is the run it
  launched; a map item's run state has no run id (spec p3/03 C10), and a parallel branch's is its
  parent's. A key from the item (its record id, an order number) tells waits apart, and the run
  tree's lock makes delivery exact (C9). Addressing child runs by id would make the sender know the
  engine's shape.
- **D2. Events as a signal source are `later`** (spec p3/09 D5: no flow waits on an event today).
  When a tenant needs it, a signal declaration may name a triggerable event type and where its key
  is in the payload, and the source must keep C9's guarantee: an event that arrives between a
  flow's check and its wait must still end the wait. This slice builds the API source, which every
  later source writes through (`flow-signals` rows). README row 08 says so.
- **D3. Waiting on an approval decision is not a signal.** The decision is already a change of the
  request (spec p3/11 C18). A flow waits on it with `approval.submit` waiting for the request to be
  final, as a subflow task waits for its child run (spec p3/03 C11): no signal to send, no race
  between the decision and the wait, and the task's `timeoutSeconds` and `catch` apply. Slice 11
  adds it; its §4 row points here.
- **D4. Third parties resume runs through slice 14, not with a PAT.** `MANAGE_WORKFLOWS` is
  admin-grade (spec p3/06 C17); an e-signature or payment callback should not hold it. A signed
  webhook starts a flow in Phase 3 and writes no signal (spec p3/14 D4); the seam is a
  `flow.signal` tool a webhook flow calls, `later`. A narrower "may send this flow's signals"
  grant is `later` too, when a tenant asks.
- **D5. A signal wait passes its input through unless `resultPath` says where the payload goes**
  (C10), so time and signal waits behave alike and taking the payload is explicit. A task's result
  replaces its input by default; a wait is not a task.
- **D6. One error name for bad wait values**, `States.WaitInvalid`, with the rule in `cause`: a
  catch rarely needs to tell a wrong type from a time too far ahead.

Design calls made while building (implementer, 2026-11-09):

- **D7. A resume job is due 100 ms after the due time, and one that runs early waits again.** The
  queue's `runAt` and the database clock can differ by a few milliseconds; the slack keeps C2's
  "never before" without a sleep, and a resume that still finds the due time ahead re-enqueues
  itself for it instead of continuing.
- **D8. The buffer limit is checked only when no wait takes the signal.** A signal a wait takes
  never sits in the buffer, so a full buffer refuses only what it would hold (C8's order: every
  field and state check first, then delivery, then the limit).
- **D9. A key is 1–200 characters wherever it comes from.** A literal `key`, a `keyPath` value and
  a signal's `key` follow the same rule; a `keyPath` that resolves to an empty or longer string
  raises `States.WaitInvalid`, so a wait can never wait on a key no signal can carry.
- **D10. `deliveredTo` names the step without a foreign key.** `flow-run-steps` rows follow the
  run's `stepLogging` (`none` writes none), so the signal keeps the step id the engine would have
  written; the step row exists only at `full`.
- **D11. Migration `0056_wait_resume.sql`.** Slices p3/06 (`0054_flow_access.sql`) and p3/15
  each claimed a `0054` while this slice was built, and p3/13 took `0057`, so this slice takes
  `0056` to collide with none. kn-db's migrator applies a lower
  pending version after a higher one, so the order they merge in does not matter.

## 6. Test map

### Black-box (`acceptance/automation/tests/wait-resume.spec.ts`, `forSlice('p3/08')`)

| Rule | Test |
|---|---|
| R1, R3, R4, C2, C4, C5 | `wait-resume.spec.ts › a seconds wait parks the run and resumes it` |
| R2, C2 | `wait-resume.spec.ts › a timestamp read from the input is waited for` |
| R2, C2 | `wait-resume.spec.ts › a past timestamp continues without waiting` |
| C3 | `wait-resume.spec.ts › a wait value that is not an integer raises States.WaitInvalid for catch` |
| C1 | `wait-resume.spec.ts › a wait over max-seconds is refused on save` |
| C1 | `wait-resume.spec.ts › timeoutSeconds on a time wait is refused on save` |
| C7 | `wait-resume.spec.ts › a wait naming an undeclared signal is refused on save` |
| R6, C8, C9, C10, C13 | `wait-resume.spec.ts › a signal resumes a waiting run with its payload` |
| C9 | `wait-resume.spec.ts › a signal sent before the wait is buffered and taken` |
| C9, C12 | `wait-resume.spec.ts › a keyed signal ends only the wait with its key` |
| C12, C8 | `wait-resume.spec.ts › waits in map items are resumed by key in any order` |
| C12 | `wait-resume.spec.ts › a waiting parallel branch holds the parallel until its signal` |
| C11 | `wait-resume.spec.ts › a signal wait times out into its catch` |
| C8 | `wait-resume.spec.ts › a payload outside the declared schema is refused at its pointer` |
| C8 | `wait-resume.spec.ts › an undeclared signal name is 422 FLOW_SIGNAL_UNDECLARED` |
| C8 | `wait-resume.spec.ts › a signal to a final run is 409 FLOW_RUN_FINAL` |
| R4, C6, C13 | `wait-resume.spec.ts › cancelling a waiting run stops it at once` |
| C6 | `wait-resume.spec.ts › the run timeout ends a waiting run` |
| R5, C16 | `wait-resume.spec.ts › a flow with a waiting run cannot be deleted` |
| C14 | `wait-resume.spec.ts › a member cannot send a signal` |
| C14 | `wait-resume.spec.ts › another tenant's run cannot be signalled` |

### Internal

As built: the pure rules are unit tests in `core_flows::wait` and `core_flows::definition::tests`;
the rules that need the queue, the run's lock and PostgreSQL are DB tests in kn-core's
`kn_core::records_it::flow_runs::waits` (`#[sqlx::test]`, step jobs run one at a time).

| Rule | Test | Where |
|---|---|---|
| C2 | `core_flows::wait::a_due_wait_continues_in_the_same_job`; `kn_core::records_it::flow_runs::waits::a_resume_never_runs_before_its_due_time` (an early resume job waits again) | kn-core |
| C3 | `core_flows::wait::values_are_never_coerced` (a string, a fraction, a negative, an epoch number, a time without an offset, a time past the limit), `…::a_missing_path_raises_path_not_found`; `…::waits::a_bad_wait_value_is_caught` (the cause never holds the value) | kn-core |
| C4 | `…::waits::a_resume_does_nothing_unless_the_run_waits_on_that_step` (cancel, the run's deadline, a timeout after a delivered signal, a second resume) | kn-core |
| C4 | `…::waits::a_resume_keeps_the_pinned_version_and_the_tree_counts` | kn-core |
| C4, C15 | `…::waits::a_restart_resumes_waiting_runs` (the queue row survives; no other store) | kn-core |
| C5 | `…::waits::an_end_wait_writes_its_step` | kn-core |
| C7 | `core_flows::definition::tests::signal_names_are_declared` (in branches and iterators; removing a declaration a wait names); kn-protocol `flow-corpus.v1.json` entries, `flow-contract.test.mjs` (the `flow-signals.v1` schema) | kn-core, kn-protocol |
| C8 | `…::waits::a_refused_signal_writes_nothing` (an unknown run, an oversized and an invalid payload, an undeclared name, a child run, a final run) | kn-core |
| C9 | `…::waits::a_send_racing_a_wait_start_is_taken_once`, `…::the_oldest_wait_takes_the_signal`, `…::the_pending_limit_is_a_setting` | kn-core |
| C10 | `core_flows::wait::a_signal_payload_lands_at_the_result_path`; `…::waits::a_signal_resumes_its_wait_with_the_payload` (`sentBy`, `deliveredTo`), `…::the_resumed_run_keeps_its_actor` | kn-core |
| C12 | `…::waits::a_branch_failure_cancels_waiting_siblings`, `…::a_waiting_item_keeps_its_concurrency_slot`; `core_flows::wait::key_path_values_are_strings_or_integers` | kn-core |
| C13 | `…::waits::pending_signals_are_discarded_when_the_run_ends` (and no client update or delete) | kn-core |
| C13 | `kn_core::records_it::retention::signals_go_with_their_run` (spec p3/04 C9: the `flow_signal` foreign key cascades) | kn-core |
| C17 | `…::waits::from_failure_at_a_wait_starts_it_anew` | kn-core |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `schemas/flows/flow-definition.v1.schema.json`: `wait` gains `timeoutSeconds` and `resultPath`
  (with `signal` only), `catch` (every wait), and `signal.key` / `signal.keyPath` (at most one);
  its description and the root's drop "refused until slice p3/08".
- `schemas/flows/flow-corpus.v1.json`: valid waits of each form; invalid ones with their codes and
  pointers (C1, C7).
- `schemas/flows/flow-run-error.v1.schema.json`: the engine name `States.WaitInvalid` (C3);
  `States.Timeout` also ends a signal wait (C11).
- `schemas/config/types/flows.v1.schema.json`: `signals` (C7).
- `openapi/core/flow-runs.yaml`: the run's `waiting` attribute and `signals` related link; step
  statuses `WAITING` and `CANCELLED`; `GET|POST /api/flow-signals`, `GET /api/flow-signals/{id}`,
  `GET /api/flow-runs/{id}/signals`, with the `flow-signals` resource (C13).
- `errors.yaml`: `FLOW_SIGNAL_UNDECLARED` (422), `FLOW_RUN_NOT_ROOT` (422),
  `FLOW_SIGNAL_BUFFER_FULL` (409, meta `limit` and `setting`); the `maxBytes` constraint's
  description covers any value with a byte limit; `FLOW_STATE_TYPE_UNAVAILABLE`'s no longer names
  waits.
- Settings (platform and tier scope): `flows.wait.max-seconds` (default 31536000, a year),
  `flows.signal.max-payload-bytes` (65536), `flows.signal.max-pending-per-run` (100).

## 8. Docs to update

kn-core `CLAUDE.md` and `docs/flows.md` (waits, signals, resume jobs), `docs/runbooks/flows.md` (a
waiting run: read `waiting`, send its signal or cancel it); spec p3/02 C17 and its test map (the
refusal case skips once slice 08 is built); spec p3/03's test map (C17's waiting-run case is here);
spec p3/04 C9 (signals go with their run); spec p3/11 §4 (D3); `inventory/features.yaml`
`core.flows.wait-resume` (`planned: slice p3/08`); `acceptance/automation/README.md`; this status
line.
