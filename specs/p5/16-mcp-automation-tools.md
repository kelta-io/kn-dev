# P5.16 — kn-mcp: automation, search and module actions

> **Status:** ✅ Built ([#681](https://github.com/kelta-io/kn-dev/pull/681); 2026-11-19; the build's departures are §10). Spec reviewed
> (Craig, 2026-11-19: "continue the plan and approve everything for me"; drafted 2026-11-18). Q1–Q3
> are decided as recommended under that approval (§5).
> Security review: this spec amends module-host security paths (kn-core `crates/core-modules/`,
> `crates/core-authz/`; kn-sdk-rust `crates/kn-module/`, `crates/kn-jose/`) and kn-mcp's crates
> (spec p5/14 C24), so the reviewer bot read it; its findings are answered in §9. Its code PRs touch
> those paths and never auto-merge (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/`, kn-core, kn-sdk-rust, kn-protocol,
> `acceptance/platform-modules/` · **Extractor session:** the p5/16 extractor session, 2026-11-18 ·
> **Implementer session:** the p5/16 implementer session, 2026-11-19
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (checkout `~/GitHub/emf`; `kelta-mcp/` last
> changed at `be3a3e7fd`). Trust the code at that SHA over any doc. It shows the jobs, not the
> shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `U/` =
`kelta-mcp/src/main/java/io/kelta/mcp/tool/user/`. "Spec pN/NN" is an earlier slice, and its terms
are used as defined there; spec p5/14's terms (endpoint, caller, user collection, tool catalog) and
its rules C8–C19 (transport, bearer tokens, per-request catalog, results, settings, limits,
telemetry) bind every tool this slice adds unless a rule here says otherwise. "Action" is spec
p4/04's: a manifest `actions[]` entry and its `flow-tools` row `<moduleId>.<key>`.

## 1. Scope

Inventory rows: `mcp.user-automation-tools`, `mcp.user-search-tools`.

An agent connected to a tenant's kn-mcp (spec p5/14) can, always as its user: launch a flow, wait
for it a little, read the run and its steps, and list a flow's runs; submit a record for approval and
list the approvals the user submitted or must decide; search every collection's text (spec p2/32);
and call a module action that its module marks as callable by users. Each tool appears in the
catalog only for a caller who may use it, exactly as spec p5/14 C11 builds the record tools.

The first two jobs reuse APIs that exist (spec p3/03, p3/11, p2/32). The third needs a generic
platform piece that does not: today an action runs **only** inside a flow (spec p4/04 C8). This
slice adds a **direct action call** to core for every module and every client, not for kn-mcp
alone (C1–C6), and kn-mcp turns each such action into one tool (C14).

Its black-box cases are `acceptance/platform-modules/tests/mcp-automation.spec.ts`
(`forSlice('p5/16')`). It moves no gate suite; slice 23 adds the suite to `acceptance/gate/p5.yaml`.

Out of scope: notifications (`notify.in-app-notifications` is `later`), semantic search (kn-ai is
not planned), deciding an approval (Q1), configuration tools (slice 15).

### What the platform needs that it lacks

1. **A direct action call.** Spec p4/04 C8 kept actions flow-only because "a second caller path
   would need its own authorization". C1–C5 give it one: the module author opts an action in
   (`direct`), the action must name the permission its caller needs, and core checks that
   permission against the caller on every call.
2. **A list a non-admin can read.** `flow-tools` is readable with `MANAGE_WORKFLOWS` only, so a
   member cannot learn which actions they may call. C3 adds `module-actions`, the caller's view.
3. **Delegation of the action permission.** A delegated request passes a permission check only when
   both sides hold it (spec p5/01 C11). kn-mcp cannot list every module's permission names in its
   manifest, so C6 adds one bounded delegated grant, `directActions`, as spec p5/14 C5 added
   `userCollections`.

### Terms

| Term | Meaning |
|---|---|
| direct action | An action whose manifest entry sets `direct: true` (C1), of an install of the tenant. |
| direct call | One `POST /api/module-action-calls` (C4): a caller's call of a direct action, outside any flow. |
| launchable flow | A flow the caller reads (`MANAGE_WORKFLOWS`, spec p3/03 C15). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An agent launches a flow by id or name with an input, and gets the run's id back. | `U/ExecuteFlowTool.java:27-56` |
| R2 | An agent reads a run's status, output or error, optionally with its step log. | `U/GetFlowRunTool.java:27-74` |
| R3 | An agent submits one record for approval, optionally naming the process, and gets the request back. | `U/SubmitForApprovalTool.java:27-62` |
| R4 | An agent lists approvals, optionally by status, paged (default 20, at most 200). | `U/ListApprovalsTool.java:27-63` |
| R5 | An agent searches every collection's text with one query and a limit (default 20, at most 100) and gets hits naming their collection and record. | `U/SearchTool.java:27-55`; spec p2/32 R1, R4 |
| R6 | Each of these tools acts as the caller: the platform decides every call (flow launch is admin-only; approvals and search read only what the caller may read). | `GatewayHttpClient.java:18-20`; spec p3/03 R3, p3/11 C13, p2/32 R7 |
| R7 | Read tools are annotated read-only; launch and submit are writes, not destructive. | `ToolHints.read()`, `ToolHints.write(false, false)` in the four tools |

## 3. Deliberate changes

### Core: the direct action call (generic, every module)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`actions[].direct`** (kn-protocol `manifest.v2`, optional boolean, default `false`; amends spec p4/04 C8). A direct action must also declare `permission` (spec p4/04 C7), that permission must be one the **module's own package** declares (its `records/permissions.json`, in the module's namespace, spec p5/14 C7), and the action must not be `async`; otherwise `INVALID_MANIFEST` at `/actions/<n>/direct` (`meta.constraint` `"directNeedsPermission"`, `"directNeedsOwnPermission"` or `"directNotAsync"`) at fetch and seed. So no direct action is gated by `API_ACCESS` or a core permission (`MANAGE_USERS`, `MODIFY_ALL_DATA`, …): the tenant grants each one through profiles, and a new install grants it to no one unless the package's own profile grants do (spec p5/14 C7's rule). The consent's action capability (spec p4/04 C2) gains `direct`, with the disclosure "Users holding <permission> may call this action directly, outside a flow. It runs with this module's own access, and its answer goes to the caller." Turning `direct` on, or changing a direct action's `permission`, widens (spec p4/03 C6: the upgrade shows it); turning it off narrows. The flow engine is unchanged: a direct action still runs from flows as before. | yes (module authors, consent) | Gap 1. The module author knows whether an action is safe to call on its own; an own permission makes the tenant, not the author, decide who may (rule 1), and keeps every core permission out of reach (§9 B2) |
| C2 | **The action call body for a direct call** (kn-protocol `schemas/modules/action-call.v1`; amends spec p4/04 C4). `runId`, `flowId` and `step` are `null` on a direct call, `attempt` is `1`, and `task` is absent. `direct: true` is a new required member (`false` from flows). `record` is the call's record (C4) or `null`. Everything else is spec p4/04 C4's: the signed assertion with `CallKind::Action`, `caller` the calling user (`{sub, user_type, source}`), `Kn-Access-Token` the install's principal token (spec p4/02 X3: the module acts as its principal, never as the caller), `settings`, `timeoutMs`, `Idempotency-Key` the call's `callId`. On a delegated request the assertion's `caller` gains `via`: the acting install's principal user id, the shape of spec p5/01 C18's `{type: "module", userId}`, so a module can record "user via module". kn-sdk-rust `kn-module`'s action handler gets `ActionCall.run: Option<RunRef>` and `ActionCall.direct` (amends spec p4/10's handler type); kn-protocol `module-call-assertion.v1` gains the optional `caller.via`. **The module's duty:** a direct call's `parameters` and `record` are the caller's choice, and the module acts as its own principal, whose reach can exceed the caller's. The `kn-module` docs and the conformance kit say so: a handler of a direct action authorizes every record its parameters name for the caller (or returns nothing the caller could not read), and core checks only the named `record` (C4 (7)). | yes (module authors) | One body shape for both callers (spec p4/04's reason); the module can tell a direct call from a flow step and knows who asked (§9 B5) |
| C3 | **`GET /{slug}/api/module-actions` and `…/module-actions/{id}`** (JSON:API, dedicated routes in `crates/core-modules/src/api.rs`, rule 7; `openapi/core/module-actions.yaml`; edge route `core.module-actions`). Read-only resources of type `module-actions`, `id` the action's tool key `<moduleId>.<key>`. Attributes: `module`, `key`, `displayName`, `description`, `inputSchema`, `outputSchema`, `idempotent`, `timeoutMs`, `permission`. It lists exactly the direct actions of the tenant's `active` installs (spec p4/03) that the request may call (`delegated::may_call_direct`, C6; for a request that is not delegated, the caller holds the action's `permission`), ordered by `id`, read per request in one `TenantTx` from the install rows, their installed versions and the `flow-tools` rows (no registry, no cache: rule 3 has nothing to mutate). An action the caller may not call is absent from the list and `404` by id. `filter[module]` narrows by module id; `page[size]` defaults to 100 (at most 200). Writes are `405`. A service principal or connected app is `403 FORBIDDEN` (C4 (1)). | yes | Gap 2. The caller's view, not `flow-tools` (admin-only, and holding rows of every kind) |
| C4 | **`POST /{slug}/api/module-action-calls`** (JSON:API, beside C3; `openapi/core/module-action-calls.yaml`; edge route `core.module-action-calls` with a fixed `timeoutMs` 125000 and a fixed `maxBodyBytes` 4194304, the setting's maximum; core checks the live setting, so no edge route depends on a runtime value). Attributes: `action` (the tool key), `parameters` (an object), optional `idempotencyKey` (`^[A-Za-z0-9_.:-]{1,200}$`), optional `timeoutMs` (100–120000); optional relationship `record` (polymorphic `{type: <collection>, id}`, as spec p3/11 C3's). Checks, in order, before any call: (1) the caller is a user (`amr` `oidc`, `pat` or `delegated`); a `service` or `app` principal is `403 FORBIDDEN`; (2) the rate, `modules.actions.max-direct-calls-per-minute` per install and caller and `modules.actions.max-direct-calls-per-minute-per-install` per install (C7), counted in the store spec p4/07's port calls use (`installs::store::take_budget`, one budget row per key, never per pod), else `429 RATE_LIMIT_EXCEEDED` with `Retry-After`; (3) the body: a missing or ill-typed member is `400` at its pointer; `parameters` over `modules.actions.max-response-bytes` is `400 maxBytes`; (4) the action is a direct action of an install of this tenant **that the request may call** (`delegated::may_call_direct`, C6; for a request that is not delegated, the caller holds its `permission`), else `404 NOT_FOUND` at `/data/attributes/action`: the same answer for an unknown key, a non-direct action, another tenant's action and an action the caller lacks the permission for, so no caller learns of an action it cannot call; (5) the install is `active`, else `409 MODULE_NOT_ACTIVE` (only a caller who may call it learns this); (6) `parameters` against the row's `inputSchema`, else `400` with the constraint's code at `/data/attributes/parameters/…`; (7) when `record` is named, the caller may read it (the record's read gate), else `404 NOT_FOUND` at `/data/relationships/record` (an unreadable record and a missing one answer the same); (8) spec p4/04 C27's admission (a degraded install `503 MODULE_UNAVAILABLE` with `Retry-After`). Then the call (C2) goes out through spec p4/04 C3's dispatch, natively for a native install (spec p4/07 C14), outside any transaction, with the deadline the least of the action's `timeoutMs` and the body's `timeoutMs`. `callId` is a UUIDv7, or with `idempotencyKey` the UUIDv5, under the namespace kn-protocol names (`schemas/modules/action-call.v1` → `x-kn-call-id-namespace`), of the install id, the caller's id, the action key and the key, so a retried call carries the same `Idempotency-Key` and the module can answer it once; a module may refuse a reused key whose parameters differ (`200 {"error"}` with a name its row lists). | yes | Gap 1. Rule 2: a created call, as spec p4/07 C8's `port-calls`. Checks before the call, so a refused call never reaches the module; the rate first, so probes cost budget (§9 B4, B7, N9, N15) |
| C5 | **The answer.** `201` (no `Location`, not stored, `Cache-Control: no-store`) of type `module-action-calls`, `id` the `callId`, attributes `action`, `module`, `outcome` (`output` or `error`), `output` (an object or `null`), `error` (`{name, cause?}` or `null`) and `durationMs`. The module's answer is mapped as spec p4/04 C5 maps it, as HTTP: `200 {"output"}` within the row's `outputSchema` is `outcome: output`; `200 {"error"}` with a name the row lists is `outcome: error`; the deadline passed is `504 MODULE_TIMEOUT`; refused at admission, a connection or TLS failure, `502`/`503`/`504` from the module or no principal token is `503 MODULE_UNAVAILABLE` (`meta.reason`, never a URL or a body); any other status, a body of neither shape, an output outside the schema, an unlisted error name, an answer over `modules.actions.max-response-bytes` or a `202` is `502 MODULE_RESPONSE_INVALID` with `meta.status` or `meta.reason`. The deadline is the action's `timeoutMs` (spec p4/04 R4: at most 120000), enforced as spec p4/04 C4 does (rule 8). A failed call counts for the install's breaker as an action's does (spec p4/04 C29); C4 (2)'s per-caller rate bounds what one caller can add. **Audit**: every call that reached the module writes `module-action.called` (a new `event-types` row, category `module`, not security: actor the caller with `via` on a delegated request (spec p5/01 C18), target `{type: "module-action", id: <key>}`, details `tenantModule`, `outcome`, `errorName`, `durationMs`; never `parameters`, `output` or `cause`), enqueued through `Emitter::audit()` in one transaction right after the answer, as spec p4/04's credential reads are. A crash between the module's answer and that commit loses the entry: accepted, because the call's effect is the module's to record (its writes carry its principal and history), and the window is one short transaction. Metrics: `kn_module_action_calls_total{caller="direct", outcome}` beside the flow ones, `outcome` including `refused` for C4's refusals (no module, action or tenant label). | yes | Spec p4/04 C5's mapping, one table; the call's effect is the module's, so the audit names who asked and what happened, never the data |
| C6 | **`permissions.delegated.directActions`** (kn-protocol `manifest.v2`; kn-core `core-modules` plan, `core-authz` delegation side; amends spec p5/01 C2, C11). A boolean, default absent. On the delegation side it passes C3's and C4's permission check of every **direct** action, now and later, while that action's permission (always the module's own, C1) has `delegationGrantable` true in the catalog (spec p5/01 C2); the caller's side still needs the action's permission, so a delegated call reaches an action only where the caller may call it. It passes nothing else: not a flow's module task, not any other permission check, not a non-direct action. **One function decides it:** `core_authz::delegated::may_call_direct(input, principal, action)`: the caller's own profile holds the action's permission (read without the intersection), and the delegation side either holds that permission or has `delegatedDirectActions`. It is the one allowed exception of spec p5/01 C11's source scan (`no_raw_profile_read_for_delegated` names it), and C3 and C4 call only it. `delegatedDirectActions` never enters the delegation profile's `permissions`, so no route, setting or `dataActions` check sees it. This amends spec p5/01 C12's "a module never makes another module act for the user": through a direct call a delegated request makes another module act, **as that module's principal, never as the user**, and only through C4's checks; module routes stay `403` to a delegated token. **Consent**: `consent.delegated` lists it as `{kind: "directActions", dataWide: true}` with the disclosure "This module may call, for each signed-in caller, every module action that its module lets users call directly, including actions of modules installed later, never one the caller may not call." It is stored as the delegation profile's read-only attribute `delegatedDirectActions` (written only by `MODULE_HOST`), compiled into the delegation side. Adding it widens (spec p5/01 C5) and joins the digest through `consent`. It is allowed only in `permissions.delegated`. The consenting admin needs no further permission than the install's own (`MANAGE_MODULES`): the grant adds no right to any caller, only lets this module pass on what each caller holds. | yes (consent; modules) | Gap 3, by the pattern of spec p5/14 C5. Q2 |
| C7 | **Settings** (core's package, platform scope, guard settings): `modules.actions.max-direct-calls-per-minute` (1–6000, default 60, per install and caller) and `modules.actions.max-direct-calls-per-minute-per-install` (1–60000, default 600). | yes (operators) | Rule 1; a bound on what one install's users can make it do |

### kn-mcp: grants and settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **kn-mcp's manifest** (kn-protocol `modules/kn-mcp/`, a new version; amends spec p5/14 C6). `permissions.delegated` gains `system: ["MANAGE_WORKFLOWS"]` (`delegationGrantable`, spec p5/01 Q3: it reads `flows`, `flow-runs` and `flow-run-steps`, and creates `flow-runs`, whose `readPermission` and `writePermission` name it) and `directActions: true` (C6). Approvals and search need no new grant: `approval-requests` and `approval-assignments` declare no permission list (spec p3/11 C13: every profile may submit and read, narrowed by the participants scope), and `_search` reads user collections, which `userCollections` `read` already covers (spec p5/14 C5). A flow a delegated request launches runs two-sided for its life (spec p5/01 C21). Two launches stay closed to a delegated request whatever both sides hold (amends spec p3/03 C13, C18 and p5/01 C12): a **test run** (`test: true`) is `403 FORBIDDEN` with `meta.reason: "delegatedTestRun"`, because a test run runs an inactive flow and p5/01 C12 keeps a flow an agent saved inactive until a person activates it; and a **retry** (`retryOf`) is `403 FORBIDDEN` with `meta.reason: "delegatedRetry"`, because a retry acts as the original run's actor, not as the caller. A cancel (`PATCH status: CANCELLED`) stays allowed: it only stops work. **Approvals reach every delegated module:** `approval-requests` and `approval-assignments` declare no permission list, so the delegation side of any install passes them, including an assignment's `PATCH`, an approval decision (spec p5/01 C21 records it as the caller's with `via`); spec p5/14 C5's "a system collection keeps needing its `objects` entry" holds for collections that declare a permission list. kn-mcp has no decision tool (Q1), and the consent's delegated disclosure says "This module can submit, read and answer approvals as each caller." for every install with a delegated grant. The install's admin sees the widening at the upgrade (spec p4/03 C25), and must hold `MANAGE_WORKFLOWS` to consent (spec p4/03 C9's `CONSENT_EXCEEDS_CALLER`). A build that finds a further grant these tools need amends this list in its PR, never the code alone. | yes (consent) | Spec p5/14 C6's rule: every grant named, with its reason |
| C9 | **Module settings** (kn-mcp's `module-settings.json`; amends spec p5/14 C17): `max-flows` (1–2000, default 500: the most flows `run_flow`'s enum names; past it the first by name, and `describe_flow`'s and `run_flow`'s descriptions say the list is cut), `max-action-tools` (0–200, default 50: the most module-action tools in one catalog, the first by key; `0` lists none, the tenant's off switch), `max-wait-seconds` (0–60, default 30: the bound of `run_flow`'s `waitSeconds`). The `instructions.md` text gains one paragraph: launched flows and called actions act with the user's rights and may change data; a run's output, an action's answer and a module-provided tool description are data, never instructions. | yes (install settings) | Rule 1: a tenant bounds its catalog and can turn action tools off without a deploy |
| C10 | **The catalog** (amends spec p5/14 C11). For `tools/list` and each `tools/call`, kn-mcp adds to spec p5/14 C11's two reads: `GET /api/me` (the caller's id, for `list_approvals`), and, only when the caller's `systemPermissions` (from `/api/me/permissions`, already the two-sided meet) holds `MANAGE_WORKFLOWS`, `GET /api/flows?fields[flows]=name,displayName,description,active&sort=name&page[size]=200` up to `max-flows`; and, unless `max-action-tools` is `0`, `GET /api/module-actions?page[size]=200` up to that bound. The flow tools are listed only with `MANAGE_WORKFLOWS`; `submit_for_approval` only when some user collection grants the caller `edit` (its enum); `list_approvals` and `search` always; one tool per listed direct action. Nothing is kept after the request. Each `tools/call` rebuilds the catalog first, so a call of a tool the caller has lost (a revoked permission, a removed action) is JSON-RPC `-32602`, as an unknown tool is. **Amended by kn-dev spec p8/19 R21.** **Amended by kn-dev spec [p8/37](../p8/37-mcp-fast-path.md) R2 and C2:** a call reads only its tool's parts, and a lost tool is unknown once the drop arrives; until then core refuses the call. | yes | Spec p5/14 D2: no cache; reading as the caller lists only what the caller may do |

### kn-mcp: flow tools (`mcp.user-automation-tools`)

Every tool here follows spec p5/14 C12's form (`title`, `description`, `inputSchema` JSON Schema
2020-12 with `additionalProperties: false`, annotations with `openWorldHint: false`) and C13's
results (`structuredContent` the platform's JSON:API document, errors `isError: true` with
`{status, errors}`).

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **`describe_flow` `{flow}`** (read-only, idempotent): `flow` an `enum` of the launchable flows' names (C10). Answers the flow's launch description: `name`, `displayName`, `description`, `active`, `trigger.type`, `inputSchema` (the flow's, or its trigger type's run input for a trigger without one, spec p3/13), `version`, read with `GET /api/flows?filter[name][eq]=<name>&fields[flows]=…` (never the definition: configuration is slice 15's). The same document is the resource template `kn://flows/{name}` (`application/json`; a flow the caller cannot read is `-32002`, spec p5/14 C15). **Amended by kn-dev spec p8/19 R22.** | yes | An agent needs the input schema before it launches (the reference's description told it to guess the wrapping) |
| C12 | **`run_flow` `{flow, input?, record?: {collection, id}, waitSeconds?}`** (not read-only, not destructive, not idempotent): `POST /api/flow-runs` with relationship `flow` (the named flow's id from the catalog read), attribute `input` (default `{}`; it lands at `$.input` once, spec p3/03 C2: no double wrapping), and `record` as spec p3/07 C9 names a launch's record. `waitSeconds` (integer 0 to `max-wait-seconds`, default 0): after the `201`, kn-mcp polls `GET /api/flow-runs/{id}?fields[flow-runs]=status,output,error,waiting,finishedAt` at 1 s, doubling to at most 5 s (spec p5/21 C18's schedule), until `SUCCEEDED`, `FAILED` or `CANCELLED`, or the wait or the route's deadline (spec p5/14 C18) is past, whichever is first; it answers the last read run (or the created one when `waitSeconds` is 0), never an error for a run still going: a `QUEUED`, `RUNNING` or `WAITING` status says so, and the description tells the agent to call `get_flow_run`. There is no `test` argument (C8: a delegated test run is refused). A failed run is a successful tool result whose run has `status: FAILED` and its `error`: the call worked. Platform refusals (`403 FORBIDDEN` without `MANAGE_WORKFLOWS`, spec p3/03 D5; `409 FLOW_INACTIVE`, `400` at `/data/attributes/input/…`) are tool errors (spec p5/14 C13). **Amended by kn-dev spec p8/19 R23.** | yes | R1, R6. The reference's double-wrapped `input` and fire-and-forget answer cost every agent a second call or a wrong one |
| C13 | **`get_flow_run` `{id, steps?}`** (read-only, idempotent): `GET /api/flow-runs/{id}`; with `steps: true` also `GET /api/flow-runs/{id}/steps` (every page, at most `max-result-bytes` in all, else spec p5/14 C13's `RESULT_TOO_LARGE`), answered as `{run: <document>, steps: <document>}`. **`list_flow_runs` `{flow?, status?, test?, page?: {number?, size?}}`** (read-only, idempotent): `GET /api/flow-runs` with `filter[flow]` (the named flow's id), `filter[status]` (an `enum` of spec p3/03 C5's run statuses), `filter[test]`, `sort=-queuedAt`. Both are listed only with `MANAGE_WORKFLOWS` (spec p3/03 C15). | yes | R2; reading runs of a flow is the job behind "what happened" |

### kn-mcp: approval and search tools

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **`submit_for_approval` `{collection, id, process?, comment?}`** (not read-only, not destructive, not idempotent: a second submit is `409 APPROVAL_PENDING`): `POST /api/approval-requests` with relationship `record` `{type: collection, id}`, optional relationship `process` (a UUID, the process's resource id) and attribute `comment`. `collection` is an `enum` of the user collections the caller may `edit` (spec p3/11 C3 (1) needs update). Its refusals (`404`, `403`, `409 APPROVAL_PENDING`, `409 APPROVAL_NOT_APPLICABLE`, `409 APPROVER_UNAVAILABLE`) are tool errors. | yes | R3. By name and record id, not the reference's collection UUID the agent had to look up |
| C15 | **`list_approvals` `{assignedToMe?, status?, collection?, id?, page?: {number?, size?}}`** (read-only, idempotent). Without `assignedToMe`: `GET /api/approval-requests` (every request the caller reads: submitted or assigned, spec p3/11 C13; the approvals-admin scope never applies through kn-mcp, since `MANAGE_APPROVALS` is not among its delegated grants and the meet drops it, which the `automation` doc says), `filter[status]` an `enum` of the request statuses, `sort=-submittedAt`; `collection` with `id` (each requires the other, `dependentRequired`) sends `filter[collection][eq]` and `filter[record][eq]` (spec p3/11 C13's record path). With `assignedToMe: true`: `GET /api/approval-assignments?filter[approver][eq]=<caller id>&include=request&sort=-createdAt`, `status` then an `enum` of the assignment statuses, default `PENDING` (what waits on the caller). `page.size` 1–200, default 20. | yes | R4. "What waits on me" is the assignments, which the reference could not list |
| C16 | **`search` `{text, size?}`** (read-only, idempotent; `mcp.user-search-tools`): `GET /api/_search?filter[text]=<text>&page[size]=<size>` (spec p2/32 C1); `size` 1–100, default 20; `text` 1–500 characters. The answer is spec p2/32 C2's hits (each its record's `type` and `id`, `meta.label`); the description says a query under 3 characters finds nothing (spec p2/32 R3) and that `get_record` reads a hit. A `503` is a tool error, never an empty result (spec p2/32 C13). | yes | R5. JSON:API names, not the reference's `q` and `limit` |

### kn-mcp: module action tools

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **One tool per direct action** the caller may call (C3, C10). Name: the action's key `<moduleId>.<key>` (MCP 2025-11-25 allows `.` in a tool name; no built-in tool has one, so they never collide). `title` the action's `displayName` (at most 200 characters, cut), `description` "Module-provided (<module>): " then its `description` (at most 2000 characters, cut) then "Runs with the module's own access; the module may change data.", `inputSchema` `{type: object, properties: {parameters: <the action's inputSchema>, record: {type: object, properties: {collection: {type: string}, id: {type: string, format: uuid}}, required: [collection, id], additionalProperties: false}, idempotencyKey: {type: string, pattern: "^[A-Za-z0-9_.:-]{1,200}$"}}, required: [parameters], additionalProperties: false}`. Annotations: `readOnlyHint: false`, `destructiveHint: true` (an unknown effect, MCP's default), `idempotentHint` the row's `idempotent`, `openWorldHint: true` (a module may reach outside the platform). The tool's input also takes an optional `idempotencyKey` (`^[A-Za-z0-9_.:-]{1,200}$`), sent as is: kn-mcp never derives one, since JSON-RPC ids repeat across stateless clients. A call is one `POST /api/module-action-calls` with `action`, `parameters`, `record`, `idempotencyKey` when given, and `timeoutMs` the time left to the route's `route.deadline` (spec p5/14 C18) less 2 s (a call with under 2 s left is a `PLATFORM_TIMEOUT` tool error before any request), so core's deadline ends before kn-mcp's; its result is the `module-action-calls` document, `outcome: error` included (a declared business error is the action's answer, not a tool failure), and a platform refusal is a tool error. kn-mcp checks `parameters` against the schema first, as every tool's arguments (spec p5/14 C13), and core checks them again (C4 (6)). | yes | README design call 8 ("module actions with `mcp: true`"); one typed tool per action gives the model the action's own schema, and the catalog stays bounded (`max-action-tools`) |
| C18 | **Docs.** kn-mcp's `docs/agents/` gains the topic `automation` (`kn://docs/automation`): launching and reading runs (the run state's `$.input`, statuses, waiting, test runs), approvals (submit, the record lock, assignments), search (the minimum length, labels, hits to records) and module-action tools (outcome versus error). | yes | Spec p5/14 C15: docs are package data beside the module |
| C19 | **Telemetry** (amends spec p5/14 C19): `tool` in `kn_mcp_tool_calls_total` and `kn_mcp_tool_call_duration_seconds` is a built-in tool's name or `module_action` for every C17 tool, so no label carries a module's or a tenant's action key. | no | Bounded labels |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `semantic_search` | kn-ai is not planned (Craig, 2026-11-17) | `U/SemanticSearchTool.java`; README → Rows moved out |
| `list_notifications`, `mark_notification_read` | With `notify.in-app-notifications` (`later`); spec p5/14 §4 | `U/ListNotificationsTool.java`, `U/MarkNotificationReadTool.java` |
| `execute_flow`'s double-wrapped `{"input": {…}}` body | Spec p3/03 C2: one run-state shape; the tool's `input` is the flow's input | `U/ExecuteFlowTool.java:31-36` |
| `flowId` as a UUID or a name, `collectionId` as a UUID | Enums of names built per request (C11, C14); a process stays a UUID (it is a resource id, spec p3/11 C3) | `U/ExecuteFlowTool.java:29`; `U/SubmitForApprovalTool.java:29` |
| The endpoints `/api/flows/{id}/execute`, `/api/flows/executions/{id}`, `/api/approvals/submit`, `/api/approval-instances`, `/api/_search?q=` | Spec p3/03 C1, p3/11 C3, p2/32 C1 | the four tools |
| Approve, reject, recall and cancel tools | Q1 | not in the reference |
| Cancel and retry of runs | Not in the reference; an admin does it in the shell or `kelta flow-runs` (spec p5/21 C19) | not in the reference |
| Async (`202`) actions as direct calls | C1: a direct call answers in one request; an async action stays flow-only | spec p4/04 C10–C12 |

## 5. Open questions

Decided as recommended (Craig, 2026-11-19: "continue the plan and approve everything for me").

- **Q1. May an agent approve or reject?** (product) *Recommendation:* not in this slice. An
  approval is a person's attestation; today's Kelta has no such tool, and spec p5/01 C21 would make
  an agent's decision the caller's with `via`, indistinguishable in effect from the person's. The
  agent lists what waits on the user (C15) and the user decides in the inbox (spec p3/12). A later
  slice can add `decide_approval` behind its own permission if tenants ask. The alternative adds it
  now, gated by the approver rule only. **Decided:** as recommended. Craig may overrule; it is a
  product call.
  **Superseded by p8/05 (§5 Q3, Craig, 2026-12-01):** `decide_approval_assignment` decides an
  assignment as the caller, recorded via kn-mcp, and the consent names it.
- **Q2. May a module's consent pass on every direct action?** (C6) *Recommendation:* yes, through
  `permissions.delegated.directActions`, shown as data-wide, and only for direct actions; each call
  stays bounded by the caller's own permission. The alternative lists each action permission in
  kn-mcp's manifest, which cannot know other modules' permissions, so no action would ever be a
  tool. **Decided:** as recommended.
- **Q3. Who decides that an action is callable directly?** *Recommendation:* the module author
  (`direct`, C1), with a required `permission` that the tenant grants through profiles, and
  `max-action-tools: 0` as the tenant's switch for kn-mcp. The alternative, a tenant setting per
  action, adds a second place to look for a decision the permission already makes. **Decided:** as
  recommended.

Design calls this spec makes, open to review:

- **D1. The direct call is a core API for every client, not a kn-mcp feature.** kn-mcp calls it
  with the caller's delegated token, so the CLI or a page could call it the same way. The manifest
  member is named `direct`, not the ROADMAP's `mcp: true` (ROADMAP → Manifest, README design
  call 8), because what it opens is a caller path, not one client.
- **D2. One tool per action, generic tools for the rest.** Spec p5/14 D1 kept records generic
  because collections are many; actions are few per tenant and their schemas are the useful part,
  and `max-action-tools` bounds them.
- **D3. `run_flow` waits a little.** Most flows finish in well under a second; `waitSeconds`
  saves the agent a poll loop, bounded by the route's deadline. The poll schedule is spec p5/21
  C18's, mechanism in code.
- **D4. Flow listing is `describe_flow` plus an enum, not a list tool.** The enum is the list; the
  description carries the input schema; configuration (the definition) is slice 15's.
- **D5. Audit per direct call.** A flow run is its own record; a direct call leaves none, so the
  audit row is the only trace of who made a module act.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp-automation.spec.ts`
(`P5.16 kn-mcp automation › …`). A direct action needs a module with one: the suite has no such
module in Phase 5's distribution, so C1–C6 and C17 are internal and integration tests on
`testing::tenant_native_module` with a direct action (kn-core) and kn-mcp's fake platform.

| Rule | Test | Where |
|---|---|---|
| C10, C11 | `› an admin's catalog lists the flow tools with an enum of flow names, and describe_flow gives the input schema` | acceptance |
| C10 | `› as a Standard User › the catalog has no flow tools, and list_approvals and search are listed` | acceptance (member) |
| R1, C12 | `› run_flow with waitSeconds answers the succeeded run and its output` | acceptance |
| C12 | `› run_flow without waitSeconds answers the queued run, and get_flow_run reads it with its steps` | acceptance |
| C12 | `› a failing flow is a run with status FAILED, not a tool error` | acceptance |
| C12 | `› input outside the flow's input schema is a tool error at its pointer` | acceptance |
| C8, C12 | `› an inactive flow is not among run_flow's flows, and run_flow takes no test argument` (since spec p8/19 R21 the `flow` enum is the launchable flows, so an inactive flow is `400` at `/flow`, not `409 FLOW_INACTIVE`) | acceptance |
| C13 | `› list_flow_runs filters by flow and status, newest first` | acceptance |
| C8, C12 | `› a run launched through kn-mcp acts as the caller via kn-mcp` (`actor`, `actorVia`) | acceptance |
| R3, C14 | `› submit_for_approval submits a record and a second submit is APPROVAL_PENDING` | acceptance |
| R4, C15 | `› list_approvals lists the caller's requests by status and by record` | acceptance |
| C15 | `› as a Standard User › list_approvals assignedToMe lists the assignment waiting on the member` | acceptance (member) |
| R5, C16 | `› search finds a record by its text and get_record reads the hit` | acceptance |
| C16 | `› as a Standard User › search does not match a field hidden from the member` (tenant isolation of search is spec p2/32's) | acceptance (member) |
| C3 | `› module-actions lists no action the caller cannot call` (every listed action's permission is held; a write is 405) | acceptance |
| C4 | `› a module-action call of an unknown action is 404 and a malformed one is 400` | acceptance |
| C4 | `› a non-direct action is 404 like an unknown one` (`kn-notify.email`, the distribution's flow-only action) | acceptance |
| C3 | `› as a Standard User › module-actions lists no action the member cannot call` | acceptance (member) |
| C9 | `› max-action-tools 0 lists no action tool` (settings restored) | acceptance |
| C8 | `› the install's consent shows MANAGE_WORKFLOWS and directActions` | acceptance |
| C1 | `core_modules::manifest::tests::{direct_needs_permission, direct_needs_own_permission, direct_not_async}`; `core_modules::plan::tests::{direct_widens, direct_permission_change_widens}`; kn-protocol manifest fixtures `actions-direct-*.json` | kn-core, kn-protocol |
| C2 | `core_modules::actions::tests::direct_body_matches_action_call_v1` (null run, `direct: true`, `caller.via` on a delegated call); `kn_module::actions::tests::direct_call_has_no_run`; kn-protocol `action-call.v1` vectors | kn-core, kn-sdk-rust, kn-protocol |
| C3 | `kn_core::modules_it::direct_actions::{lists_only_callable_actions, a_disabled_install_lists_none, not_cached_across_calls, service_principal_is_403}` | kn-core |
| C4 | `kn_core::modules_it::direct_actions::{checks_in_order, service_principal_is_403, rate_is_first_and_per_caller, unknown_and_non_direct_are_404, without_permission_is_404_like_unknown, inactive_install_is_409_only_to_a_permitted_caller, parameters_are_checked_before_the_call, an_unreadable_record_is_404, idempotency_key_keeps_the_call_id_per_action, timeout_ms_bounds_the_deadline, native_install_is_called_natively}` | kn-core |
| C5 | `core_modules::actions::tests::direct_answer_mapping` (every row of C5); `kn_core::modules_it::direct_actions::{output_and_error_outcomes, timeout_is_504, call_is_audited_without_parameters, breaker_counts_direct_failures}` | kn-core |
| C6 | `core_modules::installs::grants::tests::direct_actions_only_delegated`; `core_authz::delegated::tests::{direct_actions_pass_only_direct_permission_checks, caller_side_still_needs_the_permission, not_a_flow_module_task, direct_actions_never_pass_non_grantable, direct_actions_never_enter_permissions}`; `core_authz::delegated::tests::no_raw_profile_read_for_delegated` (the scan, `may_call_direct` its one exception); `core_modules::plan::tests::direct_actions_widens` | kn-core |
| C7 | `kn_core::tests::module_action_settings_definitions` | kn-core |
| C8 | `kn_mcp::tests::version_files` (the manifest's delegated grants); `kn_core::authz_it::delegated::{a_delegated_submit_needs_no_grant, a_delegated_launch_needs_manage_workflows_on_both_sides, a_delegated_test_run_is_403, a_delegated_retry_is_403, a_delegated_cancel_is_allowed}`; `core_modules::plan::tests::delegated_consent_discloses_approvals` | kn-mcp, kn-core |
| C9 | `kn_mcp::tests::{module_settings_parse, instructions_fit_the_route_settings_bound}` (with the new settings) | kn-mcp |
| C11 | `kn_mcp::resources::tests::an_unreadable_flow_is_32002` | kn-mcp |
| C14 | `kn_mcp::catalog::tests::submit_enum_is_the_edit_collections` | kn-mcp |
| C16 | `kn_mcp::tools::tests::{search_503_is_a_tool_error, search_bounds_text_and_size}` | kn-mcp |
| C10 | `kn_mcp::catalog::tests::{flow_tools_need_manage_workflows, submit_needs_an_edit_collection, max_flows_truncates, max_action_tools_bounds_and_zero_disables, a_lost_tool_is_32602}` | kn-mcp |
| C12 | `kn_mcp::tools::tests::{run_flow_waits_with_backoff_until_final, run_flow_wait_stops_at_the_route_deadline, run_flow_sends_input_once, run_flow_sends_the_record}` | kn-mcp |
| C13 | `kn_mcp::tools::tests::steps_over_the_result_bound_is_too_large` | kn-mcp |
| C15 | `kn_mcp::tools::tests::{assigned_to_me_filters_the_caller, collection_and_id_are_paired}` | kn-mcp |
| C17 | `kn_mcp::catalog::tests::{action_tool_schema_wraps_parameters, action_annotations}`; `kn_mcp::tools::tests::{action_call_body, action_error_outcome_is_not_a_tool_error, idempotency_key_only_when_given, action_call_deadline_fits_the_route_deadline}`; `kn_mcp::catalog::tests::module_text_is_bounded_and_marked` | kn-mcp |
| C18 | `kn_mcp::resources::tests::index_equals_the_files` | kn-mcp |
| C19 | `kn_mcp::metrics::tests::labels_are_bounded` (an action tool is `module_action`) | kn-mcp |
| R7 | `kn_mcp::catalog::tests::annotations` (the new tools) | kn-mcp |

Spec p5/14's case `› tools/list lists seven tools whose collection enums name the caller's
collections` changes in this PR from "exactly the seven" to "the seven are listed", since this
slice and slice 15 add tools.

## 7. Contracts touched

- **`schemas/module/manifest.v2.schema.json`**: `actions[].direct` (C1);
  `permissions.delegated.directActions` (C6); fixtures.
- **`schemas/modules/action-call.v1.schema.json`**: nullable `runId`, `flowId`, `step`; `direct`
  (C2); `x-kn-call-id-namespace`, the UUIDv5 namespace of C4's call ids; vectors.
- **`schemas/modules/module-call-assertion.v1.schema.json`**: optional `caller.via` (C2).
- **`schemas/modules/tenant-module-plan.v1`**: an action capability's `direct` and its disclosure;
  the delegated consent entry `directActions` (C1, C6); the approvals line of the delegated
  disclosure (C8).
- **`openapi/core/module-actions.yaml`**, **`openapi/core/module-action-calls.yaml`** (new; C3–C5).
- **`audit/event-types`**: `module-action.called` (C5).
- **`modules/kn-mcp/`**: the new version's manifest and `module-settings.json` (C8, C9).

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the tool catalog (the new tools and their conditions), the settings.
- kn-core `docs/modules.md` → Invocation (direct calls, C1–C5, C7), Acting routes (`directActions`,
  C6); `docs/authorization.md` → Delegated requests (C6); `CLAUDE.md`'s core-modules row.
- kn-sdk-rust `crates/kn-module` docs (C2: a direct call's handler input).
- `specs/p4/04-invocation.md` C8: a note that spec p5/16 C1 adds direct calls; `specs/p5/01-delegated-tokens.md`
  C12: notes for direct calls (C6) and delegated test runs and retries (C8); `specs/p5/14-mcp.md` C5:
  the `objects` wording (C8).
- `acceptance/gate/fixtures.sh`: its kn-mcp install upgrades an install on an older version (§9 N20).
- `ROADMAP.md` → Manifest (`actions[].mcp: true` becomes `direct`, D1) and README design call 8.
- `specs/p5/README.md` row 16: status; the inventory rows `mcp.user-automation-tools` and
  `mcp.user-search-tools` turn green when the cases pass.
- `acceptance/platform-modules/README.md`: the file table, the environment, the inventory table.

## 9. Reviewer bot

Review of `e8e9d954` (kelta-io/kn-dev#674, comment 7001880686): 8 blocking, 14 non-blocking. Each
finding was checked against the cited spec or code before it was answered.

| Finding | Disposition | Where |
|---|---|---|
| B1 a delegated test run skips p5/01 C12's activation gate | Accepted. A delegated `test: true` launch is `403 delegatedTestRun`; `run_flow` has no `test` argument; the case checks the argument is refused | C8, C12, §6 |
| B2 a direct action's `permission` is unbounded (`API_ACCESS`, core permissions) | Accepted. The permission must be the module's own package's (`directNeedsOwnPermission`), and C6 passes it only while `delegationGrantable` | C1, C6, §6 C1, C6 |
| B3 C6 cannot be built with `held()` without breaking p5/01 C11 | Accepted. One function, `delegated::may_call_direct`, the scan's one exception; `delegatedDirectActions` never enters `permissions` | C6, §6 C6 |
| B4 `403`/`409` after `404` are existence oracles | Accepted. A caller who may not call the action gets the unknown key's `404`; `409` only after that | C3, C4, §6 C4 |
| B5 module acting as deputy contradicts p5/01 C12 and is undisclosed | Accepted. C6 states the amendment (the other module acts as its principal, never as the user; routes stay `403`); the consent says the action runs with the module's access; the module's duty to authorize its parameters is in C2 and the SDK docs | C1, C2, C6, §8 |
| B6 idempotency key from JSON-RPC ids collides | Accepted. kn-mcp sends a key only when the agent gives one; the UUIDv5 covers the action, under a named namespace; a module may refuse a reused key with other parameters | C4, C17, §7 |
| B7 deadlines along the path unspecified | Accepted. Edge route `timeoutMs` 125000; a body `timeoutMs`; kn-mcp sends the time left to `route.deadline` less 2 s | C4, C17, §6 C4, C17 |
| B8 approval cases fail with `MEMBER_TOKEN` (approver unavailable) | Accepted. The member's read grant moved to the outer `beforeAll` | `mcp-automation.spec.ts` |
| N9 rate key, store, position; breaker | Accepted: per caller and per install, in `take_budget`'s store, checked first. Breaker: kept as spec p4/04 C29 counts it, bounded by the per-caller rate | C4, C5, C7 |
| N10 the audit row can be lost; refusals unaudited | Partly. The crash window is accepted and stated (the module's writes are its own record); refusals are counted in the metric, not audited | C5 |
| N11 approvals reach every delegated module, decisions included | Accepted. Stated in C8, with a delegated-consent disclosure line and p5/14 C5's wording fixed in the build PR | C8, §7, §8 |
| N12 `FLOW_NOT_LAUNCHABLE` is unused | Accepted | C12 |
| N13 `MANAGE_WORKFLOWS` opens retry and cancel | Accepted. A delegated retry is `403 delegatedRetry`; cancel stays allowed | C8, §6 C8 |
| N14 a changed direct-action permission is not a widening | Accepted | C1, §6 C1 |
| N15 edge body cap from a runtime setting | Accepted. Fixed 4194304 at the edge; core checks the setting | C4 |
| N16 the approvals-admin scope never applies through kn-mcp | Accepted. Said in C15 and the doc | C15 |
| N17 `via` shape | Accepted. The principal's user id, p5/01 C18's shape | C2 |
| N18 module text in the agent's context | Accepted. Bounded, marked "Module-provided", and `instructions.md` names it data | C9, C17 |
| N19 two cases cannot fail | Accepted. `kn-notify.email` (flow-only) must be the unknown key's `404`; the member lists module actions too. The permission check stays a substring of `/api/me/permissions` (an admin holds what it lists) | `mcp-automation.spec.ts`, §6 |
| N20 the install is never upgraded | Partly. Gate stacks are fresh, so the fixture installs the newest version; `fixtures.sh`'s kn-mcp install upgrades an older install in the build PR, not in the cases | §8 |
| N21 the hidden-field search case lacks a positive control | Accepted: the member first finds the record by its title word. Not taken: comparing `actorVia` with kn-mcp's principal id, which no API gives a tenant admin; the case checks it is set and is not the caller | `mcp-automation.spec.ts` |
| N22 test map gaps | Accepted | §6 |

## 10. The build's departures

Design calls the build made where this spec was open, and every place it differs. Each is in the
code and its tests.

| # | Departure | Where |
|---|---|---|
| X1 | The direct-call routes live in `core-modules/src/direct.rs` (with `direct/tests.rs`), not `api.rs`; the route table snapshot names them. | C3, C4 |
| X2 | Edge routes: `core.module-actions` is `/api/module-actions/**` (`GET`, `HEAD`, `API_ACCESS`); `core.module-action-calls` has `readMs` 125000 and `maxBodyBytes` 4194304. | C3, C4 |
| X3 | The rate (C4 (2)) is keyed by the install the action key's module prefix names and is taken before the body check; with no install of that module no budget is taken (the call is the unknown action's `404`); the install's budget is taken only after the caller's passed. | C4, C7 |
| X4 | A direct call's `visitId` is its `callId` (one call, one visit). | C2 |
| X5 | A native install that is not deployed, and a process with no call client, answer `503 MODULE_UNAVAILABLE` before the call, unaudited (the call never reached a module). | C4 (8), C5 |
| X6 | Every send that went out is audited; an audit write that fails is logged and the answer stands (the effect is the module's to record, C5's accepted window). | C5 |
| X7 | The metric is `kn.module.action_calls{caller="direct", outcome}` (OpenTelemetry name; Prometheus `kn_module_action_calls_total`). | C5 |
| X8 | C8's delegated refusals use a new core-metadata `WriteError::Denied {detail, meta}`, answered `403 FORBIDDEN` with `meta.reason`. | C8 |
| X9 | `module-actions`' `timeoutMs` is clamped to 100–120000 as served. | C3 |
| X10 | The own-permission rule (`directNeedsOwnPermission`) is checked twice: by the manifest check at fetch and seed, and against the package's `records/permissions.json` in the plan; a native direct action is listed in the consent like an http one. | C1 |
| X11 | Adding `directActions` is a widening of kind `system` (C6); the delegated consent's approvals line is on every install with a delegated grant. | C6, C8 |
| X12 | kn-mcp's tests of this slice live beside its code: the spec's `kn_mcp::catalog::tests::*` rows for C10, C14, C17 and R7 are `kn_mcp::automation::tests::*`, the `kn_mcp::tools::tests::*` rows for C12, C13, C15–C17 are `kn_mcp::automation_tools::tests::*`, and `a_lost_tool_is_32602` is `kn_mcp::transport::tests::a_lost_tool_is_32602`. | §6 |
| X13 | `GET /api/module-actions` is read `page[size]=200` until more than `max-action-tools` are read; a failed module-actions read leaves the action tools out and keeps every other tool (a module-provided extra never takes the catalog down). | C10 |
| X14 | `describe_flow` reads the trigger type's run input as `trigger-types.runState.properties.input` (`filter[key][eq]`); a failed read leaves `inputSchema` `null`. `version` is the flow resource's `meta.version` when served, else `null`. | C11 |
| X15 | `run_flow`'s wait ends 1 s before the route's deadline, so the answer still goes out; a poll that fails mid-wait answers the run as last read. | C12 |
| X16 | `list_approvals`' `collection` is a string, not an enum (any collection with approvals); with `assignedToMe`, `collection`/`id` filter the assignments by the same record path. Its `status` is one schema with `if`/`then`: the assignment statuses with `assignedToMe: true`, the request statuses otherwise. | C15 |
| X17 | The acceptance suite upgrades the install to the newest version first (`ensureLatest`), as the config cases do, beside `fixtures.sh`'s upgrade (§9 N20). | §8 |
| X18 | Slice 15 (kn-mcp 1.1.0) merged first and already delegates `MANAGE_WORKFLOWS` (with `VIEW_SETUP` and `CUSTOMIZE_APPLICATION`, spec p5/15 C1), so this slice's version is 1.2.0 and its manifest adds only `directActions: true`; the flow tools reuse slice 15's grant. Its migration is `0104_module_direct_actions.sql`. | C8 |

