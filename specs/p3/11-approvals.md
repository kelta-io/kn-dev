# P3.11 — Approvals: processes, requests, decisions and the record lock

> **Status:** ✅ Built (2026-11-09): kelta-io/kn-protocol#170 and #173, kelta-io/kn-core#197 (merged 2026-11-10),
> first released in kn-core v0.46.0. The 23 cases of `acceptance/automation/tests/approvals.spec.ts`
> passed twice in a row with `KN_PHASE=3` on a local all-in-one test stack built from the slice's
> kn-core branch; build notes in §10 (B1–B16). 🟡 Spec reviewed (Craig, 2026-11-09: "auto approve
> everything"); drafted 2026-11-08. Security slice: its code adds a platform writer purpose with a
> user's attribution and a change source to the record write pipeline, a lock check to that
> pipeline, a read scope for two system collections, and a pending approver's read to owner scope
> (CLAUDE.md rule 10, kn-core authz paths). Reviewed by the reviewer bot on 2026-11-08 (2 blockers,
> 10 major, 8 minor); every finding is accepted and answered in this revision (§9). Craig accepted
> Q1's recommendation on 2026-11-08 ("Accept Q1"): C17.
> **Repos:** kn-core (the `approval-processes` config type and its validator, the
> `approval-requests` and `approval-assignments` collections and their actions, the lock check,
> `PlatformWriter::APPROVALS`, the `APPROVAL` change source, the read scopes, the `approval.submit`
> tool, the seeded setup view, the permission catalog and seed), kn-protocol (the three resource
> schemas, the tool's schemas, the history resource's `approvalRequest`, the error codes, as spec
> text until Craig approves), kn-dev (`acceptance/automation/`) · **Extractor session:** the Phase 3
> planner session, 2026-11-08 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

> **Amended by [p10/01](../p10/01-lifecycles.md) (R13, R22, R23, 2026-12-16):** a process may carry `outcomeTransitions` (`{submit?, approve?, reject?, recall?}`, each `{lifecycle, transition}`, pinned with the process): the outcome fires that transition as the approval (an `approvalOnly` transition is admitted, the decision's comment is the `reason`, `changeSource` `APPROVAL`, `approvalRequest` set) inside the outcome's transaction, so a failed check (`TRANSITION_NOT_ALLOWED`, a guard) fails the decision and the request stays `PENDING`. A `fieldUpdates` entry naming a lifecycle-bound field is refused on save (`400 transitionManaged`). Core: `core-approvals` `apply_transition`, `process.rs`.

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`. kn-core paths are at `origin/main` `098d126`
(v0.35.1). Terms of specs p3/01–06 (tool, run, actor, run identity, record entry, error name, flow
access) and of the p2 specs (`TenantTx`, Cedar bundle, field security, owner scope and its
`ownerExempt*` flags, `PlatformWriter`, system-maintained field, config type, natural key,
`x-kn-ref`, `x-kn-access`, formula, validation rule, record event, history, read scope, setup-grade
permission) are used as defined there. [`README.md`](README.md)'s design calls 6, 7 and 8 apply;
this spec corrects design call 7 (C6).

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

- **`approval-processes`**, a config type: collection, condition, ordered steps with approvers (a
  user, a user field of the record, or the submitter's manager), editability while pending, who
  may submit, recall, self-approval, and the field updates of each outcome.
- **`approval-requests`** (one per submission) and **`approval-assignments`** (one per approver
  of a started step): runtime system collections, JSON:API resources. Submit is `POST
  /api/approval-requests`; approve and reject are `PATCH /api/approval-assignments/{id}`; recall
  and an admin's cancel are `PATCH /api/approval-requests/{id}`.
- **The record lock** as a write-pipeline check on update and delete, for every actor but a
  platform writer.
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
| pinned version | The copy of the process stored on the request at submit; the request follows it to the end (C4). |
| approvals admin | A user whose profile holds `MANAGE_APPROVALS` (Q1). |
| available approver | An active user of the tenant whose profile holds `API_ACCESS` and may read the collection (C5). |
| pending approver | The approver of a `PENDING` assignment, whose request is `PENDING`. |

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
| R15 | A user's manager is an approver source (`users.managerId`, "used by role-hierarchy sharing and approvals"). | kn-core `core-model/src/kernel.rs:286-288` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`approval-processes` is a config type** with natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`), `displayName`, `description`, `collection` (`x-kn-ref` to `collections` by name, `onDelete: restrict`, immutable after create: `400 immutable`), `active` (default `true`), `order` (integer, default `0`), `condition` (a BOOLEAN formula over the collection, spec p2/16; absent means every record), `recordEditability` (`LOCKED` or `ADMIN_ONLY`, default `LOCKED`), `submitterField` (optional), `allowRecall` (default `true`), `allowSelfApproval` (default `false`, C5), `fieldUpdates` (C9) and `steps` (C2). `steps`, `fieldUpdates`, `submitterField`, `recordEditability` and `allowSelfApproval` are `x-kn-access` (spec p2/31 R21, R49): a plan that changes one lists it in its `access` section and a PAT needs consent. Writes and reads need `MANAGE_APPROVALS` (Q1). In the config tree like `flows` and `credentials`, with history, diff and revert. Limits are settings with seeded defaults (platform and tier scope): `approvals.max-steps` 20, `approvals.max-approvers-per-step` 10, `approvals.max-field-updates` 50, `approvals.comment-max-length` 2000; a save or request past one is `400 maxItems` or `maxLength` at its pointer. Today's two collections (`approval-processes`, `approval-steps`) become one document, saved and versioned at once. A package ships no approval process (package install refuses one: C12 has no author to bound it by). | yes | config is data in the tree (spec p2/31); one save cannot leave a process half-edited; approvers and field updates change who reads and what is written past grants (C9, C14) |
| C2 | **A step** is `{name, condition?, approvers, requireAll}`: `name` unique in the process; `condition` a BOOLEAN formula (absent: always); `approvers` a non-empty list of entries, each one of `{user: <email>}` (`x-kn-ref` to `users`, `onDelete: restrict`), `{field: <name>}` (a single-valued `LOOKUP` to `users` on the collection) or `{submitterManager: true}` (the submitter's `users.managerId`, R15, which only user admins write); `requireAll` (default `false`). Today's `stepNumber` is the array position, `unanimityRequired` is `requireAll`, `approverType` follows from the entry's member, and `onApproveAction` and `onRejectAction` are dropped: approve always goes on, reject always ends (R4; §4). | yes | one entry per approver lets a step have several, which `unanimityRequired` assumed and today's single `approverId` could not express; a manager approver no submitter can redirect (D4) |
| C3 | **Submit is `POST /api/approval-requests`** with relationship `record` (polymorphic: `{"type": "<collection>", "id": "<id>"}`), optional relationship `process` (by resource id) and optional attribute `comment`. It answers `201` with the request. Checks run in this order, the first failure answering: (1) the record's gate as the caller: an unknown collection or a record the caller cannot read `404`, one they cannot update `403`; (2) a pending request on the record `409 APPROVAL_PENDING`; (3) the process: the named one, or the collection's first active process by `order`, then `name`, that *applies* (active, its `condition` true for the record, and, when it sets `submitterField`, that field naming the caller); a named process that does not apply, or none that applies, `409 APPROVAL_NOT_APPLICABLE`; a named process of another collection, or none with that id, `400 reference` at `/data/relationships/process`; (4) the first step's approvers (C5). Submit also spends the caller's rate admission like any write. | yes | R5, R6, R10 with the conditions evaluated (today's never are); submitting changes the record, so it needs update rights; a fixed order gives a non-reader no oracle |
| C4 | **A request pins its process.** Submit copies the process (steps, approvers, field updates, editability, recall, self-approval) onto the request row; it does not reference config history, so config retention never breaks a request. Editing or deactivating the process changes no pending request. Deleting a process, or a collection or field that a pending request's pinned version names (approver fields, `submitterField`, field-update fields), is `409 IN_USE` until the request is final; spec p2/08's graph holds those references. The pinned version is not an attribute: it holds field-update values a reader of the request may not see. A request serves `collection`, `status` (`PENDING`, `APPROVED`, `REJECTED`, `RECALLED`, `CANCELLED`), `comment` (the submit comment, immutable), `completionComment`, `currentStep` (the step's name, while pending), `submittedAt`, `completedAt`, and relationships `record`, `process`, `submittedBy`, `completedBy` (`users`: the recalling or cancelling user, or the last approver or the rejecter) and `assignments`. | yes | an in-flight request must not change rules under its approvers, and must stay decidable |
| C5 | **A step starts by assigning available approvers.** At submit, and after each approved step, the next steps are taken in order: a step whose `condition` is false is skipped; the first step that holds starts. Each entry resolves to a user: `field` reads the record's value, `submitterManager` the submitter's `managerId`, both as the platform. Unless the pinned `allowSelfApproval` is true, the submitter is never an approver. An approver must be available (Terms). Without `requireAll`, the step starts with the available approvers that remain (duplicates collapse) and needs at least one; with `requireAll`, every entry must resolve to a distinct available approver who is not an excluded submitter, so a two-person rule never silently becomes one. Otherwise the answer is `409 APPROVER_UNAVAILABLE` (the error's `meta.step` names the step) and the action that would start it (submit or approve) changes nothing. When no step remains, the request is approved (C7). An assignment serves `status` (`PENDING`, `APPROVED`, `REJECTED`, `CANCELLED`), `step` (the step's name), `comment`, `decidedAt`, and relationships `request` and `approver` (`users`); spec p3/12 C5 adds `collection`, `record` and `submittedBy`, copied from the request. | yes | today a `FIELD` approver that resolves to nobody leaves a request pending forever; a submitter who sets a lookup to themselves would approve their own record (D4) |
| C6 | **Approve and reject are `PATCH /api/approval-assignments/{id}`**, answering `200`. The update schema requires `status` (`APPROVED` or `REJECTED`) and allows `comment`; any other attribute is `400 immutable` at its pointer. Only the assignment's approver decides, and only while still available (re-checked at the decision: active, `API_ACCESS`, the collection's read); anyone else who can read the assignment gets `403`. A decided or cancelled assignment, or a final request, is `409 APPROVAL_NOT_PENDING`. README design call 7 named the decisions as actions on `approval-requests`; a decision is the approver's own row, which is the inbox's row (slice 12). | yes | R11; an approver demoted after assignment no longer decides |
| C7 | **A decision moves the request.** A rejection rejects the request at once: its other pending assignments become `CANCELLED` and the `reject` field updates apply. An approval completes its step when the step does not `requireAll`, or when every assignment of the step is approved; the step's other pending assignments become `CANCELLED`, and the next step starts (C5). When none remains, the request is `APPROVED` and the `approve` field updates apply. Each action runs in one `TenantTx` and locks rows in one global order, everywhere in this slice and the record pipeline: **the record first, then the request**. A decision, a recall or a cancel reads the request unlocked to find its record, locks the record `FOR UPDATE`, then locks the request `FOR UPDATE` and re-checks `PENDING`; every write (assignments, request, field updates, history, events) commits together or not at all. | yes | R3, R4; today a crash between status and field updates leaves both half-written; one order cannot deadlock against a record delete (C11) |
| C8 | **Recall and cancel are `PATCH /api/approval-requests/{id}`** with `status` (required) and an optional `completionComment`; any other attribute is `400 immutable`. `RECALLED`: the submitter, when the pinned version allows it, or an approvals admin, whatever it says; pending assignments become `CANCELLED` and the `recall` field updates apply. `CANCELLED`: an approvals admin only; pending assignments become `CANCELLED` and no field update applies, so it always succeeds and frees a request whose outcome the pipeline now refuses. Anyone else who can read the request gets `403`; a final request is `409 APPROVAL_NOT_PENDING`. Lock order as C7. | yes | R9; an admin frees a request whose approver left, or whose field updates a later rule refuses, which nobody can today |
| C9 | **Field updates go through the write pipeline as `PlatformWriter::APPROVALS` with the acting user's attribution.** `fieldUpdates` is `{submit?, approve?, reject?, recall?}`, each a list of `{field, value}`. Applying one is one record update in the action's transaction, built by one constructor, `Request::approval_outcome(request id, acting user)`, owned by the approvals crate and scan-pinned (spec p2/24 §3): it carries the purpose as its authority and the acting user as a private attribution member. The record entry of spec p3/06 C3 runs for it without the identity part (no Cedar gate, no field grants, no owner scope, no flow access) and with every storage stage: coercion, validation rules (spec p2/26, amended in this PR), required and unique checks, history, the record event through the outbox. The lock (C11) does not apply to it. Quota does not apply: an update creates no record. It may write a tenant-set `systemMaintained` field of a user collection that is not computed; audit fields are dropped as for every writer. A refusal refuses the whole action with `409 APPROVAL_OUTCOME_REFUSED`, `meta.outcome` the outcome and `meta.code` the pipeline's code, with no pointer (the caller sent no record document) and no value. | yes | R7 through the pipeline: today's raw SQL skips validation, history and the event, and logs its failures away |
| C10 | **The write names its user and its request.** `Actor::stamp` returns the attribution member for this request when that user belongs to the record's tenant, so `updatedBy`, history `changedBy` and the record event's `userId` are the acting user (the submitter, the deciding approver or the recalling user); `changeSource` is `APPROVAL` (a new value), with an `approvalRequest` relationship on the version and `approvalRequest` on the event envelope. Spec p2/30 C5 and C6 are amended in this PR; the `change_source` CHECK gains `APPROVAL` and `data_record_version` an `approval_request_id` column. | yes | the record's history says who decided and through which request |
| C11 | **The lock is a write-pipeline check.** While a record has a `PENDING` request, an update or delete of it is `409 RECORD_LOCKED` for every actor but a platform writer: the API (`Actor::User`, `PlatformAdmin`, `Guest`), the record tools (as `Record.Conflict`, spec p3/06 C6) and cascades. It runs after the gate and owner scope, so a writer who cannot see the record gets their usual `404` or `403` and learns nothing, and before the stale-write check. Under `ADMIN_ONLY`, an update passes for a writer whose profile is `ownerExemptEdit` and a delete for one that is `ownerExemptDelete` (spec p2/25 R2: a catalog permission with that data action, `MODIFY_ALL_DATA` seeded). The check probes the unique partial index of pending requests on every update and delete, after the write holds the record's row lock; submit takes that lock before it inserts the request. Any delete of a record that has a pending request (an `ADMIN_ONLY` admin's, a platform writer's, a cascade's) sets the request `CANCELLED` in the same transaction. A database `ON DELETE SET NULL` that clears a lookup of a locked record still applies, and its history row says so. | yes | R8; today the hook never fires (it reads `__collectionId`, which nothing sets), `ADMIN_ONLY` is enforced nowhere, and deletes are never checked |
| C12 | **A process names only what its author could write.** Every write path (create, update, revert, plan apply, bundle apply) checks every `fieldUpdates` entry as the current writer, whoever wrote the entry: the field exists on the collection (`400 unknownAttribute`), is not computed (`computed`), and is none of the owner field, an audit field, a server-only field, a credential or secret reference, an encrypted field or its companion (`fieldUpdateNotAllowed`); its value is one the field's type accepts (the field's own `400` codes); and the writer's profile allows the collection's `update` action, the field is writable to it in the compiled bundle, ignoring `systemMaintained`, and, on an owner-scoped collection, the profile is `ownerExemptEdit` (`fieldUpdateNotPermitted`). A PAT applying a plan is checked as its user. `collection` must be a user collection (`userCollectionRequired`). A `field` approver and `submitterField` must name a single-valued `LOOKUP` to `users` (`userFieldRequired`). Both kinds of formula compile against the collection (`FORMULA_INVALID` at their pointers, `meta.diagnostics` as spec p2/26). Changing a collection's `ownerField` to a field a process writes is `409 IN_USE`. | yes | `MANAGE_APPROVALS` decides whether non-admins author; whoever does must not write past their own rights, nor plant a secret or an ownership change |
| C13 | **Requests and assignments have their own read scope.** Both are system collections with `fieldGrants: false`, read only through a typed scope that the access stage makes (spec p2/24 §2's one maker, two new consumer rows): a request is readable by its submitter, its approvers (any step) and approvals admins; an assignment by its approver, its request's submitter and approvals admins. The record's readers read through the record: `filter[collection][eq]=<name>&filter[record][eq]=<id>`, each needing the other (`400 required` alone), runs the record's read gate as the caller first and, when it passes, scopes the query to that record's requests, or their assignments; otherwise it answers an empty page. A request or assignment outside the caller's scope is `404`. The same scope serves get, list, aggregate (slice 12's counts), realtime and `include` from either collection; `include=record` authorizes the record as its own collection does, and `include=process` needs `MANAGE_APPROVALS`. A guest is refused the record path (`403`, spec p3/12 C5). Neither takes `DELETE`, and assignments take no `POST`: `405`. | yes | today every tenant user reads every approval (inventory note) |
| C14 | **A pending approver reads the record.** On an owner-scoped collection (spec p2/25), the owner template's `read` forbid admits a record for which the caller is a pending approver. A new `OwnerRule` variant, `PendingApprover`, is built from the type like the owner branch (never by reading the residual): `sql::build` lowers it to `EXISTS (SELECT 1 FROM approval_assignment a JOIN approval_request r ON r.id = a.request_id WHERE r.tenant_id = $tenant AND r.collection_id = <this collection's id> AND r.record_id = <row>.id AND r.status = 'PENDING' AND a.approver_id = $caller AND a.status = 'PENDING')`, and `eval::matches` decides it against the caller's loaded pending `(collection, record)` pairs. Every read path that uses owner scope takes it: get, list, `include`, aggregate, `_history`, search (spec p2/32), the record tools and realtime, where the disjunct is undecidable from the event and the subscriber re-reads (a re-read per non-owner subscriber of that collection while it has pending requests). `edit` and `delete` are unchanged, a guest has no such branch, and the profile's object read and field grants still apply. Amended in spec p2/25 → Owner template. | yes | an approver who cannot see the record approves blind; owner scope would hide a subordinate's record from the manager who approves it |
| C15 | **`approval.submit`** is a `flow-tools` entry (`kind: core`, `category: approvals`, usable from every trigger type): input `{collection, id, process?, comment?}` (`process` by its natural key `name`), output the request as a resource object, as the run's actor through C3 (run identity, spec p3/06 C2; rate admission as p3/06 D5). `collection` needs flow access `write` (spec p3/06 C12); `collection` and `process` literals are checked on save (`400 reference`, `409 IN_USE` on delete). Errors: `Approval.NotApplicable` (`APPROVAL_NOT_APPLICABLE`, `APPROVAL_PENDING`, `APPROVER_UNAVAILABLE`), `Approval.OutcomeRefused` (`APPROVAL_OUTCOME_REFUSED`), and the record errors of spec p3/06 C6 for the gate. `timeoutSeconds` 30, `maxTimeoutSeconds` 60, default retry `Record.Busy` ×2, `idempotent: true` (its writes commit with the step, spec p3/06 C7). | yes | R13 through the same entry as the API; a flow's submit is the run actor's, not a platform's |
| C16 | **The process editor is a seeded view** at the setup route `approvals` (README design call 8, spec p2/41), shown to approvals admins: the list (name, collection, active, order) and the generated config-type editor of spec p2/19, with `x-kn-ref` pickers for the collection, users and fields and the `formula.boolean` editor for conditions. A field update's `value` is a JSON value input, typed by the save check, not by the picker. No block is new. A setup route needs a setup-grade permission (spec p2/41), which `MANAGE_APPROVALS` is (C17). | yes | the inventory row's `ui-route:/:tenantSlug/approvals` |
| C17 | **`MANAGE_APPROVALS` is admin-grade** (Q1, Craig 2026-11-08). (a) The catalog marks it `setupGrade: true`, and its description says what it grants: "Define approval processes and free stuck requests. Admin-grade: a process writes fields on submitted records within its author's rights, and its approvers read records owner scope would hide." (b) kn-core's package no longer grants it to Contract Manager; an installed tenant's profile follows spec p2/36's upgrade rules. Spec p2/41's ordinary permissions become three (`API_ACCESS`, `MANAGE_LISTVIEWS`, `VIEW_CREDENTIALS`; amended in this PR), and kn-core's `no_ordinary_profile_holds_a_setup_grade_permission` drops it. (c) C12's author bound stays, for custom profiles that hold it. Deciding a request needs no permission (C5). | yes | the profile editor tells an admin what they hand out; C16's setup route needs a setup-grade permission |
| C18 | **Requests and assignments are written as `APPROVALS` too.** Their rows go through the pipeline with the same attribution (C9, C10), so every change is a record event through the outbox (rule 8) and realtime serves it under C13's scope. | yes | slice 12's inbox and the record page update live |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `QUEUE` approvers | they never worked (the request is assigned to the queue's id, which no user has); groups as approvers come when a tenant needs them, as an approver entry `{group}` | `ApprovalService.java:278-282`; inventory note |
| `escalationTimeoutHours`, `escalationAction` | stored, never executed; escalation needs a timer (slice 08's wait or a scheduled job) and a tenant asking | `approvals.md` → Current limitations |
| `onApproveAction`, `onRejectAction`, step `REASSIGNED` | only `NEXT_STEP` and `REJECT_FINAL` exist; no API reassigns; an admin recall or cancel frees a stuck request (C8) | `ApprovalService.java:208-255`; `ApprovalRepository.java:21` |
| `GET /api/approvals/status`, `/history`, `/lock-status` and the five `POST` routes | C3, C6, C8, C13: reads and actions of the two resources; a client tells a lock by the record's pending request | README → Cut or merged |
| The flow handler name `SUBMIT_FOR_APPROVAL` and its `processId` config | C15; the converter maps it | `SubmitForApprovalActionHandler.java:31-45` |
| A process with no steps | `steps` needs at least one (C1); all steps skipping by condition still approves (C5) | `ApprovalService.java:47-50` |
| The MCP tools `submit_for_approval`, `list_approvals` | the MCP slice re-implements them as clients of these resources | `kelta-mcp/.../SubmitForApprovalTool.java` |
| Approval events of their own | C18's record events of the two collections carry every change; a flow waits on a decision with `approval.submit` waiting for the request to be final, as a subflow task waits for its child run (spec p3/08 D3), specified here before the slice is built | — |
| Retention of final requests | they are the approval record; a retention job type joins slice 04's catalog when a tenant asks (README Q4) | — |

## 5. Open questions

- **Q1. Who may define approval processes?** *Decided (Craig, 2026-11-08: "Accept Q1"): all three
  parts of the recommendation, built as C17.* The question as asked: A process writes fields past grants (C9) and its
  approvers read records owner scope would hide (C14), so authoring one is admin power. Today's
  catalog makes `MANAGE_APPROVALS` an ordinary permission (spec p2/41 lists it among the four that
  are not setup-grade, "seeded on Standard User and similar profiles"), and kn-core's seed grants
  it to System Administrator and Contract Manager. An ordinary permission also cannot open the
  setup route C16 needs (`routeSetupPermission`). *Recommendation*, as Craig decided for
  `MANAGE_WORKFLOWS` (spec p3/06 Q1): (a) `MANAGE_APPROVALS` becomes setup-grade and its
  description says it is admin-grade (C17); (b) kn-core's package no longer grants it to Contract
  Manager (an installed tenant follows spec p2/36's upgrade rules); spec p2/41's list of ordinary
  permissions and kn-core's `no_ordinary_profile_holds_a_setup_grade_permission` drop it; (c)
  C12's author bound stays, for custom profiles that hold it. Deciding a request needs no
  permission: an approver needs only to be available (C5).

Design calls open to review:

- **D1. Field updates write as a purpose, bounded by the author.** An approver usually cannot edit
  the record (a manager reads a report's expense claim); writing the outcome as the approver would
  fail the job. A per-process principal cannot exist (spec p2/24: purposes are compile-time
  constants), so the purpose is `APPROVALS`, bounded on every save by the current writer's rights
  (C12) and at run time by the submitter's update right on the record (C3). The residual is the
  author's rights shrinking after save, as with spec p3/06 C17.
- **D2. `ADMIN_ONLY` means owner-exempt.** Today "admin" is undefined there. The profile that is
  exempt from owner scope for the action (`MODIFY_ALL_DATA` seeded, read from the catalog's
  `dataActions`) is the admin a record lock defers to; no new permission is needed.
- **D3. Approvals admins recall and cancel anything.** Without reassignment or escalation, a
  request whose approver left, or whose outcome a later validation rule refuses, stays pending;
  cancel frees it without touching the record, and recall frees it with the recall updates.
  Approvals admins cannot approve or reject on someone's behalf.
- **D4. No self-approval by default.** A submitter can edit the record, so a `field` approver is
  only as trustworthy as who may write that field: a submitter could set it to themselves. The
  submitter is never their own approver unless the process sets `allowSelfApproval`, and
  `submitterManager` names an approver no submitter can redirect. An author who wants a field
  approver nobody else sets makes the field system-maintained and sets it from a flow.
- **D5. Process selection reveals little.** An entry condition may read fields the submitter cannot
  see. `APPROVAL_NOT_APPLICABLE`, and which process applies among a collection's N, tell a
  submitter at most log2(N + 1) bits about the record, as a validation rule's refusal does (spec
  p2/26). The process author chose the conditions.
- **D6. Approvers are fixed when their step starts.** A `field` or `submitterManager` approver is
  read once; changing it later does not move a started assignment. The next step reads afresh.
- **D7. For slice 07.** An `APPROVAL` change's record event names the approver as `userId`; README
  design call 6 would run a record-triggered flow as that user, who usually cannot edit the record.
  Spec p3/07 C5 decides: a record flow started by an `APPROVAL` change acts as the flow's own
  `runAs`, and fails with `Flow.RunAsRequired` when it has none.

## 6. Test map

### Black-box (`acceptance/automation/tests/approvals.spec.ts`, `forSlice('p3/11')`)

| Rule | Test |
|---|---|
| C1, C12 | `approvals.spec.ts › a process is checked on save: fields, approvers, conditions and its collection` |
| C3, C5, C11 | `approvals.spec.ts › submitting locks the record and assigns the first step` |
| C6, C7, C9, C10 | `approvals.spec.ts › approving the last step approves the request, writes the outcome and unlocks` |
| C7, C9 | `approvals.spec.ts › a rejection ends the request with the rejection updates` |
| C8 | `approvals.spec.ts › the submitter recalls; an approver cannot` |
| C8, D3 | `approvals.spec.ts › without recall the submitter is refused and an approvals admin recalls` |
| C8, D3 | `approvals.spec.ts › an approvals admin cancels a request without its updates` |
| C3, R6 | `approvals.spec.ts › the entry condition is evaluated and the first process that applies is taken` |
| C3, R10 | `approvals.spec.ts › a submitter field limits who submits, and a reader who cannot update is refused` |
| C3, R5 | `approvals.spec.ts › a record has one pending request` |
| C6, R11 | `approvals.spec.ts › only the assigned approver decides` |
| C5 | `approvals.spec.ts › a field approver is the user the record names, and none refuses the submit` |
| C5, D4 | `approvals.spec.ts › a submitter is not their own approver unless the process allows it` |
| C5, C7 | `approvals.spec.ts › steps run in order and a false step condition skips its step` |
| C7, R3 | `approvals.spec.ts › requireAll waits for every approver; otherwise the first decides` |
| C11, D2 | `approvals.spec.ts › ADMIN_ONLY lets an owner-exempt admin edit a pending record` |
| C11 | `approvals.spec.ts › a flow cannot update a locked record` |
| C13 | `approvals.spec.ts › a request is read only by those involved and the record's readers` |
| C14 | `approvals.spec.ts › a pending approver reads an owner-scoped record until they decide` |
| C15 | `approvals.spec.ts › a flow submits a record as its actor` |
| C4 | `approvals.spec.ts › a pending request keeps its process and blocks its deletion` |
| C3 | `approvals.spec.ts › another tenant's record cannot be submitted` |
| C17, Q1 | `approvals.spec.ts › MANAGE_APPROVALS says what it grants` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C4 | `core_approvals::pin::pinned_fields_block_field_and_collection_deletes`, `…::config_retention_does_not_touch_a_pin` | kn-core |
| C5 | `core_approvals::steps::all_skipped_approves_at_once`, `…::unavailable_approver_is_refused` (inactive, no `API_ACCESS`, no read), `…::require_all_refuses_a_missing_or_collapsed_approver`, `…::submitter_manager_resolves_manager_id` | kn-core |
| C6 | `core_approvals::decide::approver_who_lost_access_cannot_decide` | kn-core |
| C7 | `core_approvals::decide::concurrent_first_decisions_take_one` (two approvers, one wins, the other `409`), `…::admin_delete_and_decision_do_not_deadlock` | kn-core |
| C8, C9 | `core_approvals::decide::a_refused_outcome_changes_nothing_and_cancel_frees_it` (a validation rule added after submit) | kn-core |
| C9 | `core_approvals::writer::approvals_writer_is_used_only_by_its_owner` (the p2/24 scan), `…::maintained_set_is_tenant_set_non_computed_fields_of_user_collections`, `…::validation_rules_run_for_approvals` | kn-core |
| C10 | `core_approvals::writer::attribution_stamps_only_a_user_of_the_tenant`, `…::event_envelope_names_the_request` | kn-core |
| C11 | `core_query::lock::write_after_submit_sees_the_request` (the row-lock order), `…::platform_writers_are_not_locked`, `…::platform_admin_is_locked`, `…::locked_record_gives_a_non_reader_404`, `…::every_delete_cancels_the_pending_request` (admin, platform, cascade) | kn-core |
| C12 | `core_approvals::validate::field_update_needs_the_current_writers_write` (each write path, a PAT applying a plan), `…::system_maintained_counts_as_writable`, `…::owner_scoped_needs_owner_exempt_edit`, `…::forbidden_field_kinds_are_refused`, `…::owner_field_change_to_a_written_field_is_in_use`, `…::package_install_refuses_a_process` | kn-core |
| C13 | `core_approvals::read::scope_admits_submitter_approver_admin`, `…::record_filter_runs_the_record_gate`, `…::include_record_is_authorized_per_target`, `…::aggregate_and_realtime_use_the_scope` | kn-core |
| C14 | `core_authz::owner::pending_approver_admits_only_its_record` (record A not B; the same id in another collection), `…::decided_assignment_admits_nothing`, `…::sql_and_eval_agree` (the differential, with a concrete pending set), `…::realtime_re_reads_for_a_pending_approver` | kn-core |
| C15 | `core_flows::tools::approval::submit_errors_have_flow_names` | kn-core |
| C16 | `core_metadata::seed::the_approval_views_validate` | kn-core |
| C17 | `core_model::package::contract_manager_has_no_manage_approvals`, `…::manage_approvals_is_setup_grade` (and `no_ordinary_profile_holds_a_setup_grade_permission` without it) | kn-core |
| C18 | `core_approvals::events::request_and_assignment_changes_are_record_events` | kn-core |

As built (B12): kn-core's integration tests are `kn_core::authz_it::approvals` (`ap::` below), on
the core process through the record routes. The names above that are not listed here were not
written; the black-box case named for the same rule covers it.

| Rule | Test as built |
|---|---|
| C4 | `ap::pinned_fields_block_field_and_collection_deletes` (a field, the collection and the process, `meta.pendingRequests`); `core_approvals::pinned::tests::config_retention_does_not_touch_a_pin`, `…::a_pin_keeps_the_process_and_its_defaults` |
| C5 | `ap::unavailable_approver_is_refused` (no read, no `API_ACCESS`, inactive; `meta.step`), `ap::require_all_refuses_a_missing_or_collapsed_approver`, `ap::submitter_manager_resolves_manager_id` |
| C7 | `ap::concurrent_first_decisions_take_one` |
| C8, C9 | `ap::a_refused_outcome_changes_nothing_and_cancel_frees_it` (`meta.outcome`, `meta.code`, no pointer) |
| C9 | `core_authz::field_access::scans::approvals_writer_is_used_only_by_its_owner`, `…::platform_writers_are_used_only_by_their_owners` (`PlatformWriter::APPROVALS`) |
| C10, C11 | `ap::an_approval_writes_through_the_pipeline_and_unlocks` (`RECORD_LOCKED`, history `APPROVAL` with `changedBy` the approver and the request, unlocked after); `core_outbox::tests::record_event_names_the_approval_request` |
| C11 | `ap::every_delete_cancels_the_pending_request` (`LOCKED` refuses; an `ADMIN_ONLY` admin's delete and a master's cascade cancel) |
| C12 | `ap::field_updates_are_checked_as_their_writer` (`fieldUpdateNotPermitted` at its pointer, `fieldUpdateNotAllowed` for an encrypted and an audit field), `ap::owner_field_change_to_a_written_field_is_in_use` |
| C13 | `core_authz::approvals::tests::scope_admits_submitter_approver_admin` |
| C14 | `core_authz::approvals::tests::pending_approver_admits_only_its_record` |
| C15 | `ap::submit_errors_have_flow_names` (and a locked record's `Record.Conflict`) |
| C16 | `core_views::tests::seeded_views_are_valid`, `kn_core::authz_it::views::seeded_views_validate_on_a_tenant`, the hub entries golden |
| C17 | `core_model::package::tests::manage_approvals_is_setup_grade`, `…::contract_manager_has_no_manage_approvals`, `…::no_ordinary_profile_holds_a_setup_grade_permission` |

## 7. Contracts touched

- `schemas/approvals/approval-process.v1.schema.json` (C1, C2, C9; `x-kn-ref` on `collection`,
  `steps[].approvers[].user`, `.field`, `submitterField` and `fieldUpdates.*[].field`;
  `x-kn-access` on `steps`, `fieldUpdates`, `submitterField`, `recordEditability`,
  `allowSelfApproval`), `approval-request.v1.schema.json` (C3, C4, C8; the update schema requires
  `status`, `RECALLED` or `CANCELLED`, and allows `completionComment`),
  `approval-assignment.v1.schema.json` (C5, C6; the update schema requires `status`, `APPROVED` or
  `REJECTED`, and allows `comment`).
- The `approval.submit` tool's input and output schemas (C15) in the `flow-tools` package.
- The history resource: `changeSource` gains `APPROVAL`, relationship `approvalRequest` (C10); the
  record event envelope gains `approvalRequest`.
- `errors.yaml`: `RECORD_LOCKED`, `APPROVAL_PENDING`, `APPROVAL_NOT_APPLICABLE`,
  `APPROVER_UNAVAILABLE`, `APPROVAL_NOT_PENDING`, `APPROVAL_OUTCOME_REFUSED` (all `409`);
  constraints `fieldUpdateNotPermitted`, `fieldUpdateNotAllowed`, `userFieldRequired`,
  `userCollectionRequired` (`400`). Spec p3/06 C6 lists `RECORD_LOCKED` under `Record.Conflict`.
- Settings: the four `approvals.*` limits (C1).
- Routes: the generic collection routes of the three collections; no new route shape.

## 8. Docs to update

In this PR: spec p2/24 §2 (two read-scope consumer rows) and §3 (`APPROVALS`, its attribution
constructor); spec p2/25 → Owner template (C14); spec p2/26 (rules run for `APPROVALS`, M4); spec
p2/30 C5, C6 and the `change_source` CHECK (C10); spec p3/06 C6 (`RECORD_LOCKED`); README design
call 7 (C6); spec p2/41's ordinary permissions (C17). With the build: kn-core `CLAUDE.md` (the approvals crate, `APPROVALS`, the lock
check), `docs/schema.md` (the three tables, the partial unique index, `data_record_version`'s new
column and CHECK); `inventory/features.yaml` (`core.approvals.processes`, `core.approvals.runtime` → `tests`, green
when built); this status line.

## 9. Review

The reviewer bot reviewed the first draft on 2026-11-08 (2 blockers, 10 major, 8 minor). Every
finding is accepted:

| Finding | Answer |
|---|---|
| B1 `MANAGE_APPROVALS` is ordinary, so C16's setup route cannot be built and non-admins hold admin power | Q1 (setup-grade, admin-grade, dropped from Contract Manager, as p3/06 Q1); C12 adds owner exemption for owner-scoped collections |
| B2 a field approver plus self-approval lets a submitter approve their own record | C5, D4: no self-approval unless `allowSelfApproval`; `submitterManager` approver; `requireAll` refuses an excluded submitter |
| M1 a request can become stuck for ever | C8 cancel; C11 every delete cancels; C1 `collection` immutable; C4 pinned references block deletes |
| M2 the lock's skip registry can be stale | C11 probes the index on every update and delete; no registry |
| M3 the lock order deadlocks against a delete | C7 one global order, record then request; deadlock test |
| M4 p2/26 skips rules for platform writers | C9; p2/26 amended in this PR; `validation_rules_run_for_approvals` |
| M5 attribution under `Actor::Platform` is unspecified | C9's constructor, C10's `stamp`; p2/30 C5, C6 amended; D7 for slice 07 |
| M6 the author bound misses owner field, server-only, secret, encrypted fields | C12 `fieldUpdateNotAllowed`; `ownerField` change refused |
| M7 approver availability is weak for four-eyes | Terms (available approver), C5 `requireAll` strictness, C6 re-check |
| M8 C14's lowering is uncorrelated and unspecified | C14 spells out the SQL, the `PendingApprover` variant, eval and every read path; tests |
| M9 C13's read rule does not fit p2/24's read scope | C13: one typed scope from the access stage, the record filter path, include, aggregate, realtime; p2/24 §2 rows |
| M10 access attributes are not `x-kn-access`; re-check is ambiguous | C1 marks five attributes; C12 checks every entry on every write path; packages ship none |
| m1 hard-coded exemption, lock order, oracle | C11 reads `ownerExempt*`, covers every non-platform actor, runs after the gate, notes `ON DELETE SET NULL` |
| m2 recall test used an admin submitter | the test's submitter is the member |
| m3 test gaps | new cases for `submitterField`, the `403`, self-approval, cancel; `IN_USE` and `userCollectionRequired` asserted; `405` asserted |
| m4 update schemas | `status` required; `completionComment`, `completedBy`; `400 immutable` |
| m5 refusal pointer leaks | C9 `409 APPROVAL_OUTCOME_REFUSED` with `meta.outcome`, `meta.code`, no pointer |
| m6 sibling docs | §8 amends README call 7, p2/24, p2/26, p2/30, p2/25 in this PR |
| m7 limits are constants | C1 settings |
| m8 unstated points | C3 order and `404`; C15 process by name vs C3 by id; C2 single-valued lookups; C4 copy; D5 log2(N + 1); C15 admission; C16 value editor |

## 10. Build notes

Design calls the build made where the spec left a question open, and the parts it leaves to a
later slice. Each changes the text above only where it says so.

- **B1. Requests key a record by its collection's name.** `approval_request.collection_name` and
  `approval_assignment.collection_name` hold the collection's name, not its id: the name is the
  record path's filter and the polymorphic `record` linkage's `type`, and a collection's name is
  immutable. C14's SQL reads `r.collection_name = <this collection's name>`.
- **B2. Requests and assignments are `kind: log`**, as `flow-runs` and `job-runs`: rows the engine
  appends, with no natural key and no config tree. Neither sets `readPermission` or
  `writePermission`, so every non-portal profile may submit (spec p2/14 step 3) and C13's scope
  narrows every read. `comment` and `completionComment` accept 10000 characters in the column;
  `approvals.comment-max-length` (default 2000) is enforced by the hooks as `400 maxLength`.
- **B3. Refusals before the body's other stages.** The requests' and assignments' access hook
  (write stage 1a) answers `405` for `DELETE` (both) and `POST` (assignments) through
  `WriteError::MethodNotAllowed`, so no per-id route was added; an attribute the update schema does
  not allow is `400 immutable` there, before the generic stages.
- **B4. The submit gate is one function** (`core_authz::approvals::Authority::submittable`), used by
  the route and by `approval.submit`: the record's read decision and owner scope as the caller
  (`404`), then its `edit` decision and owner scope (`403`), with the record locked `FOR UPDATE`.
- **B5. Approvers by email.** `{user: <email>}` resolves through `users.email` (lowercased); an
  anonymized user's email no longer matches, so they are `APPROVER_UNAVAILABLE`. The process's
  `x-kn-ref` to `users` by key is checked by the reference guard's fallback to a keyed
  non-config collection.
- **B6. Declared reads.** The submit defaults hook declares only `approval-requests.status`. It
  also reads `users` (approvers, the submitter's manager) and `approval-processes` as the
  platform; declaring those would close submit to every profile that cannot read them (spec p2/24
  `StoredRead`), which is D5's accepted disclosure (`APPROVER_UNAVAILABLE` names a step, never a
  user).
- **B7. The event names the request in its payload.** The record event of an approval's write
  carries `approvalRequest` in the payload beside `flowRun`, not as a new envelope member: the
  envelope schema is shared by every event type. History has the `approvalRequest` relationship
  (C10).
- **B8. The pending set is not loaded.** `Condition::PendingApprover`'s in-memory form has no
  pending set yet, so `eval` answers it undecidable: SQL reads (get, list, include, aggregate)
  decide it, and realtime re-reads, as C14 allows. A write's in-memory scope check treats an
  undecidable row as outside, so an approver who cannot otherwise read a request gets `404`
  rather than `403` on a `PATCH` of it.
- **B9. Left to spec p3/12** (the approvals inbox and record panel, which reads these paths): the
  record path's own refusals (`400 required` when only one of `filter[collection]` and
  `filter[record]` is sent, and the guest's `403`) and `include=record` and `include=process`.
  Until then a record's reader reads its requests through the scope's collection branch: every
  request of a collection whose every row the caller reads; on an owner-scoped collection only the
  participants read them.
  Slice p3/12 built the record path and its refusals (spec p3/12 C5, D10 and D17).
- **B10. A flow's literals are checked when it runs.** `approval.submit`'s `collection` and
  `process` literals are not checked on save yet: a collection without `write` flow access is
  `Record.Forbidden` and an unknown process name `Approval.NotApplicable` at the step.
- **B11. C14 is a query condition.** The pending-approver branch is
  `core_query::Condition::PendingApprover`, which the read scope ORs with the owner condition on a
  user's read, rather than an `OwnerRule` variant: owner rules are compiled from the bundle, and
  this branch needs the caller, not the profile. Spec p2/25 → Owner template and p2/24 §2 say so.
- **B12. The internal tests are integration tests** on the core process (§6 → As built): most
  rules need the pipeline, the bundle and the database together, so they run through the record
  routes rather than as crate unit tests.
- **B13. A cascade carries the caller's owner exemption.** A cascade writes each child under an
  admission built from the bundle for the child's collection (spec p2/24 → Writer ownership). An
  owner exemption belongs to the profile and holds on every collection (spec p2/25 R2), so that
  admission keeps the caller's `edit` and `delete` exemptions and nothing else of its owner
  decisions. An exempt caller's delete of a master therefore deletes an `ADMIN_ONLY` locked detail
  and cancels its request (C11); a `LOCKED` detail refuses the whole delete.
- **B14. The pin guards do not declare their reads of requests.** C4's guard on `fields` and
  `collections` deletes, and the check on a changed `ownerField`, read pending requests as the
  platform. Declaring those reads (spec p2/24 §1) would close every field delete, and make
  `ownerField` read-only, for each profile that cannot read approval requests: every definer that
  is no approvals admin. They are a reviewed omission, as B6's: the `409 IN_USE` names only the
  caller's own field or collection and a count of pending requests, never a record, a user, a
  value or a step. The `ownerField` check still declares its read of processes (B15).
- **B15. Definers read processes.** `approval-processes` is written with `MANAGE_APPROVALS` and
  read by approvals admins and by every definer of collections (`CUSTOMIZE_APPLICATION`,
  `MODIFY_ALL_DATA`, the `collections` and `fields` write permissions). A process names fields
  and collections by key, so spec p2/08's graph guards read it when a definer deletes or renames
  one (G2, G4), and the bundle closes a guard that reads a type the caller cannot read (spec
  p2/24 §1). Read by approvals admins only, processes made `fields.name` read-only, so no definer
  without `MANAGE_APPROVALS` could create a field, Solution Manager included. A definer now sees
  the processes that name its definitions, as it sees the list views that do. kn-protocol's
  `openapi/core/approvals.yaml` says so.
- **B16. The save check validates the shapes.** A write through the API checks no `JSON`
  field's `schema` (spec p2/08 checks the config tree's items; the API path leaves each type's
  shape to its own check, as a theme's and a list view's). The save check (C12) first checks
  `steps` against kn-protocol `approval-process.v1#/properties/steps` and `fieldUpdates` against
  its `$defs/fieldUpdates`, with one error per failing keyword at its pointer (`minItems` at
  `/data/attributes/steps` for an empty list), then the rest of C12. kn-core's
  `core_metadata::theme::shape` now takes a fragment id.
