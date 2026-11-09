# P3.12 — Approvals in the app: the inbox, record-page actions, the timeline and flow launches

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09.
> Security slice for its kn-core read paths: a record read serves the caller's approval state, and
> record readers get a projected read of the record's flow runs, which spec p3/03 C15 keeps
> admin-only (CLAUDE.md rule 10, kn-core authz paths). The rest is UI on existing authorization.
> Reviewed by the reviewer bot (§9).
> **Repos:** kn-core (`meta.approval` on a record read, the record scope of `flow-runs`, a launch's
> `record`, `flowDisplayName`, the assignment's served members, the seeded route, view, menu link,
> record actions list, `activity-sources` rows and `app` copy, the menu `count` and view
> `flow.launch` save checks, the setting), kn-sdk-web (`kn.record-detail`'s approval badge and lock,
> the timeline's message titles and detail line, `kn.record-list`'s `$user` filters, relationship
> row parameters, bindable title and live updates in a view, the view runtime's `flow` adapter),
> kn-shell (the five approval record actions, the menu count badge, the record page's approval
> events, the adapter's registration), kn-protocol (as spec text until Craig approves), kn-dev
> (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-09 ·
> **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths: `UI` = `kelta-ui/app/src`; `INBOX` =
`UI/pages/app/ApprovalsInboxPage/ApprovalsInboxPage.tsx`; `HOOK` = `UI/hooks/useMyApprovals.ts`;
`ODP` = `UI/pages/app/ObjectDetailPage/ObjectDetailPage.tsx`; `TL` =
`UI/components/ActivityTimeline/ActivityTimeline.tsx`; `SPEC2` =
`.claude/docs/specs/_archive/app-surfacing/2-approvals-inbox.md`; `FEC` =
`kelta-worker/src/main/java/io/kelta/worker/controller/FlowExecutionController.java`. Terms of
specs p3/02, p3/03, p3/07 and p3/11 (request, assignment, approver, approvals admin, record
scope, run, actor, launch) and of the p2 specs (view, route, slot, record action, menu,
`activity-sources`, `ui-messages`, read scope, hidden field, setup-grade) are used as defined
there. [`README.md`](README.md)'s design calls 6 and 8 apply.

## 1. Scope

Inventory row: `core.approvals.inbox`. It also builds the end-user half of
`core.approvals.runtime` (spec p3/11 built the API), the record timeline's approval and flow-run
entries that spec p2/30 left to Phase 3, and the view runtime's `flow` adapter that spec p2/29
left to the flow engine (p2/34 §4).

Today an approver opens an inbox of what waits on them, approves or rejects with a comment, and
sees a count in the shell's bell; a submitter submits a record from its page, sees it marked
pending, and recalls it from the inbox; every reader of a record sees its approvals and flow runs
on the record's timeline; an admin can run a flow from a custom page's button. Phase 3 does the
same jobs with metadata and a few generic mechanisms:

- **The inbox is a seeded app view** (`core.approvals.inbox` at `/app/approvals`): two
  `kn.record-list`s over spec p3/11's resources, "Waiting on me" and "My submissions". A row opens
  the record.
- **Decisions are made on the record page**, where the approver sees what they approve: five
  record actions (submit, approve, reject, recall, cancel) driven by the record's
  `meta.approval`, which says what this caller may do now.
- **The timeline's new entries are four `activity-sources` package rows**, with titles from
  `ui-messages`.
- **The count is a menu link's `count`**, a generic badge any menu link may carry.
- **Running a flow is the view runtime's `flow.launch` action**, so a tenant puts a "Run" button
  on any view, a record page's included; a launch names its record and shows on its timeline.

Its cases are `acceptance/automation/tests/approvals-ui.spec.ts` (`forSlice('p3/12')`), API and
browser cases in the Phase 3 suite. `acceptance/ui-runtime/` is counted in
`acceptance/gate/p2.yaml`, so new cases there would change a Phase 2 count.

### Terms

| Term | Meaning |
|---|---|
| approval state | A record's `meta.approval` (C1): what the caller may do about the record's approval now. |
| record scope (runs) | The projected read of one record's flow runs that a reader of the record has (C6). |
| count | A menu link's badge: the number of rows of one collection matching fixed filters (C10). |
| `$user` | The token `{"$user": "id"}`, a filter value the client replaces with the signed-in user's id (C10, C11). |

### Reference findings

1. **The inbox is two lists of 50 with inline decisions.** "Pending on me" reads
   `approval-step-instances` assigned to the caller and `PENDING`, with no sort and no paging;
   "My submissions" reads the caller's `approval-instances`, newest first (HOOK:77-80, 108-110;
   INBOX:211-220). A pending row shows the collection, eight characters of the record id and
   "waiting since"; the submitter is loaded but not shown (INBOX:115-129; HOOK:96). Approve and
   Reject sit on the row, so the approver decides without opening the record (INBOX:132-152); a
   submission row has Recall while pending, behind "Withdraw this record from approval?"
   (INBOX:185-197, 279-286). A failure is one toast, "Action failed — the step may no longer be
   pending" (INBOX:59-91).
2. **Every action is RPC.** `POST /api/approvals/{instanceId}/approve|reject|recall` with
   `{comments}` (INBOX:56-58, 79); the record page submits with `POST /api/approvals/submit`
   `{collectionId, recordId}` and no process (ODP:646-651).
3. **The count mixes two things.** The shell adds pending approvals and unread chats into one
   `inboxCount`, shown as a red dot on the bell and as "99+" at most on the inbox item
   (`UI/shells/EndUserShell/EndUserShell.tsx:39-40, 108-115`;
   `UI/shells/EndUserShell/NotificationBell.tsx:140-160`). It refreshes every 60 s and on realtime
   changes of the approval collections (HOOK:75, 105; `UI/realtime/invalidation.ts:22-24`).
4. **The record page offers submit only, and the lock is display.** Submit shows when the caller
   can edit, an active process exists for the collection and nothing is pending (ODP:673-681),
   from three calls that read every process of the collection (`UI/hooks/useRecordApprovalState.ts:36-58`).
   A "Pending Approval" badge and a lock icon show (ODP:853-860), but Edit stays enabled
   (ODP:664), and approve, reject and recall are not on the page at all. The admin record page's
   older bar submits as `userId: 'system'` and reads its status from every instance of the tenant
   (`UI/components/RecordActionsBar/RecordActionsBar.tsx:95-102, 118-130`).
5. **The timeline is read-only and terse.** Approvals come from `approval-instances` filtered by
   record (TL:291-300), as one "submitted" entry and one completion entry with no actor, comment
   or step (TL:492-523); flow runs from `/api/flows/record-executions` (TL:360-366) as the flow's
   name and status (TL:585-596). Inline decisions on the timeline were deferred (SPEC2:16-18).
6. **No end user starts a flow.** Quick actions have no flow type
   (`UI/types/quickActions.ts:17-18`); a custom page's button can `runFlow`
   (`UI/pages/PageBuilderPage/model/pageModel.ts:39`;
   `UI/pages/PageBuilderPage/runtime/executeAction.ts:26-28, 125-146`), but the server refuses a
   non-admin launch (FEC:118-123; spec p3/03 R3).
7. **Who sees what is client-side.** The inbox route has no gate and the user menu links it for
   everyone (`UI/App.tsx:1556-1558`; `UI/components/UserMenu/UserMenu.tsx:331-335`); the server
   matches the caller to the assignee or the submitter (SPEC2:111-112), but every user reads every
   approval (spec p3/11 C13).
8. **One end-to-end case, skipped by default**
   (`e2e-tests/tests/end-user/approvals-inbox.spec.ts:23-28`).

Production (Kelta's database, aggregate counts, 2026-11-09): 1 approval process in 1 tenant; 45
requests, all in the last 90 days (35 approved, 1 rejected, 9 pending), in that tenant. 0 quick
actions and 0 of 23 custom pages hold a `runFlow` action; 45 autolaunched flows in 21 tenants
have never run.

## 2. Behavior to keep

| # | Behavior | Reference |
|---|---|---|
| R1 | An approver lists what waits on them, oldest first, and opens each. | INBOX:94-129; HOOK:77-80 |
| R2 | A submitter lists what they submitted, newest first, with each one's status. | INBOX:180-197; HOOK:108-110 |
| R3 | An approver approves or rejects with an optional comment; a decision that is no longer possible says so. | INBOX:56-91; `UI/components/ApprovalActionDialog/ApprovalActionDialog.tsx:41-66` |
| R4 | A submitter recalls a pending request after confirming. | INBOX:185-197, 279-286 |
| R5 | A record editor submits the record from its page when a process exists and nothing is pending. | ODP:646-681 |
| R6 | A pending record is marked on its page, with a lock when it is locked. | ODP:853-860 |
| R7 | The shell shows how many approvals wait on the caller, at most "99+", and keeps it current. | finding 3 |
| R8 | A record's readers see its approvals and its flow runs on its timeline. | TL:291-300, 360-366, 492-523, 585-596 |
| R9 | An admin starts a flow from a button on a page. | finding 6 |
| R10 | The inbox and the record page update when an approval changes. | `UI/realtime/RealtimeProvider.tsx:18, 61`; `UI/realtime/invalidation.ts:22-24` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A record read serves the caller's approval state.** `GET /api/{collection}/{id}` (one record; never a list, an `include` or a write's answer) serves `meta.approval` when the collection has an active approval process or the record has a `PENDING` request, and omits it otherwise: `{"submittable": <bool>, "pending": null \| {"request", "submittedBy", "currentStep", "assignment"?, "recallable", "cancellable", "locked": {"update", "delete"}}}`. `submittable`: the collection has an active process, nothing is pending, and the caller passes the record's update gate (spec p3/11 C3 step 1); no process condition is evaluated, so a submit may still answer `409 APPROVAL_NOT_APPLICABLE`. `request`, `submittedBy` (a user id) and `currentStep` are the pending request's, which the record's readers read anyway (spec p3/11 C13). `assignment`: the caller's own `PENDING` assignment id, only while they are still available to decide (spec p3/11 C6). `recallable`: the caller would pass spec p3/11 C8's `RECALLED` check now (the submitter while the pinned process allows recall, or an approvals admin). `cancellable`: the caller holds `MANAGE_APPROVALS`. `locked.update` and `locked.delete`: spec p3/11 C11 would refuse this caller's update or delete now (`ADMIN_ONLY` against the caller's `ownerExemptEdit` and `ownerExemptDelete`). The lookups run in the read's `TenantTx` on the pending-request index and the caller's assignments; the process registry answers "has an active process" from memory, refreshed only by `ConfigChanged` (rule 3). | yes | finding 4: one read tells the page what to show, from the server's own rules, without reading processes (which need `MANAGE_APPROVALS`, spec p3/11 C1) |
| C2 | **Five record actions in the shell's app code**, keys `core.approvals.submit`, `core.approvals.approve`, `core.approvals.reject`, `core.approvals.recall` and `core.approvals.cancel` (catalog placement `record-action`, no `bundle`: the shell's own, so an app route may hold them, spec p2/33 R20). Each is `visible` only from `meta.approval`: submit when `submittable`; approve and reject when `pending.assignment` is set; recall when `recallable`; cancel when `cancellable`. Their menu labels are "Submit for approval", "Approve", "Reject", "Recall" and "Cancel approval". Each dialog has an optional comment (`approval-comment`, a textarea, at most the setting `approvals.comment-max-length`) and a confirm button (`approval-confirm`), sends one write and, on success, reloads the record and shows a toast: submit `POST /api/approval-requests` (relationship `record`, attribute `comment`, no `process`: spec p3/11 C3 takes the first that applies); approve and reject `PATCH /api/approval-assignments/{assignment}` (`status`, `comment`); recall and cancel `PATCH /api/approval-requests/{request}` (`status` `RECALLED` or `CANCELLED`, `completionComment`), recall and cancel behind a confirmation. A refusal shows its own message in the dialog (`approval-error`) and keeps the comment: `APPROVAL_NOT_APPLICABLE` "No approval process applies to this record.", `APPROVER_UNAVAILABLE` "No approver is available for step {meta.step}.", `APPROVAL_PENDING` and `APPROVAL_NOT_PENDING` "This approval changed. Reload to see it." (and the record reloads), `APPROVAL_OUTCOME_REFUSED` "The record's rules refused this outcome.", any other the shell's generic error. | yes | R3–R5; findings 1, 2, 4: all four actions on the page, as resource writes; the approver decides with the record in view |
| C3 | **The record page shows the state and honours the lock.** `kn.record-detail` shows a "Pending approval" badge (`record-approval-badge`) while `meta.approval.pending` is set, with a lock icon when `locked.update`; when `locked.update` it hides Edit and turns inline editing off, and when `locked.delete` it leaves Delete out of the menu. The seeded route `core.app.record` lists the five actions in its `actions` param. A form reached by URL still saves through the server, whose `409 RECORD_LOCKED` the form shows. | yes | R6; finding 4: today Edit stays on a locked record |
| C4 | **The record page follows approval events.** While a record page whose record has `meta.approval` is mounted, the shell holds realtime subscriptions to `approval-requests` and `approval-assignments`; an event whose row names this record (`collection` and `record`) reloads the record, and with it the timeline (spec p2/30 C12 keys the timeline under the record). Events reach only callers spec p3/11 C13's scope admits; another reader sees the change on their next load. | yes | R10 |
| C5 | **An assignment serves its request's record and submitter.** Spec p3/11 C5's assignment gains `collection` (the request's collection name), the relationships `record` (polymorphic, as the request's) and `submittedBy` (`users`), all copied from the request when the assignment is written and never changed; and `createdAt` is when its step started. `filter` admits them, `approver` and `status`; `sort` admits `createdAt` and `decidedAt`. Its schema (`collection-schema`) is readable by every caller with `API_ACCESS`, as is the request's, so `kn.record-list` renders both. Amends spec p3/11 C5. | yes | the inbox lists assignments without an `include` (`kn.record-list` has none) and links each to its record |
| C6 | **A record's readers read its runs, projected.** `GET /api/flow-runs` with both `filter[collection]` and `filter[record]` (spec p3/07 C8), by a caller without `MANAGE_WORKFLOWS`: the record's read gate runs as the caller first; when it fails the answer is an empty page (as spec p3/11 C13), and when it passes the page holds that record's runs that are not `test`, each with only `status`, `flowName`, `flowDisplayName`, `trigger` reduced to `{type}`, `queuedAt`, `startedAt` and `finishedAt`, and the relationships `actor` and `record`. Every other attribute and relationship is a hidden field of spec p2/24 for this read: absent, and naming one in `filter`, `sort` or `fields` answers `403 FORBIDDEN` with `source.parameter` and no value. `include` answers `400 INVALID_QUERY` at `include`. Without both filters, `GET /api/flow-runs`, `GET /api/flow-runs/{id}` and its steps stay `MANAGE_WORKFLOWS`-only (spec p3/03 C15). The projection is one typed read scope the access stage makes (spec p2/24 §2's one maker), not a filter in the handler. Amends spec p3/03 C15. | yes | R8: spec p3/03 C15 promised record readers a run's status, never its data |
| C7 | **A run serves `flowDisplayName`**, the pinned version's `displayName` (its `flowName` when it has none). Amends spec p3/03's resource schema. | yes | a timeline names the flow as its admin titled it; the flow itself is admin-only |
| C8 | **A launch may name its record.** `POST /api/flow-runs` takes an optional polymorphic relationship `record` (`{"type": "<collection>", "id": "<id>"}`). The record's read gate runs as the caller; an unknown collection or a record they cannot read is `400 reference` at `/data/relationships/record`, the same answer for both. The run gets the `record` relationship (so it shows on the timeline and in `filter[record]`) and `$.record`, built as spec p3/07 C6 builds a record trigger's (the record as the actor reads it, read at the launch); `trigger.type` stays `launch` and `manual`'s `runState` gains the optional `record`. A retry keeps it (spec p3/03 C13). Amends spec p3/03 C1 and C2. | yes | R8, R9: a flow run from a record page is about that record |
| C9 | **The timeline's approval and flow-run entries are four `activity-sources` rows** of kn-core's package (spec p2/30 → Activity sources), each `kind: entries`: **`approval-submissions`** (`/api/approval-requests`, `filter[collection][eq]={collection}`, `filter[record][eq]={id}`, `sort=-submittedAt`; time `submittedAt`, actor `submittedBy`, title `core.activity.approvalSubmitted`, detail `comment`); **`approval-decisions`** (`/api/approval-assignments`, the same two filters, `filter[status][in]=APPROVED,REJECTED`, `sort=-decidedAt`; time `decidedAt`, actor `approver`, title `core.activity.approvalDecision` by `status`, detail `comment`); **`approval-endings`** (`/api/approval-requests`, the two filters, `filter[status][in]=RECALLED,CANCELLED`, `sort=-completedAt`; time `completedAt`, actor `completedBy`, title `core.activity.approvalEnded` by `status`, detail `completionComment`); **`flow-runs`** (`/api/flow-runs`, `filter[collection]={collection}`, `filter[record]={id}`, `sort=-queuedAt`; time `queuedAt`, actor `actor`, title `core.activity.flowRun` by `status`). The row type gains three optional attributes: `titleMessage` (a `ui-messages` key of area `app`), `titleVariant` (an attribute of the result) and `detailField` (an attribute shown as a second line of text). The block shows the message `<titleMessage>.<variant value>` when it exists, else `<titleMessage>`; its `{name}` placeholders take the result's attribute values as text (a missing one renders empty); then `titleField`, then the source's name. A row with `titleVariant` and no `titleMessage` is refused at package load. The `en` copy: `core.activity.approvalSubmitted` "Submitted for approval"; `core.activity.approvalDecision.APPROVED` "Approved at {step}" and `.REJECTED` "Rejected at {step}"; `core.activity.approvalEnded.RECALLED` "Recalled" and `.CANCELLED` "Approval cancelled"; `core.activity.flowRun.QUEUED`, `.RUNNING`, `.WAITING`, `.SUCCEEDED`, `.FAILED`, `.CANCELLED` "{flowDisplayName} queued", "… running", "… waiting", "… succeeded", "… failed", "… cancelled". Amends spec p2/30 → Activity sources. | yes | R8; finding 5: who decided, at which step and why, with each entry's own time; spec p2/30 said "with no shell change": titles need copy, and copy is data |
| C10 | **A menu link may carry a `count`**: `{"collection": <name>, "filters": [{"field", "op": "eq", "value"}]}` (one to three filters; `value` a string, number, boolean or `$user`). The shell asks `GET /api/{collection}/_aggregate` with those filters, `$user` replaced by the signed-in user's id, and shows the one group's `count` on the link (`nav-count-<key>`, "99+" above 99, nothing at 0). A `401`, `403` or `404` hides the badge without a message; another failure hides it and logs once. It asks again when a realtime event of that collection arrives (coalesced as spec p2/02 S1) and when the window regains focus; never on a timer. Write checks, each `400` at its pointer under `/data/attributes/items/<n>/count`: `collection` names a collection (`reference` at `/collection`; an `x-kn-ref` graph edge, so deleting the collection is `409 IN_USE`), each `field` is one the collection serves and filters by `eq` (`unknownAttribute` at `/filters/<m>/field`), `op` is `eq` (`enum` at `/filters/<m>/op`), a `value` object is exactly `{"$user": "id"}` (`invalidToken` at `/filters/<m>/value`); and a menu holds at most the setting `ui.menus.max-counts` counts (`maxItems` at `/data/attributes/items`). Amends spec p2/22's link item and `ui-menu-items.v1`. | yes | R7: a generic badge (finding 3 mixed two counts in one); p2/34 C11 left counts to their modules |
| C11 | **`kn.record-list` grows four small things:** (a) a `fixedFilters` `value` may be `$user`, replaced before the request (no signed-in user: the list is empty, as an unsendable filter is); (b) `rowParams` may name a to-one relationship, whose related id fills the parameter, and may fill `collection` and `id` (spec p2/34 already lets it override them); (c) `title` is `x-kn-bindable` to `$message`; (d) wherever it renders, a route, a view or a slot, it holds a realtime subscription to its collection, so a list in a view updates live (today only route pages subscribe). Amends spec p2/34's `kn.record-list` and the catalog entry. | yes | the inbox is a view of two lists (C12), live (R10), with no inbox-only block |
| C12 | **The inbox is a seeded app view.** kn-core seeds the view `core.approvals.inbox` (area `app`): `kn.page-header` "Approvals"; `kn.record-list` `waiting` over `approval-assignments` (`fixedFilters` `approver` `eq` `$user` and `status` `eq` `PENDING`; columns `collection`, `step`, `submittedBy`, `createdAt`; `defaultSort` `createdAt`; title "Waiting on me"); `kn.record-list` `submitted` over `approval-requests` (`fixedFilters` `submittedBy` `eq` `$user`; columns `collection`, `status`, `currentStep`, `submittedAt`, `completedAt`; `defaultSort` `-submittedAt`; title "My submissions"); both with `rowActions` `[]`, `routes.detail` `core.app.record` and `rowParams` `{"collection": "collection", "id": "record"}`. The route `core.app.approvals` (`/app/approvals`, area `app`, chrome `app`, no `permissions`: anyone may be an approver) renders it, and the `default` menu gains the link `approvals` (icon `inbox`) with the count `approval-assignments` / `approver` `eq` `$user` / `status` `eq` `PENDING`. The page header is "Approvals", and the lists' titles "Waiting on me" and "My submissions". All copy, the record actions' included, is `ui-messages` rows of area `app` (`core.approvals.*`, `core.activity.*`), seeded by kn-core, which a tenant overrides as any copy (spec p2/41 → Copy). A tenant that runs no approvals removes the link from its menu. | yes | R1, R2, R7; finding 7: anyone may be an approver, and the scope (spec p3/11 C13) shows each caller only theirs |
| C13 | **The view runtime's `flow` adapter**: one operation, `flow.launch`, input `{flow, collection?, id?, input?}`. `flow` is a flow's `name` and must be a literal; `collection` and `id` (both or neither, literals or bindings such as `$route`) name the record (C8); `input` is the run input (literal or bindings, at most what spec p3/03 admits). It resolves the flow by name (`GET /api/flows?filter[name][eq]=`), launches (`POST /api/flow-runs`) and resolves when the launch answers `201`; it does not wait for the run. A refusal is the action's failure (spec p2/29: Retry and Cancel, never resubmitted), so a member's click fails with the launch's `403 FLOW_NOT_LAUNCHABLE` (spec p3/03 R3). The shell registers it. A view save checks every `flow.launch` (kn-core's `ui-views` check and kn-sdk-web's `check.ts`): a literal `flow` naming no flow is `400 reference` at `/data/attributes/definition/actions/<id>/input/flow`, a bound one `400` with the diagnostic `VIEW_ACTION_INVALID`; the literal is an `x-kn-ref` graph edge, so deleting the flow is `409 IN_USE`. Amends spec p2/29 → Sources, actions and bounds. | yes | R9 through the view builder that replaced the page builder (`core.ui-meta.page-builder`); p2/29 Q2 left the adapter to the flow slice |
| C14 | **Setting** `ui.menus.max-counts` (integer 0–20, default 5, platform and tenant scope, at most inherited). | no | rule 1: a bound on badge requests per page |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Approve and reject buttons on the inbox row | the approver decides on the record page, with the record in view (C2); the row opens it | INBOX:132-152 |
| One count for approvals and chat | a count is per link (C10); chat is not in Phase 3 | finding 3 |
| The 60 s polling of the inbox and count | realtime and focus refresh them (C4, C10, C11) | HOOK:75, 105 |
| `GET /api/approvals/status`, `/lock-status` and the process read on the record page | one `meta.approval` (C1) | `UI/hooks/useRecordApprovalState.ts:36-58` |
| The admin record page's submit bar | one record page; it submitted as `system` | `UI/components/RecordActionsBar/RecordActionsBar.tsx:95-130` |
| Choosing a process at submit | a submitter cannot read processes (spec p3/11 C1); the first that applies is taken, as today | ODP:646-651 |
| A page action that waits for the run (`awaitResult`) | 0 pages use `runFlow`; a run's data is admin-only (spec p3/03 C15); a view shows the run's status on the record's timeline | `UI/pages/PageBuilderPage/runtime/executeAction.ts:125-146` |
| Members starting flows | spec p3/03 R3 keeps member-launchable flows `later`; `flow.launch` fails closed for them | FEC:118-123 |
| A flow quick action | 0 quick actions (`core.ui-meta.quick-actions` is `later`) | `UI/types/quickActions.ts:17-18` |
| Inline approval on the timeline | deferred today too; the record's actions sit beside it | SPEC2:16-18 |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. Decide on the record page, not on the inbox row.** Today's inline buttons let an approver
  approve what they have not opened. The row is one click from the record, whose page carries
  the actions and the record itself; spec p3/11 C14 gives a pending approver that read.
- **D2. `meta.approval` instead of a client that reads the approval resources.** A record action's
  `visible` is synchronous over the record (`RecordAction.visible`), and the rules (recall
  allowed, the lock's `ADMIN_ONLY` exemption, the approver's availability) are the server's.
  One served member keeps the client from re-implementing them and costs two indexed lookups per
  single-record read of a collection with a process. It is not on lists.
- **D3. `submittable` is a hint.** Evaluating every process's entry condition on each read would
  show a reader, before any write, which records qualify (spec p3/11 D5 bounds that only at
  submit). The action shows when the collection has a process and the caller may update; a
  submit that no process applies to says so in the dialog.
- **D4. A generic count and a generic `$user`.** The inbox badge is the first count, but "my open
  cases" is the same mechanism. `$user` is a closed token (`{"$user": "id"}`), not a new binding
  kind of spec p2/29, so no other position accepts it.
- **D5. Run timeline entries for every reader, with no data.** Spec p3/03 C15 keeps a run's data
  admin-only; the projection (C6) serves the facts a timeline shows, and the flow's display name,
  which today's timeline shows to every reader too.
- **D6. The inbox link is in every tenant's default menu.** Anyone may be an approver, and today's
  link shows for everyone (finding 7). Of today's 22 tenants one uses approvals; the others drop
  the link from their menu, which is data (rule 1), instead of the shell guessing.

## 6. Test map

### Black-box (`acceptance/automation/tests/approvals-ui.spec.ts`, `forSlice('p3/12')`)

API cases need `MEMBER_TOKEN` (the member submits or approves); browser cases sign tenant A's
admin in through the shell (support/browser.ts) and need `MEMBER_TOKEN` too.

| Rule | Test |
|---|---|
| C1 | `approvals-ui.spec.ts › a record serves each reader's approval state` |
| C1, C3 | `approvals-ui.spec.ts › the lock state follows ADMIN_ONLY` |
| C5, C10 | `approvals-ui.spec.ts › an approver counts and lists what waits on them` |
| C6, C8 | `approvals-ui.spec.ts › a record's readers see its runs' status and never their data` |
| C7, C8 | `approvals-ui.spec.ts › a launch names its record` |
| C9 | `approvals-ui.spec.ts › the timeline's approval and run sources are package rows` |
| C3, C12 | `approvals-ui.spec.ts › the inbox, its route, its menu link and the record actions are seeded` |
| C10 | `approvals-ui.spec.ts › a menu count is checked on save` |
| C13 | `approvals-ui.spec.ts › a view's flow launch names an existing flow` |
| R1, R10, C11, C12 | `approvals-ui.spec.ts › the inbox lists what waits on me live and opens the record` |
| R3, C2 | `approvals-ui.spec.ts › an approver approves on the record page with a comment` |
| R4–R6, C2, C3 | `approvals-ui.spec.ts › a submitter submits and recalls on the record page, and the lock hides Edit` |
| R8, C9 | `approvals-ui.spec.ts › the timeline shows the submission, the decision and the run` |
| R7, C10 | `approvals-ui.spec.ts › the menu counts what waits on me and follows it live` |
| R9, C13 | `approvals-ui.spec.ts › a view button launches a flow on its record` |
| C2, C12 | `approvals-ui.spec.ts › the inbox and an approval dialog have no axe violations` |

### Internal

| Rule | Test | Repo |
|---|---|---|
| C1 | `core_api::records::approval_meta::absent_without_process_or_request`, `…::submittable_needs_update_and_nothing_pending`, `…::pending_serves_only_the_callers_assignment`, `…::recallable_follows_the_pinned_process_and_admins`, `…::locked_follows_admin_only_exemptions`, `…::never_on_lists_includes_or_writes`, `…::unavailable_approver_has_no_assignment` | kn-core |
| C5 | `core_approvals::assignment_copies_collection_record_and_submitter`, `…::assignment_filters_and_sorts` | kn-core |
| C6 | `core_authz::read_scope::run_record_scope_projects_runs` (attributes, relationships, tests excluded), `…::run_record_scope_hidden_fields_are_forbidden`, `…::run_record_scope_refuses_include`, `…::run_record_scope_unreadable_record_is_empty`, `…::runs_without_both_filters_stay_admin_only` | kn-core |
| C7, C8 | `core_flows::launch::record_relationship_sets_record_and_state`, `…::unreadable_record_is_reference`, `…::retry_keeps_the_record` | kn-core |
| C9 | `core_model::activity_sources::variant_needs_a_message`, `kn_core::package::activity_sources_rows_load`, `…::every_activity_message_has_its_variants` | kn-core |
| C10, C14 | `core_ui::menus::count_checks` (reference, field, op, token), `…::counts_per_menu_follow_the_setting`, `…::count_collection_is_a_graph_edge` | kn-core |
| C12 | `kn_core::package::approvals_inbox_view_route_and_link`, `…::record_route_lists_the_approval_actions` | kn-core |
| C13 | `core_ui::views::flow_launch_needs_an_existing_literal_flow`, `…::flow_launch_is_a_graph_edge` | kn-core |
| C3 | `RecordDetail.test.tsx › shows the approval badge and hides edit and delete when locked` | kn-sdk-web |
| C9 | `activity.test.ts › titles from a message and its variant, then titleField`, `…› a detail line from detailField` | kn-sdk-web |
| C11 | `RecordList.test.tsx › $user fills a fixed filter`, `…› rowParams take a relationship id`, `…› title is a bound message`, `…› a list in a view follows its collection's events` | kn-sdk-web |
| C13 | `view-runtime/check.test.ts › flow.launch needs a literal flow`, `ViewRuntime.test.tsx › flow.launch launches with the record and fails closed on refusal` | kn-sdk-web |
| C2 | `src/approvals/actions.test.tsx › each action is visible from meta.approval`, `…› each dialog sends its document`, `…› each refusal shows its message and keeps the comment` | kn-shell |
| C4 | `src/approvals/events.test.tsx › an approval event for this record reloads it` | kn-shell |
| C10 | `src/chrome/MenuCount.test.tsx › shows the count, 99+, nothing at 0`, `…› hides on 401, 403, 404`, `…› refreshes on an event and on focus` | kn-shell |
| C13 | `src/views/adapters.test.ts › the flow adapter is registered` | kn-shell |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `openapi/core/records.yaml`: `meta.approval` on `GET /api/{collection}/{id}` (C1).
- `schemas/resources/approval-assignments.v1.schema.json`: `collection`, `record`, `submittedBy`
  (C5).
- `schemas/resources/flow-runs.v1.schema.json`: `flowDisplayName` (C7), `record` on a launch (C8);
  `openapi` `GET /api/flow-runs`: the record scope's projection and errors (C6).
- `schemas/config/types/activity-sources.v1`: `titleMessage`, `titleVariant`, `detailField` (C9).
- `schemas/ui/ui-menu-items.v1.schema.json`: a link's `count` (C10).
- `schemas/ui/view.v1` (spec p2/29's action schema): the `flow` adapter's `flow.launch` input
  (C13).
- Error codes: none new (`invalidToken` is a pointer code of the menu check).
- Setting: `ui.menus.max-counts` (C14).
- The components catalog: the five record actions (placement `record-action`), `kn.record-list`'s
  props (C11).
- Test ids: `record-approval-badge`, `nav-count-<key>`, `approval-comment` (each dialog's
  textarea), `approval-confirm` (each dialog's submit button), `approval-error` (a dialog's
  refusal).

## 8. Docs to update

- kn-dev: [`README.md`](README.md) row 12's status; spec p3/11 C5 and C13's "slice 12's counts"
  (C5 here); spec p3/03 C1, C2, C15 and its schema (C6–C8); spec p2/30 → Activity sources (C9);
  spec p2/22 (C10); spec p2/34's `kn.record-list` (C11); spec p2/29 → Sources, actions and bounds
  (C13). This PR adds a line naming this spec to each; the implementer's PR updates them as built.
- `inventory/features.yaml`: `core.approvals.inbox` turns green.
- kn-core: `docs/runbooks/approvals.md` (the inbox and the record actions), `CLAUDE.md`.
- kn-sdk-web: `packages/blocks/README.md` (`kn.record-list`, the timeline, the `flow` adapter).
- kn-shell: `CLAUDE.md` (the approval actions, the menu count).

## 9. Review

Pending: the reviewer bot reviews this draft before the PR merges; its findings are answered here.
