# P8.39 — Task notices below the root

> **Status:** 🟡 Spec reviewed (2026-12-28). Q1–Q3 decided by Craig, each as
> recommended (§5). Not built.
> **Security slice:** it lets a module action run for a node below the root, and touches listed
> paths (`kn-notify/`, `core-modules`, `core-authz`, `kn-db`'s `org_tree.rs`), so the PR waits for Craig's review
> (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-core/` (`core-modules`, `core-flow-runs`,
> `core-authz`), `kn-notify/` (`notifications/`), `kn-sdk-rust/` (`kn-db`), `kn-protocol/` (§7),
> `kn/` (tests), `acceptance/`. One PR · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session.
> **Reference:** none needed. This slice repairs [p8/25](25-record-notes-and-composer.md) R19 and
> amends [p9/06](../p9/06-async-and-module-surfaces.md) R20, R43 and C14.
> **Source checked:** kn-dev `main` at `a265e407c`, on 2026-12-28. §0 says what was run and what was
> only read.

**Depends on:** p8/25, p8/27, p9/06, p10/13 (all built).

## 0. Why now

p8/25 R19 promises that a person is told when a task is assigned to them. On a tenant with an org
tree it does not work, for three separate reasons:

| # | Defect | Effect | Evidence |
|---|---|---|---|
| D1 | A flow run below the root may not call any module action (p9/06 R20), and the notice is one: `kn-notify.notify`. | A task on a record that sits under a node sends nothing. The run ends `FAILED` with `Flow.ModuleTaskAtNode`. | Run on a tenant copy at `119dfe1fe`; `core-flow-runs/src/engine.rs` (the `MODULE_TASK_AT_NODE` branch) |
| D2 | The action answers `{id, locale, deliveries, replayed}`; its catalog row allows only `{id, deliveries}`. | At the root the notice **arrives**, then the run ends `FAILED`: `the output fails the tool's outputSchema (additionalProperties at '/locale')`. | Run on the same copy; `notifications/mod.rs` `Answer::to_json`; `package/records/flow-tools.json` |
| D3 | The notice's link stores the record's bare UUID; the record API takes only typed ids (p10/09). | The notice should open "Record not found". | Read in `notifications/mod.rs` `route_params`; `GET` of a record by its UUID answers `404`, `meta.reason` `bareUuid`. The click itself was not tried. |

**D1's rule is stricter than its reason.** R20 blocks module tasks below the root because "a module
task is sent with the install's principal token, which holds a root assignment". That is true of an
installed module. It is not true of a **native** action, one that a platform service in this repo
serves: `core-modules/src/actions.rs` `native` sends no principal token at all (p4/07 C14–C17), so
the call carries no authority over the tenant's records. p9/06 Q4 said to open this "when a module
needs [it], in its own slice". This is that slice.

**Why the tests missed all three.** `acceptance/api/tests/record-entries/notify.spec.ts` assigns a
task and polls only the inbox. It never reads the run (D2), names no node (D1) and never opens the
notice (D3). Two tests that p9/06's test map names for R20 and R43,
`module_task_at_a_node_fails_before_the_call` and `root_task_claims_carry_the_runs_binding`, are not
in the code.

## 1. Scope

Inventory row: `notify.in-app-notifications`.

After this slice a task assigned on a record at any node tells the assignee, the notice opens the
record, and the run ends `SUCCEEDED`. Any other flow that calls `kn-notify.notify` gains the same.
Every installed module's action, and every native action that does not opt in, stays root-only.

## 2. Behavior to keep

### A. A native action may opt in to runs below the root

| # | Rule | From |
|---|---|---|
| R1 | A manifest action gains `tree`: `root-only` (the default) or `reach`, the words module routes use. `reach` says: this action may be called by a flow run at any node, and it limits what it does to that node. | p9/06 R44 |
| R2 | `reach` is accepted only on a `runtime: native` action of a distribution module. On any other action, and in every fetched or registered module version, it is `INVALID_MANIFEST` at `/actions/<n>/tree`. | p9/06 R44 |
| R3 | A `kind: module` task in a run below the root is called only when its action is `reach`. Otherwise the run ends with `Flow.ModuleTaskAtNode` before the call, not catchable, as today. | p9/06 R20 |
| R4 | A task's signed call names the run's node and assignment: `caller.nid` and `caller.aid`, at the root too. p9/06 R43 requires this, and today both are always absent. Below the root, a run with no actor, node or assignment fails as R3 does: the call is never sent without its node. | p9/06 R43 |
| R5 | Still no principal token on a native call. Direct calls, jobs, deliveries and ports stay at the root, whatever `tree` says. | p4/07 C14–C17; p9/06 R49 |

### B. The notice at a node

| # | Rule | From |
|---|---|---|
| R6 | `kn-notify.notify` is `reach`. `kn-notify.email` stays `root-only` (Q2). | — |
| R7 | The action reads the node from the verified assertion, never from the body or parameters. The delivery rows and the events name that node, and the brand and From name are that node's. A root run's notice is the root's, as today. | p9/08 R19, R20 |
| R8 | Below the root, the recipient must be an active user with an active assignment **on the run's line**: one that reaches the run's node, or one at a node below it (Q1). Anyone else answers `Notify.Invalid`, `unknown at /recipient`: the answer for a user who does not exist, so a node cannot probe for people elsewhere in the tree. A root run keeps today's rule: any active user. | p9/03 |
| R9 | "Reaches" is p8/25's check (`core-authz/src/record_entries.rs` `REACH`), extra assigned nodes, their expiry and suspended nodes included. It moves to `kn-db` and both callers use it; kn-notify does not copy the SQL. | p8/25 R8 |
| R10 | Preferences, channel switches, caps, idempotency (`flow:<visitId>`) and the secret-variable refusal do not change. The flow cap stays one per tenant, so all nodes share it. | p10/13 R28, R51 |

### C. An honest run

| # | Rule | From |
|---|---|---|
| R11 | The action answers exactly the output p10/13 R27 fixes, `{id, deliveries}`. `locale` and `replayed` stay in the stored idempotency answer, the REST resource and the port's output, whose schemas declare them. | p10/13 R27 |
| R12 | Every answer the action can give fits its catalog row. One test builds each delivery status and skip reason, first answer and replay, and checks it against the packaged `outputSchema`, so the two cannot drift again. | — |

### D. A link that opens

| # | Rule | From |
|---|---|---|
| R13 | A record route's `id` is the typed id the sender gave, in the inbox row and in the push payload. The stored record linkage stays a UUID. | p10/09 |
| R14 | The REST send and the port's `notify` take a typed id for `record.id` too. A bare UUID is still accepted there, but it names no prefix, so that notice is sent with no `route` instead of with a link that opens nothing. | p10/13 R25 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | p9/06 R20 and C14 narrow from "no module task below the root" to "none that is not `reach`". | yes: a notify step works at a node | R20's reason does not hold for a native action (§0). |
| C2 | Root runs that notified and then failed now succeed. | yes: run status | D2. Old runs keep their status. |
| C3 | A notice about a record named by bare UUID has no link. | yes | It opens nothing today. |

## 4. Not built

| What | Why |
|---|---|
| Module tasks below the root for installed modules | They do carry the principal token. It needs a delegated token per task (p9/06 Q4). |
| Resending notices that failed before this slice | Nothing runs in production; the tasks themselves are in My tasks. |
| Due-date reminders | p8/25 R19 left them out. |
| Hiding the task's title from an assignee who cannot read the record | See Q1. The assignment flow is data: a tenant may edit it or turn it off. |

## 5. Open questions

**Q1. May a run at a node notify people whose only assignment is below that node?** Example: a flow
on a company's record tells one of its employees. They may not be able to open the company's record,
but they would see the notice's text, which can include a task's title. The flow's author works at
the root and chose that text. **Recommendation: yes** (R8 as written), since telling people further
down is a common reason to notify. The stricter choice is to allow only people who reach the run's
node, which makes those flows fail. ✅ **Decided as recommended** (Craig, 2026-12-28): yes.

**Q2. Should `kn-notify.email` open below the root in this slice too?** It has the same block and
carries no token either, but it takes any address, so R8's recipient check cannot apply.
**Recommendation: no.** `notify` already sends mail to users through their email channel. Open
`email` later, once someone decides which addresses a node may write to. ✅ **Decided as
recommended** (Craig, 2026-12-28): `email` stays `root-only`.

**Q3. Should a run fail when the recipient is off the run's line?** An admin at the root can assign
a task on one company's record to a person who belongs only to another. **Recommendation: yes**,
fail with `Notify.Invalid`. That person cannot open the task, so a visible failure is right; a
silent skip would hide the mistake. ✅ **Decided as recommended** (Craig, 2026-12-28): the run fails.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `core_modules::manifest::tests::{action_tree_defaults_to_root_only, reach_needs_a_native_distribution_action}` | kn-core unit |
| R3 | `records_it::flow_runs::module_task_at_a_node_fails_before_the_call` (p9/06's missing test: the recording module receives nothing), `…::a_reach_action_is_called_at_a_node` | kn-core DB |
| R4, R5 | `authz_it::module_installs::action_calls::root_task_claims_carry_the_runs_binding` (p9/06's missing test), `…::a_node_task_claims_its_node_and_no_principal_token`, `…::a_node_task_without_its_binding_is_not_sent` | kn-core DB |
| R6, R7 | `notifications::ops::tests::{the_action_stores_the_assertions_node, a_node_in_the_parameters_is_refused}` | kn-notify DB |
| R8, R9 | `kn_db::org_tree::tests::reach_matrix` (own, above, below, sibling, extra node, expired, suspended); `notifications::ops::tests::{recipient_on_the_line, a_sibling_reads_as_unknown}` | kn-sdk-rust, kn-notify DB |
| R10 | `notifications::ops::tests::a_retried_visit_at_a_node_sends_once` | kn-notify DB |
| R11, R12 | `notifications::ops::tests::every_action_answer_fits_the_catalog_row` | kn-notify unit |
| R13, R14 | `notifications::tests::{the_link_keeps_the_typed_id, a_bare_uuid_has_no_link}` | kn-notify unit |
| R3–R13, C2 | `kn/tests/notify.rs › a_flow_notify_step_succeeds_at_the_root_and_at_a_node` | all-in-one DB |
| D1–D3, C1, C2 | `acceptance/org-tree/tests/task-notices.spec.ts`: "a task on a record under a node tells its assignee", "the notice's link opens the record", "an assignee in a sibling node gets nothing and the run fails", "the assignment run succeeds" | Kelta Next suite |
| D2, D3 | `acceptance/api/tests/record-entries/notify.spec.ts`: the existing case also asserts that the run is `SUCCEEDED` and that a `GET` of the link's record answers `200` | Kelta Next suite |
| C3 | `acceptance/api/tests/record-entries/notify.spec.ts › a send that names a bare UUID has no link` | Kelta Next suite |

## 7. Contracts touched

- `kn-protocol/schemas/module/manifest.v2.schema.json`: `action.tree` (R1).
- `kn-protocol/modules/kn-notify/kn-module.json`: `tree: reach` on `notify`, the next minor version;
  the generated copies follow. `flow-tools.json` keeps its `outputSchema` (R11).
- `kn-protocol/schemas/modules/module-call-assertion.v1.schema.json`: the description of `nid` and
  `aid` for a task's call (R4). No new member.
- `kn-protocol/schemas/notify/notification.v1.schema.json`: `record.id` takes a typed id or a UUID
  (R14); the port's v4 input follows by reference.
- `kn-protocol/schemas/flows/flow-run-error.v1.schema.json`: the text of `Flow.ModuleTaskAtNode`.

No new endpoint, event, setting or migration.

## 8. Docs to update

- p9/06: R20, C14 and Q4 point here; R43 records that the claims are now sent; the test map's two
  missing tests exist.
- p8/25 "as built": R19 works at every node. p10/13 R27: `notify` is `reach`; R25's record id.
- `kn-notify/CLAUDE.md` (the action's node, recipient rule and answer); `kn-core/CLAUDE.md`
  (an action's `tree`).
- `.github/security-paths.yaml` if the shared reach check lands in a new file.
- The inventory row `notify.in-app-notifications`, this status line and the p8 README row.
