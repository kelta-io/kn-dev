# P8.19 — Member flow launches (security): a flow its admin opens to named profiles, run from a record page

> **Status:** ✅ Built ([kelta-io/kn-dev#979](https://github.com/kelta-io/kn-dev/pull/979), merged 2026-12-06). Spec reviewed (Craig, 2026-12-05: "i approve them all": Q1–Q6
> as recommended, §5). Drafted 2026-12-05.
> This is a **security slice**: a caller without `MANAGE_WORKFLOWS` starts a run, which spec p3/03
> R3 refuses today. The launch decision lives in `kn-core/crates/core-authz/` and the run read
> scopes in `core-authz` and `core-api`, listed security paths, and kn-mcp's crates are listed
> whole, so the implementing PR waits for Craig's review. The reviewer bot reads this spec too.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (the trigger type's config
> schema, the `launchable-flows` read, errors, the agent tags, the view conformance fixture),
> `kn-core/` (`core-authz`, `core-api`, `core-flow-runs`, `core-metadata`, the seeded
> `trigger-types` row, the setting), `kn-ui-core/` (the `flow` adapter), `kn-mcp/` (the flow
> tools' catalog), `acceptance/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` at `00540fe92`. It shows the job, not the shape (CLAUDE.md
> rule 2). **Source checked:** kn-dev `9711f6c5f`.

Reference paths: `FEC` = `kelta-worker/src/main/java/io/kelta/worker/controller/FlowExecutionController.java`,
`FAR` = `kelta-worker/src/main/java/io/kelta/worker/service/FlowActorResolver.java`,
`PB` = `kelta-ui/app/src/pages/PageBuilderPage/`.

## 0. Why

A tenant building a quoting app over kn-mcp asked for buttons on a quote's page: **New
version**, **Make primary**, **Recalculate**, **Send quote**. Each runs a flow after the user
confirms. The view language already draws that button: `kn.button` `click` → `invoke` with
adapter `flow` and operation `flow.launch`, which reads the flow, confirms with its
`displayName` and posts `POST /api/flow-runs` (spec p3/12 C13). But the people who press those
buttons are sales reps, not flow admins, and:

- `flows` and `flow-runs` are `MANAGE_WORKFLOWS`-only for read and write
  (`kn-core/metadata/system/collections/flows.json`, `flow-runs.json`). A member's click fails at
  the flow read, before any dialog (p3/12 C13, `kn-ui-core/crates/kn-ui-core/src/controller.rs`
  `flow_read`).
- Spec p3/03 R3 kept member-launchable flows `later` (`core.flows.member-launchable`), and D5
  answers a member's launch with the collection's `403 FORBIDDEN`.
- Giving the reps `MANAGE_WORKFLOWS` would let them read every flow, every run's input and
  output (p3/03 C15) and edit flows. That is the wrong grant.

Today's Kelta did this job with one boolean (finding 1). This slice does it with data that names
who may launch, a guard on the record, a read the confirmation can use, and status only for the
launcher.

## 1. Scope

Inventory rows: `core.flows.member-launchable` (`later` → this slice; its `SCREEN` flow type is
not ported, §4), `mcp.user-automation-tools`.

The slice makes these work:

- **Who may launch is data on the flow.** The `manual` trigger's config gains `launchers`: the
  profiles that may launch the flow, and the record access they need (R1–R4).
- **The launch decides it.** `POST /api/flow-runs` admits a caller without `MANAGE_WORKFLOWS`
  for a launch, never a retry or a test run, when the flow names their profile and they may edit
  (or read) the record (R5–R12).
- **As whom it runs: the caller.** Unchanged from p3/03 C14; the flow's `runAs` never applies to
  a launch (R13).
- **A read the confirmation can use.** `GET /api/launchable-flows` serves the flows the caller
  may launch, with `displayName`, and kn-ui-core's `flow` adapter reads it instead of
  `/api/flows` (R14–R17).
- **Status only.** The launch's answer and a read of the launcher's own run are the projection
  of p3/12 C6 (R18–R20).
- **Agents.** kn-mcp's `describe_flow` and `run_flow` read the same resource, so a member's agent
  launches the same flows, two-sided (R21–R24).

Its cases are `acceptance/automation/tests/member-flow-launch.spec.ts` (`forSlice('p8/19')`).
Not in this slice: a button that hides itself when the caller cannot launch (§5 Q4), a launcher
cancelling their run (§5 Q5), member runs of flows with no record (§5 Q1).

### What today's Kelta does (findings, at `00540fe92`)

1. **One boolean opens a flow to every member.** A launch without `MANAGE_WORKFLOWS` passes when
   the flow is a `SCREEN` flow or its trigger config holds `memberLaunchable: true`
   (FEC:110-123, 544-566). There is no profile or permission list: every user with `API_ACCESS`
   may launch every such flow. The gateway exempts the execute route from its write check
   (`RouteConfigService.java:363-364`).
2. **No record check.** A member's input is not checked against anything, and nothing checks
   that the member may read or edit the record the flow touches (FEC:125-167;
   `.claude/docs/architecture.md:2875-2876`).
3. **The run acts as the caller, nominally.** `FAR:73-100` picks the initiating user over the
   flow's `run_as_user_id`, but the engine runs on the internal tier and the actor is "audit
   identity" only (`FAR:15`; `architecture.md:657`), so a member's flow writes with no
   permission limit. Kelta Next already enforces the actor's permissions in every record tool
   (spec p3/03 C14, p3/06).
4. **Status only for the member.** The launch answers the id and status; `GET
   /executions/{id}` answers a member only for runs they started, with id, flow, status and
   times; steps are `404` (FEC:174-180, 527-581). Retry and cancel need `MANAGE_WORKFLOWS`.
5. **The UI path is a page-builder button.** `runFlow` posts straight to the execute route with
   no read of the flow and no confirmation; `awaitResult` polls the run for up to 60 s and
   toasts a failure (`PB/runtime/executeAction.ts:26-28, 86-147`; `PB/model/pageModel.ts:38-47`).
   Quick actions cannot run a flow (`kelta-ui/app/src/types/quickActions.ts:17-18`); `SCREEN`
   flows have no runtime (only labels in the designer).
6. **No audit, no idempotency, no limit.** A launch writes log lines only; each POST is a new
   run and the button is never disabled while one runs; only the gateway's tenant rate limit
   applies (FEC:113-178; `RateLimitFilter.java:38-60`).

Production (from spec p3/12 §1): 0 of 23 custom pages hold a `runFlow` action. The job is new
demand, from the quoting tenant above, not a port of used behavior.

## 2. Behavior

### Who may launch: the `manual` trigger's `launchers`

| # | Rule | Reference |
|---|---|---|
| R1 | The `manual` trigger type's `configSchema` (`kn-core/metadata/system/records/trigger-types.json`) gains an optional `launchers`: `{profiles, recordAccess}`. `profiles` is an array of 1–50 unique profile names, each `x-kn-ref` `{type: profiles, by: key, scope: tenant, onDelete: restrict}` (as `auth-method-mfa.v1`'s `profiles`), so naming an unknown profile is `400 reference` at its pointer and deleting a named profile is `409 IN_USE` (spec p2/08 G2). `recordAccess` is `edit` (default) or `read`. `additionalProperties: false`. The flow designer's trigger form draws it from the schema with its profile picker, with no code of its own (spec p3/13 C10). | finding 1 |
| R2 | A flow whose trigger config holds `launchers` must also name the trigger's `collection` (spec p3/12 C8): without it the save is `400 required` at `/data/attributes/trigger/config/collection` (§5 Q1). The save rules are `core_metadata` `record_triggers::manual_checks`, which already checks `collection`. | — |
| R3 | `profiles` is stored sorted, so a reordering is no change (as `mfa.profiles`, spec p5/05). Only a writer of `flows` sets it, which needs `MANAGE_WORKFLOWS` today; a flow a delegated request saves or edits is saved inactive (spec p5/01 C12), so an agent never opens a live flow to new launchers on its own. | — |
| R4 | `launchers` is the only member-launch switch. A flow without it is launched by `MANAGE_WORKFLOWS` holders only, as today (spec p3/03 R3). | finding 1 |

### The launch

`POST /api/flow-runs` by a caller **with** `MANAGE_WORKFLOWS` is unchanged (spec p3/03, p3/07
C9, p3/12 C8). A caller **without** it reaches R5–R12 instead of the collection's `403`. The
checks run in this order; the first that fails answers.

| # | Rule | Reference |
|---|---|---|
| R5 | A guest (spec p2/25) is `401`, as on every `flow-runs` path (spec p3/12 D10). | — |
| R6 | A body with `retryOf`, `mode` or `test: true` is `403 FORBIDDEN`, as today: a retry acts as the original run's actor (spec p3/03 C13) and a test run runs an inactive flow (C18), both `MANAGE_WORKFLOWS` jobs. | finding 4 |
| R7 | The flow is launchable by the caller when it exists, is `active`, its trigger type is `manual`, its config holds `launchers`, and the caller's profile is in `launchers.profiles`. Otherwise `403 FORBIDDEN` with no `meta`: an unknown flow id, an inactive flow, a flow of another trigger type and a flow that does not name the caller's profile answer the same, so the refusal says nothing about the flow. The decision reads the flow's current row in the launch's transaction (`FOR SHARE`), never a cache, so a profile removed from `launchers` stops the next launch. | finding 1 |
| R8 | A delegated request (spec p5/01) launches only when both sides allow it: the user side is R7 for the user's profile, and the delegation side holds `MANAGE_WORKFLOWS` (kn-mcp's consented `permissions.delegated.system` does). Otherwise `403 FORBIDDEN`. The run records `actorVia` and every step is decided two-sided (spec p5/01 C21). Spec p5/16 C8's refusals of a delegated retry and test run stay. A connected app's service principal (spec p5/08) is a caller with a profile like any other: R7 decides it. | — |
| R9 | The input is checked as today against the flow's `inputSchema` (spec p3/03 C2). A flow with no `inputSchema` admits only `{}` from a launcher: any other input is `400 inputNotAllowed` at `/data/attributes/input`. The launcher's input cannot carry what the flow's author did not declare. | finding 2 |
| R10 | The launch must name `record` (spec p3/12 C8): without it `400 required` at `/data/relationships/record`. A record of another collection is `400 reference` there, and an unknown record or one the caller cannot read is `404`, one answer for both (p3/12 C8, unchanged). | finding 2 |
| R11 | With `recordAccess: edit`, the caller must also be allowed to update the record: the update admission an empty `PATCH` of it would get (`core_api::records::admit_update`, which `record_tools::principal_record_access` already uses for `update`, spec p6/04 C6: the object grant, owner scope and sharing, as the caller). Refused, it is `403 FORBIDDEN` with `meta.reason` `recordAccess`. With `recordAccess: read`, R10's read is enough. An approval lock (spec p3/11) is not judged here: the run's record writes meet it as any write does. | finding 2 |
| R12 | A launcher's runs that are not final (`QUEUED`, `RUNNING`, `WAITING`) launched by R7 are at most the setting `flows.launch.max-active-per-user` (integer 1–1000, default 10; platform, tier and tenant scope). Past it the launch is `429 FLOW_LAUNCH_LIMIT` with `meta.limit` and no run. The count runs in the launch's transaction under a per-user advisory lock, so two clicks cannot both pass at the limit. `MANAGE_WORKFLOWS` launches are not counted and not limited. | finding 6 |

### As whom it runs

| # | Rule | Reference |
|---|---|---|
| R13 | A launch acts as its caller: `actor` the caller, `actorSource` `CALLER`, `actorVia` the module for a delegated request (spec p3/03 C14, p5/01 C21; `core_flow_runs::hooks::LaunchOrRetry::launch`, unchanged). The flow's `runAs` never applies to a launch, so a launcher never acts as the flow's run-as user, whoever that is. Every record tool runs with the launcher's own permissions (spec p3/06); a write the launcher may not make fails the step as p3/06 fails it. What a flow does that is not a record write (an email, an API call with a tenant credential, a document, a subflow) is the author's choice, opened to the named profiles by R1 (§5 D2). | finding 3 |

### The read the confirmation uses

| # | Rule | Reference |
|---|---|---|
| R14 | **`GET /api/launchable-flows`** and **`GET /api/launchable-flows/{id}`** (JSON:API, `x-kn-caller: member`): the flows the caller may launch now. For a `MANAGE_WORKFLOWS` holder, every active flow; for any other caller, the active `manual` flows whose `launchers.profiles` names their profile (R7's rule, one function). A resource is type `launchable-flows`, id the flow's `flw_` wire id (p10/09), attributes `name`, `displayName` (the flow's, else `name`), `description`, `collection` (the trigger's, or absent) and `inputSchema` (the flow's, or absent), and no relationships, links beyond `self`, or `meta`. Nothing else of the flow is served: not the definition, `runAs`, `launchers`, `trigger` or any version. | p3/12 C13 |
| R15 | The list takes `filter[name][eq]` (one value), `sort` by `name` or `displayName`, and `page[size]` 1–200 with cursor links; any other parameter is `400` at it. An unknown id, or a flow the caller may not launch, is `404 NOT_FOUND` on `/{id}`, one answer. A guest is `401`. A delegated request reads it when R8's two sides hold. Every answer is `Cache-Control: private, no-store`. | — |
| R16 | **The `flow` adapter reads it** (amends spec p3/12 C13). `flow.launch` reads `GET /api/launchable-flows?filter[name][eq]=<flow>&fields[launchable-flows]=displayName` instead of `/api/flows`, then confirms with that `displayName` in `flow-launch-name` and launches with the read's id, as today. An empty page (the caller may not launch it) fails the action `VIEW_ACTION_FAILED` before any dialog or launch, as a refused read does today. A `MANAGE_WORKFLOWS` holder's inactive flow is not in the read, so their click fails at the read too, instead of at the launch's `409 FLOW_INACTIVE`: no run either way. | p3/12 C13 |
| R17 | After the launch's `201` the adapter has the page's sources read again, as the `module` adapter does on `outcome: output` (spec p6/06 C15), so a record timeline (spec p3/12 C6) shows the queued run without a reload. | — |

### What the launcher sees of the run

| # | Rule | Reference |
|---|---|---|
| R18 | **The launch's answer is projected.** To a caller without `MANAGE_WORKFLOWS`, the `201` body is the run as spec p3/12 C6 projects it: `status`, `flowName`, `flowDisplayName`, `trigger` as `{"type"}`, `queuedAt`, `startedAt`, `finishedAt`, the relationships `actor` and `record` with `data` only, `links.self`, no `meta`. `input` is not echoed. `Location` is the run's URL. | finding 4 |
| R19 | **The launcher reads their own run, projected.** `GET /api/flow-runs/{id}` by a caller without `MANAGE_WORKFLOWS` answers that projection when the run's `actor` is the caller, `actorSource` is `CALLER`, it is not `test` and has no `parentRun`; otherwise `404 NOT_FOUND`, the same answer as an unknown id. A delegated read takes R8's two sides. The projection is a third case of the one maker (`core_authz::read_scope`, after p3/12 C6's record scope), not a filter in a handler. `…/{id}/steps`, `…/{id}/signals`, `PATCH` and every list but p3/12 C6's record scope stay `MANAGE_WORKFLOWS`-only; the two related links answer the run's read first (spec p3/03 C15), so another actor's run's steps are its `404`. | finding 4 |
| R20 | The record's readers keep seeing the run on its timeline through p3/12 C6, unchanged: a member's launch on a record is one more run of that record. | p3/12 C6 |

### Agents (kn-mcp)

| # | Rule | Reference |
|---|---|---|
| R21 | kn-mcp's catalog (amends spec p5/16 C10) reads `GET /api/launchable-flows?sort=name&page[size]=200` up to `max-flows` for every caller, instead of `GET /api/flows` for `MANAGE_WORKFLOWS` holders only. `describe_flow` and `run_flow` are listed when that read has at least one flow, their `flow` `enum` its names. `get_flow_run` and `list_flow_runs` stay listed with `MANAGE_WORKFLOWS` only. | p5/16 C10 |
| R22 | `describe_flow` (amends p5/16 C11) answers from the read: `name`, `displayName`, `description`, `collection`, `inputSchema` (the flow's; for a flow without one, a `MANAGE_WORKFLOWS` caller gets the trigger type's run input as today, read from `/api/flows`, and any other caller `{"type": "object", "maxProperties": 0}`, since R9 admits only `{}`). `active`, `trigger.type` and `version` go: a launchable flow is active (and, for a member, manual), and the version is the run's (`flowVersion`). The resource `kn://flows/{name}` follows. | p5/16 C11 |
| R23 | `run_flow` (amends p5/16 C12) is unchanged for a `MANAGE_WORKFLOWS` caller. For any other caller, `record` is required when the flow has a `collection` (R10), and `waitSeconds` polls R19's read; the answer is R18's projection, so an agent learns whether the run succeeded, never its output. | p5/16 C12 |
| R24 | The agent tags (spec p8/04, p8/05 C4): `createFlowRun`'s `gate` becomes `"none"` (the server decides who launches; its description names R5–R12), `getFlowRun`'s becomes `"none"` (R19), and `listLaunchableFlows` and `getLaunchableFlow` are `{expose: tool, tier: read, gate: "none"}`, served by kn-mcp's hand-written flow tools (no toolset). `listFlowRuns` and the rest keep `{system: MANAGE_WORKFLOWS}`. | p8/05 C4 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Who launches is a profile list on the flow, not one boolean.** Today `memberLaunchable: true` opens a flow to every member (finding 1). Here the author names the profiles (R1), so a tenant gives "Send quote" to sales reps and not to support agents. | yes | rule 1: two tenants want different launchers; a boolean cannot say who |
| C2 | **A member launch is about a record they may edit.** Today no record is checked (finding 2). Here a launcher names the record, reads it and, by default, may update it (R10, R11). | yes | A flow is a bundle of the author's effects; the record guard keeps a rep's button to the quotes the rep may change |
| C3 | **The run's writes are the launcher's.** Today the actor was attribution only and the flow wrote with no limit (finding 3). Here p3/06 already decides every record tool as the actor, and R13 keeps `runAs` out of launches. | yes | authorization holds inside flows (p3/03 C14) |
| C4 | **A confirmation from a member-readable read.** Today there is no confirmation (finding 5). p3/12 C13 added one that read `/api/flows`; R14–R16 give it a read members may make, without opening `flows`. | yes | p3/12 D7 left this read to this slice |
| C5 | **An active-run cap per launcher** (R12). Today only the gateway's tenant limit applied (finding 6). | yes | a member's launch spends the tenant's queue, mail and API budgets; the cap bounds one user's share |
| C6 | **No awaited result in the view runtime.** Today `awaitResult` polled for 60 s (finding 5). Here the adapter resolves at `201` (p3/12 C13) and re-reads the page (R17); the timeline shows the status. | yes | p3/12 C13: the action does not wait for the run |
| C7 | `FLOW_NOT_LAUNCHABLE` stays unused (spec p3/03 D5): a caller who may not launch gets `403 FORBIDDEN`, as every refused write does. | no | one refusal shape, no flow-name oracle |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `SCREEN` flows (member-launchable by type) | no screen runtime exists today; only a label in the designer (finding 5). A screen flow is a form; forms are views (p2/29) | `TestFlowDialog.tsx:41`, `FlowToolbar.tsx:37` |
| `memberLaunchable: true` | C1 replaces it with `launchers` | FEC:544-566 |
| `awaitResult` polling in the page runtime | C6 | `executeAction.ts:86-115` |
| A member's `state` override | removed for everyone by p3/03 C2 | FEC:125-131 |

## 5. Decisions and design calls

Product decisions, each the extractor's recommendation, all approved by Craig on 2026-12-05
("i approve them all"):

- **Q1. Must a member-launchable flow be about a record?** **Decided: yes for this slice
  (R2, R10).** Every job asked for (New version, Make primary, Recalculate, Send quote) is a
  record action. Requiring the record gives each launch a guard (R11) and a place where its
  status shows (p3/12 C6). A flow about no record (for example "Rebuild my pipeline report")
  would need R19 alone for status and has no data guard but its input. Lifting R2 later is one
  save check and R10's `required`.
- **Q2. `recordAccess` default `edit`?** **Decided: yes.** Most record buttons change the
  record or act for it ("Send quote"); `read` is there for flows that only produce something from
  it (a document, a notification).
- **Q3. Audit each member launch?** **Decided: no new audit event.** The run row is the
  record: actor, `actorVia`, flow version, record and times, kept for the flow's retention
  (p3/04). Who may launch is a `flows` config change, already in the setup audit trail (p2/19).
  A security audit event per launch would duplicate the run log at click volume.
- **Q4. Hide or disable a button the caller cannot launch?** **Decided: later.** In this
  slice a non-launcher's click fails with the generic action error before any dialog (R16). The
  view author places the button on a page only launchers see, or accepts the error. Doing it well
  means the runtime asking every `flow.launch` of a page at open (one `launchable-flows` read) and
  a disabled state on `kn.button`: a kn-ui-core and view-language change worth its own slice.
- **Q5. May a launcher cancel their own run?** **Decided: no, later.** Today members
  cannot (finding 4), and none of the asked jobs needs it.
- **Q6. Profiles only, or groups too?** **Decided: profiles only.** Profiles are what grants
  are made of (p2/04); a group list would be a second grant model on one flow.

Design calls (open to review):

- **D1. A new read, not the render.** The confirmation could take `displayName` from the view
  render (`GET /api/ui-views/{name}/render`), but the render serves no grant list and no record
  data (`view-render.v1`), is shared by every caller of a view, and would not serve kn-mcp.
  `launchable-flows` is one rule (R7) behind the UI, the agents and the launch, as
  `GET /api/module-actions` lists the direct actions a caller may call (spec p5/16 C3).
- **D2. What R1 opens.** `launchers` lets the named profiles cause the flow's non-record effects
  (an email from the tenant's mailbox, a call to an approved API with a tenant credential, a
  generated document) that they could not cause directly. That is the point: the author bundles
  a bounded job and gives it to them. The record writes stay the launcher's (R13), the input is
  only what the author declared (R9), the record is one they may edit (R11), and the count is
  capped (R12). A flow's author already holds `MANAGE_WORKFLOWS`; a delegated author cannot make
  the change live (R3).
- **D3. Residuals.** A launcher learns a flow's `name`, `displayName`, `description` and
  `inputSchema` (R14): the author writes these for the people they open the flow to. A run's
  outcome (`SUCCEEDED` or `FAILED`) can depend on steps over data the launcher cannot see, one bit
  per run, as p3/12 D5 already accepts for record readers.
- **D4. One refusal for "not yours".** R7 folds inactive and unknown into `403 FORBIDDEN`, and
  R15 into `404`, so a launcher cannot probe flow names or ids.
- **D5. A member's launch is not closed by the launch hooks' reads** (implementer's call). Spec
  p2/24 §1 closes a create whose hooks read a collection the caller cannot read; the launch
  hooks read `flows`, `event-types` and `users`, so every member's create would be closed. The
  member's `flow-runs` admission keeps creates open: R5–R12 refuse at the access hook, with one
  `403`, before any of those hooks read, and what they read of a launchable flow is what R14
  serves the caller already.

## 6. Test map

### Black-box (`acceptance/automation/tests/member-flow-launch.spec.ts`, `forSlice('p8/19')`)

The suite seeds two profiles (`Sales Rep`, `Support Agent`), a collection `quotes` both read and
only `Sales Rep` edits, a manual flow `send-quote` on `quotes` with `launchers.profiles:
["Sales Rep"]` and an `inputSchema`, and signs in one user of each (PATs).

| Rule | Test |
|---|---|
| R1, R3 | `› launchers names profiles by name, sorted, and an unknown one is 400 reference` |
| R1 | `› a profile a flow's launchers names cannot be deleted (409 IN_USE)` |
| R2 | `› launchers without a collection is 400 required` |
| R7, R13, R18 | `› a sales rep launches send-quote on a quote and gets the projected run, acting as themself` |
| R7, C7 | `› a support agent's launch is 403 FORBIDDEN with no meta` |
| R7, D4 | `› an inactive, unknown or record-triggered flow answers the same 403` |
| R7 | `› removing the profile from launchers stops the next launch` |
| R6 | `› a launcher's retry or test run is 403` |
| R9 | `› input outside the schema is 400 at its pointer, and a flow without a schema admits only {}` |
| R10 | `› a launcher must name a record; another collection's is 400 reference, an unreadable one 404` |
| R11, Q2 | `› recordAccess edit refuses a quote the rep can read but not edit; read admits it` |
| R12 | `› a launcher past flows.launch.max-active-per-user gets 429 FLOW_LAUNCH_LIMIT and no run` |
| R13 | `› a record write the launcher may not make fails the step, though the flow's runAs could` |
| R14, R15 | `› launchable-flows lists exactly the caller's flows with the five attributes and nothing else` |
| R15 | `› a flow the caller may not launch is 404 by id and absent by name` |
| R19 | `› a launcher reads their own run projected; another user's run is 404` |
| R19 | `› a launcher still cannot read steps, signals or the run list` |
| R20 | `› the quote's readers see the launched run on its timeline` |
| R8, R21–R23 | `› (kn-mcp) a sales rep's agent sees describe_flow and run_flow with send-quote only, and run_flow answers the projected run` |
| R8 | `› (kn-mcp) a support agent's catalog has no flow tools` |

### Internal

| Rule | Test | Where |
|---|---|---|
| R1–R3 | `core_metadata::record_triggers::tests::{launchers_need_a_collection, launchers_profiles_are_sorted}`; `kn_core::wiring::tests::every_seeded_record_validates_against_its_served_schema` (the new `configSchema`) | kn-core |
| R5–R12 | `kn_core::authz_it::flow_launch::{a_guest_is_401, retry_and_test_stay_admin, not_a_launcher_is_one_403, launch_reads_the_flow_row_not_a_cache, input_without_schema_is_empty_only, record_required_and_guarded, record_access_edit_uses_the_update_decision, the_active_cap_holds_under_two_launches, admins_are_unchanged}` | kn-core |
| R7, R14 | `core_authz::flow_launch::tests::one_rule_for_launch_and_read` (the launch and the read call the same function) | kn-core |
| R8 | `kn_core::authz_it::delegated::{a_delegated_member_launch_needs_both_sides, a_delegated_member_run_records_actor_via}` | kn-core |
| R13 | `kn_core::authz_it::flow_launch::a_member_launch_never_takes_run_as`; `core_authz::run_identity::actor_columns_are_written_only_by_the_engine` (unchanged scan) | kn-core |
| R14, R15 | `kn_core::authz_it::launchable_flows::{serves_five_attributes, unknown_and_not_launchable_are_one_404, parameters_are_closed, no_store}`; the route-table snapshot | kn-core |
| R16 | `controller::tests::flow_launch_reads_launchable_flows`, `…::an_empty_launchable_read_fails_before_the_dialog`; fixture `kn-protocol/ui/conformance/render/actions/invoke-flow.json` updated | kn-ui-core |
| R17 | `controller::tests::flow_launch_rereads_sources_after_201` | kn-ui-core |
| R18, R19 | `kn_core::authz_it::run_record_scope::{a_member_launch_answer_is_projected, own_run_by_id_is_projected, another_actors_run_is_404, steps_and_signals_stay_admin}` | kn-core |
| R21–R23 | `kn_mcp::automation::tests::{flow_tools_follow_launchable_flows, member_run_flow_schema_names_the_record}`, `kn_mcp::automation_tools::tests::{run_flow_needs_record_for_a_member, wait_polls_the_projected_read}` | kn-mcp |
| R24 | the agent-parity lint and `routes::tests::agent_tier_matches_the_contract` | kn-protocol, kn-core |

## 7. Contracts touched

- `kn-core/metadata/system/records/trigger-types.json`: the `manual` row's `configSchema` gains
  `launchers` (R1); its `description` names it.
- A new `kn-protocol/openapi/core/launchable-flows.yaml`: `GET /api/launchable-flows`, `GET
  /api/launchable-flows/{id}` (R14, R15), `x-kn-caller: member`, with the resource schema
  `kn-protocol/schemas/flows/launchable-flow.v1.schema.json`.
- `kn-protocol/openapi/core/flow-runs.yaml`: `createFlowRun` (R5–R12, the projected `201`) and
  `getFlowRun` (R19): descriptions, `x-kn-caller` `admin` → `member`, and the `x-kn-agent` gates
  (R24).
- `kn-protocol/errors.yaml`: `FLOW_LAUNCH_LIMIT` (429); the constraint `inputNotAllowed` (R9);
  `meta.reason` `recordAccess` on `403 FORBIDDEN` (R11).
- Settings: `flows.launch.max-active-per-user` (R12) in `setting-definitions.json`.
- `kn-protocol/ui/conformance/render/actions/invoke-flow.json` (R16, R17).
- kn-mcp's package: no manifest change (its delegated `MANAGE_WORKFLOWS` already covers R8);
  `kn-protocol/generated/agent-tools.json` and `agent-surface.json` regenerate.
- `.github/security-paths.yaml`: no new entry; the new code is in `core-authz`, `core-api` and
  kn-mcp, already listed. The implementer adds an entry if the launch decision lands elsewhere.

## 8. Docs to update

`kn-core/docs/flows.md` (member launches, `launchers`, the projected answers),
`kn-core/docs/authorization.md` (the launch decision and the third read case of the one maker),
`kn-core/CLAUDE.md` (the package map row), `kn-ui-core/CLAUDE.md` (the `flow` adapter's read),
kn-mcp's `CLAUDE.md` / docs (the catalog read), `inventory/features.yaml`
(`core.flows.member-launchable` → `planned: slice p8/19`, then built), specs p3/03 (R3, D5), p3/12
(C13, D7) and p5/16 (C10–C12) with an "amended by p8/19" note, `specs/p8/README.md` and this
status line.
