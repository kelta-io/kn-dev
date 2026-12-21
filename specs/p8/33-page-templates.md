# P8.33 — Page templates: a composed screen to start from

> **Status:** ⚪ Draft. Q1–Q5 (§5) are open; the rules follow the recommendations.
> Expected to touch no listed security path. A change that lands in a listed `core-metadata` or
> `core-authz` file waits for Craig's review (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (the template schema, the config
> type, fill fixtures), `kn-core/` (the system collection, its save checks, the seeded rows),
> `kn-ui-core/` (the fill), `kn-sdk-web/packages/ui-core` (its export), `kn-shell/` (the two start
> screens), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session.
> **Reference:** none needed. Today's Kelta has no page templates, and this slice does not copy
> another product's (CLAUDE.md rule 2, "same jobs, best design").
> **Source checked:** kn-dev `main` at `3113aae0e`, and PR #1109 (p8/23, open) at `a874c4a97`, on
> 2026-12-20.

Slice I of [p8/23](23-record-page-work-surface.md) §9. It builds on p8/23, which must merge first.

## 0. Why

The blocks to compose a good work screen exist. Nothing puts them together for an admin.

| # | Observation | Where |
|---|---|---|
| E1 | A new view starts empty: **New view** posts `EMPTY_DEFINITION`, no nodes. | `kn-shell/mfe/setup/src/blocks/builder/NewView.tsx:23-27`, `model.ts:22` |
| E2 | The only composed start is a record page: the collection's "Record page" step creates the default page the core builds, with every field placed, and opens the builder. There is no other shape to choose. | `RecordPageStart.tsx:46-100`; `kn-ui-core/crates/kn-ui-core/src/record_view.rs:139` |
| E3 | A master list beside a detail is already composable (`kn.split-view`, `kn.record-list`'s `selectState`, `kn.record-detail` with `id: {"$state": …}`), but an admin must know the three parts and the state entry that joins them. | p2/45 R37, R38 (`specs/p2/45-controls-input-composite.md:140-141`) |
| E4 | A view definition names its collection and fields literally. There is no way to write "this collection's stage field". | `components.json` props `collection`, `columns`, `statusField`; p2/29 §3 binding tags (`$route`, `$message`, `$state`, `$source`, `$formula`) |
| E5 | The metadata already says which fields matter: the display field, the stage field (`picklist.stage`), and, with p8/23, `keyFields` and `relatedLists`. | `record_view.rs:65-73`; p8/23 R1–R10 |
| E6 | With no `actions` prop, a record header draws the collection's `primary` data actions, in any view. A template therefore names no action. | PR #1109, `models/record_page.rs` `header_model` |

Unverified: that the queue template below renders well as written. No one has drawn a
`kn.record-detail` with its rail inside a split view's detail pane on a stack; the implementer
checks it at compact, medium and expanded, on web and Apple.

## 1. Scope

Inventory row: `core.ui-meta.page-builder`.

An admin starts a view or a record page from a **template**: chooses one, chooses a collection,
and gets an ordinary view, already composed and filled with that collection's fields. A template is
a row of data (`ui-view-templates`). One generic function fills any template; no template has code.
Two templates ship: a work queue (list, record and activity side by side) and a record page with a
summary strip, tabs and a side rail.

Gate suites moved: `ui-runtime` (`page-templates`, `builder`), `api` `config`.

## 2. Behavior to keep

### The template

| # | Rule |
|---|---|
| R1 | `ui-view-templates` is a tenant config type with natural key `name` (route-name grammar; tenant rows start `tenant.`; a module's package apply may also create `<moduleId>.` names, p4/08 C13; `core.` rows come only from the platform package or a reset). Attributes: `label` and `description` (a text or an `app` message key), `kind` (`view` or `detail.page`, closed), `definition` (`view-template.v1`), `sortOrder` (default 0), `active` (default true). Reads need `VIEW_SETUP`, writes `CUSTOMIZE_APPLICATION`. It goes through the generic record API, pipeline, history, outbox, export and apply. Quota `quota.ui-view-templates`, default 100. Its collection is `agent: {read: true, write: "direct"}`, as `ui-views`. |
| R2 | `view-template.v1` is `view.v1` (p2/29) with exactly four additions and nothing else: the value marker `{"$fill": "<selector>"}` wherever a literal prop or source member may stand; the node list marker `{"$nodes": "<selector>"}` as an item of a `slots` array; and the node members `when` / `unless` (one selector each) and `optional` (boolean). A template names no collection and no field. |
| R3 | Value selectors are closed: `collection` (the chosen collection's name), `displayField`, `stageField` (the field `record_view::stage_field_of` picks), `keyFields` (p8/23 R8's, as served to the author), `listColumns` (`displayField`, `stageField`, then `keyFields`, without repeats). A selector with nothing to give is **empty**: `$fill` then removes its member. |
| R4 | Node selectors are closed: `fields.all` (a `kn.record-field` for every non-audit field), `fields.key` (for `keyFields`), `fields.rest` (non-audit fields not in `keyFields`), `fields.audit`, and `relatedTabs` (one tab section holding a `kn.related-list` for each served `relatedLists` entry, p8/23 R4). `fields.*` and `relatedTabs` are the generated record page's own builders (`record_view.rs`), so a template and the default page place a field or a related list the same way. |
| R5 | `when` keeps a node only if its selector is not empty; `unless` only if it is empty. Every selector of R3 and R4 may be used. |
| R6 | A template write is refused, at the member's pointer, with `viewTemplateInvalid` (not `view-template.v1`), `viewTemplateSelectorUnknown`, `viewTemplateComponentUnknown` (a component key the catalog lacks, or without placement `view`, on a node that is not `optional`) or `viewTemplateUnguarded` (a `$fill` that can be empty on a prop its descriptor requires, on a node with no `when` for that selector). Only `collection` is never empty (`displayField` may be null). A `detail.page` template's root is a `kn.record-detail` with `collection: {"$fill": "collection"}` and `id: {"$route": "id"}` (p2/34 R3), else `viewTemplateInvalid`. |

### The fill

| # | Rule |
|---|---|
| R7 | `kn-ui-core` fills: `fill(template, collection definition, catalog) → {definition, omitted}`. It is pure, deterministic and exported to WASM beside `defaultRecordView`. It has no case for any template name. The input definition is `GET /api/collection-definitions/{name}` as the author reads it, so a field the author cannot read is not placed. |
| R8 | **An unbuilt block never breaks a template.** An `optional` node whose component is not in the author's catalog at the template's major version, or has no placement `view`, is dropped with its subtree and listed in `omitted` with `reason: "component"`. A node that is not optional makes the template **unavailable**: the fill returns the missing key and no definition. Each written node takes the catalog's current `componentVersion` of that major. |
| R9 | A node dropped by `when` or `unless` is listed in `omitted` with `reason: "selector"` and the selector. A container left with no children follows its block's own empty behaviour (p2/34 R4, R5): an empty `kn.record-detail` slot draws the default, an empty section draws nothing. |
| R10 | The filled definition is a plain `view.v1` with no marker left in it, obeys the `ui.views.*` limits, and passes the server's view check with no error for any collection, one with a single field and no display field included. A definition over a limit is refused by the ordinary save; the fill never truncates. |
| R11 | Node ids are the template's; a `$nodes` expansion derives unique ids from the field or list name. Filling the same inputs twice gives byte-equal output. |

### Starting, editing, keeping

| # | Rule |
|---|---|
| R12 | **New view** (`kn.view-new`) asks what to start from: **Blank** (today's, preselected) or an active `view` template, by `sortOrder` then `name`, with its label and description; and, for a template, a collection the author can read. It then asks display name and name as today, creates one unpublished view of area `app` holding the filled definition, and opens the builder. |
| R13 | A collection's **Record page** step, when the collection has no assigned page and no own unassigned one (today's lookup, `recordPageView`), offers **Generated page** (preselected) and the active `detail.page` templates. With no active `detail.page` template it does what it does today, with no question. The view takes the same name (`tenant.record-page.<collection>`); opening the step again never makes a second view. Publish and assignment are p2/35 R16's. |
| R14 | Before creating, the chooser says what the fill leaves out, in words ("No stage field: no stage path"; "No related lists: no related tabs"), and, for key fields and related lists, links to the collection's editor where they are set (p8/23 R7). An unavailable template shows disabled with its reason. A failed create shows the server's diagnostic and leaves nothing behind. |
| R15 | **A filled view is the tenant's own.** It keeps no link to its template: `systemView` is false, a change to a template, an upgrade or a reset never changes it, and only new fills see the new template. Its blocks upgrade as any view's do (p2/29 R16, p2/35 R18). A field or related list added later shows where a slot is left to the default (R9), and not where the fill placed fields; the builder's palette adds it (p2/35 R16). |
| R16 | **Template rows** follow the package upgrade table and reset like any package row (p2/41): an unedited row updates, an edited one is kept and shows `packageUpdate`, a deleted one stays deleted until reset. A tenant edits its own or a shipped row through a seeded list at `/view-templates` (category `userInterface`, `CUSTOMIZE_APPLICATION`) over the generic editor, as `core.slot-assignments` (p2/34). There is no template designer. |

### The shipped templates

Both are rows of the platform package. All copy is `$message`. Routes are the generic seeded ones
(`core.app.records`, `.record`, `.record-new`, `.record-edit`).

| # | Rule |
|---|---|
| R17 | `core.templates.work-queue` (kind `view`): state `selected` (`string` or null, max 64, default null); a `kn.split-view` with `selectionState: "selected"`. **Primary:** `kn.record-list` of the collection with `selectState: "selected"`, `columns: {"$fill": "listColumns"}`, `defaultSort: "-updatedAt"`. **Detail:** `kn.record-detail` with `id: {"$state": "selected"}`; `header`: `kn.record-header` (`statusField` from `stageField`, `highlightFields` from `keyFields`) and, `when: "stageField"`, `kn.stage-path`; `rail`: `kn.timeline` with `activity: true`. `body` and `tabs` are left to the default, so opted-in related lists show. With nothing selected the pane is empty and reads nothing (p2/45 R38). The template sets no filter: which records are waiting is the admin's choice, made in the builder. |
| R18 | `core.templates.record-summary` (kind `detail.page`): `header`: as R17's. `body`: a `kn.record-section` of four columns with `fields.key`, `when: "keyFields"` (the summary strip); a `kn.record-section` with `fields.all`, `unless: "keyFields"`. `tabs`: a "Details" section with `fields.rest`, `when: "keyFields"`; then `relatedTabs`. `rail`: `kn.timeline` with `activity: true`, and a `kn.card` holding a record section with `fields.audit`. |
| R19 | Later slices add to these rows, in their own PRs, as `optional` nodes, so a shell, module set or renderer without the block still gets a working screen (R8): the queue pager (p8/30) and peek card (p8/29) in the queue's detail pane; the drawer (p8/28) where a create or a related record should not leave the page; conditional blocks (p8/24) and the composer (p8/25) in either. Drag scheduling (p8/31) and nested create (p8/32) may ship templates of their own. A slice that needs a new selector (a date field for a schedule) adds it to R3 or R4. None of them is designed here, and none blocks this slice. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Templates are their own config type, not `ui-views` rows as p8/23 §9 row I first put it. | yes | Q1. |
| C2 | **New view** asks what to start from; the "Record page" step asks too when a template exists. | yes | E1, E2. Blank and Generated stay the defaults, so today's path is one press longer at most. |
| C3 | The generated record page stays core code, not a template. | no | It runs with no view and no stored row, on every renderer. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A template designer, or "save this view as a template" | A view names its fields literally; turning it back into selectors is guessing. Tenant templates are written as data. Add it if tenants ask. | — |
| A live link from a view to its template | A later template change would rewrite a tenant's screen without review. | p2/29 R16 |
| `form.page` templates | The form starts from the detail page (p2/34 Q1). | p2/35 R16 |
| Several collections per template, field pickers as parameters | No shipped template needs them; one parameter keeps the chooser one step. | R17, R18 |
| Seeding a menu entry or route with a template | Publish already offers "Add a route" (p2/35 R19). | — |
| A server fill endpoint | The builder is the one filler; an agent reads templates and writes a view through the config tools. | Q2 |

## 5. Decisions for Craig

- **Q1. Where a template lives.** (a) A new config type `ui-view-templates` — **recommended**: it holds markers `view.v1` must refuse, so it cannot be a valid `ui-views` row without widening the runtime's grammar and hiding the rows from every list, render and agent read. (b) `ui-views` rows with a `template` flag, the collection picked by rewriting a placeholder: no new type, but the rows are invalid views and the views list and checks each need an exception.
- **Q2. Where the fill runs.** (a) `kn-ui-core` — **recommended**: it reuses the generated page's field, stage and related-list rules (R4), is testable against the protocol fixtures, and costs some bytes in the shared WASM every member loads (the implementer reports the number; over the budget, it becomes (b)). (b) TypeScript in the setup bundle: no member cost, a second copy of those rules. (c) A core endpoint: agents and the CLI could fill too, for a new API.
- **Q3. Filled views are detached (R15).** **Recommended.** The alternative is an "update from template" action with a diff; nothing asks for it yet.
- **Q4. The record page step asks (R13).** **Recommended**, with Generated preselected. The alternative keeps the step silent and puts templates only behind **New view**, where an admin would have to bind `{"$route":"id"}` by hand.
- **Q5. Ship two templates (R17, R18).** **Recommended.** A dashboard-and-list overview is the likely third; add it when a walkthrough shows the need, as a row.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R6 | `acceptance/api/tests/config/ui-view-templates.spec.ts › natural key, permissions, quota, the four refusals, export and apply` | Kelta Next suite |
| R2 | `kn-protocol` schema fixtures `view-template.v1` (valid and invalid), protocol job | contracts |
| R3–R5, R7, R9, R11 | `kn-ui-core template::tests::{selectors, empty_selector_removes_member, when_unless, related_tabs_match_record_view, unreadable_field_not_placed, deterministic}`; fixtures `ui/conformance/template/*.json` | unit, conformance |
| R8 | `template::tests::{optional_unknown_component_is_omitted, required_unknown_component_is_unavailable}` | unit |
| R10, R17, R18 | `kn-core core-views tests::filled_shipped_templates_validate` (each shipped row's filled fixtures: a bare collection, and one with stage, key fields and related lists) | unit |
| R6, R17, R18 | `kn-core` package test `seeded_templates_pass_the_template_check` | unit |
| R12, R14 | `kn-shell` `NewView.test.tsx`; `acceptance/ui-runtime/tests/page-templates.spec.ts › new view from the work queue: pick, omissions, publish, open, select a row` | unit, suite |
| R13, R14 | `kn-shell RecordPageStart.test.tsx`; `page-templates.spec.ts › record page from the summary template, assigned and drawn; a second start makes no second view` | unit, suite |
| R15, R16 | `page-templates.spec.ts › editing a template leaves the filled view alone; reset restores the shipped row` | Kelta Next suite |
| R17 | `page-templates.spec.ts › the queue reads nothing with no selection; compact shows one pane and Back` | Kelta Next suite |
| R19 | `template::tests::optional_unknown_component_is_omitted` (each later slice adds its own case) | unit |
| C1–C3 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: new `schemas/ui/view-template.v1.schema.json` (referencing `view.v1`'s
definitions), the `ui-view-templates` config type schema and `openapi/core` paths, the generated
config, tree and agent files, `errors.yaml` (the four codes), `ui/conformance/template/` fixtures,
descriptor changes for `kn.view-new` and `kn.record-page-start` in the setup bundle. No change to
`view.v1`, the render contract or any member-facing endpoint.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (the fill), `kn-shell/CLAUDE.md` (the start screens),
`kn-core/docs/system-collections.md` and `config-types.md`, `specs/p2/35` (R2 and R16 amended by
R12 and R13; status line), `specs/p8/23` §9 row I (points here), `specs/p8/README.md` (row 33),
`inventory/features.yaml` (`core.ui-meta.page-builder`).
