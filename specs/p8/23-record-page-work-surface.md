# P8.23 — The record page as a work surface: opt-in related lists, key fields, data-defined record actions, a working activity feed

> **Status:** 🟡 Built in PR #1109 (2026-12-20). Q1–Q6 decided by Craig (§5). Package-level `relatedLists` and `keyFields` in `package.v1` are not built (a module's collection cannot ship them yet). Rules R12a, R15, R19 and R22 were corrected from the build. `related-lists.spec.ts` passed on a local all-in-one stack on 2026-12-23. R12's `values` reach the web's new-record page too, and a create goes back to the parent record on save, on both forms, through the link's `returnTo` (a record's collection and id, never a URL). Written from a walkthrough of a staging
> workspace and a read of the code (§0), by an extractor session.
> Expected to touch no listed security path. If the manifest filter for record actions lands in
> `kn-core/crates/core-authz/`, the implementing PR waits for Craig's review (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (`collections` attribute, the new
> config type, schemas, fixtures), `kn-core/` (system collection, manifest, admission),
> `kn-ui-core/` (the default record page, action model and runner), `kn-sdk-web/` (blocks),
> `kn-notify/` (one filter), `kn-apple/` (draws the core's model), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session.
> **Reference:** none needed. Today's Kelta had page-layout related lists and quick actions, and
> this slice does not copy them (CLAUDE.md rule 2, "same jobs, best design"). **Source checked:**
> kn-dev `main` at `b4af91a6f`, and staging on 2026-12-20.

## 0. Why

A staging workspace for a staffing business is built almost wholly from curated views: a menu
grouped by role, a "my work" page, a desk with a "coverage to review" queue, a day timeline and a
KPI close page. Those work. The walkthrough then followed one row of that queue to the place
where the work is done, and the platform's own generic pages did not carry it. What I saw, and
what the code says about each:

| # | Observation | Cause (code) | Verdict |
|---|---|---|---|
| O1 | The default record page shows a tab and a big-number rail card for every reverse reference, here two, both `0`. | `record_view.rs` builds a `kn.record-section` and a `kn.stat` per `schema.relatedLists` entry; p2/34 R2 serves every reverse `LOOKUP`/`MASTER_DETAIL` field. | A defect of the default, not of a view. |
| O2 | The header's key fields are the record key and a flag, not what a user scans for. | `highlight_fields_of`: "the first six fields that are not an audit field, the title, the stage field, write-only, or a long type", in definition order. | Arbitrary by construction. |
| O3 | **More actions** holds Delete only. No page can offer "Publish", "Mark covered" or "Add shift", though a curated page in the same workspace has a "Publish" button. | A record action is code: `RecordAction` in `@kn/blocks` `context.tsx` has a React `Dialog` and is registered by kn-shell (five approval actions). The one data-defined slot action, `kn.action-button`, "opens a route by name and does nothing else". | The main gap. |
| O4 | A curated review page says "Coverage review needed: approved time off overlaps this shift", and offers no way to resolve it. Its **Publish** button also shows on a shift already Published. | Views can run flows and module actions (`kn.button` → `invoke`, p8/19) but a button's visibility is a node rule (p2/29), not a per-record action list, so the default page cannot offer one and a button cannot hide itself by the record's status without a bespoke view. | Worth fixing by data, not by this tenant's view. |
| O5 | Activity reads "Some activity could not be loaded." | The timeline's `email-messages` source sends `filter[record]=abi_…`. kn-notify's admission accepts only a UUID there (`email_log.rs:138`, `Uuid::parse_str`), so it answers `400`. p2/30 still says record ids are UUIDv7. | A bug: stale after prefixed ids. |
| O6 | The same source needs `VIEW_EMAIL_LOG` and `x-kn-tree: root-only`. A member without it very likely gets `403` and the same red banner on every record. | `email-messages.yaml`; p2/30 C11 makes fetch failures show. | Unverified: I walked as an admin. |
| O7 | Home is blank. | Deliberate today: `AppHome` draws nothing (p1/11 R28) and an acceptance test asserts it; p8/27 replaces it. | A gap; slice p8/27. |
| O8 | The list is strong: saved list views, publish, group by, density, modes, filters, column chooser. It has no row selection column, so no bulk action. | `record-list` descriptor, observed. | Mostly fine; follow-on slice C. |

I corrected three of my own earlier claims in the walkthrough: views already run flows with
confirmation (p8/19), the platform already has role menus and a curated "my work", and the line
grid (p8/15) already adds rows in place with the parent prefilled. What is missing is not those
primitives. It is that the generic page uses none of them, and that its actions cannot be data.

## 1. Scope

Inventory rows: `shell.record-pages`, `core.ui-meta.page-layouts`, `core.ui-meta.quick-actions`
(from `later` to partly built: kinds `route`, `update`, `flow`, `module`, `create-related`),
`shell.activity-timeline`.

This slice makes a collection's default record page calm and useful with no view written, and
lets an admin add the buttons that do the work, as data. Four parts, one PR (CLAUDE.md memory:
land a slice as one PR):

- **A. Related lists are opted into** by the parent collection, with their columns and order.
- **B. Key fields are named** by the collection, not guessed.
- **C. Record actions are data**: a config type, run by `kn-ui-core`, drawn by the header and
  More actions on every renderer.
- **D. The activity feed works** for every caller and says which source failed.

Out of scope, named in §9: a drawer, peek cards, a queue pager, bulk selection, drag scheduling,
notes, a workspace home.

Gate suites moved: `ui-runtime` `record-pages`, a new `record-actions`; `api` `activity`.

## 2. Behavior to keep

Kept from p2/34: R3–R13 (a `detail.page` view replaces the default page), R14–R27 (slot
assignments), and a view that places its own `kn.related-list` stays as written. Kept from p8/15:
the line grid, p8/19: member flow launches, p3/12: approval lock and badge.

### A. Related lists (opt in)

| # | Rule |
|---|---|
| R1 | The `collections` system collection gains `relatedLists`: an ordered array, at most 20, of `{collection, field, label?, columns?, sortField?, sortDirection?, limit?, edit?, visibleWhen?}` (`visibleWhen`: [p8/24](24-conditional-record-blocks.md) R19). `collection` and `field` name a reference field (`LOOKUP` or `MASTER_DETAIL`, active) of another collection that targets this one, or a self-reference. `columns` are field names of the child; `limit` is 1–50, default 5; `sortDirection` is `asc` or `desc`; `edit` takes the line grid's members (p8/15), and since [p8/32](32-nested-create.md) is typed, with `onCreate` (the list is offered on the create page). Default: `[]`. |
| R2 | A save is refused with the member's pointer when the field is unknown (`relatedListFieldUnknown`), does not reference this collection (`relatedListTargetMismatch`), appears twice (`relatedListDuplicate`), or a column is unknown (`relatedListColumnUnknown`). `collection` and `field` are restrict edges of the config graph, so deleting the child field or collection is refused while a list names it, as for `ui-slot-assignments` (p2/34 R16). |
| R3 | `GET /api/collection-definitions/{name}` serves `relatedLists` as the caller's readable subset of R1's array, in its order, each entry carrying `displayName` and the members above. It no longer serves every reverse reference. The caller's read check on the child collection and its field is p2/34 R2's. |
| R4 | The default record page draws one tab per served entry, with the count of the child rows the caller can read, and the entry's `columns`, sort and `limit`. When there is no entry, it draws no tab bar: the details are the page. |
| R5 | The default page's rail has no count cards. A count is the tab's badge, shown once. |
| R6 | "Show all" is p2/34 R9's: the child list filtered on `field` equal to this record. |
| R7 | The generated collection editor (p2/19) edits `relatedLists` from the schema, with no bespoke page. Its field pickers list only the reverse references of this collection. |

### B. Key fields

| # | Rule |
|---|---|
| R8 | `collections` gains `keyFields`: an ordered array of at most 6 field names. A name must be an active field of the collection that is readable, not write-only and not of a long type (`keyFieldInvalid`). |
| R9 | The default page's header shows `keyFields` that the caller may read and that have a value, in order, after the title and the stage badge. With no `keyFields`, it shows the title and the stage badge only. It no longer takes the first six fields. |
| R10 | The details section still lists every field the caller may see. A key field is not removed from it. |

### C. Record actions are data

| # | Rule |
|---|---|
| R11 | New config type `ui-record-actions`, natural key `name` (tenant rows start `tenant.`; a module's package apply may also create `<moduleId>.` names, p4/08 C13). Attributes: `collection` (required), `profile` (nullable), `label` (≤60, a text or an `app` message key), `icon` (an icon-set name), `kind`, `config`, `visibleWhen` (nullable), `confirm` (nullable `{title?, message}`), `placement` (`primary` or `menu`, default `menu`), `sortOrder` (default 0), `active` (default true). Writes need `CUSTOMIZE_APPLICATION`, reads `VIEW_SETUP`. It goes through the generic record API, the pipeline, history and the outbox. `collection`, `profile` and every named `flow` are restrict edges. Quota `quota.ui-record-actions`, default 200, under the tenant fence of p2/29. Because a flow can be named by an action, **writing a flow now needs `VIEW_SETUP`** as well as `MANAGE_WORKFLOWS`: the write reads the record actions to hold the restrict edge (Craig, 2026-12-20). The only seeded profile with `MANAGE_WORKFLOWS` also has `VIEW_SETUP`. |
| R12 | `kind` is closed. `route`: `config {route, params}`, navigates like `kn.action-button`. `update`: `config {set}`, a map of field name to a literal or a relative token (p8/18's grammar), sent as one `PATCH` with the record's `If-Match`. `flow`: `config {flow}`, p8/19's `flow.launch` with this record. `module`: `config {action, parameters}`, one `POST /api/module-action-calls` (p6/06 C15) with this record's `collection` and `id`. `create-related`: `config {collection, field, values}`, opens the child's create form with `field` set to this record and `values` filled, and returns to this page on save. `log-activity` (kn-dev spec p8/25 R27): `config {entryType, title?, body?, dueInDays?, assignee?}`, one `POST /api/record-entries` that logs a note or a task on this record; the action shows only when the collection's `composer` lists the type and the caller may update the record. |
| R13 | The binding token `{"$record": "<field>"}` reads a field of the page's record, where a token may stand: `route.params`, `update.set` values, `module.parameters` and `create-related.values`. It is checked at save: an unknown field is `recordActionFieldUnknown`. No other binding is allowed in `config`. |
| R14 | `visibleWhen` is a BOOLEAN formula (p2/16) over the record's fields, compiled at save against the collection's schema (`recordActionWhenInvalid`). `kn-ui-core` evaluates it on the record as read, in the collection's `formulaTimeZone` at `Env.now`. A formula that fails or is not BOOLEAN **hides** the action (it fails closed, unlike p8/13's `applicableWhen`). p8/24 shares the evaluator (`record_when::holds`). |
| R15 | An action shows for the caller only when every gate holds: `active`; the collection matches; `profile` is null or the caller's; `visibleWhen` is true; and its kind's gate: `update` — the caller may edit every field in `set`; `create-related` — the caller may create the child and read the field; `flow` — the flow is in `GET /api/launchable-flows` for the caller (one read of the first page of 200 per page, matched by name: the endpoint has no `filter[name][in]`, so a flow past 200 stays hidden until it does); `module` — the module is installed and the caller holds the action's permission; `route` — the route is in the manifest. Hiding is presentation. Every write is still the normal API write, with its validation rules, field security and approval lock. |
| R12a | `route` and `create-related` are links the renderer follows (a route and params, with the query for the prefilled values), not presses the core runs: they have no `busy` and no re-read. *Since p8/28 (R15–R17): `create-related` is a press that opens a drawer on the page; it stays this link only when the child has an active `form.page` or `form.section` assignment.* |
| R16 | Order is `sortOrder`, then `name`. At most 3 `placement: primary` actions draw as header buttons, the first with the primary style. Others go to **More actions**, after the code-registered record actions and before Delete, which stays last. |
| R17 | The manifest gains the relationship `recordActions`, always included: only rows R15's first four gates apply to this caller, after `filter_manifest_targets`. The stamp and `manifest.changed` cover it (p2/33 R25), so an open shell applies a change within 5 seconds (p2/34 R25). |
| R18 | `kn-ui-core` owns the run. A press is a core event, with no host-run dialog. `confirm`, when set, is the confirmation; for `flow`, p8/19's `displayName` confirmation applies when `confirm` is null. A double press while running is ignored and the control is busy. On success the page's record, its related lists and its sources are read again, and a toast `blocks.action.done` shows. On a refusal the toast shows the server's error `detail`. On `409 STALE_WRITE` it offers a reload. |
| R19 | A locked record (`meta.approval.pending.locked`, p3/12) draws its write actions disabled, with the lock's reason. A read-only session (the MCP view app, p8/10 R14) draws every action inert. `read_only.rs` is a security path and this slice leaves it alone, so in a read-only session the detail's `menu` stays empty (code-registered and data actions alike) and the header's data actions draw disabled. |
| R20 | `kn.record-header` 1.2.0's `actions` prop accepts a `ui-record-actions` name as well as a code key. A view can then place a data-defined action by name. |
| R21 | The default page and a view draw an action the same way on web, Apple and watch: the render model of `kn.record-header` and the More menu carries the label, icon, tone, `busy` and `disabled` reason. No renderer has per-action code. |

### D. A working activity feed

| # | Rule |
|---|---|
| R22 | kn-notify's `email-messages` `filter[record]` and `filter[flowRun]` accept the platform's record id grammar (the prefixed id and a UUID), not a UUID alone. p2/30's "ids are UUIDv7" is corrected. kn-notify still stores bare UUIDs (p10/09 status: its served ids and `record` prefix are not built), so it decodes a prefixed id and keeps accepting a bare one; this is the one exception to p10/09 R26 until that lands. |
| R23 | An activity source whose read the caller's permissions do not allow is not asked, and shows no error. A source's gate is its operation's `x-kn-agent` gate, read from the contract, never a list kept in the shell. |
| R24 | When a source does fail, the timeline names it ("Email could not be loaded") with **Retry** for that source; the other sources' entries stay. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Reverse references are no longer related lists unless the parent lists them. | yes | Craig, 2026-12-20: related records are opted into. A page with every reverse reference is the schema, not a work surface. Nothing is in production (memory: no expand/contract), so this is one step. |
| C2 | The rail's count cards go. | yes | They repeated the tab badge. |
| C3 | The header's key fields are named by the collection. | yes | "The page never guesses" (`record_view.rs`) already holds for the stage field. |
| C4 | A record action can be data. Today's code registry stays for actions that need their own dialog. | yes | Rule 1: could two tenants want this different? Yes. |
| C5 | `core.ui-meta.quick-actions` moves from `later`. Of the reference's kinds, `update_field` (`update`), `run_script` (`flow`, a flow in place of script), `send_email` stay later; `log_activity` is built by p8/25 R27 as the kind `log-activity` over the activity composer (§9 B). | yes | README Q1a, now on a base that exists (p3, p8/19). |
| C6 | An existing tenant's default pages lose their related tabs until the parent opts in. A seed step adds nothing. | yes | C1. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Per-layout related lists keyed by record type | Record types are `later` (p2/34 §4). | 1 tenant, 5 rows. |
| `style`, `sectionType`, tab groups of the layout tree | No runtime reader. | p2/34 §4. |
| Actions with `condition` or `evaluationOrder` | `visibleWhen` replaces them. | Never evaluated by the reference UI. |

## 5. Decisions

Craig, 2026-12-20: "use your recommendations", for all six questions the first draft left open.
They are decided as the extractor recommended, and the rules above already follow them.

- **Q1. Where the opt-in lives:** on the parent collection (R1). A related list is a property of the page the parent shows, it orders naturally and one editor shows them all. The restrict edges of R2 keep it honest.
- **Q2. `MASTER_DETAIL` children:** not opted in by default (C1). The setup editor, when it creates a `MASTER_DETAIL` field, may offer "Show on the parent's record page", unticked.
- **Q3. `keyFields` absent:** the header shows the title and the stage badge only (R9). A collection created through the setup editor is seeded with its required fields, up to 4, as a one-time default.
- **Q4. A new config type:** `ui-record-actions` (R11), not a new `ui-slot-assignments` target kind. An action carries `kind`, `config` and `visibleWhen`, which an assignment does not, and one row is both definition and placement.
- **Q5. `update` with a user-chosen value:** not in R12. A literal value covers "Mark covered", "Approve", "Close". A later `prompt` member (one field, drawn by the core) is a separate change.
- **Q6. `create-related` placement:** navigate to the child's `new` route with the prefilled values in the URL state (p2/28's pattern). *Since [p8/28](28-record-drawer.md) the drawer of §9 keeps the user on the page: `create-related` opens a drawer (R15), and stays a link only for a child with its own form page or sections (R17).*

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R3 | `acceptance/ui-runtime/tests/related-lists.spec.ts › opt in, order, columns, unreadable child` | Kelta Next suite |
| R2 | `acceptance/api/tests/metadata/related-lists.spec.ts › the five refusals, restrict edge` | Kelta Next suite |
| R4, R5 | `kn-ui-core record_view::tests::no_related_list_has_no_tabs_and_no_rail_counts` | unit |
| R8, R9, R10 | `acceptance/api/tests/metadata/key-fields.spec.ts`; `record_view::tests::header_shows_named_key_fields` | suite, unit |
| R11, R17 | `acceptance/api/tests/config/ui-record-actions.spec.ts › natural key, edges, quota, manifest` | Kelta Next suite |
| R12, R13 | `kn-ui-core models::record_actions::tests::{update, route, module, create_related, flow}`; fixtures `render/models/kn.record-header.actions.json` | unit, conformance |
| R14 | `record_actions::tests::when_fails_closed` | unit |
| R15 | `acceptance/ui-runtime/tests/record-actions.spec.ts › gates: profile, edit rights, launchable, module` | Kelta Next suite |
| R16, R21 | `acceptance/ui-runtime/tests/record-actions.spec.ts › primary and menu order`; `@kn/blocks` `RecordHeader.test.tsx` | suite, unit |
| R18, R19 | `record_actions::tests::{busy_ignores_double_press, reread_after_success, stale_write, locked_disabled, read_only_inert}` | unit |
| R20 | `kn-sdk-web descriptors.test.ts` (version 1.3.0); `record-header` fixture | unit |
| R22 | `kn-notify email_log::tests::record_filter_takes_prefixed_ids`; `acceptance/api/tests/notify/email-log.spec.ts` | unit, suite |
| R23, R24 | `acceptance/ui-runtime/tests/activity.spec.ts › member without the log gate sees no error; failing source is named` | Kelta Next suite |
| C1–C6 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: `collection-definition.v1` (`relatedLists`, `keyFields`), `collection-schema.v1`
(`relatedLists` entries), a new `ui-record-action.v1` schema and `openapi/core` path for
`ui-record-actions`, the manifest schema (`recordActions`), `ui/render-models/kn.record-header.v1`
(action items), `kn.record-header` descriptor 1.3.0, `openapi/notify/email-messages.yaml` (id
grammar), fixtures under `ui/conformance/render/`. Contract version of `view-result` unchanged.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (record view and the action runner), `kn-sdk-web/CLAUDE.md` (record header),
`specs/p2/34` (R2 replaced by R1–R4 here; status line), `specs/p2/30` (id grammar),
`specs/p8/README.md` (row 23), `inventory/features.yaml` (`core.ui-meta.quick-actions`).

## 9. Next slices: composing related records on one screen

This is direction, not rules. The question: if one built the work screens as a React app from
scratch, what would one have that Kelta's blocks lack? A from-scratch app gets, for free: a router
with URL-addressable panels, a shared query cache, a drag-and-drop library, a command palette,
keyboard shortcuts, and per-screen code. Kelta gives up that freedom for views a tenant can edit
without a deploy, drawn alike on web, Apple and the MCP view app by one core (p2/46). So each new
interaction costs a core model, a web renderer, an Apple renderer, a descriptor and fixtures, and
the right set is **few and general**.

**What already composes (do not rebuild):** `kn.split-view` with `kn.record-list`'s
`selectState` (p2/45 R38: a master list beside a detail), `kn.tabs`, `kn.dashboard`, view state
shared across blocks, `kn.related-list` as a line grid with add, edit, delete and nesting (p8/15),
`kn.timeline`, `kn.stage-path`, `kn.interval-tree` (a day timeline), `kn.stat` and `kn.chart` over
`_aggregate`, `kn.map`, `kn.wizard`.

**What a custom app has that views lack, in the order I would build it:**

| Slice | Missing piece | What the user gets | React equivalent | Notes |
|---|---|---|---|---|
| A. Workspace | A default **home** (favorites, waiting on me, recently opened), **recents** (`ui.recent` own setting, newest first) and a global **New** | Land on work, not a blank page; get back to the last record | Home route, `cmdk` palette | Reuses the p3/12 inbox view and the own-setting store (`own-setting.ts`). |
| B. Composer | **Notes, tasks and files** on the timeline with a composer (built: p8/25); `log-activity` (built: p8/25 R27) and `send-email` record-action kinds | Record what happened where it happened | Rich composer + feed | Needs `files.notes` and `files.attachments` (now `later`); C5. |
| C. Surface | `kn.drawer`: a view-placeable surface opened by a state entry or an action, holding any nodes (`kn.record-detail`, `kn.record-form`); a sheet at compact; focus trap and Back close it; addressable by URL state (`?panel=`) | Open a related record or a quick-create without leaving the page (resolves Q6; built by [p8/28](28-record-drawer.md): `create-related` opens a drawer) | `Sheet`/`Dialog` + a parallel route | `@kn/ui` has Dialog and Popover as code only; none is a placeable block. |
| D. Peek | `kn.related-record`: a to-one reference card showing chosen fields of the record a reference points at, with a hover peek | See the person on a shift, the account on a quote, without a click | Popover + prefetch | Reads the target under the caller's scope (24). *Built: [p8/29](29-related-record-peek.md).* |
| E. Queue | `kn.record-pager`: next and previous within the list's current sort and filter, with `j`/`k` keys; the master list stays beside the record | Work through a queue, such as "coverage to review", in one flow | List + detail route with prev/next | Builds on `selectState`. *Built: [p8/30](30-record-queue-pager.md).* |
| F. Selection | A selection set on `kn.record-list` and a **bulk action bar** whose items are `ui-record-actions` with scope `selection`; one confirm, one result list | Act on many rows; today no row can be selected | Checkbox column + bulk bar | `update` and `flow` kinds extend from R12. |
| G. Board | Drag to move: `kn.interval-tree` and the calendar or kanban modes send `move {key, to}`; the core turns it into one `PATCH` of the time, assignee or stage field, with `If-Match` and an undo toast | Schedule by dragging a shift onto a person or an hour | `dnd-kit` + optimistic update | Needs the rules the server already enforces (overlap, validation) to surface as the refusal. |
| H. Nested create | Create a parent with its lines in one save, by JSON:API 1.1 atomic operations (rule 2 names JSON:API exactly) | An order with lines as one form | Form with a field array | Today the grid saves a row after the parent exists; `kn.wizard` can step it. |
| I. Templates | Built as [p8/33](33-page-templates.md): `ui-view-templates`, filled into an ordinary view. | An admin starts from a good screen, not a blank canvas | Layout components | p8/33 C1. |
| J. Dynamic page | Component visibility by field value and profile; record types | Different pages for different states | Conditional render | `later` today (p2/34 §4). |

Each becomes its own spec, in the order above, with a staging walkthrough as its first evidence,
and with the extractor and implementer separated (CLAUDE.md, Spec workflow). The Salesforce
counterpart, for reference only: A is Home, recents and the global create; B is the Activity
composer; C is utility items and subtabs; D is hover cards and Related Record; E is a Console
list view with workspace tabs; F is list-view mass actions; G has none (a separate scheduling
product); H is nothing (a flow or custom code); I is Lightning page templates; J is Dynamic
Forms and record types. Kelta does not copy these. It keeps what users need done, in fewer parts.

## 10. Build order of p8/23–27

p8/23 is built. p8/24, p8/25 and p8/26 each amend what it built; build them in this order, one PR each, each reading the previous one's code, not this text:

| Order | Slice | What it changes in p8/23's work |
|---|---|---|
| 1 | p8/24 | `relatedLists` entry gains `visibleWhen` (its R19); `record_view` copies it. |
| 2 | p8/25 | `ui-record-actions` gains kind `log-activity`; the activity feed moves into the core, replacing p8/23 D's per-source retry with the core's model. |
| 3 | p8/26 | `ui-record-actions` gains `scope`; `kn.record-list` gains selection. |
| 4 | p8/27 | independent of the others except its Home sections (p8/25's My tasks read). |

A slice whose rule contradicts the built code fixes this spec in the same PR.
