# P4.04 — Invocation: actions, jobs, async tasks, settings, credential reads, health

> **Status:** ✅ Built (kn-core kelta-io/kn-core#231, #233 and #235, 2026-11-12; not yet in a
> kn-core release, and its black-box cases have not run: they need the gate stack).
> Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-12).
> Not a security slice in the README's list, but its code PRs touch security paths: kn-core
> `crates/core-modules/` (call admission, the action and job engines, tasks, health), the vault's
> read capabilities (`crates/core-vault/src/capabilities.rs`, `crates/kn-core/src/vault/`: the new
> `modules.credential` capability) and `crates/core-identity-data/` only if a principal lookup is
> added. They merge on green under rule 10's Phase 4 exception, and each PR body names the security
> paths it touches. The reviewer bot reads this spec for the credential capability (C24–C26).
> **Repos:** kn-protocol, kn-core, kn-sdk-rust (`kn-audit` catalog entries), kn-dev
> (`acceptance/modules/`) · **Extractor session:** the p4/04 extractor session, 2026-11-12 ·
> **Implementer session:** the p4/04 implementer session, 2026-11-12
> **Reference:** `kelta-io/kelta` at `a80f13e`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`, `DOC/` = `.claude/docs/`. Short names: `RA` =
`W/module/RemoteActionHandler.java`, `INV` = `W/module/ExternalModuleInvoker.java`, `HC` =
`W/module/ModuleHttpClient.java`, `REG` = `W/module/ExternalModuleRegistry.java`, `ATS` =
`W/module/ModuleAsyncTaskStore.java`, `MTS` = `W/module/ModuleTaskService.java`, `MTC` =
`W/controller/ModuleTaskController.java`, `MCS` = `W/module/ModuleCredentialService.java`, `SS` =
`W/module/ModuleScheduleSync.java`, `SJ` = `W/service/ScheduledJobExecutorService.java`, `CB` =
`W/module/ModuleCircuitBreaker.java`, `MP` = `RC/module/ModuleManifestParser.java`, `TSE` =
`RC/flow/executor/TaskStateExecutor.java`, `HG` = `RC/outbound/ModuleHostGuard.java`, `IT` =
`kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/ExternalModuleInstallScenarioTest.java`.
Other slices' terms are used as defined there: installs, their `status`, the plan, consent,
contributors and `moduleWrite` (spec p4/03); the module call client, its headers, `caller` and the
principal token (spec p4/02); `flow-tools`, tasks, `retry` and `catch` (specs p3/02, p3/03); the
durable wait and its resume job (spec p3/08); `job-types`, `scheduled-jobs`, job runs and their
retry (spec p3/01); read capabilities (spec p3/05). The README's design calls 1, 3, 5 and 6 apply.

## 1. Scope

Inventory row: `core.modules.invocation` (the calls half; the routes half is slice 06, the wasm
half slice 11).

Today a flow step can call a module's action, a long action can answer later, a module's
schedules run its actions, a module reads the credentials its manifest declared, and a module
that keeps failing is marked degraded and probed until it recovers. Kelta Next keeps those jobs
on the engines Phases 2 and 3 built. It changes what is lossy or unsafe today: a module's `4xx`
no longer counts as an outage, the breaker is one state every replica shares, a task's timeout is
enforced, a schedule's run retries, settings are really sent, and a credential opens only for the
destination the admin consented to.

This slice builds:

- **Actions.** A manifest `actions[]` entry runs as the package's `flow-tools` row of kind
  `module`. The flow engine sends it as a signed call to `POST {baseUrl}/actions/{key}`.
- **Async actions.** An action that declares `async` may answer `202`. The task's step waits,
  durable, until the module completes its **module task** through the API as its principal, or
  until the task's deadline.
- **Jobs.** A manifest `jobs[]` entry runs as the package's `job-types` row. Core's scheduler and
  queue own every run and call `POST {baseUrl}/jobs/{key}`. A package may ship schedules of its
  own job types.
- **Module settings.** Definitions in the package (`module-settings.json`), values per install,
  the resolved object on every action call, job call and wasm call.
- **Credential reads.** The `modules.credential` read capability: an install opens a credential
  its consent lists, of the declared type, bound to a consented egress host.
- **Call admission.** One check before every call to a module: the install is `active`, its
  breaker is closed, and the destination is the consented one. Slices 05 and 06 call it too.
- **Health.** `GET {baseUrl}/health`, one breaker state per install in the database, a probe job
  while it is open, `health` on `tenant-modules`, and a check on demand.

It lifts spec p4/03 C10's `MODULE_CAPABILITY_UNSUPPORTED` blocker for `actions` and `jobs`. It
moves no gate suite. Its black-box cases are `acceptance/modules/tests/invocation.spec.ts`
(`forSlice('p4/04')`), which the Phase 4 gate runs (slice 15).

### Terms

| Term | Meaning |
|---|---|
| action | One manifest `actions[]` entry, and the package `flow-tools` row `<moduleId>.<key>` that is its palette entry and schemas (C1). |
| job | One manifest `jobs[]` entry, and the package `job-types` row `<moduleId>.<key>` (C15). |
| module task | A `module-tasks` row: one async action call waiting for its outcome (C10). |
| admission | The check before a call (C27). |
| counted failure | A call outcome that counts against the breaker (C29). |
| resolved settings | The install's settings object: each definition's default, overlaid by the install's value (C21). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow task can call a module's action by name. The module receives the task's resolved parameters and answers an output, which the flow's result path takes. | `RA:100-102`, `:200-234`, `:267-308`; `TSE:98-103`, `:192-202`; `IT:225-332` |
| R2 | The call is signed by the platform, names the tenant and the install, carries a short-lived token for the install's principal and an idempotency key that is stable for one attempt. | `HC:284-321`; `RA:117-136`; `W/module/ModuleAssertionSigner.java:169-213` |
| R3 | The call names the user the run acts for, and how (`initiator`, `run_as`, `owner`). | `ModuleAssertionSigner.java:222-228`; `REG:302-319` |
| R4 | Every call has an enforced deadline, declared per action (1–120000 ms, default 30000). | `MP:49-51`, `:313-314`; `RA:195`; `HC:66`, `:115-117` |
| R5 | A module's business failure is an answer, not an outage: the flow gets the module's error and may catch it. An unreachable or timed-out module is a different, catchable error. | `RA:296-308`; `INV:138-203`; `TSE:157-165` |
| R6 | A step naming a disabled or failed install fails with a catchable "unavailable" error, and the module is not called. | `INV:139-143`; `IT:314-323` |
| R7 | A long action answers `202`. The run waits. The module completes the task later, as its own principal, with an output or an error, once. | `RA:131-170`, `:274`; `MTS:133-156`; `ATS:151-161`; `IT:499-608` |
| R8 | A waiting task has a deadline (the action's `maxDurationSeconds`, capped by the platform). Past it the step fails with a timeout its retry and catch see. | `ATS:119-137`, `:193-217`; `MP:57-58`, `:318-320`; `TSE:75-90` |
| R9 | While a task waits, the module can ask for a fresh principal token. Asking never extends the task. | `MTS:164-178`; `ATS:169-179`; `IT` (heartbeat) |
| R10 | Only the task's own install completes it. Another install, a user, a finished or an expired task is refused, and a refused completion consumes nothing. | `MTS:133-156`; `W/module/ModuleSelfPrincipal.java:40-50`; `IT:540-575` |
| R11 | Cancelling a waiting run ends its task. | `RC/flow/FlowEngine.java:511-523`; `ATS:223-227` |
| R12 | A module's schedules run on the platform's scheduler: one run per slot across replicas, recorded in the job log, skipped while the install is not active, removed at uninstall. | `SS:46-91`; `SJ:116-232`; `IT:876-888` |
| R13 | A module reads a credential only if its manifest declared it and the admin consented, only as its own principal, only while the install is active. A read is audited with the module as the actor. A refusal returns no secret. | `MCS:134-189`; `W/controller/ModuleCredentialController.java:63-105`; `IT:428-497` |
| R14 | Consecutive failed calls mark the install degraded and stop calls for a while. A healthy probe recovers it. An admin's disable is never overwritten by this. | `CB:23-104`; `INV:235-280`; `REG:216-221`, `:462-473` |
| R15 | An admin can ask for a module's health now and see the breaker's state. | `REG:225-239`; `INV:206-217` |
| R16 | Calls to a module leave the platform only through the outbound guard: `https`, no redirect, a response cap. | `HG:93-144`; `HC:58`, `:162-165`, `:300-303` |

## 3. Deliberate changes

### Actions

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **An action is a manifest entry plus a `flow-tools` row.** The package's `records/flow-tools.json` holds one row per action: `key` `<moduleId>.<actionKey>`, `kind: module`, `owner: module:<moduleId>`, with its `displayName`, `inputSchema`, `outputSchema`, `errors`, `retry`, `timeoutSeconds` and `maxTimeoutSeconds`. `flow-tools` gets `moduleWrite: host` (spec p4/03 C7), so the row is written as `PlatformWriter::MODULE_HOST` and is read-only to the tenant. kn-protocol's manifest text "naming `<id>:<key>`" becomes `<id>.<key>`: a tool key has no colon (`flow-tools.v1`), and a module id has no dot, so the first segment is the module's namespace and no two modules collide. `kind: module` stops being reserved: `core_flows::AVAILABLE_TOOL_KINDS` gains it, and `owner_problem` requires `module:<id>` with it. | yes | README design calls 1 and 5; spec p3 design call 4. The designer, the schemas and the retry defaults of a module tool are the same data every tool has |
| C2 | **The `actions` contributor** (spec p4/03 C10) checks the pair at plan time. Blockers: an action with no row is `MODULE_TOOL_MISSING` at `/actions/<n>`; a `kind: module` row naming no action, another module's namespace or another owner is `MODULE_TOOL_UNDECLARED` (`meta.file`, `meta.key`); a row of another kind in a module package is `MODULE_TOOL_INVALID`. Timeouts (`MODULE_TOOL_INVALID`, `meta.member`): for a sync action the row's `maxTimeoutSeconds` is at most `ceil(timeoutMs / 1000)`; for an async action it is at most `async.maxDurationSeconds`; `timeoutSeconds` is at most `maxTimeoutSeconds`; absent values take those bounds. An `errors` name starting `States.`, `Flow.`, `Port.` or `Module.` is `MODULE_TOOL_INVALID`: those are the engine's. A declared `permission` (C7) that resolves in neither the tenant's catalog nor the package is `PERMISSION_UNKNOWN` at `/actions/<n>/permission`. The consent lists each action: `{kind: "action", key, runtime, async, permission, timeoutMs}` (`tenant-module-plan.v1`'s `capability.kind` gains `action` and `job`, `runtime` gains `http` and `native`). The contributor's apply hook writes nothing: the row is the package's, and the engine finds the install at call time (C3). | yes | The install never claims an action nothing can run, and a task's timeout can never outlast what the module declared |
| C3 | **The engine's `module` dispatch.** For a task whose tool row is `kind: module`, the flow engine calls `core_modules::actions::call`, outside the step's transaction like every tool (spec p3/03 C4). In one short `TenantTx` it reads the tenant's install of the owner's module id, its version's action entry and base URL, its last apply's consent and its resolved settings (C21), then commits. Then: admission (C27); the permission check (C7); the signed call (C4); the answer (C5). No install of that module in the tenant is `Module.Unavailable` (`cause`: `not installed`). The installed version no longer declaring the action is `Module.Unavailable` (`no such action`): the row is then stale, and the next apply removes it. Nothing is cached between calls, so a disable or an upgrade on one replica holds for the next call on every replica. Amended by spec [p4/07](07-ports-notify.md) C17: a native job has no install; native admission admits it, not `TARGET_MISSING`. | no | Rule 3 without a registry: the reference kept a per-pod snapshot, so a disable took up to 60 s to reach other pods (`REG:197-222`; `RA:35-37`) |
| C4 | **The action call** (kn-protocol `module/openapi.yaml`, Annex A). `POST {baseUrl}/actions/{key}` through spec p4/02 C11's client with `CallKind::Action`: the assertion, `Kn-Access-Token`, `Content-Type: application/json`, `traceparent`, and `Idempotency-Key` = the call's `callId`: the same for a step repeated after a crash, new for each retry attempt. Spec p3/10 C3's call id is per visit and is kept across a state's retries, so the module call's id is that id for the first attempt and a UUIDv5 of it and the attempt number for each later one (`core_flow_runs::module_tasks::attempt_call_id`). `caller` is the run's identity (spec p3/06): `{sub, user_type, source}`. Body (`schemas/modules/action-call.v1`): `callId`, `action`, `runId`, `flowId`, `step` (the state's name), `attempt` (from 1), `record` (`{type, id}` or `null`), `parameters` (resolved and checked against the row's `inputSchema` before the call), `settings`, `timeoutMs`, and `task` exactly when the action is async (C10). The tenant and the install are the assertion's `tenant_id` and `sub`, never repeated in the body. The deadline is the least of the action's `timeoutMs` and the task's remaining timeout, sent as `timeoutMs` and enforced by `kn_egress::Limits` (`connect` = `modules.calls.connect-timeout-ms`) and an outer timer (rule 8). The answer is capped at `modules.actions.max-response-bytes`. | yes (module authors) | R1–R4. One body shape with spec p3/10's port call, so `kn-module` (slice 10) has one handler type. The reference sent `record`, `previousRecord` and `changedFields` members that a flow never filled (`TSE:126-140`), and `config` that repeated `input` (`TSE:119-125`) |
| C5 | **The answer.** `200` with `{"output": <object>}`, checked against the row's `outputSchema`, is the task's result. `200` with `{"error": {"name", "cause"?}}` raises `name` when the row's `errors` lists it. `202` is C10's. The engine maps the rest: its deadline passed → `States.Timeout`; refused at admission, a connection or TLS failure, a blocked destination, `502`, `503`, `504`, or no principal token → `Module.Unavailable` (catchable; `cause` says which, never a URL's query or a body); any other status, a body that is not one of the two shapes, an answer over the cap, an output outside the schema, an unlisted error name, or `202` from an action that is not async → `States.TaskFailed` with the status or reason in `cause`. `Module.Unavailable` and `Module.Forbidden` (C7) join `core-flows`' error names, and every `kind: module` row lists them implicitly, as port rows list `Port.Unavailable`. Amended by spec [p4/07](07-ports-notify.md) C30: no `port` tool rows and no `Port.Unavailable`. | yes | R5. The reference turned every non-`2xx`, a validation `400` included, into `ModuleUnavailableException` (`INV:178-189`), so a flow could not tell a bad request from an outage |
| C6 | **Retries are the task's.** Core never repeats a call by itself. A task's `retry` (or the row's default) decides, per error name, as for every tool. A retry is a new attempt with a new `callId`, so a new `Idempotency-Key`. | no | Spec p3/03; `TSE:64-69` |
| C7 | **An action may require a permission of its caller.** `actions[].permission` (optional, new in the manifest): a permission name of the tenant's catalog or of the module's own package (spec p4/03 C7). Before signing, core checks that the run's identity holds it (core-authz, the tenant's compiled bundle). If not, the task raises `Module.Forbidden` and the module is not called. Without `permission` every run may call the action. The output goes only into that run's state. | yes | Spec p4/02 X3: the principal's grants, not the caller's, reach the API during the call, so the module's author says who may trigger it. The reference had no such check |
| C8 | **A module action runs in flows only.** There is no direct "invoke" route. A UI or an external client reaches a module through its routes (slice 06), and a schedule through a job (C15). *Amended by kn-dev spec p5/16 C1–C5:* an action the module marks `direct` (with its own permission, never `async`) may also be called by a user holding that permission through `POST /api/module-action-calls`, outside any flow; every other action still runs in flows only. | no | The reference's actions ran from flows and schedules only (`REG:373-377`, `SJ:194-232`); a second caller path would need its own authorization |
| C9 | **`runtime: native` actions and jobs** (the distribution's modules, spec p4/01 C7) are not dispatched by this slice: kn-notify keeps spec p3/10's and p3/04's ports until slice 07 moves it. A `native` entry in a seeded manifest is stored and ignored here. Amended by spec [p4/07](07-ports-notify.md) C14: `runtime: native` is dispatched, as a signed native call. | no | One slice moves kn-notify, with its tests |

### Async actions

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **A module task is a row, made before the call.** For an action with `async`, core inserts a `module_task` row in its own committed `TenantTx` before the call: `id` (UUIDv7), `tenant_id`, `tenant_module_id`, `action`, `run_id`, `step_id`, `call_id` (unique), `status` (`PENDING`, `SUCCEEDED`, `FAILED`, `EXPIRED`, `CANCELLED`), `output`, `error`, `expires_at`, `last_heartbeat_at`, `created_at`, `completed_at`. `expires_at` is now plus the least of the action's `async.maxDurationSeconds`, the task state's remaining timeout and `modules.tasks.max-duration-seconds`. A step repeated after a crash finds its row by `call_id`. An install holding `modules.tasks.max-pending-per-install` pending tasks raises `Module.Unavailable` (`too many pending tasks`). The call's body carries `task: {id, expiresAt}`. There is no task token: the task's id and the install's principal token identify the caller (C12). | yes (module authors) | R7. The reference's `kmt_` token was a second secret beside the principal token, and proved nothing more: any code holding the principal's token is the module (`MTS:133-156`) |
| C11 | **`202` parks the step.** On `202` (any body) the step waits as spec p3/08 C4 has a wait state wait: in one transaction the step is `WAITING`, the run is `WAITING` with `waiting: {state, step, until, moduleTask: {id}}`, and a resume job is enqueued at `expires_at`. `awaiting.kind` gains `module-task`. It works in a parallel branch and a map item as waits do (spec p3/08 C12). **Any other outcome settles the task at once:** on `200` the answer is the result and the row becomes `CANCELLED`; on an error the row becomes `CANCELLED` and the error is raised, unless the module already completed the task, in which case the completion is the result. | yes | R7; spec p3/08's "Not ported" row promised it. The reference deleted the task row when the `202` timed out, losing an outcome the module had already delivered (`ATS:140-142`) |
| C12 | **The module completes its task through the API**, as its principal: `PATCH /api/module-tasks/{id}` (JSON:API; a dedicated route of `core-api/src/modules/`, rule 7) with attributes `{status: "SUCCEEDED", output}` or `{status: "FAILED", error: {name, cause?}}`. Checks, in order: (1) the caller is the `SERVICE` principal of an install, else `403 FORBIDDEN`; (2) the task exists and is that install's, else `404 NOT_FOUND` (the same answer for another install's, another tenant's and an unknown id); (3) the body: any other attribute or status is `400` at its pointer, an output that is not an object or exceeds `modules.actions.max-response-bytes` is `400 maxBytes`, an output outside the row's `outputSchema` or an error name the row does not list is `422 MODULE_TASK_OUTCOME_INVALID` with the constraint in `meta`; (4) the task is `PENDING` and not past `expires_at`, else `409 MODULE_TASK_FINAL` with `meta.status`. A refused completion changes nothing. Then, in one transaction under the root run's row lock (spec p3/08 C9): the row takes the outcome, and if its step is waiting, the resume job is enqueued at once. A completion that arrives before the engine has read the `202` is kept and taken when the step parks. The answer is `200` with the row. Repeating a completion with the same outcome answers `200` again; a different one is `409 MODULE_TASK_FINAL`. | yes | R7, R10. Rule 2: a resource and a `PATCH`, not `POST …/self/tasks/complete`. An idempotent repeat lets a module retry a lost answer; the reference answered `404` to it (`ATS:151-161`) |
| C13 | **The outcome is the task's result.** The resumed step continues with the output through its result path, or raises the error for its `retry` and `catch`. Past `expires_at` the resume job makes a `PENDING` row `EXPIRED` and raises `States.Timeout`. A retry is a new call with a new task. The task state's own `timeoutSeconds` bounds the call and the wait together (C10), so it is enforced (rule 8; pitfall "a `TimeoutSeconds` that is parsed but never enforced"). | yes | R8 |
| C14 | **Heartbeat.** `POST /api/module-task-heartbeats` with relationship `task`, as the install's principal. The checks are C12's (1), (2) and (4). It sets `last_heartbeat_at` and answers `201` with attributes `accessToken`, `accessTokenExpiresAt` (the install's current token from spec p4/02 C22's client, which mints when less than half its lifetime is left) and `taskExpiresAt`, with `Cache-Control: no-store`, no `Location`, and a route tag that keeps its body out of every log (as spec p3/05 C14's read). The token leaves core through one explicit `expose` in that handler (rule 5). It never extends `expires_at` and is refused once the task is final or expired, so no token is handed out past the task's deadline. No token available is `503 MODULE_TOKEN_UNAVAILABLE` with `Retry-After`. `lastHeartbeatAt` is shown on the task; nothing times out on it. | yes | R9; spec p4/02 X3. A principal token lasts `identity.service-tokens.ttl-seconds` (default 900), so a module working for an hour needs a way to get the next one without holding a credential |
| C15a | **Reading tasks.** `module-tasks` is a system collection of core's package (`readOnly: true`, `kind: log`, `readPermission: [VIEW_SETUP]`): attributes `action`, `status`, `output`, `error`, `expiresAt`, `lastHeartbeatAt`, `createdAt`, `completedAt`; relationships `tenantModule`, `run`, `step`. The generic routes read it (`filter[tenantModule]`, `filter[status]`, newest first) for slice 09's module detail. An install's principal reads its own task with `GET /api/module-tasks/{id}` (the dedicated route, C12's checks 1 and 2). Cancelling a run (spec p3/03 C12), the run's own timeout, and disabling or uninstalling the install make its `PENDING` tasks `CANCELLED`; the module learns it from its next heartbeat or completion (`409 MODULE_TASK_FINAL`). Tasks go with their run's retention (spec p3/04 C9). | yes | R11. An operator can see what a module still owes |

### Jobs and schedules

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **A job is a manifest entry plus a `job-types` row.** The package's `records/job-types.json` holds one row per job: `key` `<moduleId>.<jobKey>`, `owner: module:<moduleId>`, `runsAs: system`, `scopes: ["tenant"]`, its `parametersSchema`, `outputSchema`, `retry`, and `timeoutSeconds` at most `ceil(timeoutMs / 1000)`. `job-types` gets `moduleWrite: host`. The manifest's text "`key` is a package `job-types` key" becomes "`<id>.<key>` is". The `jobs` contributor's blockers mirror C2's: `MODULE_JOB_TYPE_MISSING` at `/jobs/<n>`, `MODULE_JOB_TYPE_UNDECLARED` and `MODULE_JOB_TYPE_INVALID` (`meta.file`, `meta.key`, `meta.member`). The consent lists each job: `{kind: "job", key, runtime, timeoutMs}`. | yes | README design call 5; spec p3/04 C15 already runs a module's type in the module |
| C16 | **A package may ship schedules of its own job types.** `scheduled-jobs` gets `moduleWrite: user`, with one more rule in the `jobs` contributor: a packaged row's `jobType` is a job type of the same package, and it has no `runAs`, else the blocker `MODULE_SCHEDULE_NOT_OWN` (`meta.file`, `meta.key`). This amends spec p4/03 C7, which refused the type because a scheduled job runs as its author: a run of a module's `runsAs: system` type runs in the module as its principal, so the row carries no one's authority. The row is the consenting admin's write, with provenance, so the tenant may change its cron, time zone, parameters and `active`, and an upgrade keeps those edits (spec p4/03 C24). A tenant may add its own schedules of a module's job type and run one now (`POST /api/job-runs`), as for any type. The uninstall plan lists every schedule of the module's types the tenant added under `destructive`: they go with the type. The manifest has no `schedules` list: a cron is data a tenant may want different (rule 1). | yes | R12. The reference compiled `schedules[] {action, cron}` into rows it deleted and re-created on every change (`SS:46-91`), so a tenant could not move a module's schedule |
| C17 | **The job call** (Annex B). For a run of a type owned by `module:<id>`, core's job engine first uses spec p3/04 C15's port when one reaches that module (kn-notify, until slice 07). Otherwise it calls `core_modules::jobs::call`: the install read and admission as C3, then `POST {baseUrl}/jobs/{key}` with `CallKind::ScheduleRun`, no `caller`, `Idempotency-Key` = the run's id (the same for every attempt of a run), and body (`schemas/modules/job-call.v1`) `{runId, job, dueAt, attempt, parameters, settings, timeoutMs}`. The deadline is the least of the job's `timeoutMs` and the run's remaining timeout. `200` with `{"output": <object>}` is stored on the run (`jobs.run.max-output-bytes`). A timeout, a transport failure, `5xx` or no token is transient: the type's retry (spec p3/01 C12). `4xx` fails the run `HANDLER_FAILED` with the module's first error code, or the status. `202` and a malformed answer fail it `HANDLER_FAILED` (`MODULE_ANSWER_INVALID`): a job has no async form. Amended by spec [p4/07](07-ports-notify.md) C21: the native job call replaces spec p3/04 C15's module job port. | yes (module authors) | R12. A reference schedule run had no retry at all (`SJ:194-232`) |
| C18 | **A slot of an install that is not `active` is `SKIPPED`** with reason `MODULE_NOT_ACTIVE`, and so is a run now. No install of the owner's module in the tenant is `TARGET_MISSING` (spec p3/01). A degraded install's run is a transient failure (`MODULE_UNAVAILABLE`), so it retries and may run once the module recovers. Amended by spec [p4/07](07-ports-notify.md) C17: a native job run that is not admitted is transient (`MODULE_UNAVAILABLE`). | yes | R12; `SJ:190-211` |

### Module settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **Definitions are a package file.** `module-settings.json` (`schemas/modules/module-settings.v1`): `{formatVersion: 1, settings: [{key, displayName, description?, schema, default}]}`, at most 100 entries. `key` matches `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*){0,3}$`, unique in the file, local to the module. `schema` is spec p1/04's JSON Schema subset, and `default` is valid against it. A definition marks nothing secret: a secret is a credential (rule 5). The `settings` contributor checks the file at fetch (`422 INVALID_PACKAGE`, `meta.file`) and at plan (`MODULE_SETTINGS_INVALID`), and the serialized defaults are at most `modules.settings.max-bytes`. The file reaches a tenant-tier package, which may hold no platform content (spec p4/01 C8), so module settings are install-scoped, never rows of the platform's `setting-definitions`. | yes | Spec p1/04 C21; README → Cut or merged. The reference parsed a `settings` schema, stored an empty column and never sent a value (`RC/module/TenantModuleData.java:35-55`; `RA:200-234`; `HC:130-132`) |
| C20 | **Values are per install.** `tenant-modules` gains the attribute `settings`: the install's own values by key (default `{}`), in `tenant_module.settings jsonb`. `PATCH /api/tenant-modules/{id}` takes `settings` beside `enabled` (spec p4/03 C1): it replaces the whole object, needs `MANAGE_MODULES`, admits a PAT (a setting is not consent), and audits `tenant-module.settings-changed` with the changed keys, never the values. An unknown key is `400 unknownKey` at `/data/attributes/settings/<key>`; a value outside its definition's schema is `400` with the constraint's code at that pointer. A value equal to the default is stored as written. The read also shows `resolvedSettings`. The plan's `settings` section (spec p4/03 X3) lists each definition with its default and the tenant's value, and for an upgrade the keys the new version drops (their values are deleted by the apply) and the values the new schema refuses (the blocker `MODULE_SETTING_VALUE_INVALID`, `meta.key`: the admin fixes the value first). | yes | The same resource the admin already uses for the install. Install-scoped values need no new layer of the settings service; a platform or tier default for a registered module is one slice when a module needs it (D2) |
| C21 | **Resolved settings go on every call.** `core_modules::module_settings::resolve` returns each definition's default overlaid by the install's value, read in the call's own short transaction, never cached: the apply writes the installed version's defaults to `tenant_module.setting_defaults`, so the install row holds both and no call reads the package. Action and job calls carry it as `settings` (C4, C17), spec p4/11's wasm calls take it as their input's `settings`, and slices 05 and 06 use the same function for theirs. A lifecycle notice carries none (spec p4/03 Annex C). A change holds for the next call on every replica. | yes (module authors) | Spec p1/04 C21: no module reads the platform's settings tables |

### Credential reads

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C22 | **A module may add credential types and message templates.** `credential-types` gets `moduleWrite: host`: a packaged type has `owner: module:<id>`, `scopes: ["tenant"]`, a key starting `<moduleId>-`, and `testable: false` (a test would run in the owner; a module's own test is a route of its own), else `MODULE_CREDENTIAL_TYPE_INVALID`. `message-templates` is kn-notify's collection, so its `moduleWrite: user` lands with slice 07, which also builds the `notify.send` port that sends one. Amended by spec [p4/07](07-ports-notify.md) C29: `message-templates` gets `moduleWrite: user`. | yes | Spec p4/03 C7 named both for this slice. Billing ships a `stripe` type today (`IT:428-440`) |
| C23 | **What the manifest declares, checked at plan.** Each `credentials[]` entry `{key, type}` names a credential by its `name` and a `credential-types` key of the tenant's catalog or the package, else `CREDENTIAL_TYPE_UNKNOWN` at `/credentials/<n>/type`. A missing credential stays spec p4/03 C5's warning `CREDENTIAL_MISSING`: the admin may create it after the install. | yes | R13 |
| C24 | **`modules.credential`, a read capability** (spec p3/05 C13; code in `core-vault` and `crates/kn-core/src/vault/`, a security path). Consumer: an install's principal. Route: `POST /api/module-credential-reads` (JSON:API, attributes `key` and optional `purpose`, `^[A-Za-z0-9_.:-]{1,64}$`), as the principal. Checks, in order, before anything is opened: (1) the caller is the `SERVICE` principal of an install, else `403 FORBIDDEN`; (2) the install is `active`, else `409 MODULE_NOT_ACTIVE` (the error catalog holds one status per code, and the health check's is `409`; a disabled install's token is already refused at the edge, spec p4/03 C23); (3) `key` is in the `credentials` of the install's last apply, the consent record, never the manifest alone, else `403 CREDENTIAL_NOT_DECLARED`; (4) the tenant's credential of that name exists, is active, has a secret and is of the consented type, else `422 CREDENTIAL_UNAVAILABLE`; (5) the destination check (C25), else `422 CREDENTIAL_BINDING_MISMATCH`; (6) the install's read rate, `modules.credential-reads.max-per-minute`, else `429 RATE_LIMIT_EXCEEDED` with `Retry-After`. The answer is `201` with `key`, `credentialType`, `properties` and `secret`, `Cache-Control: no-store`, no `Location`, and the unlogged-body tag. It counts `kn_vault_reads_total{capability="modules.credential",outcome}`, sets `lastUsedAt`, and audits `vault-credential.read` (the existing event of spec p3/05 C19, through its window) with the principal as the actor, `consumer` `module:<id>`, the install, the module id and `purpose`; the window's closing event carries the module id only. A refusal is counted and logged with its reason, never the value. Only tenant credentials are readable: a platform credential is never a module's. | yes | R13. Rule 5: one capability with a fixed consumer and a checked destination, not a generic "read a secret" route. The reference re-read the manifest, not what was consented (`MCS:146-149`) |
| C25 | **The destination check binds a secret to a consented host.** For each binding property of the credential's type (`x-kn-secret-binding`, spec p3/05 C7) whose normalized value is a host or a URL, its host must be the host of one of the consent's egress entries (the base URL's host or a manifest `egress.hosts` entry; for a URL with a port, that `host:port`). A type with no host-valued binding property has no such check, and the plan shows the warning `CREDENTIAL_UNBOUND` for it, so the admin knows the secret is usable anywhere. | yes | An admin who consented to a module calling `api.stripe.com` has not agreed to hand it the SMTP relay's password. This is where a manifest's `egress` can be enforced for an `http` module: what a remote server calls is outside the platform (C26) |
| C26 | **What `egress` means for an `http` module.** The platform enforces the entries it acts on: its own calls go only to the consented base URL (C27), and a bound credential opens only for a consented host (C25). What the module's own server calls cannot be enforced by the platform, so the consent labels the list "declared by the module", and the plan's text for an `http` module says so. A wasm capability gets no network at all (spec p4/11). The reference's `kelta.modules.allowed-hosts` and spec p1/04's planned `modules.allowed-hosts` are not built: `net.egress.allowed-hosts` is the one list an operator keeps for private destinations (spec p4/01 C11). | yes (consent text) | Consent must not promise a control that does not exist |

### Admission and health

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C27 | **Admission: one check before every call to a module**, `core_modules::admission::admit(&InstallCall) -> Result<(), Refusal>`, used by actions, jobs, slice 05's deliveries and slice 06's route calls (spec p4/06 X1). In order: the install's `status` is `active` (`Refusal::NotActive`); its breaker is closed (`Refusal::Degraded {retry_at}`); the version's base URL is the `baseUrl` the last apply consented to, compared normalized (`Refusal::NotConsented`, which cannot happen unless a row was changed outside an apply, and is logged as an error). Lifecycle notices (spec p4/03 C22) and health probes skip admission: a notice must reach a disabled or degraded module. Every admitted call goes through `kn-egress` with the platform's policy, unchanged (spec p4/01 C11): `https`, no redirect, the checked address, TLS, the caps. | no | R6, R16. One place decides "may the platform call this install now" |
| C28 | **One breaker state per install, in the database.** Table `tenant_module_health` (tenant-scoped, RLS forced): `tenant_module_id` (primary key, `ON DELETE CASCADE`), `state` (`closed`, `open`), `consecutive_failures`, `opened_at`, `retry_at`, `open_seconds`, `last_failure jsonb` (`{code, at}`), `last_success_at`. No row means closed. A replica reads it with the install (C3's transaction), so every replica sees the same state at the next call. Writes happen only on a change: a counted failure increments `consecutive_failures` in one `UPDATE … RETURNING`; reaching `modules.breaker.failure-threshold` sets `open`, `retry_at` = now + `modules.breaker.open-seconds`, and enqueues the probe job (C30) in the same transaction; a success writes only when the row shows failures, resetting them. The common path, a success on a healthy install, writes nothing. | no | README → Cut or merged ("the breaker per pod → one health state per install that every replica reads"). The reference kept a breaker per pod and raced to write `DEGRADED` (`INV:99`, `:235-280`) |
| C29 | **What counts.** A counted failure is a call that got no usable answer from the module: a connection or TLS failure, the deadline, or a `5xx`. A `4xx`, a business error, a malformed `2xx`, a blocked destination (`DESTINATION_BLOCKED`: the operator's policy, not the module's health) and a refusal at admission do not count. Lifecycle notices do not count either way; health probes and every admitted call do. | no | The reference counted a module's `400` as an outage (`INV:178-189`), so one flow sending bad input could open the breaker for the whole tenant |
| C30 | **Health and the probe.** `GET {baseUrl}/health` with `CallKind::Health` (signed, no `Kn-Access-Token`, no body), deadline `modules.health.timeout-ms`. Healthy is `200` with `{"status": "ok"}` (`schemas/modules/health.v1`; other members are kept in `last_failure`/the check's answer but decide nothing); anything else is a counted failure. While the breaker is open, admission refuses every call without calling the module, and the queue kind `modules.health-probe` (one queue job per open breaker, so one replica runs it) probes at `retry_at`. It is a queue kind as the lifecycle notice is, not a `job-types` row: a job type would be schedulable by a tenant and would write a job run per probe. A healthy probe closes the breaker. A failed one doubles `open_seconds` up to `modules.breaker.max-open-seconds`, sets the next `retry_at` and enqueues the next probe. Live traffic never probes, so there is no half-open race. Disable, uninstall and an upgrade's apply delete the health row and its probe job: a new version starts closed. | yes (module authors) | R14. The reference accepted any string `status`, `"degraded"` included, as healthy (`REG:462-473`) |
| C31 | **`health` on the install.** `tenant-modules` gains the read-only attribute `health`: `{state: "ok" \| "degraded", consecutiveFailures, lastFailure: {code, at} \| null, since, retryAt}`, where `degraded` is an open breaker. `status` keeps spec p4/03 C21's four values: degraded is not a status, and an admin's disable is never touched by the breaker. Opening and closing write the audit events `tenant-module.degraded` and `tenant-module.recovered` (actor: the platform) and the same two `event-types` entries (triggerable, spec p3/09), so a tenant's flow can react to a module going down. Metrics: `kn_module_calls_total{kind,outcome}` (no module or tenant label), `kn_module_breaker_transitions_total{transition}`, `kn_module_call_duration_seconds{kind}`. | yes | R14, R15. Spec p4/06 → Not ported ("`DEGRADED` as a callable status → slice 04's breaker decides per call") |
| C32 | **A check on demand.** `POST /api/tenant-module-health-checks` with relationship `tenantModule` (needs `VIEW_SETUP`; a PAT may). It sends one probe now, whatever the breaker's state, and answers `201` (no `Location`, not stored) with `healthy`, `status` (the HTTP status, or `null`), `code` (the failure's code, or `null`), `durationMs` and the install's `health` after it. Its outcome counts as any probe's. An install that is not `active` or has no base URL is `409 MODULE_NOT_ACTIVE`. A failed check of an open breaker records nothing more: the breaker's own probe keeps its schedule. At most `modules.health.checks-per-minute` per install, else `429 RATE_LIMIT_EXCEEDED`. | yes | R15. Rule 2: a created check, not `GET …/health` with a side effect |
| C33 | **Settings** (core's package, platform scope, each a guard setting with its range): `modules.calls.connect-timeout-ms` (500–10000, default 2000), `modules.actions.max-response-bytes` (1024–4194304, default 1048576), `modules.tasks.max-duration-seconds` (60–604800, default 86400), `modules.tasks.max-pending-per-install` (1–100000, default 1000), `modules.settings.max-bytes` (1024–262144, default 16384), `modules.credential-reads.max-per-minute` (1–6000, default 60), `modules.health.timeout-ms` (500–10000, default 2000), `modules.health.checks-per-minute` (1–600, default 12), `modules.breaker.failure-threshold` (1–100, default 5), `modules.breaker.open-seconds` (5–3600, default 30), `modules.breaker.max-open-seconds` (30–86400, default 300; at least `open-seconds`, cross-checked on write). | yes (operators) | Rule 1. The reference's 5 failures, 30 s and 2 s were constants (`CB:23-24`; `REG:78`) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `Kelta-*` headers, `/kelta/v1/actions/{key}`, the v1 body (`tenantId`, `input`, `config`, `record`, `previousRecord`, `changedFields`, `execution`, `success`) | C4, C5, Annex A; Guiding rule 1 | `HC:48`, `:55`; `RA:200-234`, `:267-308` |
| The `kmt_` task token and its hash column | C10: the principal token and the task id | `ATS:54-63`, `:127-129` |
| `POST /api/modules/self/tasks/complete`, `…/heartbeat`, `GET /api/modules/self/credentials/{name}` | C12, C14, C24 (JSON:API resources) | `MTC:64-103`; `W/controller/ModuleCredentialController.java:63-105` |
| `X-Connected-App-Id` and the connected app behind a module | spec p4/02: the principal is the identity | `W/module/ModuleSelfPrincipal.java:40-50` |
| Manifest `schedules[] {action, cron}` and `MODULE_ACTION` scheduled jobs | C15, C16: job types and packaged `scheduled-jobs` rows | `MP:421-436`; `SS:46-91` |
| The resume poller (10 s, 25 rows, 300 s lease) for module tasks | C11: spec p3/08's resume job | `W/config/FlowResumePollerConfig.java:65-85` |
| The per-pod breaker, half-open probing by live calls, `DEGRADED` as a stored status | C28, C30, C31 | `CB:54-104`; `INV:235-280` |
| `ExternalModuleReconcileScheduler` (60 s) and the per-pod endpoint snapshot | C3 reads the install per call; C30's probe job | `W/module/ExternalModuleReconcileScheduler.java:44-60`; `REG:197-222` |
| `kelta.modules.allowed-hosts`, plain `http` and private addresses for listed hosts | C26: `kn-egress` and `net.egress.allowed-hosts` | `HG:39-144` |
| A heartbeat liveness timeout | not built today either: `last_heartbeat_at` is written and never read; one slice when a module needs it | `ATS:174` |
| The 1000-key cap on an output | the row's `outputSchema` and `modules.actions.max-response-bytes` bound it | `RA:64` |
| An async job, a direct invoke route, an action called from a schedule | C8, C17: no module uses one | prod: 23 requests in 30 days, 1 tenant |

Reference bugs fixed here, each a behavior change for the parity report: a `4xx` counted as an
outage (C5, C29); a completed task lost when its `202` timed out (C11); a schedule run without
retry (C17); settings documented and never sent (C19–C21); a `"degraded"` health answer taken as
healthy (C30); a disable that other pods learned up to 60 s late (C3); the flow task's timeout
parsed and not enforced (C13).

## 5. Open questions

None for Craig: no product decision is open. Design notes the implementer may revisit, with the
reason in this spec:

- **D1. No task token.** If a later module needs to complete a task from a process that never
  holds a principal token, a single-use completion token is one column and one route check.
- **D2. Install-scoped settings.** A platform or tier default for a registered module's setting
  would put module definitions into the settings service's layers; it waits for a module that
  needs one (kn-billing's Stripe mode is a credential and a per-tenant value).
- **D3. The breaker row is read per call.** It rides the install read every call already makes.
  If that read shows up in profiles, the row moves behind a `kn.inval` broadcast; the write rules
  of C28 stay.

Hand-offs to other slices:

- **X1. Slice 05** calls C27's admission and C21's `resolve` for deliveries; its failures count
  per C29.
- **X2. Slice 06** calls C27's admission at spec p4/06 C13 (8); a route call's outcome counts per
  C29 (`MODULE_TIMEOUT`, `MODULE_UNREACHABLE` and a module `5xx` count; `MODULE_ERROR` from a
  `4xx` does not).
- **X3. Slice 07** moves kn-notify's `notify.email` tool and retention job from the ports to C3
  and C17 (`runtime: native`, C9), and removes `Ports` and `ModulePort`.
- **X4. Slice 09** shows `health`, `settings` with their definitions, `module-tasks` and the
  health check on the module detail view.
- **X5. Slice 10** gives `kn-module` typed handlers for `/actions/{key}`, `/jobs/{key}` and
  `/health`, a task handle (complete, fail, heartbeat on a timer) and the credential read;
  `kn-conformance` adds the checks of §6's last table.
- **X6. Slice 11** takes its wasm input's `settings` from C21.

## 6. Test map

Black-box: `acceptance/modules/tests/invocation.spec.ts` (kn-dev, `forSlice('p4/04')`). Each case
installs a fixture module by URL, so it also needs slices 01–03.

| Rule | Case |
|---|---|
| C2 | `an action without its flow-tools row blocks the plan` |
| C2 | `a module tool row without its action blocks the plan` |
| C2, C15, C20; p4/03 C10 | `the plan lists actions, jobs and settings, and the module installs` |
| C16 | `a packaged schedule of another owner's job type blocks the plan` |
| R1–R4, C1, C3, C4 | `a flow task calls the module's action, signed, with its parameters and settings` |
| R5, C5 | `a module's listed error is caught by its name` |
| C5 | `an unlisted error, a 4xx and an output outside the schema are States.TaskFailed` |
| R4, C4, C5 | `a slow action raises States.Timeout at its timeoutMs` |
| C5, C6 | `a 503 is Module.Unavailable, and a retry calls again with a new idempotency key` |
| C7 | `an action's permission is checked against the run's identity` |
| R6, C27 | `a disabled install's action is Module.Unavailable and the module is not called` |
| R7, C10–C13 | `an async action parks the run until the module completes its task` |
| C12 | `a repeated completion is accepted once and a different one is refused` |
| R9, C14 | `a heartbeat returns a token and never extends the task` |
| R10, C12 | `only the install's own principal completes a task` |
| R8, C13 | `a task nobody completes raises States.Timeout at its deadline` |
| R11, C15a | `cancelling the run cancels its task` |
| C5 | `a 202 from an action that is not async is States.TaskFailed` |
| R12, C15, C17 | `a run of a module's job type calls the module's job` |
| C16 | `a packaged schedule is created at install and removed at uninstall` |
| C18 | `a disabled install's job run is SKIPPED` |
| C17 | `a job's 4xx fails the run HANDLER_FAILED` |
| C19–C21 | `a setting's default, the tenant's value and its validation` |
| R13, C23–C25 | `a module reads only the credentials it declared` |
| C25 | `a credential bound to a host outside the consent is refused` |
| R14, C28–C31 | `repeated failures degrade the install, and a healthy probe recovers it` |
| C29 | `a module's 4xx never opens the breaker` |
| R15, C30, C32 | `a health check on demand carries no token and reports the answer` |
| C12, C15a | `another tenant cannot read or complete a task` |

Internal rules, as unit and integration tests in the repos:

| Rule | Test | Where |
|---|---|---|
| C1 | `core_metadata::flows::owner_is_required_with_module`, `core_flows::tests::module_is_an_available_kind` | kn-core |
| C2, C15, C16, C19, C22, C23 | `core_modules::contributors::actions::*`, `::jobs::*`, `::settings::*` (each blocker at its pointer; absent timeouts take the bounds; reserved error names) | kn-core |
| C3 | `core_modules::actions::tests::reads_the_install_per_call` (a disable between two calls refuses the second with no event applied) | kn-core integration |
| C4 | `…::actions::tests::the_deadline_is_the_least_of_action_and_task`, `::the_body_matches_action_call_v1`, `::a_repeated_step_keeps_its_call_id` | kn-core |
| C5 | `…::actions::tests::answer_mapping` (every row of C5) | kn-core |
| C10, C11 | `…::tasks::tests::a_repeated_step_finds_its_task`, `::a_completion_before_the_202_is_taken`, `::a_completed_task_survives_a_failed_call`, `::a_200_cancels_the_task`, `::pending_cap` | kn-core integration |
| C12, C14 | `…::tasks::tests::checks_run_in_order_and_consume_nothing`, `::completion_and_cancel_race` (both orders under the run's lock), `::heartbeat_after_expiry_hands_out_no_token`, `kn_core::tests::heartbeat_body_is_unlogged` | kn-core integration |
| C13 | `kn_core::records_it::flow_runs::module_tasks::the_task_timeout_bounds_call_and_wait` | kn-core integration |
| C17, C18 | `core_jobs::run::tests::a_module_type_prefers_its_port_then_its_install`, `core_modules::jobs::tests::answer_mapping`, `::not_active_is_skipped` | kn-core |
| C20, C21 | `core_modules::settings::tests::resolve_overlays_defaults`, `::an_upgrade_drops_removed_keys`, `::a_refused_value_blocks_the_upgrade` | kn-core |
| C24, C25 | `kn_core::authz_it::module_installs::credential_reads::module_credential_checks_run_in_order`, `::reads_the_consent_not_the_manifest`, `::binding_host_must_be_consented`, `::a_platform_credential_is_never_read`, `::answer_is_no_store_and_unlogged` | kn-core integration |
| C27 | `core_modules::admission::tests::order_of_refusals`, `::notices_and_probes_skip_admission` | kn-core |
| C28–C30 | `core_modules::health::tests::two_replicas_share_one_breaker`, `::a_success_on_a_healthy_install_writes_nothing`, `::what_counts`, `::the_probe_backs_off_to_the_maximum`, `::disable_and_upgrade_clear_the_row`, `::one_probe_job_per_open_breaker` | kn-core integration |
| C31 | `kn_audit::catalog::tests::module_health_entries`; `kn_core::tests::degraded_and_recovered_are_triggerable_event_types` | kn-sdk-rust, kn-core |
| C33 | `kn_core::tests::module_call_settings_definitions` (each key, range, default, guard) | kn-core |
| rule 7 | the route-table snapshot gains `PATCH`/`GET /api/module-tasks/{id}`, `POST /api/module-task-heartbeats`, `POST /api/module-credential-reads`, `POST /api/tenant-module-health-checks` | kn-core |

Conformance checks slice 10 adds (X5): an action answers `output` or `error` only; a repeated
`Idempotency-Key` has no second effect; an action that declares `async` answers `202` only when
the body carries `task`; `/health` answers `{"status": "ok"}` to a call without
`Kn-Access-Token`; a call failing M1–M12 gets `401` on all three paths.

## 7. Contracts touched

kn-protocol:

- `schemas/module/manifest.v2.schema.json`: `actions[].permission`; the `<id>.<key>` text for
  actions and jobs. Still `2.0.0-draft`.
- `module/openapi.yaml`: `POST /actions/{key}`, `POST /jobs/{key}`, `GET /health`.
- New `schemas/modules/`: `action-call.v1`, `job-call.v1`, `health.v1`, `module-settings.v1`,
  `module-task.v1`, `module-task-heartbeat.v1`, `module-credential-read.v1`,
  `tenant-module-health-check.v1`.
- `schemas/modules/tenant-module.v1` (`settings`, `resolvedSettings`, `health`),
  `tenant-module-plan.v1` (`capability.kind` `action` and `job`, `runtime` `http` and `native`,
  the `settings` section's items, the new blocker and warning codes).
- `schemas/config/types/flow-tools.v1` (`module` no longer reserved; `owner` with it),
  `job-types.v1`, `scheduled-jobs.v1`, `credential-types.v1` (text only).
- `openapi/core/module-tasks.yaml` (new; `modules.yaml` is the tenantless JWKS file): the four new
  routes. `openapi/core/tenant-modules.yaml`: `PATCH /api/tenant-modules/{id}`'s `settings`. `openapi/core/flow-runs.yaml`: `waiting.moduleTask`.
- `errors.yaml`: `MODULE_NOT_ACTIVE`, `MODULE_TASK_FINAL`, `MODULE_TASK_OUTCOME_INVALID`,
  `CREDENTIAL_NOT_DECLARED`, the constraint `unknownKey`, and the plan codes of C2, C15, C16, C19, C20, C22, C23, C25. Flow
  error names `Module.Unavailable`, `Module.Forbidden`.

kn-sdk-rust (v0.29.0): `kn-audit` catalog entries `tenant-module.degraded`, `tenant-module.recovered`
(both triggerable, read with `VIEW_SETUP`, lane `ordinary`: spec p2/11's containment lane is a
closed list) and `tenant-module.settings-changed`; `vault-credential.read` gains the module fields.

## 8. Docs to update

- kn-core `CLAUDE.md` and `.claude/docs/modules.md` (invocation, tasks, health), `settings.md`
  (C33), `docs/runbooks/modules.md` (a degraded install: what to read, how to check, how to
  disable), `docs/schema.md` (`module_task`, `tenant_module_health`, `tenant_module.settings`).
- kn-dev `CLAUDE.md` rule 10: `crates/kn-core/src/vault/` already covers the capability; add
  `crates/core-modules/` text for spec p4/04 beside p4/01 and p4/02.
- Spec p4/03 C7 (the `scheduled-jobs` amendment, C16) and spec p1/04's `modules.allowed-hosts`
  line (C26), in this slice's kn-dev PR.
- `inventory/features.yaml`: `core.modules.invocation` gets `built: slice p4/04` for its calls
  half. `specs/p4/README.md`'s slice table and this status line.

## 9. As built

What the build changed or left, each with its reason. The rules above carry the corrected text.

- **C16's uninstall rule is a cascade** (kelta-io/kn-core#235): `scheduled-jobs.jobType` has
  `onDelete: cascade`, so a schedule goes with the `job-types` row it names, and the uninstall
  plan's `destructive` lists each schedule that goes with the type, the tenant's own included.
  A tenant deleting a job type of its own takes its schedules the same way.
- **The call id is per attempt** (C4, C6): spec p3/10 C3's call id is per visit and kept across
  retries, so a module call's id is derived from it and the attempt number.
- **The health probe is a queue kind** (`modules.health-probe`), not a `job-types` row (C30).
- **Resolved settings come from the install row** (C21): `tenant_module.setting_defaults` is
  written by the apply. The plan's `settings` section is outside the plan digest; an apply
  recomputes it.
- **Statuses and names:** `MODULE_NOT_ACTIVE` is `409` on both routes; a rate refusal is `429
  RATE_LIMIT_EXCEEDED`; a credential read audits `vault-credential.read`; `tenant-module.degraded`
  is in the `ordinary` audit lane; the four core routes are `openapi/core/module-tasks.yaml`.
- **Credential binding** (C25): a host-valued binding property with no value, or whose value
  names no host, is `CREDENTIAL_BINDING_MISMATCH`, not skipped; an explicit default port
  (`https://host:443`) compares by host. Check (1) also requires `amr` `service`.
- **Jobs** (C17): an unreadable or oversized answer and a `3xx` are `HANDLER_FAILED`
  (`MODULE_ANSWER_INVALID`); a `5xx` is transient with the detail `HTTP <status>`.
- **`message-templates`** gets `moduleWrite` with slice 07 (C22).
- **Internal tests** live where the fixture is: `kn_core::authz_it::module_installs::{invocation,
  action_calls, job_calls, credential_reads}`; the engine's task rules are
  `core_flow_runs::engine::tests` (`settle_call`).
- **Generated schemas:** kn-core's `package.v1` with `credential-types` `moduleWrite` reaches
  kn-protocol with kelta-io/kn-core#232, the last of the two to merge, which publishes the union
  of slices 04 and 06.

## Annex A — The action call

```http
POST /actions/sync-order HTTP/1.1
Host: module.example
Authorization: Bearer <kn-module-call+jwt>
Kn-Access-Token: <principal token>
Content-Type: application/json
Idempotency-Key: 0193f5a2-7c1e-7b3a-9f10-2d4c5e6f7a8b
traceparent: 00-…

{
  "callId": "0193f5a2-7c1e-7b3a-9f10-2d4c5e6f7a8b",
  "action": "sync-order",
  "runId": "0193f5a2-…", "flowId": "0193f5a1-…", "step": "Sync", "attempt": 1,
  "record": { "type": "orders", "id": "0193f59f-…" },
  "parameters": { "orderId": "A-17" },
  "settings": { "region": "eu", "batch.size": 50 },
  "timeoutMs": 30000,
  "task": { "id": "0193f5a2-9d00-…", "expiresAt": "2026-11-12T18:00:00Z" }
}
```

Answers: `200 {"output": {…}}`; `200 {"error": {"name": "Orders.NotFound", "cause": "…"}}`;
`202` (async only, any body). `task` is present exactly when the action declares `async`. The
module verifies the call as spec p4/02 M1–M13 says, and treats a repeated `Idempotency-Key` as the
same call.

## Annex B — The job call

```http
POST /jobs/nightly-sync HTTP/1.1
Authorization: Bearer <kn-module-call+jwt>
Kn-Access-Token: <principal token>
Idempotency-Key: <job run id>

{ "runId": "…", "job": "nightly-sync", "dueAt": "2026-11-12T03:00:00Z", "attempt": 1,
  "parameters": {}, "settings": { "region": "eu" }, "timeoutMs": 30000 }
```

Answer: `200 {"output": {…}}`. A `4xx` carries a JSON:API error whose first `code` becomes the
run's failure detail.

## Annex C — Completing a task

```http
PATCH /acme/api/module-tasks/0193f5a2-9d00-… HTTP/1.1
Authorization: Bearer <principal token>
Content-Type: application/vnd.api+json

{ "data": { "type": "module-tasks", "id": "0193f5a2-9d00-…",
    "attributes": { "status": "SUCCEEDED", "output": { "rows": 42 } } } }
```

`200` with the row. A heartbeat is `POST /acme/api/module-task-heartbeats` with
`{"data": {"type": "module-task-heartbeats", "relationships": {"task": {"data": {"type":
"module-tasks", "id": "…"}}}}}`, answering `201` with `accessToken`, `accessTokenExpiresAt` and
`taskExpiresAt`.
