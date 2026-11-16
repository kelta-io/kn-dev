# Runbook: approvals in the app

Approvals (kn-dev spec p3/11) are approval processes on user collections, requests, and the
assignments each started step writes. Spec p3/12 puts them in the app: an inbox, five record
actions, the record's `meta.approval`, a menu count, and timeline entries. Everything in the app is
seeded metadata. A tenant changes it like any other copy, view, route or menu.

## What the seed holds

| Row | Where | What |
|---|---|---|
| view `core.approvals.inbox` | `ui-views`, area `app` | `kn.page-header` and two `kn.record-list`s: `waiting` (`approval-assignments`, `approver eq $user`, `status eq PENDING`) and `submitted` (`approval-requests`, `submittedBy eq $user`). A row opens `core.app.record` with `rowParams` `{"collection": "collection", "id": "record"}`. |
| route `core.app.approvals` | `ui-routes` | `/app/approvals`, chrome `app`, no `permissions`: anyone may be an approver, and the read scope shows each caller only their own rows. |
| link `approvals` | `ui-menus` `default` | icon `inbox`, `count` over `approval-assignments` (`approver eq {"$user":"id"}`, `status eq PENDING`). A tenant that runs no approvals removes the link. |
| `core.app.record` `actions` | `ui-routes` | the five record actions `core.approvals.submit`, `.approve`, `.reject`, `.recall`, `.cancel` (catalog placement `record-action`, no bundle: the shell's own code). |
| timeline sources | `activity-sources` | `approval-submissions`, `approval-decisions`, `approval-endings`, `flow-runs`, after `record-versions`. |
| copy | `ui-messages`, area `app` | `core.approvals.*`, `core.activity.*`, `core.flows.launch.*`, from `metadata/ui-messages.app.en.json` (vendored by `scripts/vendor-ui-messages.sh`). |

## `meta.approval`

`GET /api/{collection}/{id}` on a user collection serves `data.meta.approval` to a signed-in user
when the collection has an active process or the record has a `PENDING` request. It is never on a
list, an `include`, a write's answer, a record tool's read, or a guest's read
(`core_approvals::meta`, registered with `RecordsState::with_meta`):

```json
{"submittable": false, "pending": {"request": "…", "submittedBy": "…", "currentStep": "Review",
  "assignment": "…", "recallable": false, "cancellable": false,
  "locked": {"update": true, "delete": true}}}
```

- `submittable`: an active process exists, nothing is pending, and the caller passes the record's
  update gate. No process condition is evaluated, so a submit can still answer
  `409 APPROVAL_NOT_APPLICABLE`.
- `assignment`: the caller's own `PENDING` assignment. It is absent when the caller is no longer
  available to decide (no `API_ACCESS`).
- `recallable`: the caller is an approvals admin, or is the submitter and the pinned process
  allows recall (`core_approvals::meta::may_recall`, which the write uses too).
- `cancellable`: the caller holds `MANAGE_APPROVALS`.
- `locked`: what the pinned editability would refuse this caller, even with update rights:
  `LOCKED` refuses everything; `ADMIN_ONLY` refuses whatever the caller's profile is not
  owner-exempt for.

Cost: one indexed statement per single-record read of a user collection
(`approval_process_collection`, `approval_request_pending`). When it finds something, the read
also asks the gate about the caller and runs one more lookup on the caller's assignment. Nothing
is cached, so no `ConfigChanged` refresh is needed.

## Reading requests and assignments

- An assignment carries `collection`, `record` and `submittedBy`, copied from its request when
  its step starts.
- `filter[collection]` and `filter[record]` are the record path. Each needs the other: one alone
  is `400 required` at the missing parameter, on lists and `_aggregate` of both collections
  (`core_authz::approvals::record_path`).
- A guest is `403 FORBIDDEN` on every path of both collections, even with a grant.

## Menu counts

A link's `count` is `{"collection", "filters": [{"field", "op": "eq", "value"}]}` (one to three
filters; `value` is a scalar or `{"$user": "id"}`). For a signed-in user, the shell sends
`GET /api/{collection}/_aggregate` and shows the count.

- **Shape checks** (`core_metadata::menus`): `menuItem`, `enum` at `…/op`, `invalidToken` at
  `…/value`, and at most `ui.menus.max-counts` counts per menu (`maxItems`). A lowered setting
  refuses only a save that adds counts.
- **Author checks** (`core_authz::menu_counts`, the `ui-menu-counts` validator): each new or
  changed count runs under its author's read scope. A collection the author cannot read is
  `reference`; a hidden field, an unknown field, or one that does not filter by `eq` is
  `unknownAttribute`.
- **Deletes:** the collection is an `x-kn-ref`, so deleting it is `409 IN_USE`.

The shell refetches on frames at most once per `ui.realtime.min-refetch-ms`.

## Flow launch from a view

A view action `{"adapter": "flow", "operation": "flow.launch", "input": {"flow": "<name>", …}}`
runs a flow from a button.

- **Author limit:** adding or changing one needs the author to hold `MANAGE_WORKFLOWS` now.
  Otherwise the save is `403 VIEW_AUTHOR_NOT_PERMITTED` at `/data/attributes/definition/actions/<id>`
  (`core_authz::author::FlowLaunchAuthor`).
- **Unknown flow:** a literal `flow` that names no flow is `VIEW_ACTION_UNRESOLVED`, a warning on a
  draft and an error on a published view.
- **Bound flow:** a bound `flow` is `VIEW_ACTION_INVALID`.
- **Deletes:** the flow is a graph edge, so deleting a named flow is `409 IN_USE`.
- **Validation endpoint:** for an author without `MANAGE_WORKFLOWS`, it treats every flow name as
  found, so it never reveals which flow names exist.

## Troubleshooting

| Symptom | Check |
|---|---|
| No `meta.approval` on a record | The process is `active` and its `collection` is the record's; the read is `GET /api/{collection}/{id}` by a signed-in user. |
| Approve and Reject missing for an approver | `pending.assignment` is absent: the user lost `API_ACCESS`, or the step's assignment is decided or cancelled. |
| Edit hidden on a record | `pending.locked.update` is `true`: `LOCKED`, or `ADMIN_ONLY` and the profile is not `ownerExemptEdit`. Approve, reject, recall or cancel the request to unlock it. |
| A menu save answers `maxItems` | The menu holds more counts than `ui.menus.max-counts` allows. Raise the setting, or remove a count. |
| A timeline source answers `400` | `flow-runs` needs the run record scope (spec p3/12 C6). Until that lands, the source fails on its own and the other sources still render. |
