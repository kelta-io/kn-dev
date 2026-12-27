# P3.12 — Approvals in the app: the inbox, record-page actions, the timeline and flow launches

> **Status:** ✅ Built 2026-11-09: kelta-io/kn-protocol#175 and #177; kelta-io/kn-sdk-web#71 and #72
> (v0.8.0, v0.8.1); kelta-io/kn-shell#95, #96, #97 and #98 (v0.9.0, v0.9.1); kelta-io/kn-core#204
> and #208 (v0.48.0; `kn` is pinned with it and kn-shell v0.9.1 by kelta-io/kn-dev#481).
> `acceptance/automation/tests/approvals-ui.spec.ts` passed 20/20 twice on a local all-in-one test
> stack at `KN_PHASE=3`, built from kn-core `main` with #204 and #208 and kn-shell with #97 on
> kn-sdk-web #72. Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09.
> Security slice for its kn-core read paths: a record read serves the caller's approval state, and
> record readers get a projected read of the record's flow runs, which spec p3/03 C15 keeps
> admin-only (CLAUDE.md rule 10, kn-core authz paths). The rest is UI on existing authorization.
> Reviewed by the reviewer bot on 2026-11-09: 3 blockers, 8 major and 10 minor findings, all
> answered (§9).
> **Repos:** kn-core (`meta.approval` on a record read, the record scope of `flow-runs`, the
> `manual` trigger's `collection` and a launch's `record`, `flowDisplayName`, the assignment's
> served members, the seeded route, view, menu link, record actions list, `activity-sources` rows
> and `app` copy, the menu `count` and view `flow.launch` save checks, the settings), kn-sdk-web (`kn.record-detail`'s approval badge and lock,
> the timeline's message titles and detail line, `kn.record-list`'s `$user` filters, relationship
> row parameters, bindable title and live updates in a view, the view runtime's `flow` adapter and its
> confirmation),
> kn-shell (the five approval record actions, the menu count badge, the record page's approval
> events, the adapter's registration), kn-protocol (as spec text until Craig approves), kn-dev
> (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-09 ·
> **Implementer session:** the p3/12 implementer session, 2026-11-09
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
6. **A member starts only member-launchable flows.** Quick actions have no flow type
   (`UI/types/quickActions.ts:17-18`); a custom page's button can `runFlow`
   (`UI/pages/PageBuilderPage/model/pageModel.ts:39`;
   `UI/pages/PageBuilderPage/runtime/executeAction.ts:26-28, 125-146`). The server refuses a
   non-admin launch unless the flow is a `SCREEN` flow or its trigger config says
   `memberLaunchable` (FEC:118-123, 545-561). Phase 3 keeps member-launchable flows `later`
   (`core.flows.member-launchable`, spec p3/03 R3).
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
| C1 | **A record read serves the caller's approval state.** `GET /api/{collection}/{id}` (one record; never a list, an `include` or a write's answer), for a signed-in user (`Actor::User`; never a guest, spec p2/25), serves `meta.approval` when the collection has an active approval process or the record has a `PENDING` request, and omits it otherwise: `{"submittable": <bool>, "pending": null \| {"request", "submittedBy", "currentStep", "assignment"?, "recallable", "cancellable", "locked": {"update", "delete"}}}`. `submittable`: the collection has an active process, nothing is pending, and the caller passes the record's update gate (spec p3/11 C3 step 1); no process condition is evaluated, so a submit may still answer `409 APPROVAL_NOT_APPLICABLE`. Its ids are wire ids (spec p10/09 R14): `request` `apr_…`, `submittedBy` `usr_…`, `assignment` `aas_…`, each the id the resource's own route serves and takes. `request`, `submittedBy` (a user id) and `currentStep` are the pending request's, which the record's readers read anyway (spec p3/11 C13). `assignment`: the caller's own `PENDING` assignment id, only while they are still available to decide (spec p3/11 C6). `recallable`: the caller would pass spec p3/11 C8's `RECALLED` check now (the submitter while the pinned process allows recall, or an approvals admin). `cancellable`: the caller holds `MANAGE_APPROVALS`. `locked.update` and `locked.delete`: the pinned process's editability would refuse this caller's update or delete of the record even if they had the right to make it (spec p3/11 C11: always under `LOCKED`; under `ADMIN_ONLY` unless the caller's profile is `ownerExemptEdit`, or `ownerExemptDelete` for a delete), so a caller who may not update the record anyway still sees `true` and the page shows the lock. The lookups run in the read's `TenantTx` on the pending-request index and the caller's assignments; the process registry answers "has an active process" from memory, refreshed only by `ConfigChanged` (rule 3). | yes | finding 4: one read tells the page what to show, from the server's own rules, without reading processes (which need `MANAGE_APPROVALS`, spec p3/11 C1) |
| C2 | **Five record actions in the shell's app code**, keys `core.approvals.submit`, `core.approvals.approve`, `core.approvals.reject`, `core.approvals.recall` and `core.approvals.cancel` (catalog placement `record-action`, no `bundle`: the shell's own, so an app route may hold them, spec p2/33 R20). Each is `visible` only from `meta.approval`: submit when `submittable`; approve and reject when `pending.assignment` is set; recall when `recallable`; cancel when `cancellable`. Their menu labels are "Submit for approval", "Approve", "Reject", "Recall" and "Cancel approval". Each dialog has an optional comment (`approval-comment`, a textarea, at most the setting `approvals.comment-max-length`) and a confirm button (`approval-confirm`), sends one write and, on success, reloads the record and shows a toast: submit `POST /api/approval-requests` (relationship `record`, attribute `comment`, no `process`: spec p3/11 C3 takes the first that applies); approve and reject `PATCH /api/approval-assignments/{assignment}` (`status`, `comment`); recall and cancel `PATCH /api/approval-requests/{request}` (`status` `RECALLED` or `CANCELLED`, `completionComment`), recall and cancel behind a confirmation. A refusal shows its own message in the dialog (`approval-error`) and keeps the comment: `APPROVAL_NOT_APPLICABLE` "No approval process applies to this record.", `APPROVER_UNAVAILABLE` "No approver is available for step {meta.step}.", `APPROVAL_PENDING` and `APPROVAL_NOT_PENDING` "This approval changed. Reload to see it." (and the record reloads), `APPROVAL_OUTCOME_REFUSED` "The record's rules refused this outcome.", any other the shell's generic error. | yes | R3–R5; findings 1, 2, 4: all four actions on the page, as resource writes; the approver decides with the record in view |
| C3 | **The record page shows the state and honours the lock.** `kn.record-detail` shows a "Pending approval" badge (`record-approval-badge`) while `meta.approval.pending` is set, with a lock icon when `locked.update`; when `locked.update` it hides Edit and turns inline editing off, and when `locked.delete` it leaves Delete out of the menu. The seeded route `core.app.record` lists the five actions in its `actions` param. A form reached by URL still saves through the server, whose `409 RECORD_LOCKED` the form shows. | yes | R6; finding 4: today Edit stays on a locked record |
| C4 | **The record page follows approval events.** A realtime frame names a row, never its data (`{collection, changeType, recordId, timestamp}`, spec p2/02 C2). While a record page whose record has `meta.approval` is mounted, the shell holds subscriptions to `approval-requests` and `approval-assignments`. With a pending request, a frame whose `recordId` is `pending.request` (on requests) or `pending.assignment` (on assignments) reloads the record, and with it the timeline (spec p2/30 C12 keys the timeline under the record); every decision changes the request (its `currentStep` or `status`), so another approver's decision matches too. With nothing pending, an `approval-requests` `CREATED` frame, which may be any record's, reloads the record at most once per `ui.realtime.min-refetch-ms` (C14: the first frame at once when the last reload is older, later ones folded into one at the interval's end), and only while the document is visible (once on becoming visible, if a frame arrived meanwhile). Frames reach only callers spec p3/11 C13's scope admits; another reader sees the change on their next load. The record's own events reload it as on any record page (spec p2/02 S2). | yes | R10; frames carry no row data, so a frame is matched by id or bounded |
| C5 | **An assignment serves its request's record and submitter.** Spec p3/11 C5's assignment gains `collection` (the request's collection name), the relationships `record` (polymorphic, as the request's) and `submittedBy` (`users`), all copied from the request when the assignment is written and never changed; and `createdAt` is when its step started. `filter` admits them, `approver` and `status`; `sort` admits `createdAt` and `decidedAt`. `filter[collection]` and `filter[record]` stay spec p3/11 C13's record path: each needs the other (`400 required` alone), and the pair runs the record's read gate. A guest (spec p2/25) is refused that record path on both resources, `403 FORBIDDEN`, so no guest reads approval comments through a record (amends spec p3/11 C13). Its schema (`collection-schema`) is readable by every caller with `API_ACCESS`, as is the request's, so `kn.record-list` renders both. Amends spec p3/11 C5. | yes | the inbox lists assignments without an `include` (`kn.record-list` has none) and links each to its record |
| C6 | **A record's readers read its runs, projected.** For a signed-in user without `MANAGE_WORKFLOWS`, `GET /api/flow-runs` (and `GET /api/flow-runs/_aggregate`) is the record scope when, and only when, it has exactly one `filter[collection]` (or `filter[collection][eq]`) and exactly one `filter[record]` (or `filter[record][eq]`), each a single value. Any other operator on either (`neq`, `in`, `isnull`, `contains`, `ieq`, …), a repeat or a value list is `400 INVALID_QUERY` at that parameter before any read; a query without both stays `403 FORBIDDEN` (spec p3/03 C15). A guest (spec p2/25) is `403 FORBIDDEN` on every `flow-runs` path. The scope runs the record's read gate as the caller first: an unknown collection or a record they cannot read answers an empty page (as spec p3/11 C13). Otherwise the page holds that record's runs that are not `test` and have no `parentRun` (a child run's facts are its parent's), and leaves out a run whose pinned version has a `record` trigger with `fields` or a `condition` unless the caller reads every field those name (`fields`, and the condition's field references, spec p2/16), since such a run's existence says a field changed or met the condition. Each run serves only `status`, `flowName`, `flowDisplayName`, `trigger` reduced to `{"type"}`, `queuedAt`, `startedAt` and `finishedAt`, the relationships `actor` and `record` with `data` only, `links.self` and no `meta`. Every other attribute and relationship is a hidden field of spec p2/24 for this read, with p2/24's answers: absent; dropped silently from `fields[flow-runs]` (`200`); in `filter`, `sort`, `groupBy` or a measure (so `filter[test]` too), `403 FORBIDDEN` with `source.parameter` and no value (spec p2/24 contract §7 step 3); in `include`, `403 FORBIDDEN`. `include=actor` and `include=record` follow each target's own read scope, as on any read. A realtime subscription to `flow-runs` stays `MANAGE_WORKFLOWS`-only, so a member's timeline shows a new run on its next load; `GET /api/flow-runs/{id}` and its steps stay `MANAGE_WORKFLOWS`-only. The projection is one typed read scope the access stage makes (spec p2/24 §2's one maker), not a filter in the handler. Amends spec p3/03 C15 and p3/07 C8. | yes | R8: spec p3/03 C15 promised record readers a run's status, never its data |
| C7 | **A run serves `flowDisplayName`**, the pinned version's `displayName` (its `flowName` when it has none). Amends spec p3/03's resource schema. | yes | a timeline names the flow as its admin titled it; the flow itself is admin-only |
| C8 | **A manual flow may declare its collection, so its launch names a record.** Spec p3/07 C9 stays the one rule: a launch may name the relationship `record` only for a flow that declares a collection, and only a record of it. This slice adds the second way to declare one: the `manual` trigger type's `configSchema` gains an optional `collection` (`x-kn-ref` `{type: collections, by: name, scope: tenant, onDelete: restrict}`, as the `record` trigger's) and its `runState` an optional `record`. A launch of such a flow may name `record` (`{"type": "<collection>", "id": "<id>"}`): an unknown record or one the caller cannot read is `404`, one answer for both; a record of another collection (an unknown collection's name included) is `400 reference` at `/data/relationships/record`; an id whose prefix is not that of the collection its `type` names is `400 INVALID_ID` at the linkage's `id` before any lookup (spec p10/09 R22); naming `record` for a flow with no collection is `400 recordNotAllowed` there. The launch's own checks run first (spec p3/03 R2, R3). The run gets the relationship `record` and `$.record` as spec p3/07 C9 builds it (the record as the caller reads it, at the launch); `$.trigger` stays `{"type": "launch"}`, and a retry keeps both (spec p3/07 C8). A launch without `record` stays allowed (`$.record` absent). Amends spec p3/02 C14's `manual`, p3/03 C1 and C2, and p3/07 C9. | yes | R8, R9: a flow run from a record page is about that record, and a record trigger would also fire on every change |
| C9 | **The timeline's approval and flow-run entries are four `activity-sources` rows** of kn-core's package (spec p2/30 → Activity sources), each `kind: entries`: **`approval-submissions`** (`/api/approval-requests`, `filter[collection][eq]={collection}`, `filter[record][eq]={id}`, `sort=-submittedAt`; time `submittedAt`, actor `submittedBy`, title `core.activity.approvalSubmitted`, detail `comment`); **`approval-decisions`** (`/api/approval-assignments`, the same two filters, `filter[status][in]=APPROVED,REJECTED`, `sort=-decidedAt`; time `decidedAt`, actor `approver`, title `core.activity.approvalDecision` by `status`, detail `comment`); **`approval-endings`** (`/api/approval-requests`, the two filters, `filter[status][in]=RECALLED,CANCELLED`, `sort=-completedAt`; time `completedAt`, actor `completedBy`, title `core.activity.approvalEnded` by `status`, detail `completionComment`); **`flow-runs`** (`/api/flow-runs`, `filter[collection]={collection}`, `filter[record]={id}`, `sort=-queuedAt`; time `queuedAt`, actor `actor`, title `core.activity.flowRun` by `status`). The row type gains three optional attributes: `titleMessage` (a `ui-messages` key of area `app`), `titleVariant` (an attribute of the result) and `detailField` (an attribute shown as a second line of text). The block shows the message `<titleMessage>.<variant value>` when it exists, else `<titleMessage>`; its `{name}` placeholders take the result's attribute values as text (a missing one renders empty); then `titleField`, then the source's name. Load checks (kn-core `core-model`): an `entries` row needs `timeField` and either `titleField` or `titleMessage` (today it needs `titleField`); a row with `titleVariant` and no `titleMessage` is refused; `titleVariant` must name an enum attribute of the collection the row's `path` names, and a package row's messages must exist for every value of that enum (`<titleMessage>.<value>`). Every row's request, its `path` and `params` filled as kn-sdk-web's `sourceRequest` fills them, plus the block's `page[number]` and `page[size]`, answers `200` for any signed-in reader of the record (C6; spec p3/11 C13), so no timeline asks for what a projection refuses. The `en` copy: `core.activity.approvalSubmitted` "Submitted for approval"; `core.activity.approvalDecision.APPROVED` "Approved at {step}" and `.REJECTED` "Rejected at {step}"; `core.activity.approvalEnded.RECALLED` "Recalled" and `.CANCELLED` "Approval cancelled"; `core.activity.flowRun.QUEUED` "{flowDisplayName} queued", `.RUNNING` "{flowDisplayName} running", `.WAITING` "{flowDisplayName} waiting", `.SUCCEEDED` "{flowDisplayName} succeeded", `.FAILED` "{flowDisplayName} failed" and `.CANCELLED` "{flowDisplayName} cancelled". Amends spec p2/30 → Activity sources. | yes | R8; finding 5: who decided, at which step and why, with each entry's own time; spec p2/30 said "with no shell change": titles need copy, and copy is data |
| C10 | **A menu link may carry a `count`**: `{"collection": <name>, "filters": [{"field", "op": "eq", "value"}]}` (one to three filters; `value` a string, number, boolean or `{"$user": "id"}`). For a signed-in user (with none, as for a guest, the shell sends no request and shows no badge), the shell asks `GET /api/{collection}/_aggregate` with those filters, `$user` replaced by the user's id, through the standard SDK client (whose session handling applies to a `401`, spec p1/11), and shows the one group's `count` on the link (`nav-count-<key>`, "99+" above 99, nothing at 0). A `403` or `404` hides the badge without a message; another failure hides it and logs once. The shell renders at most `ui.menus.max-counts` counts across the menus on screen (menu order, then item order); the rest show no badge. It asks again on a realtime frame of that collection, at most once per `ui.realtime.min-refetch-ms` (C14: the first frame at once when the last ask is older, later ones folded into one at the interval's end; the provider's 100 ms coalescing, spec p2/02 S2, comes first); only while the document is visible (once on becoming visible, if a frame arrived meanwhile); after a `resync`, with a random delay of up to that interval; and when the window regains focus. Never on a timer. Write checks, each `400` at its pointer under `/data/attributes/items/<n>/count`, run under the author's read scope (a collection they cannot read answers as an unknown one, and a field their grants hide as an unknown one): `collection` names a collection (`reference` at `/collection`; an `x-kn-ref` graph edge, so deleting the collection is `409 IN_USE`), each `field` is one the collection serves and filters by `eq` (`unknownAttribute` at `/filters/<m>/field`), `op` is `eq` (`enum` at `/filters/<m>/op`), a `value` object is exactly `{"$user": "id"}` (`invalidToken` at `/filters/<m>/value`); and a menu holds at most `ui.menus.max-counts` counts (`maxItems` at `/data/attributes/items`; a lowered setting refuses no saved menu, and the shell's bound still holds). Amends spec p2/22's link item and `ui-menu-items.v1`. **A menu behind a closed button** (the app chrome's Views popover, spec p2/22 → Navigation; Craig, 2026-11-23: "Yes"): the button shows the sum of the counts its links show once open (`nav-views-count`, the same rules: "99+" above 99, nothing at 0; an unknown or failed count adds nothing). The chrome reads those links' counts (its first `ui.menus.max-counts` count links, item order) while the popover is closed, follows each as above, and the links' badges show the same values when it opens: one read per link, never one per badge. The sum, not one chosen link: the shell knows no link by key (rule 0). | yes | R7: a generic badge (finding 3 mixed two counts in one); p2/34 C11 left counts to their modules |
| C11 | **`kn.record-list` grows four small things:** (a) a `fixedFilters` `value` may be `$user`, replaced before the request (no signed-in user: the list is empty, as an unsendable filter is); (b) `rowParams` may name a to-one relationship, whose related id fills the parameter, and may fill `collection` and `id` (spec p2/34 already lets it override them); (c) `title` is `x-kn-bindable` to `$message`; (d) wherever it renders, a route, a view or a slot, it holds a realtime subscription to its collection, so a list in a view updates live (today only route pages subscribe). Amends spec p2/34's `kn.record-list` and the catalog entry. | yes | the inbox is a view of two lists (C12), live (R10), with no inbox-only block |
| C12 | **The inbox is a seeded app view.** kn-core seeds the view `core.approvals.inbox` (area `app`): `kn.page-header` "Approvals"; `kn.record-list` `waiting` over `approval-assignments` (`fixedFilters` `approver` `eq` `$user` and `status` `eq` `PENDING`; columns `collection`, `step`, `submittedBy`, `createdAt`; `defaultSort` `createdAt`; title "Waiting on me"); `kn.record-list` `submitted` over `approval-requests` (`fixedFilters` `submittedBy` `eq` `$user`; columns `collection`, `status`, `currentStep`, `submittedAt`, `completedAt`; `defaultSort` `-submittedAt`; title "My submissions"); both with `rowActions` `[]`, `routes.detail` `core.app.record` and `rowParams` `{"collection": "collection", "id": "record"}`. The route `core.app.approvals` (`/app/approvals`, area `app`, chrome `app`, no `permissions`: anyone may be an approver) renders it, and the `default` menu gains the link `approvals` (icon `inbox`) with the count `approval-assignments` / `approver` `eq` `$user` / `status` `eq` `PENDING`. The page header is "Approvals", and the lists' titles "Waiting on me" and "My submissions". All copy, the record actions' and the flow launch's included, is `ui-messages` rows of area `app` (`core.approvals.*`, `core.activity.*`, `core.flows.launch.*`), seeded by kn-core, which a tenant overrides as any copy (spec p2/41 → Copy). A tenant that runs no approvals removes the link from its menu. | yes | R1, R2, R7; finding 7: anyone may be an approver, and the scope (spec p3/11 C13) shows each caller only theirs |
| C13 | **The view runtime's `flow` adapter**: one operation, `flow.launch`, input `{flow, collection?, id?, input?}`. `flow` is a flow's `name` and must be a literal; `collection` and `id` (both or neither, literals or bindings such as `$route`) name the record (C8); `input` is the run input (literal or bindings, at most what spec p3/03 admits). On run it reads the flow (`GET /api/flows?filter[name][eq]=<flow>&fields[flows]=displayName`, which needs `MANAGE_WORKFLOWS`), then confirms (spec p2/41 R19): a dialog (`flow-launch-dialog`) titled by the copy `core.flows.launch.title` "Run this flow?", with the flow's `displayName` from that read in its own element (`flow-launch-name`), outside any message, and the buttons `core.flows.launch.run` "Run" (`flow-launch-confirm`) and `core.flows.launch.cancel` "Cancel". Run launches (`POST /api/flow-runs`) and resolves when the launch answers `201`; it does not wait for the run. Cancel ends the event's action list there, with no error and no run. A refusal of either request is the action's failure (spec p2/29: Retry and Cancel, never resubmitted): a member's click fails at the read (`403 FORBIDDEN`), before any dialog or launch, and starts no run. The shell registers the adapter. **Author limit** (spec p2/41 R16): adding or changing a `flow.launch` in a view's `actions` needs the author to hold `MANAGE_WORKFLOWS` now, else `403 VIEW_AUTHOR_NOT_PERMITTED` at `/data/attributes/definition/actions/<id>`, checked before the save checks below, so an author without it learns no flow name and makes no graph edge; removing one is free. **Save checks** (kn-core's `ui-views` validator and kn-sdk-web's `check.ts`, as spec p2/29's diagnostics): a literal `flow` naming no flow is `VIEW_ACTION_UNRESOLVED` at `/actions/<id>/input/flow` (a warning on a draft; on a published view `422 VIEW_INVALID` with that diagnostic at `/data/attributes/definition/actions/<id>/input/flow`), and a bound `flow` is `VIEW_ACTION_INVALID` there (always an error); the literal is an `x-kn-ref` graph edge, so deleting the flow is `409 IN_USE`. Amends spec p2/29 → Sources, actions and bounds. **Amended by kn-dev spec p8/19 R16, R17:** the adapter reads `GET /api/launchable-flows?filter[name][eq]=<flow>&fields[launchable-flows]=displayName` instead of `/api/flows`; an empty page fails the action before any dialog or launch; after the `201` it has the page's sources read again. | yes | R9 through the view builder that replaced the page builder (`core.ui-meta.page-builder`); p2/29 Q2 left the adapter to the flow slice |
| C14 | **Settings** `ui.menus.max-counts` (integer 0–20, default 5) and `ui.realtime.min-refetch-ms` (integer 1000–600000, default 10000), each of platform, tier and tenant scope with `exposure: client`, so the shell reads them. | no | rule 1: bounds on badge requests per page and on refetches driven by frames that do not say which row changed |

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
| Members starting member-launchable flows (`SCREEN`, `memberLaunchable`) | spec p3/03 R3 keeps them `later` (`core.flows.member-launchable`); a member's `flow.launch` fails closed at the flow read (C13) | FEC:118-123, 545-561 |
| Recall on the inbox row | the record page carries Recall (C2); a submitter who has since lost the record's read recalls with `PATCH /api/approval-requests/{id}`, or an approvals admin cancels | INBOX:185-197 |
| A flow quick action | 0 quick actions (`core.ui-meta.quick-actions` is `later`) | `UI/types/quickActions.ts:17-18` |
| Inline approval on the timeline | deferred today too; the record's actions sit beside it | SPEC2:16-18 |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. Decide on the record page, not on the inbox row.** Today's inline buttons let an approver
  approve what they have not opened. The row is one click from the record, whose page carries
  the actions and the record itself; spec p3/11 C14 gives a pending approver that read. Residual:
  under `ADMIN_ONLY` an owner-exempt editor may change the record after the approver opened it.
  The page reloads on the record's own events (spec p2/02 S2), so the approver sees the edit
  unless it lands in the moment before they confirm; a decision does not carry the record's
  version, as today. The process author chose to exempt that editor.
- **D2. `meta.approval` instead of a client that reads the approval resources.** A record action's
  `visible` is synchronous over the record (`RecordAction.visible`), and the rules (recall
  allowed, the lock's `ADMIN_ONLY` exemption, the approver's availability) are the server's.
  One served member keeps the client from re-implementing them and costs two indexed lookups per
  single-record read of a collection with a process. It is not on lists. Residual: its presence
  tells a reader of the record that its collection has an active process; the process itself
  (conditions, steps, approvers) stays `MANAGE_APPROVALS`-only, and the submit action would show
  the same.
- **D3. `submittable` is a hint.** Evaluating every process's entry condition on each read would
  show a reader, before any write, which records qualify (spec p3/11 D5 bounds that only at
  submit). The action shows when the collection has a process and the caller may update; a
  submit that no process applies to says so in the dialog.
- **D4. A generic count and a generic `$user`.** The inbox badge is the first count, but "my open
  cases" is the same mechanism. `$user` is a closed token (`{"$user": "id"}`), not a new binding
  kind of spec p2/29, so no other position accepts it. Kn-dev spec p8/18 makes it one of three
  relative values (`$user`, `$today`, `$now`) in one grammar, `relative-value.v1`; see that spec
  for where each may stand and how the client binds it.
- **D5. Run timeline entries for every reader, with no data.** Spec p3/03 C15 keeps a run's data
  admin-only; the projection (C6) serves the facts a timeline shows, and the flow's display name,
  which today's timeline shows to every reader too. A run whose record trigger names a field the
  reader cannot read is left out, so its existence says nothing about that field. `actor` is
  served: who a flow acts as is no secret from the record's readers, since its writes on the
  record carry that user in the record's history (spec p2/30). Residuals: a run's outcome
  (`SUCCEEDED` or `FAILED`) can depend on step logic over data the reader cannot see, one bit per
  run, as a validation rule's refusal (spec p2/26); and `currentStep` (C1) can show that a step
  whose condition reads a hidden field was skipped, as spec p3/11 D5 bounds process selection.
  In both, an admin wrote the logic.
- **D6. The inbox link is in every tenant's default menu.** Anyone may be an approver, and today's
  link shows for everyone (finding 7). Of today's 22 tenants one uses approvals; the others drop
  the link from their menu, which is data (rule 1), instead of the shell guessing.
- **D7. The `flow` adapter reads the flow before it launches.** A launch by name in one request
  would let a member's click reach the launch's `FLOW_NOT_LAUNCHABLE`; reading first gives the
  confirmation its `displayName` from the server (spec p2/41 R19) and costs nothing while members
  cannot launch. When `core.flows.member-launchable` lands, that slice gives the adapter a read a
  member may make. **Amended by kn-dev spec p8/19 R16:** that read is `/api/launchable-flows`.
- **D8. A manual flow may declare its collection.** A "Run" button on a record needs a flow about
  that record; a record trigger would also fire on every change. The `manual` trigger's optional
  `collection` keeps one launch rule (spec p3/07 C9), and the designer's record picker and
  `$.record` suggestions already follow any trigger config that names a collection (spec p3/13
  C9, C15).

Decided while building (the implementer):

- **D9. `meta.approval` is one indexed statement per single-record read, with no process registry.**
  The statement finds the collection's active process and the record's pending request in the
  read's `TenantTx`; nothing is cached, so nothing needs a `ConfigChanged` refresh (rule 3). It
  replaces C1's "the process registry answers from memory".
- **D10. A guest gets `401`, not `403`.** A guest cannot be granted a system collection, so the
  guest check answers first with spec p2/25's uniform `401` on the approvals record path (C5) and
  on every `flow-runs` path (C6); the access stage also refuses a guest there, as a backstop.
- **D11. C1's facts.** `assignment` is served while its approver holds `API_ACCESS` (the read
  already shows the user active and a reader of the record); it is absent, not `null`, when the
  caller has none. `locked` follows the pipeline's lock rule with the caller's owner exemptions; a
  refused update gate is `submittable: false`, not an error. Recall shares one rule with
  spec p3/11's `RECALLED` check (`core_approvals::submit`).
- **D12. C5's record path.** The assignment's `collection`, `record` and `submittedBy` were already
  stored by slice p3/11; this slice adds `400 required` for either filter alone, on lists and
  `_aggregate`. The read scope stays spec p3/11's.
- **D13. C9's variants.** A package row needs a message for each value its source can serve;
  `flow-runs.status` gains an enum so `titleVariant` can name it.
- **D14. C10's checks.** A lowered `ui.menus.max-counts` refuses only a save that adds a count;
  the author checks run on new or changed counts; a collection the author cannot read answers
  `reference`, as an unknown one.
- **D15. C13's validation endpoint.** `POST /api/ui-view-validations` reports every literal flow
  as found to an author without `MANAGE_WORKFLOWS`, so the endpoint names no flow; the save
  always checks.
- **D16. `{"$user":"id"}` is a literal value, never a binding.** kn-sdk-web's `check.ts` and
  kn-core's view validator agree: the prop's schema decides where it may stand
  (`kn.record-list`'s `fixedFilters[].value` is untyped, since the props dialect refuses `$user`
  as a property name); in a string prop it is `VIEW_PROP_INVALID`, outside props
  `VIEW_BINDING_UNKNOWN`. With no signed-in user a list shows its header and `empty-state` and
  reads no records.
- **D17. C6's scope is made after the access stage refuses.** A member's list or `_aggregate` of
  `flow-runs` that the access stage refuses is read through the record scope when it names one
  record; the route's `filter[test]=false` default (spec p3/03 D11) is the admin's only. The
  admin's unpaired-filter `400 required` runs after the access stage, so a member sending one of
  the two filters gets `403`. `trigger` is hidden for naming (`filter`, `sort`, `groupBy`), since
  its stored value holds more than `type`. A run whose pinned snapshot is gone, or whose trigger
  no longer compiles, is left out. `include=record` is `400` for every caller, since no
  polymorphic include exists yet.
- **D18. C7 is stored.** `flow_run.flow_display_name` (migration `0065`, backfilled) is written at
  launch, by the engine's inserts and by a retry.
- **D19. C8's reference is `by: key`**, as the `record` trigger's (the meta-schema allows `id` or
  `key`), and a manual collection flows may not read is `400 noFlowAccess`, as for a record
  trigger.
- **D20. The shell's choices.** App copy loads at boot beside the manifest (`GET /api/ui/messages`,
  after sign-in; a failed read leaves keys unlabelled and boot goes on). A blank comment is not
  sent; the comment box takes at most `approvals.comment-max-length` when the client's settings
  carry it, else 2000. The dialog's test id is `approval-dialog`; recall and cancel confirm in an
  alert dialog with the comment inside. A resync of either approval collection reloads the record
  within the refetch interval, and window focus is bounded by it too. Count badges are given out
  in document order of the menus, then item order. The end-user bundle budget (kn-shell B5) is
  956,543 bytes.
- **D21. Two fixes the acceptance run found.** The inbox's two lists each named their pagination
  `Pagination`, two landmarks with one name (axe `landmark-unique`): a list's pagination is now
  `Pagination, <the list's heading>` (kn-sdk-web#72). The shell's `recordRoute` answered a record
  route without the record's `id`, so every reference cell in a block linked `#`, among them the
  inbox's `submittedBy` (kn-shell#97). The inbox case opens its record from a plain cell, since the
  submitter's cell links the user.

## 6. Test map

### Black-box (`acceptance/automation/tests/approvals-ui.spec.ts`, `forSlice('p3/12')`)

API cases need `MEMBER_TOKEN` (the member submits, approves or reads); browser cases sign tenant
A's admin in through the shell (support/browser.ts) and need `MEMBER_TOKEN` too. The suite has no
member browser sign-in, no author without `MANAGE_WORKFLOWS` and no guest token, so a member's
click on `flow.launch`, the author limit and the guest rules are internal tests (below).

| Rule | Test |
|---|---|
| C1 | `approvals-ui.spec.ts › a record serves each reader's approval state` |
| C1, C3 | `approvals-ui.spec.ts › the lock state follows ADMIN_ONLY` |
| C5, C10 | `approvals-ui.spec.ts › an approver counts and lists what waits on them` |
| C6, C8 | `approvals-ui.spec.ts › a record's readers see its runs' status and never their data` |
| C6 | `approvals-ui.spec.ts › the record scope takes one record by eq only` |
| C6 | `approvals-ui.spec.ts › a run whose trigger reads a field the reader cannot see is left out` |
| C7, C8 | `approvals-ui.spec.ts › a launch names a record of its flow's collection` |
| C9 | `approvals-ui.spec.ts › the timeline's approval and run sources are package rows` |
| C6, C9 | `approvals-ui.spec.ts › each timeline source answers a reader of the record` |
| C3, C12 | `approvals-ui.spec.ts › the inbox, its route, its menu link and the record actions are seeded` |
| C10 | `approvals-ui.spec.ts › a menu count is checked on save` |
| C13 | `approvals-ui.spec.ts › a published view's flow launch names an existing flow` |
| R1, R10, C11, C12 | `approvals-ui.spec.ts › the inbox lists what waits on me live and opens the record` |
| R3, C2 | `approvals-ui.spec.ts › an approver approves on the record page with a comment` |
| R4–R6, C2, C3 | `approvals-ui.spec.ts › a submitter submits and recalls on the record page, and the lock hides Edit` |
| R8, C9 | `approvals-ui.spec.ts › the timeline shows the submission, the decision and the run` |
| R7, C10 | `approvals-ui.spec.ts › the menu counts what waits on me and follows it live` (the closed Views button's sum, then the link's count) |
| R9, C13 | `approvals-ui.spec.ts › a view button launches a flow on its record after confirming` |
| C13 | `approvals-ui.spec.ts › a refused flow launch starts no run` (since spec p8/19 R16 it fails at the `launchable-flows` read, before the dialog) |
| C2, C12 | `approvals-ui.spec.ts › the inbox and an approval dialog have no axe violations` |

### Internal

| Rule | Test | Repo |
|---|---|---|
| C1 | `core_approvals::meta::tests::absent_without_process_or_request`, `…::submittable_needs_update_and_nothing_pending`, `…::pending_serves_only_the_callers_assignment`, `…::recallable_follows_the_pinned_process_and_admins`, `…::locked_follows_admin_only_exemptions`, `…::locked_is_true_for_a_reader_who_cannot_update`, `…::unavailable_approver_has_no_assignment`; `kn_core::authz_it::approvals::approval_meta_serves_each_readers_state`, `…::approval_meta_never_on_lists_includes_or_writes`, `…::approval_meta_never_for_a_guest`, `…::approval_meta_unavailable_approver_has_no_assignment` | kn-core |
| C5 | `kn_core::authz_it::approvals::assignment_copies_collection_record_and_submitter`, `…::assignment_filters_and_sorts`, `…::record_path_refuses_guests` (spec p3/11 C13); `core_authz::approvals::tests::record_path_needs_both_filters` | kn-core |
| C6 | `kn_core::authz_it::run_record_scope::run_record_scope_projects_runs` (attributes, relationships with `data` only, `links.self`, no `meta`; tests and child runs left out), `…::run_record_scope_takes_one_eq_each` (other operators, repeats and lists `400` before any read), `…::run_record_scope_leaves_out_runs_whose_trigger_reads_hidden_fields`, `…::run_record_scope_follows_p2_24_answers` (`fields` dropped; `filter`, `sort`, `groupBy`, `include` `403`), `…::run_record_scope_unknown_or_unreadable_is_empty`, `…::run_record_scope_refuses_guests`, `…::run_aggregate_takes_the_record_scope`, `…::runs_without_both_filters_stay_admin_only`; `kn_core::realtime::it::run_realtime_stays_admin_only` | kn-core |
| C7, C8 | `kn_core::authz_it::run_record_scope::manual_collection_admits_a_record`, `…::unknown_or_unreadable_record_is_404`, `…::other_collection_is_reference`, `…::no_collection_is_record_not_allowed`, `…::retry_keeps_the_record`, `…::manual_collection_is_a_graph_edge` | kn-core |
| C9 | `core_model::activity_sources::tests::variant_needs_a_message`, `…::entries_take_title_field_or_message`, `…::variant_names_an_enum_attribute`; `core_model::package::tests::activity_sources_rows_load`, `…::every_activity_message_has_its_variants` | kn-core |
| C10, C14 | `core_metadata::menus::tests::count_checks` (reference, field, op, token); `kn_core::authz_it::menus::count_checks_use_the_authors_read_scope`, `…::counts_per_menu_follow_the_setting`, `…::count_collection_is_a_graph_edge` | kn-core |
| C12 | `core_model::package::tests::approvals_inbox_view_route_and_link`, `…::record_route_lists_the_approval_actions` | kn-core |
| C13 | `kn_core::authz_it::admin_views::flow_launch_needs_manage_workflows_before_its_checks`, `…::flow_launch_is_a_graph_edge`; `core_views::tests::flow_launch_unresolved_is_a_draft_warning_and_a_publish_error`, `…::flow_launch_bound_flow_is_invalid` | kn-core |
| C3 | `RecordDetail.test.tsx › shows the approval badge and hides edit and delete when locked` | kn-sdk-web |
| C9 | `activity.test.ts › titles from a message and its variant, then titleField`, `…› a detail line from detailField` | kn-sdk-web |
| C11 | `RecordList.test.tsx › $user fills a fixed filter`, `…› rowParams take a relationship id`, `…› title is a bound message`, `…› a list in a view follows its collection's events` | kn-sdk-web |
| C12 | `RecordList.test.tsx › names its pagination by the list's heading, so two lists are two landmarks` (the inbox's two lists, axe `landmark-unique`) | kn-sdk-web |
| C13 | `view-runtime/check.test.ts › flow.launch needs a literal flow`, `ViewRuntime.test.tsx › flow.launch reads the flow, confirms with its display name and launches with the record`, `…› flow.launch stops at a refused read with no dialog and no launch`, `…› cancel ends the action list with no launch`, `…› a refused launch fails the action and is never resubmitted` | kn-sdk-web |
| C2 | `src/approvals/actions.test.tsx › each action is visible from meta.approval`, `…› each dialog sends its document`, `…› each refusal shows its message and keeps the comment` | kn-shell |
| C4 | `src/approvals/events.test.tsx › a frame naming the pending request or assignment reloads the record`, `…› with nothing pending a created request reloads at most once per interval, only while visible` | kn-shell |
| C10 | `src/chrome/MenuCount.test.tsx › shows the count, 99+, nothing at 0`, `…› hides on 403 and 404; a 401 goes to the session`, `…› sends nothing without a signed-in user`, `…› refetches on frames at most once per interval, only while visible`, `…› renders at most max-counts badges across menus`, `…› refreshes on focus, and after resync with jitter`, `…› shows the sum on the closed Views button and follows it live (Craig, 2026-11-23)`, `…› the closed button counts only what max-counts lets the menu show`, `…› sums known counts only, 99+ above 99, nothing at 0` | kn-shell |
| C13 | `src/views/adapters.test.ts › the flow adapter is registered` | kn-shell |
| C12 | `src/router/build.test.tsx › the blocks' record route carries the record's id, so a reference link resolves` (the inbox's `submittedBy` cells) | kn-shell |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `openapi/core/records.yaml`: `meta.approval` on `GET /api/{collection}/{id}` (C1).
- `schemas/resources/approval-assignments.v1.schema.json`: `collection`, `record`, `submittedBy`
  (C5).
- `schemas/resources/flow-runs.v1.schema.json`: `flowDisplayName` (C7), `record` on a launch (C8);
  `openapi` `GET /api/flow-runs` and its `_aggregate`: the record scope's projection and errors
  (C6).
- The `manual` entry of `trigger-types`: `configSchema` `collection`, `runState` `record` (C8).
- `schemas/config/types/activity-sources.v1`: `titleMessage`, `titleVariant`, `detailField` (C9).
- `schemas/ui/ui-menu-items.v1.schema.json`: a link's `count` (C10).
- `schemas/ui/view.v1` (spec p2/29's action schema): the `flow` adapter's `flow.launch` input
  (C13).
- Error codes: none new (`invalidToken` is a pointer code of the menu check).
- Settings: `ui.menus.max-counts`, `ui.realtime.min-refetch-ms` (C14).
- The components catalog: the five record actions (placement `record-action`), `kn.record-list`'s
  props (C11).
- Test ids: `record-approval-badge`, `nav-count-<key>`, `approval-comment` (each dialog's
  textarea), `approval-confirm` (each dialog's submit button), `approval-error` (a dialog's
  refusal), `flow-launch-dialog`, `flow-launch-name`, `flow-launch-confirm` (C13).

## 8. Docs to update

- kn-dev: [`README.md`](README.md) row 12's status; spec p3/11 C5 and C13's "slice 12's counts"
  (C5 here) and C13's guest rule (C6); spec p3/02 C14's `manual` (C8); spec p3/03 C1, C2, C15
  and its schema (C6–C8); spec p3/07 C8 and C9 (C6, C8); spec p2/30 → Activity sources (C9);
  spec p2/22 (C10); spec p2/34's `kn.record-list` (C11); spec p2/29 → Sources, actions and bounds
  (C13). This PR adds a line naming this spec to each; the implementer's PR updates them as built.
- `inventory/features.yaml`: `core.approvals.inbox` turns green.
- kn-core: `docs/runbooks/approvals.md` (the inbox and the record actions), `CLAUDE.md`.
- kn-sdk-web: `packages/blocks/README.md` (`kn.record-list`, the timeline, the `flow` adapter).
- kn-shell: `CLAUDE.md` (the approval actions, the menu count).

## 9. Review

The reviewer bot reviewed the draft on 2026-11-09: 3 blockers, 8 major and 10 minor findings, all
accepted and answered in this text.

| Finding | Answer |
|---|---|
| B1. C8 contradicted spec p3/07 C9: any flow could name a record, and unknown or unreadable was `400 reference` | One rule, p3/07 C9's. A launch names `record` only for a flow that declares a collection: a `record` trigger, or the `manual` trigger's new optional `collection` (C8, D8). Unknown or unreadable is `404`, another collection `400 reference`, no collection `400 recordNotAllowed`. p3/07 C9 names the `manual` way in this PR; its case is unchanged, and this suite's launches use manual flows that declare their collection. |
| B2. The record scope's filter operators were not pinned: `filter[record][neq]=<readable id>` would gate on one record and list all others | C6: exactly one `eq` value each for `filter[collection]` and `filter[record]`; any other operator, a repeat or a list is `400 INVALID_QUERY` before any read. Case `the record scope takes one record by eq only` (`neq`, `in`, `isnull`, a repeat). |
| B3. A record-triggered run's existence revealed that a hidden field changed or met the condition | C6 leaves such a run out unless the caller reads every field the pinned trigger's `fields` and `condition` name. Case `a run whose trigger reads a field the reader cannot see is left out`. D5 states the residuals: a run's outcome, and `currentStep` after a skipped step, beside spec p3/11 D5. |
| M1. C6 broke spec p2/24's answers and was silent on aggregate, links, meta, realtime, test, child runs, `runAs` and unknown collections | C6 now takes p2/24's answers (hidden `fields` dropped with `200`; `filter`, `sort`, `groupBy`, measures and `include` `403`), and states: `_aggregate` takes the scope, realtime stays admin-only, `links.self` only and relationships with `data` only, no `meta`, `filter[test]` `403`, child runs never listed, an unknown collection an empty page. D5 says why `actor` is served. |
| M2. The C6 case expected the admin's list to hold the test run without `filter[test]=true` (spec p3/03 C18) | The case lists the admin's runs with and without `filter[test]=true`, checks `trigger` with `toEqual({type: 'launch'})`, and asserts no `meta` and no relationship links. |
| M3. Guests got approval state, comments and runs; a count had no rule without a user | C1: no `meta.approval` for a guest. C5: the requests and assignments record path refuses a guest (amends spec p3/11 C13). C6: a guest is `403` on every `flow-runs` path. C10: no signed-in user, no request. Internal tests; the suite has no guest token. |
| M4. `flow.launch` skipped spec p2/41 R16 and R19, and its member failure text was wrong | C13: placing or changing a `flow.launch` needs `MANAGE_WORKFLOWS` now (`403 VIEW_AUTHOR_NOT_PERMITTED`, before the save checks, so no name oracle and no graph edge for others); the action confirms with the flow's `displayName` from the server, outside any message. A member's click fails at the flow read (`403`), before any dialog or launch (D7). |
| M5. C13's save errors contradicted spec p2/29 (`422 VIEW_INVALID` with a diagnostic; unresolved is a draft warning) | C13 now uses `VIEW_ACTION_UNRESOLVED` (a draft warning, a publish error) and `VIEW_ACTION_INVALID` under `422 VIEW_INVALID`. The case `a published view's flow launch names an existing flow` saves a draft and a published view. |
| M6. C4 needed row data that realtime frames do not carry | C4 matches a frame's `recordId` against `pending.request` and `pending.assignment`; with nothing pending, a `CREATED` request frame reloads at most once per `ui.realtime.min-refetch-ms`, only while visible. |
| M7. Count refreshes could amplify load (high churn, resync herds, hidden tabs, per-menu bound) | C10, C14: `ui.realtime.min-refetch-ms` (default 10 s, first at once, then trailing), visible documents only, jitter after `resync`, and at most `ui.menus.max-counts` badges across the menus on screen. The cite is spec p2/02 S2. |
| M8. The browser cases ran only as the admin, so a member's timeline was never exercised | Case `each timeline source answers a reader of the record`: each of the four rows' requests, filled as `sourceRequest` fills them with the block's paging, answers the member `200` with entries. C9 states the rule. |
| m1. `locked` was ambiguous for a caller who may not update | C1: `locked` says what the pinned editability would refuse even with update rights, so such a reader sees `true`. |
| m2. `meta.approval`'s presence reveals that a process exists | Stated as a residual in D2. |
| m3. The count's save check was a name oracle | C10: the checks run under the author's read scope; an unreadable collection or a hidden field answers as unknown. |
| m4. "A 401 hides the badge" was false in the SDK client | C10: the count uses the standard client, whose session handling takes a `401`; only `403` and `404` hide the badge. |
| m5. `core-model` requires `titleField`; `titleVariant` was unchecked; the run copy used "…" | C9: an `entries` row takes `titleField` or `titleMessage`; `titleVariant` must name an enum attribute and every variant's message must exist; the copy is spelled out. |
| m6. Was `filter[record]` alone on assignments still `400 required`? | Yes (C5). |
| m7. §4 omitted "Recall on the inbox row" | Added, with the path for a submitter who lost the record's read. |
| m8. Finding 6 misread FEC:118-123: members launch member-launchable flows today | Finding 6 and §4 corrected; Phase 3 keeps those flows `later` (spec p3/03 R3). |
| m9. D1 raced an owner-exempt edit under `ADMIN_ONLY` | Stated as a residual in D1; the page reloads on the record's own events. |
| m10. Test gaps: live cases raced the first load; no `maxItems`, `{"$user": "email"}` or member fail-closed case | The inbox case waits for the list's loaded state before the submit, and the menu case starts from a shown count. `a menu count is checked on save` adds `maxItems` and `{"$user": "email"}`. A member has no browser sign-in in this suite, so `a refused flow launch starts no run` (an inactive flow, as the admin) covers the fail-closed path in the browser, and kn-sdk-web's `ViewRuntime.test.tsx` covers the member's refused read. |
