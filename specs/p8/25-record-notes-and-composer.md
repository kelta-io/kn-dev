# P8.25 — Notes, tasks and attachments on the record timeline, with a composer

> **Status:** 🟡 Built (2026-12-21), in review. Decided by Craig 2026-12-21 (§5). Rust, TypeScript and Swift tests pass locally; the black-box suites (`api` `record-entries`, `ui-runtime` `activity`, `record-actions`, `my-tasks`) have not run on a stack. Deviations: see the PR.
> **Security:** the typed read and write scopes and the record hook live in `kn-core/crates/core-authz/` and the access stage (listed paths,
> rule 10), a consumer for parent deletes is the kn-files pattern, and the slice changes `kn-files/`, its kn-protocol package and `kn-mcp/`
> (all listed). The implementing PR waits for Craig's review.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (a system collection, the `collections` attribute, a source kind, the block
> model, kn-files' package), `kn-core/` (collection, hooks, scopes, consumer, seeds), `kn-ui-core/` (the activity feed model, the composer, the record page layout), `kn-sdk-web/`
> (`kn.record-composer`, the feed's renderer), `kn-apple/` (draws the models), `kn-files/` (`createdByUser`), `kn-mcp/` (entry writes), `kn-notify/` (seeded rows), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` has a `note` table and notes CRUD (inventory `files.notes`). Not copied (rule 2). **Source checked:** kn-dev `main`
> at `b4af91a6f` (2026-12-20). A claim marked *(unverified)* was not confirmed in code. The claims R5, R8, R10, R16, R18, R19, R22 and R25 first made were re-read on 2026-12-21 and the rules rewritten to match.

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
| R1 | New system collection `record-entries` (`kind: data`, `idPrefix: ent`, tenancy `tenant`, natural display field `title`, `treeScope: node`, a `flowAccess` other than `none` so R19's record trigger is admitted). One row is one entry on one record. Not versioned (p2/30 R1); never `config`. |
| R2 | Fields: `entryType` (`note` or `task`, required, immutable); `record` (polymorphic `LOOKUP`, required, immutable) with sibling `recordCollection` (`STRING`, immutable); `title` (`STRING` ≤200; required for a task, optional for a note); `body` (`RICH_TEXT`, optional for a task, required for a note); `assignee` (`LOOKUP users`, task only); `dueDate` (`DATE`, task only); `status` (`open` or `done`, task only, default `open`); `completedAt`, `completedBy` (system-maintained); `editedAt` (system-maintained). The author is the audit field `createdBy`. A member that does not belong to the type is refused at its pointer (`entryFieldNotForType`). |
| R3 | A write is refused when `record` does not resolve to a record the caller can read (`404`, one answer for unknown and unreadable, as p3/12 C6), when `recordCollection` is a system collection, or when the collection has not enabled the type (R9: `409 ENTRY_TYPE_NOT_ENABLED`). |
| R4 | `body` is canonicalised by the core's `rich_text` rules (HTML imported into the subset) and capped by the setting `entries.max-body-bytes` (default 32768, `422 ENTRY_TOO_LARGE`). A note whose body is empty after canonicalisation is `400 minLength` at `/data/attributes/body`. |
| R5 | An entry sits at its parent's org node. No generic mechanism does this for a polymorphic parent, so the record hook copies the parent's `orgNode` at create (the approval requests' precedent, `core-approvals/src/submit.rs`), a migration adds the column and tree policies, and a parent's move (a master-detail cascade included) moves its entries in the same transaction. A reader who can read the parent can read its entries: where the parent collection's tree reads are wider than the entry's policies would admit (shared records), the entry's policies must follow the parent's *(unverified how; a test fixes it)*. |
| R6 | The parent's delete, erase or purge removes its entries. A consumer on `KELTA_RECORDS` (filters `kelta.record.changed.>` `DELETED` and `kelta.record.erased.>`, as `kn-files/src/consumer.rs`) deletes them in the tenant's `TenantTx`, with a per-tenant sweep as the backstop. Entries never outlive a parent. |
| R7 | Quota `quota.record-entries` (tenant, default 100000) and the per-record setting `entries.max-per-record` (default 500, `422 ENTRY_LIMIT_REACHED`), counted in the write's transaction under a tenant advisory lock. A deleted entry frees both. |

### B. Access: the record's own scope

| # | Rule |
|---|---|
| R8 | **Read.** `GET /api/record-entries` answers only two shapes, **to every caller, administrators included**: exactly one `filter[recordCollection]` and one `filter[record]`, each `eq` and single-valued (any other operator, repeat or list is `400 INVALID_QUERY` at that parameter; p3/12 C6's grammar), or `filter[assignee][eq]` that is the caller, with R17's `filter[status]` and `sort`. Anything else is `403`. This is a new access-stage rule: today's record scope applies only after a `403`, so an admitted caller would get the whole list, and the assignee shape is new. The record shape runs the parent's read gate as the caller first: an unreadable parent answers an empty page. Never a filter in a handler (p2/24 §2). `GET /api/record-entries/{id}` answers `404` when the caller cannot read the parent. |
| R9 | **Opt in, per collection.** `collections` gains `composer`: an array of `note`, `task`, `file`, default `[]`; the setup editor ticks `note` and `task` on a new collection. Create of an entry of a type not listed is `409 ENTRY_TYPE_NOT_ENABLED`; `file` is a switch for the composer's attach control only (kn-files enforces its own rules). Existing entries stay readable when a type is turned off. The generated collection editor (p2/19) edits it from the schema. |
| R10 | **Create** needs the caller to be allowed to **update the parent** (the authorization decision for that record, the rule attachments use). There is no separate write permission *(assumption)*. An approval lock does **not** stop it (p3/12): an entry is not a field write, so the gate asks authorization, not the lock. A guest is `401`. The access stage admits the create from the parent's decision; a member profile needs no grant on `record-entries` itself. |
| R11 | **Edit.** The author may edit `title`, `body`, `assignee` and `dueDate` of their own entry while they may still update the parent; `editedAt` is set and the timeline shows "edited". `MANAGE_RECORD_ENTRIES` may edit any entry. `entryType`, `record`, `recordCollection` are immutable. |
| R12 | **Complete.** Anyone who may update the parent, a holder of `MANAGE_RECORD_ENTRIES`, and the task's assignee may set `status`. The assignee may do so **without** edit access to the parent, but must be able to read it, and may change nothing else *(assumption)*. That write can sit above the assignee's node (p9/03 R27), so the access stage admits it and a platform writer binds the entry's node. The server sets `completedAt` and `completedBy` on `done` and clears them on `open`. A reopen is allowed. |
| R13 | **Delete.** The author (while they may update the parent), or `MANAGE_RECORD_ENTRIES`. A delete is a delete: no tombstone. |
| R14 | Every write is the generic record API (`/api/record-entries`), through the pipeline, rate admission, the outbox and `kelta.record.changed`; it has no bespoke route. Field-level rules are one hook `record-entry-rules` (R2, R4, R11, R12). |
| R15 | A task that names an `assignee` the caller may not see in a picker, or an inactive user, is `400 reference` at `/data/relationships/assignee`. An assignee who cannot read the parent gets no task in their list (R17, fail closed). |
| R16 | **Agents write entries in the first version**, with the caller's own gates. The generic record operations are not enough: kn-mcp's write tools never name a system collection (`kn-mcp/crates/kn-mcp/src/catalog.rs`). kn-mcp admits `record-entries` in its create and update tools, its package grants add `create` and `edit` on the collection, and the module version is bumped. The collection declares `agent {read: true, write: direct}`. The MCP view app's blocks stay read-only (p8/10 R14). |

### C. Tasks for people: the read the home uses

| # | Rule |
|---|---|
| R17 | **My tasks.** `GET /api/record-entries?filter[assignee][eq]=<caller>&filter[status][eq]=open&sort=dueDate` is the one read. Rows whose parent the caller cannot read are dropped (the read check batched per collection, at most 5 collections per page, page size ≤50). Each row carries `meta.record = {collection, id, label}`: the parent's display value as the caller reads it, since a polymorphic reference follows no `include`. `_aggregate` over the same filter returns the counts a `kn.stat` shows (open, overdue by `dueDate` before `{"$today": "P0D"}`, p8/18's grammar). A caller reads only their own assignment this way; another user's id is `403`. |
| R18 | A seeded route whose `kn.record-list` carries the `$user` and `open` fixed filters is the only UI this slice adds for it. There is **no** `list-views` row: list views on system collections are refused (`core-authz/src/list_views.rs`). The home slice places the route. *(unverified: that the list block draws a system collection)* |
| R19 | Notify hooks, as data: seeded rows in **kn-notify's package** (so no core row names a tool that may be absent): a notification category `record-task-assigned`, its message templates, and a flow `core.record-entry-assigned` with a `record` trigger on `record-entries` (created, or `assignee` changed, to a user other than the actor) that calls `kn-notify.notify` with a route to the record. A tenant edits or turns it off and picks channels in its notification preferences. No package seeds a `flows` record today; if package apply does not support one, the slice adds it *(unverified)*. Due-date reminders are not built. |

### D. The timeline and the composer

| # | Rule |
|---|---|
| R20 | **The feed becomes a core model.** `kn-ui-core` gains `models/activity.rs` (`kn.timeline` with `activity: true`): it reads the caller's sources, merges them with p2/30's low-water mark, shows R24's per-source failure and retry, and sends events. It pages each source by its `links.next` (kn-files uses `page[after]` and ignores `page[number]`, which would repeat entries). `RecordActivity.tsx` becomes a renderer of that model, as Apple and the MCP view draw it. p2/30's merge, "Show more" and silent-failure rules are unchanged and are tested on the core. |
| R21 | New `activity-sources` kind `notes`, seeded row `record-entries` (`path: /api/record-entries`, `params: filter[recordCollection]={collection}, filter[record]={id}, sort=-createdAt`). The kind is added to the collection's enum, the Rust `Kind`, the generated schema and the client mapping, which drops unknown kinds today. Its entries render with: the author, the time, "edited", the body (`rich-text.v1`, drawn as text, never as HTML), and for a task the title, the assignee, the due date (overdue when past, in the user's zone) and a done control. A `notes` entry sends core events `edit`, `remove`, `toggleDone`; each shows only when R10–R13 would allow it (the server decides either way). |
| R22 | **Files on the timeline, with who attached them.** A seeded `entries` row `file-attachments` in kn-files' package: its list route, `titleField: name`, `timeField: createdAt`, `actorField: createdByUser`, and a new source attribute `link` that saves through the `content` route (`activity-sources` has no link member today). kn-files serves `createdByUser`, a to-one relationship present when a user attached the file. It is fetched only when kn-files is installed and the caller holds `KN_FILES__USE`: the activity gates gain the `/modules/kn-files/` prefix, which today's matcher does not see. A `403`, `404` or `424` from it is silent (`424` is a new silent status; p2/30 lists 401, 403 and 404). |
| R23 | **The composer** is `kn.record-composer` 1.0.0 (kn-sdk-web descriptor, render model `kn.record-composer.v1`): props `collection`, `record` (bound from the record page), `placement` (above the timeline). The core's model: the enabled types (R9) the caller may create, the active type, the fields of that type (the rich text input; for a task `title`, an assignee picker (p8/22) and a due date), `busy`, `canSubmit`, field errors by pointer, and the `attach` control when `file` is enabled and the caller holds `KN_FILES__USE`. Events: `setType`, `change {field, value}`, `submit`, `attach`, `cancel`. The core runs the write (`POST /api/record-entries`) or the upload chain of `kn.upload-button` with the record as parent (`files.pick`, create, `upload`, completion); on success it clears the form and re-reads the feed. A failure keeps the draft and shows the server's `detail`. A double press is ignored. A draft survives a route change within the page, never a reload (no storage). |
| R24 | With `composer: []` (R9) the composer is not drawn and the default page shows the timeline alone. A read-only session (the MCP view app) never draws it: `kn.record-composer` is in `excluded.ts`. |
| R25 | **Main column.** When the collection's `composer` is not empty, the default record page puts the composer and the timeline in the main column, open, below the record's sections and related lists, and drops the collapsed Activity accordion from the side rail (`kn-ui-core/src/record_view.rs`). The composer is one line, "Add a note", until focused. With `composer: []` the page keeps today's layout. The timeline there reads with the page, not on opening (a change from #740). A view places the same blocks by name. |
| R26 | A write by the user refreshes their own feed at once. Another user's new entry shows on the next load or the p2/30 C12 refetch (Q7); no realtime subscription to `record-entries` is admitted for a member. |
| R27 | **`log-activity`.** p8/23's record-action kinds gain `log-activity`: `config {entryType, title?, body?, dueInDays?, assignee?}` where `assignee` is `"$caller"` (a new token) or `{"$record": "<field>"}` (a to-one user reference). One press is one `POST /api/record-entries` with those members. Its gate (p8/23 R15) is: the type is enabled (R9), the caller may create (R10), and `assignee` readable. With no `title` and no `body` it opens the composer on that type. p8/23 R12, R13 (which allows only `$record`) and C5 are amended in the PR that builds both. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Notes and tasks are one system collection, not today's `note` table plus a per-collection setup. | yes | One read scope, one source, one hook. Two tenants want the same shape; the opt-in is data (R9). |
| C2 | Visibility is the parent's, by a typed scope, not a flat permission on notes; writing needs edit access to the parent. | yes | Rule 4: a note on a record a user cannot read is invisible. The reference checked notes on their own. |
| C3 | The activity feed moves into `kn-ui-core`. | yes (Apple, MCP view gain it) | p2/46: logic in the core; a composer and a done control on a React-only feed would be web-only. |
| C4 | p2/30's `activity-sources` grows: kind `notes` (R21); a `link` member (R22); `path` may begin `/modules/<moduleId>/` as well as `/api/` (the shell calls it through the client's `moduleRoute`; `core-model` validation allows exactly that prefix and still refuses `..`, `%`, `?`, `#`, extra placeholders); `{id}` is the platform's prefixed id and a UUID (p8/23 R22 fixes kn-notify's side). p2/30's "record ids are UUIDv7" is corrected. | no | Attachments and notes cannot be sources otherwise. |
| C5 | `log-activity` is built; `send-email` stays later. | yes | R27; email needs a composer with templates and recipients, a separate slice. |
| C6 | `files.notes` moves from `later` to built when this lands. | no | §1. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Notes as a standalone list page and its menu entry | The timeline is the surface; `core.my-tasks` covers the cross-record read. | §0 |
| A file attached to an entry (not to the record) | Files hang on the record (p6/04); two parents would split the attachments list and the cleanup. | Q4 |
| `@mentions`, comment threads, reactions | Not a job today's Kelta did either; later (Q6). | |
| Full-text search of notes | No index for it; `core-search` indexes fields of collections (core-search excludes system collections). | |
| The reference's per-note visibility flag | Visibility is the parent's (C2). | |

## 5. Decisions

Craig, 2026-12-21.

- **Q1. One collection**, `record-entries`, for notes and tasks (C1).
- **Q2. Only who can edit the record may write** (R10). An approval-locked record still takes notes.
- **Q3. Opt in per collection** (R9), default off.
- **Q4. Files hang on the record**, not on an entry, and **are on the timeline** in the first version (R22).
- **Q5. The timeline shows who attached a file** (R22).
- **Q6. No mentions, no due reminders.**
- **Q7. No live push** of another user's entry (R26).
- **Q8. Agents write entries in the first version** (R16).
- **Q9. An assignee who cannot read the parent:** the task is not in their list and the author sees a notice on save (R15, R17). Core can check another user's read access (`record_tools::principal_record_access`, behind a new port); refusing the write is not chosen.
- **Q10. Authors edit and delete any time**, marked "edited" (R11).
- **Q11. The composer and timeline sit in the main column** (R25).

Two assumptions the build may take unless Craig says otherwise: there is no separate write permission (R10), and a task's assignee may complete it without edit access (R12).

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R4 | `acceptance/api/tests/record-entries/entries.spec.ts › fields by type, rich text, size cap, unknown parent, system parent` | Kelta Next suite |
| R5 | `kn-core records_it::record_entries::{entry_follows_parent_node, parent_move_moves_entries, shared_record_entries_readable_where_the_record_is}` | integration |
| R6 | `kn-core records_it::record_entries::{parent_delete_removes_entries, erase_removes_entries, sweep_backstop}` | integration |
| R7 | `acceptance/api/tests/record-entries/quota.spec.ts › tenant quota, per-record limit, delete frees` | Kelta Next suite |
| R8 | `acceptance/api/tests/record-entries/scope.spec.ts › one record filter only, unreadable parent is empty, other filters 400, no filter 403 for an administrator too, get by id` | Kelta Next suite |
| R9 | `acceptance/api/tests/record-entries/opt-in.spec.ts › type not enabled is 409, turned off keeps reads` | Kelta Next suite |
| R10–R13 | `acceptance/api/tests/record-entries/rules.spec.ts › create needs edit on the parent, locked parent takes a note, author edits, assignee without edit completes only, delete` | Kelta Next suite |
| R14 | `core_metadata::record_entry_rules::tests::*`; `kn-core scan: record_entries_have_no_route` | unit |
| R15, R17 | `acceptance/api/tests/record-entries/my-tasks.spec.ts › own only, unreadable parent dropped, meta.record label, aggregate, another user 403` | Kelta Next suite |
| R16 | `acceptance/api/tests/record-entries/agent.spec.ts › mcp tools create and complete with the caller's gates`; `kn-mcp` catalog tests | suite, unit |
| R18, R19 | `acceptance/ui-runtime/tests/my-tasks.spec.ts`; `acceptance/api/tests/record-entries/notify.spec.ts › assignment notifies the assignee, not the actor` | Kelta Next suite |
| R20 | `kn-ui-core models::activity::tests::{merge_low_water_mark, source_failure_names_and_retries, silent_403}`; fixtures `ui/conformance/activity/*.json` | unit, conformance |
| R21 | `models::activity::tests::{note_entry, task_entry_overdue, actions_follow_gates}`; `acceptance/ui-runtime/tests/activity.spec.ts › a task is completed from the timeline` | unit, suite |
| R22 | `acceptance/ui-runtime/tests/activity.spec.ts › attachments show with their author and page by cursor, no kn-files is silent`; `core-model` `activity_sources::tests::{module_path_prefix, link}`; kn-files `createdByUser` test | suite, unit |
| R23, R24, R25 | `kn-ui-core models::record_composer::tests::{types_follow_enabled, task_needs_title, submit_busy_ignores_double, failure_keeps_draft, attach_runs_upload_chain}`; `record_view::tests::composer_moves_activity_to_main`; `@kn/blocks` `RecordComposer.test.tsx`; fixture `render/models/kn.record-composer.json` | unit, conformance |
| R24 | `@kn/mcp-view` `excluded.test.ts › kn.record-composer` | unit |
| R26 | `acceptance/ui-runtime/tests/activity.spec.ts › own write shows at once, other's on refetch` | Kelta Next suite |
| R27 | `kn-ui-core models::record_actions::tests::log_activity_*`; `acceptance/ui-runtime/tests/record-actions.spec.ts › log-activity` | unit, suite |
| C4 | `core-model` `activity_sources::tests::{kind_notes, id_grammar}`; `kn-notify email_log::tests::record_filter_takes_prefixed_ids` (p8/23 R22) | unit |
| C1–C3, C5, C6 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: `metadata/collection-definition.v1` and `collection-schema.v1` (`composer`); system collection `record-entries` (generated
`package.v1` and `openapi/core` paths, `agent` block); `schemas/config/types/activity-sources.v1` (kind `notes`, `link`, path prefix); the seeded
`activity-sources` rows (core, and kn-files' package for `file-attachments`); `openapi/modules/kn-files.yaml` (`createdByUser`);
`ui/render-models/kn.record-composer.v1` and the activity model; descriptor `kn.record-composer` 1.0.0 and `kn.timeline` (activity);
`ui-record-action.v1` (`log-activity`); permission `MANAGE_RECORD_ENTRIES`; settings `entries.max-body-bytes`, `entries.max-per-record`,
`quota.record-entries`; kn-notify package rows (category, templates, flow); kn-mcp's package grants and version; errors
`ENTRY_TYPE_NOT_ENABLED`, `ENTRY_TOO_LARGE`, `ENTRY_LIMIT_REACHED`; fixtures under `ui/conformance/`.

## 8. Docs to update

`kn-core/CLAUDE.md` (the collection, hook, scopes, consumer), `kn-ui-core/CLAUDE.md` (activity and composer models, the record page layout), `kn-files/CLAUDE.md` (`createdByUser`), `kn-mcp/CLAUDE.md` (entry writes),
`kn-sdk-web/CLAUDE.md` (`RecordActivity` as a renderer, `RecordComposer`), `specs/p2/30-record-history.md` (Activity sources: kind `notes`, path
prefix, id grammar; "UUIDv7" corrected), `specs/p8/23` (R12, C5, §9 row B → this slice), `specs/p8/README.md` (row 25),
`inventory/features.yaml` (`files.notes` decision and status; `shell.activity-timeline`; `core.ui-meta.quick-actions`), and this status line.

## 9. Built differently from the rules above (2026-12-21)

- R17: parent readability is computed over all of the caller's assigned entries (exact paging and `_aggregate`), not per page of at most 5 collections.
- R10/R11: the access stage admits a `record-entries` write for any signed-in user with API_ACCESS; the hook decides by the parent, so `/api/me/permissions` reports CRUD true for the collection. R15's "visible in a picker" is an active internal or portal user.
- Create takes `recordCollection` from `relationships.record.data.type`; a body that names the attribute is `400`. Rich text uses `children`.
- Q9: `data.meta.assigneeCanRead: false` on a create or an assignee-changing `PATCH` (checked at the tenant root; a node-bound assignee's reach may be missed, never a false "readable"); atomic-operations answers carry none.
- R19: the flow is `core-record-entry-assigned` (flow names take no dots), template `record.task_assigned`; `flows` gained `moduleWrite: user`. Notices route to `core.app.record`.
- R20: the core owns the merge, paging, gates and events (gate table `kn-protocol/ui/activity-gates.json`). The React feed (`RecordActivity.tsx`, `activity.ts`) stays for the code `RecordDetail` and for views whose detail places no activity timeline; those show neither notes, tasks nor files. Removing it needs the core to place the timeline there.
- R21: a source `link` under `/api/` does nothing (the core's download allows `/modules/` only); only `file-attachments` has one.
- R23: `placement` is not a prop (node order places the composer). R25: the default page uses a new `kn.record-detail` 1.6.0 slot `footer`.
- p2/46 R56: the core WASM raw budget is 4 MiB (3,711,429 bytes built).
- Tests: the scope, placement, delete, erase and sweep rules are `kn-core authz_it::record_entries` (real Cedar and consumers), not `records_it`. The quota and my-tasks rules have unit and black-box tests only.
- R16: a delegated object grant (`permissions.delegated.objects`) may now write a system collection only when it is `kind: data` with `agent.write: direct` (today `record-entries` and `email-suppressions`); the caller's own gates still decide every write. Every other system collection keeps `SYSTEM_COLLECTION_WRITE` there, and a module principal's own grants keep it for all system collections (`core-modules` `installs/grants.rs`). Amends p5/01 C2 and B1.

- Tree scope and offboarding (decided with the CI fallout): `record-entries` is deliberately `treeScope: node`, `treeReads: down-and-up` (R1, R5), as the record it sits on, so `records_it::tree_scope::packaged_system_collections_are_root` lists it with the other node-placed system collections. Offboarding treats `record_entry` as `record_transition`: purged at the node in the `other` phase and named in `RECORD_IDS` (deleted at S, since the row sits at its record's node); it is in `UNFROZEN` as a log, because a create or edit needs update on the parent, which a freeze already refuses. A purge test row of `record_entry` is seeded in `one_row_of_each_table_at_s_and_lowers_document_usage`.
- R19 (2026-12-24): the notice never arrived. `kn-notify.notify` parsed its body by the `email` key and answered `400` to every flow; each action now reads its own key (`tools::Call::parse`).
