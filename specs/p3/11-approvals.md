# P3.11 — Approvals: processes, requests, decisions and the record lock

> **Status:** ⚪ Draft (2026-11-08). Security slice: its code adds a platform writer purpose and a
> change source to the record write pipeline, a lock check to that pipeline, and a pending
> approver's read to owner scope (CLAUDE.md rule 10, kn-core authz paths). Reviewer bot: pending.
> **Repos:** kn-core (the `approval-processes` config type and its validator, the
> `approval-requests` and `approval-assignments` collections and their actions, the lock check,
> `PlatformWriter::APPROVALS`, the `APPROVAL` change source, the owner-scope widening, the
> `approval.submit` tool, the seeded setup view), kn-protocol (the three resource schemas, the
> tool's schemas, the history resource's `approvalRequest`, the error codes, as spec text until
> Craig approves), kn-dev (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner
> session, 2026-11-08 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`. kn-core paths are at
`origin/main` `098d126` (v0.35.1). Terms of specs p3/01–06 (tool, run, actor, run identity, record
entry, error name, flow access) and of the p2 specs (`TenantTx`, Cedar bundle, field security,
owner scope, `PlatformWriter`, system-maintained field, config type, natural key, `x-kn-ref`,
formula, record event, history) are used as defined there. [`README.md`](README.md)'s design calls
6, 7 and 8 apply.

## 1. Scope

Inventory rows: `core.approvals.processes`, `core.approvals.runtime`

An approval routes a record to people who decide on it. A tenant admin defines a process for a
collection: which records it accepts, the ordered steps, who approves each step, and what the
record gets on submit, approval, rejection and recall (usually a status field). A user submits a
record; the record is locked while the request is pending; each step's approvers approve or reject;
the last approval or any rejection ends the request and writes the outcome onto the record.

Today it works only in part. The entry condition and the step conditions are stored and never
evaluated. The lock hook never fires and does not cover deletes. `ADMIN_ONLY` editability, which
the one tenant using approvals has, is enforced nowhere. Field updates are raw SQL that skips
validation, history and the record event, and swallows its errors. A `QUEUE` approver is
assigned to an id no user has, and a `FIELD` approver that resolves to nobody leaves the request
pending forever. Any tenant user reads every approval, and nobody can free a stuck request (§2,
§4).

This slice builds:

- **`approval-processes`**, a config type: collection, condition, ordered steps with approvers by
  user or by a user field of the record, editability while pending, who may submit, recall,
  and the field updates of each outcome.
- **`approval-requests`** (one per submission) and **`approval-assignments`** (one per approver
  of a started step): runtime system collections, JSON:API resources. Submit is `POST
  /api/approval-requests`, approve and reject are `PATCH /api/approval-assignments/{id}`, and
  recall is `PATCH /api/approval-requests/{id}` (README design call 7).
- **The record lock** as a write-pipeline check on update and delete, for every user and flow
  write.
- **The `approval.submit` flow tool.**
- **The process editor**, a seeded setup view (README design call 8).

The inbox, record-page actions and the timeline are slice 12. Its cases are
`acceptance/automation/tests/approvals.spec.ts` (`forSlice('p3/11')`).

### Terms

| Term | Meaning |
|---|---|
| process | An `approval-processes` row (C1). |
| request | An `approval-requests` row: one submission of one record (C3). |
| assignment | An `approval-assignments` row: one approver of one started step of a request (C5). |
| outcome | One of `submit`, `approve`, `reject`, `recall`: the four points where field updates apply (C9). |
| pinned version | The process as it was when the request was submitted; the request follows it to the end (C4). |
| approvals admin | A user whose profile holds `MANAGE_APPROVALS`. |
| pending approver | The approver of a `PENDING` assignment of a `PENDING` request. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An admin defines approval processes per collection, with an order among a collection's processes, an active flag and a description. | `W/repository/ApprovalRepository.java:40-62`; `kelta-marketing/.../automation/approvals.md` |
| R2 | A process has ordered steps; each step names its approver: a user, or a user field of the record. | `ApprovalRepository.java:81-102`; `W/service/ApprovalService.java:258-283` |
| R3 | A step can require every approver (unanimity) or take the first decision. | `ApprovalService.java:92-99` |
| R4 | Submitting a record starts the first step; approving a step starts the next; approving the last step approves the request; rejecting a step rejects the request. | `ApprovalService.java:208-255` (`NEXT_STEP`, `REJECT_FINAL`, the only values) |
| R5 | A record has at most one pending request. | `ApprovalService.java:52-56` |
| R6 | Without a named process, submit takes the collection's first active process by order. | `ApprovalService.java:60-71` |
| R7 | Field updates on submit, approval, rejection and recall set fields of the record to fixed values. Used by the one tenant on all four outcomes. | `ApprovalService.java:296-355` |
| R8 | While a request is pending, the record is locked (`LOCKED`) or editable by admins only (`ADMIN_ONLY`). | `W/listener/ApprovalRecordLockHook.java:62-86`; `ApprovalProcessesPage.tsx:86-89` |
| R9 | Only the submitter recalls, and only when the process allows recall. | `ApprovalService.java:131-145` |
| R10 | A process may name the field whose user may submit (`initialSubmitterField`; the one tenant sets it). | `ApprovalRepository.java:58-62` |
| R11 | Only the assigned approver decides; an identity in the body is ignored. | `ApprovalService.java:80-84`; `ApprovalActorScenarioTest.java:45-142` |
| R12 | Decisions carry an optional comment; the request's history lists each step's decisions. | `ApprovalService.java:86,158-170` |
| R13 | A flow submits a record for approval, with or without a named process. | `W/handler/SubmitForApprovalActionHandler.java:35-74` |
| R14 | Status is `PENDING`, `APPROVED`, `REJECTED` or `RECALLED`. | `approvals.md` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`approval-processes` is a config type** with natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`), `displayName`, `description`, `collection` (`x-kn-ref` to a user collection by name, `onDelete: restrict`), `active` (default `true`), `order` (integer, default `0`), `condition` (a BOOLEAN formula over the collection, spec p2/16; absent means every record), `recordEditability` (`LOCKED` or `ADMIN_ONLY`, default `LOCKED`), `submitterField` (optional), `allowRecall` (default `true`), `fieldUpdates` (C9) and `steps` (1–20, C2). Writes need `MANAGE_APPROVALS`; so do reads, since steps name users and field updates hold values. In the config tree like `flows` and `credentials`, with history, diff and revert. Today's two collections (`approval-processes`, `approval-steps`) become one document, saved and versioned at once. | yes | config is data in the tree (spec p2/31); one save cannot leave a process half-edited |
| C2 | **A step** is `{name, condition?, approvers, requireAll}`: `name` unique in the process; `condition` a BOOLEAN formula (absent: always); `approvers` 1–10 entries, each `{user: <email>}` (`x-kn-ref` to `users`, `onDelete: restrict`) or `{field: <name>}` (a `LOOKUP` to `users` on the collection); `requireAll` (default `false`). Today's `stepNumber` is the array position, `unanimityRequired` is `requireAll`, `approverType` follows from the entry's member, and `onApproveAction` and `onRejectAction` are dropped: approve always goes on, reject always ends (R4; §4). | yes | one entry per approver lets a step have several, which `unanimityRequired` assumed and today's single `approverId` could not express |
| C3 | **Submit is `POST /api/approval-requests`** with relationship `record` (polymorphic: `{"type": "<collection>", "id": "<id>"}`), optional relationship `process` and optional attribute `comment` (≤ 2000 characters). It answers `201` with the request. The caller must be able to update the record through its gate (`404` if they cannot read it, `403` if they cannot update it). The process is the named one, or the collection's first active process by `order`, then `name`, that *applies*: active, its `condition` true for the record, and, when it sets `submitterField`, that field naming the caller. A named process that does not apply, or no process that applies, is `409 APPROVAL_NOT_APPLICABLE`; a pending request on the record is `409 APPROVAL_PENDING`. A named process of another collection, or none of that name, is `400 reference` at `/data/relationships/process`. | yes | R5, R6, R10 with the conditions evaluated (today's never are); submitting changes the record, so it needs update rights |
| C4 | **A request pins its process.** Submit stores the process's version with the request (steps, approvers, field updates, editability, recall); editing or deactivating the process changes no pending request. Deleting a process with a pending request is `409 IN_USE`. The pinned version is not an attribute: it holds field-update values a reader of the request may not see. A request serves `collection`, `status` (`PENDING`, `APPROVED`, `REJECTED`, `RECALLED`, `CANCELLED`), `comment`, `currentStep` (the step's name, while pending), `submittedAt`, `completedAt`, and relationships `record`, `process`, `submittedBy` (`users`) and `assignments`. | yes | an in-flight request must not change rules under its approvers |
| C5 | **A step starts by assigning its approvers.** At submit, and after each approved step, the next steps are taken in order: a step whose `condition` is false is skipped; the first step that holds starts. Each approver entry resolves to a user (a `field` entry reads the record's value as the platform); duplicates collapse to one assignment. An approver must be an active user of the tenant whose profile may read the collection (an object grant, spec p2/14). A step with no approver left is `409 APPROVER_UNAVAILABLE` (the error's `meta` names the step), and the action that would start it (submit or approve) changes nothing. When no step remains, the request is approved (C7). An assignment serves `status` (`PENDING`, `APPROVED`, `REJECTED`, `CANCELLED`), `step` (the step's name), `comment`, `decidedAt`, and relationships `request` and `approver` (`users`). | yes | today a `FIELD` approver that resolves to nobody leaves a request pending forever, and step conditions are ignored |
| C6 | **Approve and reject are `PATCH /api/approval-assignments/{id}`** with `status` `APPROVED` or `REJECTED` and an optional `comment` (≤ 2000), answering `200`. Only the assignment's approver may decide: anyone else who can read it gets `403`. Only `status` and `comment` are writable (the update schema), and only from `PENDING`: a decided or cancelled assignment, or a final request, is `409 APPROVAL_NOT_PENDING`. | yes | R11; one resource per decision is the inbox's row (slice 12) |
| C7 | **A decision moves the request.** A rejection rejects the request at once: its other pending assignments become `CANCELLED`, the `reject` field updates apply, `completedAt` is set. An approval completes its step when the step does not `requireAll`, or when every assignment of the step is approved; the step's other pending assignments become `CANCELLED`, and the next step starts (C5). When none remains, the request is `APPROVED` and the `approve` field updates apply. Each decision runs in one `TenantTx`: the request row, then the record row, are locked `FOR UPDATE` in that order, and every write (assignments, request, field updates, history) commits together or not at all. | yes | R3, R4; today a crash between status and field updates leaves both half-written |
| C8 | **Recall is `PATCH /api/approval-requests/{id}`** with `status` `RECALLED` and an optional `comment`, answering `200`: pending assignments become `CANCELLED` and the `recall` field updates apply. The submitter may recall when the pinned version allows it; an approvals admin may recall any pending request, whatever `allowRecall` says. Anyone else who can read the request gets `403`. A final request is `409 APPROVAL_NOT_PENDING`. | yes | R9; an admin frees a request whose approver left, which nobody can today |
| C9 | **Field updates go through the write pipeline as `PlatformWriter::APPROVALS`.** `fieldUpdates` is `{submit?, approve?, reject?, recall?}`, each a list of `{field, value}` (≤ 50). Applying one is one record update in the action's transaction, through the record entry of spec p3/06 C3 as `Actor::Platform(PlatformWriter::APPROVALS)` (owned by the approvals crate, scan-pinned, spec p2/24 §3), with the acting user as attribution (C10). The purpose skips the record's Cedar gate and field grants, which bound the author on save instead (C12); storage, coercion, validation rules, required and unique checks, history and the record event all run. It may write a tenant-set `systemMaintained` field of a user collection that is not computed; audit fields are dropped as for every writer. A refusal (a validation rule, a unique value, a required field) refuses the whole action with the pipeline's answer, and nothing changes. | yes | R7 through the pipeline: today's raw SQL skips validation, history and the event, and logs its failures away |
| C10 | **The write names its request.** History rows of a field update have `changeSource: APPROVAL` (a new value), `changedBy` the acting user (the submitter, the deciding approver or the recalling user), and an `approvalRequest` relationship; the record event's envelope has `userId` the acting user and `approvalRequest` the request's id. | yes | the record's history says who decided and through which request |
| C11 | **The lock is a write-pipeline check.** While a record has a `PENDING` request, an update or delete of it is `409 RECORD_LOCKED` for every `Actor::User` writer, which covers the API, the record tools (as `Record.Conflict`, spec p3/06 C6) and cascades. Under `ADMIN_ONLY`, a writer whose profile holds `MODIFY_ALL_DATA` is let through. The check reads the pending request after the write holds the record's row lock; submit takes that lock before it inserts the request; one pending request per record is a unique partial index. Platform purposes are not locked (migrations, grant cleanup, `APPROVALS` itself). It runs only on collections an active or pinned process names (the registry knows them, fed by `ConfigChanged`, rule 3). When an `ADMIN_ONLY` admin deletes the record, its pending request becomes `CANCELLED` in the same transaction. | yes | R8; today the hook never fires (it reads `__collectionId`, which nothing sets), `ADMIN_ONLY` is enforced nowhere, and deletes are never checked |
| C12 | **A process names only what its author could write.** On save, each `fieldUpdates` entry must name a field of the collection that exists, is not computed and is not an audit field (`400 unknownAttribute`, `computed`), with a value its type accepts (the field's own `400` codes). The writer's profile must allow the collection's `update` action and the field must be writable to it in the compiled bundle, ignoring `systemMaintained` (`400 fieldUpdateNotPermitted` at the entry's pointer). A PAT applying a plan is checked as its user. A `field` approver and `submitterField` must name a `LOOKUP` to `users` on the collection (`400 userFieldRequired`), and both formulas compile against the collection (`FORMULA_INVALID` at their pointers, `meta.diagnostics` as spec p2/26). Deleting or retyping a field a process names fails atomically through spec p2/08's graph, as for validation rules. | yes | `MANAGE_APPROVALS` is also held by Contract Manager: a purpose that skips grants must not write past its author |
| C13 | **Requests and assignments are read by those involved.** A request, and its assignments, are readable by its submitter, any of its approvers, an approvals admin, and anyone who can read its record. A list without a record filter answers the requests the caller submitted or is assigned (all of them for an approvals admin); `filter[collection][eq]=<name>&filter[record][eq]=<id>` answers every request of that record when the caller can read the record, and nothing otherwise. A request the caller may not read is `404`. Neither collection takes `POST` (assignments) or `DELETE`: `405`. | yes | today every tenant user reads every approval (inventory note) |
| C14 | **A pending approver reads the record.** On an owner-scoped collection (spec p2/25), the owner template's `read` forbid also admits a record for which the caller is a pending approver: one more branch of its `unless`, an attribute left unknown like `owner` and lowered into the same SQL as one `EXISTS` on `approval_assignment` (`approver = caller`, `status = 'PENDING'`, request `PENDING`); amended in spec p2/25 → Owner template. Reads only (the `edit` and `delete` forbids are unchanged, and a guest has no such branch); the profile's object read and field grants still apply, and the admission ends with the assignment. | yes | an approver who cannot see the record approves blind; owner scope would hide a subordinate's record from the manager the record names |
| C15 | **`approval.submit`** is a `flow-tools` entry (`kind: core`, `category: approvals`, usable from every trigger type): input `{collection, id, process?, comment?}`, output the request as a resource object (`{type, id, attributes, relationships}`), as the run's actor through C3 (run identity, spec p3/06 C2). `collection` needs flow access `write` (spec p3/06 C12); `collection` and `process` literals are checked on save (`400 reference`, `409 IN_USE` on delete). Errors: `Approval.NotApplicable` (`APPROVAL_NOT_APPLICABLE`, `APPROVAL_PENDING`, `APPROVER_UNAVAILABLE`), and the record errors of spec p3/06 C6 for the rest (a refused field update raises `Record.Invalid` or `Record.RuleFailed`). `timeoutSeconds` 30, `maxTimeoutSeconds` 60, default retry `Record.Busy` ×2, `idempotent: true` (its writes commit with the step, spec p3/06 C7). | yes | R13 through the same entry as the API; a flow's submit is the run actor's, not a platform's |
| C16 | **The process editor is a seeded view** at the setup route `approvals` (README design call 8, spec p2/41): the list (name, collection, active, order) and the generated config-type editor of spec p2/19, with `x-kn-ref` pickers for the collection, users and fields and the `formula.boolean` editor for conditions. Shown to approvals admins. No block is new. | yes | the inventory row's `ui-route:/:tenantSlug/approvals` |
| C17 | **`MANAGE_APPROVALS`'s description** says what it grants: "Define approval processes, which write fields on submitted records within your own rights, and recall any pending request." | yes | the profile editor tells an admin what they hand out |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `QUEUE` approvers | they never worked (the request is assigned to the queue's id, which no user has); groups as approvers come when a tenant needs them, as an approver entry `{group}` | `ApprovalService.java:278-282`; inventory note |
| `escalationTimeoutHours`, `escalationAction` | stored, never executed; escalation needs a timer (slice 08's wait or a scheduled job) and a tenant asking | `approvals.md` → Current limitations |
| `onApproveAction`, `onRejectAction`, step `REASSIGNED` | only `NEXT_STEP` and `REJECT_FINAL` exist; no API reassigns; an admin recall frees a stuck request (C8) | `ApprovalService.java:208-255`; `ApprovalRepository.java:21` |
| `GET /api/approvals/status`, `/history`, `/lock-status` and the five `POST` routes | C3, C6, C8, C13: reads and actions of the two resources; a client tells a lock by the record's pending request | README → Cut or merged |
| The flow handler name `SUBMIT_FOR_APPROVAL` and its `processId` config | C15; the converter maps it | `SubmitForApprovalActionHandler.java:31-45` |
| A request completing as approved when its process has no steps | a process has 1–20 steps (C1); all steps skipping by condition still approves (C5) | `ApprovalService.java:47-50` |
| The MCP tools `submit_for_approval`, `list_approvals` | the MCP slice re-implements them as clients of these resources | `kelta-mcp/.../SubmitForApprovalTool.java` |
| Approval events on a stream | field updates fire record triggers (07); a flow that waits on a decision gets an event type with slice 08 or 09 when one needs it | — |
| Retention of final requests | they are the approval record; a retention job type joins slice 04's catalog when a tenant asks (README Q4) | — |

## 5. Open questions

None for Craig: every call below is a design call the reviewer may challenge.

- **D1. Field updates write as a purpose, bounded by the author.** An approver usually cannot edit
  the record (a manager reads a report's expense claim); writing the outcome as the approver would
  fail the job. A per-process principal cannot exist (spec p2/24: purposes are compile-time
  constants), so the purpose is `APPROVALS`, and its reach is bounded on save by the author's own
  write rights (C12) and at run time by the submitter's update right on the record (C3). The
  residual is the author's rights shrinking after save, as with spec p3/06 C17.
- **D2. `ADMIN_ONLY` means `MODIFY_ALL_DATA`.** Today "admin" is undefined there. The holder of
  "modify all data" is the admin a record lock defers to; no new permission is needed.
- **D3. Approvals admins recall anything.** Without reassignment or escalation, a request whose
  approver left or lost access stays pending; recall is the one action that frees it, and the
  recall field updates record it. Approvals admins cannot approve or reject on someone's behalf.
- **D4. Self-approval is allowed**, as today: a submitter may be a step's approver. Separation of
  duties becomes a process attribute when a tenant needs it.
- **D5. A condition reveals one bit.** An entry condition may read fields the submitter cannot see;
  `APPROVAL_NOT_APPLICABLE` tells them it was false, as a validation rule's refusal does (spec
  p2/26). The process author chose the condition.
- **D6. Approvers are fixed when their step starts.** A `field` approver is read once; changing the
  field later (under `ADMIN_ONLY`) does not move a started assignment. The next step reads the
  record afresh.

## 6. Test map

### Black-box (`acceptance/automation/tests/approvals.spec.ts`, `forSlice('p3/11')`)

| Rule | Test |
|---|---|
| C1, C12 | `approvals.spec.ts › a process is checked on save: fields, approvers, conditions and its collection` |
| C3, C5, C11 | `approvals.spec.ts › submitting locks the record and assigns the first step` |
| C6, C7, C9, C10 | `approvals.spec.ts › approving the last step approves the request, writes the outcome and unlocks` |
| C7, C9 | `approvals.spec.ts › a rejection ends the request with the rejection updates` |
| C8 | `approvals.spec.ts › the submitter recalls; an approver cannot` |
| C8 | `approvals.spec.ts › without recall the submitter is refused and an approvals admin recalls` |
| C3, R6 | `approvals.spec.ts › the entry condition is evaluated and the first process that applies is taken` |
| C3, R5 | `approvals.spec.ts › a record has one pending request` |
| C6, R11 | `approvals.spec.ts › only the assigned approver decides` |
| C5 | `approvals.spec.ts › a field approver is the user the record names, and none refuses the submit` |
| C5, C7 | `approvals.spec.ts › steps run in order and a false step condition skips its step` |
| C7, R3 | `approvals.spec.ts › requireAll waits for every approver; otherwise the first decides` |
| C11, D2 | `approvals.spec.ts › ADMIN_ONLY lets a MODIFY_ALL_DATA holder edit a pending record` |
| C11 | `approvals.spec.ts › a flow cannot update a locked record` |
| C13 | `approvals.spec.ts › a request is read only by those involved and the record's readers` |
| C14 | `approvals.spec.ts › a pending approver reads an owner-scoped record until they decide` |
| C15 | `approvals.spec.ts › a flow submits a record as its actor` |
| C4 | `approvals.spec.ts › a pending request keeps its process and blocks its deletion` |
| C3 | `approvals.spec.ts › another tenant's record cannot be submitted` |
| C17 | `approvals.spec.ts › MANAGE_APPROVALS says what it grants` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C7 | `core_approvals::decide::concurrent_first_decisions_take_one` (two approvers, one wins, the other `409`) | kn-core |
| C7 | `core_approvals::decide::a_refused_field_update_changes_nothing` | kn-core |
| C9 | `core_approvals::writer::approvals_writer_is_used_only_by_its_owner` (the p2/24 scan) | kn-core |
| C9 | `core_approvals::writer::maintained_set_is_tenant_set_non_computed_fields_of_user_collections` | kn-core |
| C11 | `core_query::lock::write_after_submit_sees_the_request` (the row-lock order), `…::platform_purposes_are_not_locked`, `…::unnamed_collections_skip_the_lookup` | kn-core |
| C11 | `core_query::lock::admin_only_delete_cancels_the_request` | kn-core |
| C12 | `core_approvals::validate::field_update_needs_the_authors_write` (a profile without the field's write, a PAT applying a plan), `…::system_maintained_counts_as_writable` | kn-core |
| C12 | `core_approvals::validate::deleting_a_named_field_fails_atomically` | kn-core |
| C14 | `core_authz::owner::pending_approver_disjunct_lowers_to_one_exists`, `…::decided_assignment_admits_nothing` | kn-core |
| C5 | `core_approvals::steps::all_skipped_approves_at_once`, `…::inactive_or_unreadable_approver_is_unavailable` | kn-core |
| C15 | `core_flows::tools::approval::submit_errors_have_flow_names` | kn-core |
| C16 | `core_metadata::seed::the_approval_views_validate` | kn-core |

## 7. Contracts touched

- `schemas/approvals/approval-process.v1.schema.json` (C1, C2, C9; `x-kn-ref` on `collection`,
  `steps[].approvers[].user`, `.field`, `submitterField` and `fieldUpdates.*[].field`),
  `approval-request.v1.schema.json` (C3, C4, C8; the update schema allows `status: RECALLED` and
  `comment` only), `approval-assignment.v1.schema.json` (C5, C6; the update schema allows `status`
  `APPROVED` or `REJECTED` and `comment` only).
- The `approval.submit` tool's input and output schemas (C15) in the `flow-tools` package.
- The history resource: `changeSource` gains `APPROVAL`, relationship `approvalRequest` (C10); the
  record event envelope gains `approvalRequest`.
- `errors.yaml`: `RECORD_LOCKED`, `APPROVAL_PENDING`, `APPROVAL_NOT_APPLICABLE`,
  `APPROVER_UNAVAILABLE`, `APPROVAL_NOT_PENDING` (all `409`); constraints `fieldUpdateNotPermitted`
  and `userFieldRequired` (`400`). Spec p3/06 C6 lists `RECORD_LOCKED` under `Record.Conflict`
  (amended in this PR).
- Routes: the generic collection routes of the three collections; no new route shape.

## 8. Docs to update

kn-core `CLAUDE.md` (the approvals crate, `PlatformWriter::APPROVALS`, the lock check),
`docs/schema.md` (the three tables, the partial unique index); spec p2/24 §3's writer table
(`APPROVALS`, amended in this PR); spec p2/25's owner template (C14, amended in this PR); spec
p3/06 C6 (`RECORD_LOCKED`); `inventory/features.yaml` (`core.approvals.processes`,
`core.approvals.runtime` → `tests`, green when built); this status line.

## 9. Review

Pending: the reviewer bot runs on this spec before Craig reviews it.
