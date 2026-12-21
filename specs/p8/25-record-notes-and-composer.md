# P8.25 — Notes, tasks and attachments on the record timeline, with a composer

> **Status:** ⚪ Draft (2026-12-20). Build third (p8/23 §10). **Before building, verify** the claims marked *(unverified)*: R5 (org node of a polymorphic parent), R10 (which profiles get `WRITE_RECORD_ENTRIES`), R22 (kn-files rows have no flat actor), Q8 (how the parity guard declares the operation) and Q9 (a read check as another user). A claim that fails changes the rule, in this file, in the build PR. R22 edits a `kn-protocol/modules/kn-files/` package file, a security path.
> **Security:** the typed read scope and the write hook live in `kn-core/crates/core-authz/` and the access stage (listed paths, rule 10), and a
> consumer for parent deletes is the kn-files pattern. The implementing PR waits for Craig's review. The composer reuses kn-files' routes and
> `kn.upload-button`'s upload chain unchanged: it edits nothing under `kn-files/` or `kn-ui-core`'s `egress`.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (a system collection, the `collections` attribute, a source kind, the block
> model), `kn-core/` (collection, hooks, read scope, consumer, seeds), `kn-ui-core/` (the activity feed model, the composer), `kn-sdk-web/`
> (`kn.record-composer`, the feed's renderer), `kn-apple/` (draws the models), `kn-notify/` (seeded rows only), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` has a `note` table and notes CRUD (inventory `files.notes`). Not copied (rule 2). **Source checked:** kn-dev `main`
> at `b4af91a6f` (2026-12-20). A claim marked *(unverified)* was not confirmed in code.

## 1. Scope

Inventory rows: `files.notes` (from `later`: decided "2 tenants, 3 notes", Craig 2026-11-14 "build when a tenant due to move uses it"; the goal
changed, see §0), `shell.activity-timeline`, `core.ui-meta.quick-actions` (its `log-activity` kind, deferred in p8/23 C5), `files.attachments` (read
on the timeline only).

A user records what happened where it happened: a **note** (rich text), a **task** (a title, an assignee, a due date, done or not) or a **file**,
from a composer on the record page; and sees all of it on the same timeline as history, approvals, flow runs and email. A task assigned to a user
is readable as "my tasks" for the workspace home (p8/27 builds the home; this slice defines the read). Opt-in per collection. Gate suites moved:
`api` `record-entries`, `ui-runtime` `activity`, `record-actions`.

### 0. What exists today (read 2026-12-20)

| Fact | Evidence |
|---|---|
| Attachments are built: kn-files, module routes `/{slug}/modules/kn-files/attachments`, the view `kn-files.attachments`, `kn.upload-button`, parent read or update decided by core's record-access check. A file belongs to a record, never to a note. | `kn-files/CLAUDE.md`; p6/04 C6, C9; p4/16 C9 |
| No notes or tasks exist. `files.notes` is `later`; no `note` collection is in `kn-core/metadata/system/collections/`. | `inventory/features.yaml` `files.notes`; `ls` of that directory |
| The timeline reads `activity-sources` package rows, kinds `versions` and `entries`, `path` under `/api/`. Seeds: `record-versions`, four approval and flow-run rows (core), `email-messages` (kn-notify). | `kn-core/metadata/system/records/activity-sources.json`; `kn-protocol/modules/kn-notify/package/records/activity-sources.json`; p2/30 → Activity sources |
| The feed is React: `RecordActivity.tsx` fetches the sources itself and merges them. It is not a kn-ui-core model, so Apple and the MCP view app cannot draw it from the core. | `kn-sdk-web/packages/blocks/src/RecordActivity.tsx`; no `activity-sources` hit in `kn-ui-core/crates` |
| `RICH_TEXT` is a `rich-text.v1` document with a web editor (Lexical, lazy) and a core canonicaliser; a write may send HTML. | inventory `field-type:RICH_TEXT` note; `kn-sdk-web` `RichTextEditor.tsx`, `richText.ts` |
| A polymorphic reference exists: a `LOOKUP` of a system collection plus a sibling `STRING` naming the target collection; "the collection's hooks resolve the target". | `kn-protocol/schemas/metadata/package.v1.schema.json:1257`; `approval-requests.json` `record` |
| A typed read scope for "a record's readers" exists: `flow-runs` serves exactly one `filter[collection]` and one `filter[record]`, runs the record's read gate first, and answers an empty page for an unreadable record. | p3/12 C6 |
| System collections are never versioned; `kind` is `config`, `data` or `log`. | p2/30 R1; `collection-schema.v1` `kind` |
| The in-app inbox is `notifications` (kn-notify writes); flows notify with the tool `kn-notify.notify`. | `kn-core/metadata/system/collections/notifications.json`; `kn-protocol/modules/kn-notify/package/records/flow-tools.json` |
| `$user` fixed filters exist for `kn.record-list`; `kn.timeline` renders days of entries. | `kn-sdk-web/CLAUDE.md`; p8/18 |

## 2. Behavior to keep

Kept from p2/30: R21–R24, C11, C12 (the timeline's order, five entries then "Show more", silent `401/403/404`, refetch on invalidation). From
p6/04: attachments are as built. From p8/23: R22–R24 (the feed names a failed source).

### A. The data: one system collection

| # | Rule |
|---|---|
| R1 | New system collection `record-entries` (`kind: data`, `idPrefix: ent`, tenancy `tenant`, natural display field `title`). One row is one entry on one record. Not versioned (p2/30 R1); never `config`. |
| R2 | Fields: `entryType` (`note` or `task`, required, immutable); `record` (polymorphic `LOOKUP`, required, immutable) with sibling `recordCollection` (`STRING`, immutable); `title` (`STRING` ≤200; required for a task, optional for a note); `body` (`RICH_TEXT`, optional for a task, required for a note); `assignee` (`LOOKUP users`, task only); `dueDate` (`DATE`, task only); `status` (`open` or `done`, task only, default `open`); `completedAt`, `completedBy` (system-maintained); `editedAt` (system-maintained). The author is the audit field `createdBy`. A member that does not belong to the type is refused at its pointer (`entryFieldNotForType`). |
| R3 | A write is refused when `record` does not resolve to a record the caller can read (`404`, one answer for unknown and unreadable, as p3/12 C6), when `recordCollection` is a system collection, or when the collection has not enabled the type (R9: `409 ENTRY_TYPE_NOT_ENABLED`). |
| R4 | `body` is canonicalised by the core's `rich_text` rules (HTML imported into the subset) and capped by the setting `entries.max-body-bytes` (default 32768, `422 ENTRY_TOO_LARGE`). A note whose body is empty after canonicalisation is `400 minLength` at `/data/attributes/body`. |
| R5 | An entry belongs to its parent's org node at write time (p9/06 R51–R52's rule for attachments *(unverified for a polymorphic system collection)*), so a tree-scoped reader sees entries of the records they see and no others. |
| R6 | The parent's delete, erase or purge removes its entries. A consumer on `KELTA_RECORDS` (filters `kelta.record.changed.>` `DELETED` and `kelta.record.erased.>`, as `kn-files/src/consumer.rs`) deletes them in the tenant's `TenantTx`, with a per-tenant sweep as the backstop. Entries never outlive a parent. |
| R7 | Quota `quota.record-entries` (tenant, default 100000) and the per-record setting `entries.max-per-record` (default 500, `422 ENTRY_LIMIT_REACHED`), counted in the write's transaction under a tenant advisory lock. A deleted entry frees both. |

### B. Access: the record's own scope

| # | Rule |
|---|---|
| R8 | **Read.** `GET /api/record-entries` is the record scope when, and only when, it has exactly one `filter[recordCollection]` and one `filter[record]`, each `eq` and single-valued (any other operator, repeat or list is `400 INVALID_QUERY` at that parameter; the same grammar as p3/12 C6), or exactly one `filter[assignee][eq]` that is the caller (R17). Anything else is `403`. The scope runs the parent's read gate as the caller first: an unreadable parent answers an empty page. It is one typed read scope the access stage makes (p2/24 §2), never a filter in a handler. `GET /api/record-entries/{id}` answers `404` when the caller cannot read the parent. |
| R9 | **Opt in.** `collections` gains `composer`: an array of `note`, `task`, `file`, default `[]`. Create of an entry of a type not listed is `409 ENTRY_TYPE_NOT_ENABLED`; `file` is a switch for the composer's attach control only (kn-files enforces its own rules). Existing entries stay readable when a type is turned off. The generated collection editor (p2/19) edits it from the schema. |
| R10 | **Create** needs read on the parent plus the system permission `WRITE_RECORD_ENTRIES` (seeded on the member profiles *(unverified which)*). It does not need update on the parent and is not stopped by an approval lock (p3/12): an entry is not a field write. A guest is `401`. |
| R11 | **Edit.** The author may edit `title`, `body`, `assignee` and `dueDate` of their own entry at any time; `editedAt` is set and the timeline shows "edited". `MANAGE_RECORD_ENTRIES` may edit any entry. `entryType`, `record`, `recordCollection` are immutable. |
| R12 | **Complete.** The task's assignee, its author, a holder of `MANAGE_RECORD_ENTRIES`, and a caller who may update the parent may set `status`; a caller who is only the assignee may change nothing else. The server sets `completedAt` and `completedBy` on `done` and clears them on `open`. A reopen is allowed. |
| R13 | **Delete.** The author, or `MANAGE_RECORD_ENTRIES`. A delete is a delete: no tombstone. |
| R14 | Every write is the generic record API (`/api/record-entries`), through the pipeline, rate admission, the outbox and `kelta.record.changed`; it has no bespoke route. Field-level rules are one hook `record-entry-rules` (R2, R4, R11, R12). |
| R15 | A task that names an `assignee` the caller may not see in a picker, or an inactive user, is `400 reference` at `/data/relationships/assignee`. An assignee who cannot read the parent gets no task in their list (R17, fail closed). |
| R16 | Agents: `agent.read` is true and `agent.write` follows the caller's own permissions (Q8), so the MCP tools list, create and complete entries as the user would. The MCP view app's blocks stay read-only (p8/10 R14). |

### C. Tasks for people: the read the home uses

| # | Rule |
|---|---|
| R17 | **My tasks.** `GET /api/record-entries?filter[assignee][eq]=<caller>&filter[status][eq]=open&sort=dueDate` is the one read. Rows whose parent the caller cannot read are dropped (the read check batched per collection, at most 5 collections per page, page size ≤50). Each row carries `meta.record = {collection, id, label}`: the parent's display value as the caller reads it, since a polymorphic reference follows no `include`. `_aggregate` over the same filter returns the counts a `kn.stat` shows (open, overdue by `dueDate` before `{"$today": "P0D"}`, p8/18's grammar). A caller reads only their own assignment this way; another user's id is `403`. |
| R18 | A seeded list view `core.my-tasks` (a `list-views` row of the collection, `$user` fixed filter) and a seeded route are the only UI this slice adds for it. The home slice places it. |
| R19 | Notify hooks, as data: seeded package rows, none in code. A notification category `record-task-assigned` and its message templates, and a seeded flow `core.record-entry-assigned` with a `record` trigger on `record-entries` (created, or `assignee` changed, to a user other than the actor) that calls `kn-notify.notify` with a route to the record. A tenant edits or turns off the flow, and picks the channels in its notification preferences. Due-date reminders are not built (Q6). |

### D. The timeline and the composer

| # | Rule |
|---|---|
| R20 | **The feed becomes a core model.** `kn-ui-core` gains `models/activity.rs` (`kn.timeline` with `activity: true`): it reads the caller's sources, merges them with p2/30's low-water mark, shows R24's per-source failure and retry, and sends events. `RecordActivity.tsx` becomes a renderer of that model, as Apple and the MCP view draw it. p2/30's merge, "Show more" and silent-failure rules are unchanged and are tested on the core. |
| R21 | New `activity-sources` kind `notes`, seeded row `record-entries` (`path: /api/record-entries`, `params: filter[recordCollection]={collection}, filter[record]={id}, sort=-createdAt`). Its entries render with: the author, the time, "edited", the body (`rich-text.v1`, drawn as text, never as HTML), and for a task the title, the assignee, the due date (overdue when past, in the user's zone) and a done control. A `notes` entry sends core events `edit`, `remove`, `toggleDone`; each shows only when R10–R13 would allow it (the server decides either way). |
| R22 | **Files on the timeline.** A seeded `entries` row `file-attachments` for the module `kn-files`: its list route, `titleField: name`, `timeField: createdAt`, a link that saves through the `content` route. It is fetched only when kn-files is installed and the caller holds `KN_FILES__USE`; a `403`, `404` or `424` is silent (p2/30). It has no actor (`createdBy` is an object, `actorField` reads a flat attribute: Q5). |
| R23 | **The composer** is `kn.record-composer` 1.0.0 (kn-sdk-web descriptor, render model `kn.record-composer.v1`): props `collection`, `record` (bound from the record page), `placement` (top of the timeline). The core's model: the enabled types (R9) the caller may create, the active type, the fields of that type (the rich text input; for a task `title`, an assignee picker (p8/22) and a due date), `busy`, `canSubmit`, field errors by pointer, and the `attach` control when `file` is enabled and the caller holds `KN_FILES__USE`. Events: `setType`, `change {field, value}`, `submit`, `attach`, `cancel`. The core runs the write (`POST /api/record-entries`) or the upload chain of `kn.upload-button` with the record as parent (`files.pick`, create, `upload`, completion); on success it clears the form and re-reads the feed. A failure keeps the draft and shows the server's `detail`. A double press is ignored. A draft survives a route change within the page, never a reload (no storage). |
| R24 | With `composer: []` (R9) the composer is not drawn and the default page shows the timeline alone. A read-only session (the MCP view app) never draws it: `kn.record-composer` is in `excluded.ts`. |
| R25 | The default record page (p8/23's) places the composer above the activity, collapsed to one line "Add a note" until focused. A view places the same block by name. |
| R26 | A write by the user refreshes their own feed at once. Another user's new entry shows on the next load or the p2/30 C12 refetch (Q7); no realtime subscription to `record-entries` is admitted for a member. |
| R27 | **`log-activity`.** p8/23's record-action kinds gain `log-activity`: `config {entryType, title?, body?, dueInDays?, assignee?}` where `assignee` is `"$caller"` or `{"$record": "<field>"}` (a to-one user reference; p8/23 R13's token). One press is one `POST /api/record-entries` with those members. Its gate (p8/23 R15) is: the type is enabled (R9), the caller may create (R10), and `assignee` readable. With no `title` and no `body` it opens the composer on that type. p8/23 R12 and C5 are amended in the PR that builds both. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Notes and tasks are one system collection, not today's `note` table plus a per-collection setup. | yes | One read scope, one source, one hook. Two tenants want the same shape; the opt-in is data (R9). |
| C2 | Visibility is the parent's, by a typed scope, not a flat permission on notes. | yes | Rule 4: a note on a record a user cannot read is invisible. The reference checked notes on their own. |
| C3 | The activity feed moves into `kn-ui-core`. | yes (Apple, MCP view gain it) | p2/46: logic in the core; a composer and a done control on a React-only feed would be web-only. |
| C4 | p2/30's `activity-sources` grows: kind `notes` (R21); `path` may begin `/modules/<moduleId>/` as well as `/api/` (R22, the shell calls it through the client's `moduleRoute`; `core-model` validation allows exactly that prefix and still refuses `..`, `%`, `?`, `#`, extra placeholders); `{id}` is the platform's prefixed id and a UUID (p8/23 R22 fixes kn-notify's side). p2/30's "record ids are UUIDv7" is corrected. | no | Attachments and notes cannot be sources otherwise. |
| C5 | `log-activity` is built; `send-email` stays later. | yes | R27; email needs a composer with templates and recipients, a separate slice. |
| C6 | `files.notes` moves from `later` to built when this lands. | no | §1. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Notes as a standalone list page and its menu entry | The timeline is the surface; `core.my-tasks` covers the cross-record read. | §0 |
| A file attached to an entry (not to the record) | Files hang on the record (p6/04); two parents would split the attachments list and the cleanup. | Q4 |
| `@mentions`, comment threads, reactions | Not a job today's Kelta did either; later (Q6). | |
| Full-text search of notes | No index for it; `core-search` indexes fields of collections *(unverified for system collections)*. | |
| The reference's per-note visibility flag | Visibility is the parent's (C2). | |

## 5. Decisions needed

For Craig. Each with a recommendation; the rules above follow them.

- **Q1. One collection or two (notes, tasks)?** Recommend one, `record-entries` (C1).
- **Q2. Who may write: read on the parent, or update?** Recommend read plus `WRITE_RECORD_ENTRIES` (R10): people note what they can see, and an approval-locked record still takes a note. Attachments keep p6/04's rule (update).
- **Q3. Opt in per collection, or on for all?** Recommend opt in (R9), default off, with the setup editor offering "Notes and tasks" ticked on a new collection. Matches "related records are opted into".
- **Q4. Files on the record or on the entry?** Recommend the record; the composer's attach is an upload to the record and shows as its own timeline row (R22). An entry holds no file in v1.
- **Q5. Show who attached a file?** `createdBy` is `{type, id}`. Recommend v1 shows none; a later kn-files change serves a flat `createdByUser` relationship. Changing kn-files is a security-path PR.
- **Q6. Mentions and due reminders?** Recommend neither now. A reminder is a seeded scheduled flow over `core.my-tasks`' filter; add it when a tenant asks.
- **Q7. Live push of another user's entry?** Recommend no (R26), as p3/12 C6 did for runs. A frame carries the entry's id, not its parent's, so a scoped subscription needs its own design.
- **Q8. May agents write entries?** Recommend yes, with the user's own gates (R16): logging what an agent did is a core use. The parity guard (p8/04) will list the operation *(unverified how it is declared)*.
- **Q9. Assignee who cannot read the parent.** Recommend fail closed: the task is not in their list and the author sees a notice on save (R15, R17). Refusing the write would need a read check as another user *(unverified that core can)*.
- **Q10. Edit window.** Recommend the author edits and deletes any time with an "edited" mark (R11), moderation by permission. A tenant that wants a window sets a validation rule on `editedAt` later.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R4 | `acceptance/api/tests/record-entries/entries.spec.ts › fields by type, rich text, size cap, unknown parent, system parent` | Kelta Next suite |
| R5 | `kn-core records_it::record_entries::entry_follows_parent_node` | integration |
| R6 | `kn-core records_it::record_entries::{parent_delete_removes_entries, erase_removes_entries, sweep_backstop}` | integration |
| R7 | `acceptance/api/tests/record-entries/quota.spec.ts › tenant quota, per-record limit, delete frees` | Kelta Next suite |
| R8 | `acceptance/api/tests/record-entries/scope.spec.ts › one record filter only, unreadable parent is empty, other filters 400, no filter 403, get by id` | Kelta Next suite |
| R9 | `acceptance/api/tests/record-entries/opt-in.spec.ts › type not enabled is 409, turned off keeps reads` | Kelta Next suite |
| R10–R13 | `acceptance/api/tests/record-entries/rules.spec.ts › create needs read and the permission, locked parent takes a note, author edits, assignee completes only, delete` | Kelta Next suite |
| R14 | `core_metadata::record_entry_rules::tests::*`; `kn-core scan: record_entries_have_no_route` | unit |
| R15, R17 | `acceptance/api/tests/record-entries/my-tasks.spec.ts › own only, unreadable parent dropped, meta.record label, aggregate, another user 403` | Kelta Next suite |
| R16 | `acceptance/api/tests/record-entries/agent.spec.ts › mcp tools follow the caller's gates` | Kelta Next suite |
| R18, R19 | `acceptance/ui-runtime/tests/my-tasks.spec.ts`; `acceptance/api/tests/record-entries/notify.spec.ts › assignment notifies the assignee, not the actor` | Kelta Next suite |
| R20 | `kn-ui-core models::activity::tests::{merge_low_water_mark, source_failure_names_and_retries, silent_403}`; fixtures `ui/conformance/activity/*.json` | unit, conformance |
| R21 | `models::activity::tests::{note_entry, task_entry_overdue, actions_follow_gates}`; `acceptance/ui-runtime/tests/activity.spec.ts › a task is completed from the timeline` | unit, suite |
| R22 | `acceptance/ui-runtime/tests/activity.spec.ts › attachments show, no kn-files is silent`; `core-model` `activity_sources::tests::module_path_prefix` | suite, unit |
| R23, R24, R25 | `kn-ui-core models::record_composer::tests::{types_follow_enabled, task_needs_title, submit_busy_ignores_double, failure_keeps_draft, attach_runs_upload_chain}`; `@kn/blocks` `RecordComposer.test.tsx`; fixture `render/models/kn.record-composer.json` | unit, conformance |
| R24 | `@kn/mcp-view` `excluded.test.ts › kn.record-composer` | unit |
| R26 | `acceptance/ui-runtime/tests/activity.spec.ts › own write shows at once, other's on refetch` | Kelta Next suite |
| R27 | `kn-ui-core models::record_actions::tests::log_activity_*`; `acceptance/ui-runtime/tests/record-actions.spec.ts › log-activity` | unit, suite |
| C4 | `core-model` `activity_sources::tests::{kind_notes, id_grammar}`; `kn-notify email_log::tests::record_filter_takes_prefixed_ids` (p8/23 R22) | unit |
| C1–C3, C5, C6 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: `metadata/collection-definition.v1` and `collection-schema.v1` (`composer`); system collection `record-entries` (generated
`package.v1` and `openapi/core` paths, `agent` block); `schemas/config/types/activity-sources.v1` (kind `notes`, path prefix); the seeded
`activity-sources` rows (core, and kn-files' package for `file-attachments`: a package file under the listed `kn-protocol/modules/kn-files/`, so the
PR waits for Craig's review); `ui/render-models/kn.record-composer.v1` and the activity model; descriptor `kn.record-composer` 1.0.0 and
`kn.timeline` (activity); `ui-record-action.v1` (`log-activity`); permissions `WRITE_RECORD_ENTRIES` and `MANAGE_RECORD_ENTRIES`; settings
`entries.max-body-bytes`, `entries.max-per-record`, `quota.record-entries`; kn-notify package rows (category, templates, flow); errors
`ENTRY_TYPE_NOT_ENABLED`, `ENTRY_TOO_LARGE`, `ENTRY_LIMIT_REACHED`; fixtures under `ui/conformance/`.

## 8. Docs to update

`kn-core/CLAUDE.md` (the collection, hook, scope, consumer), `kn-ui-core/CLAUDE.md` (activity and composer models),
`kn-sdk-web/CLAUDE.md` (`RecordActivity` as a renderer, `RecordComposer`), `specs/p2/30-record-history.md` (Activity sources: kind `notes`, path
prefix, id grammar; "UUIDv7" corrected), `specs/p8/23` (R12, C5, §9 row B → this slice), `specs/p8/README.md` (row 25),
`inventory/features.yaml` (`files.notes` decision and status; `shell.activity-timeline`; `core.ui-meta.quick-actions`), and this status line.
