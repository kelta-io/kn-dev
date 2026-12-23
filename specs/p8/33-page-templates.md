# P8.33 — Page templates: a composed screen to start from

> **Status:** 🟡 Built, PR open (2026-12-22). Q1–Q5 decided on Craig's delegation (§5).
> **Security slice:** it touches listed paths (§7), so the PR waits for Craig's review (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (the template schema, the config
> type, fill fixtures), `kn-core/` (the system collection, its save check, the seeded rows),
> `kn-ui-core/` (the fill), `kn-sdk-web/packages/ui-core` (its export), `kn-shell/` (the two start
> screens), `kn-mcp/` (the generated grant), `acceptance/`. One PR ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session.
> **Reference:** none needed. Today's Kelta has no page templates, and this slice does not copy
> another product's (CLAUDE.md rule 2, "same jobs, best design").
> **Source checked:** kn-dev `main` at `a19c5e04b`, on 2026-12-21. Read from the code; nothing was run.

Slice I of [p8/23](23-record-page-work-surface.md) §9. **Depends on:** p8/23 (built, #1109) and
what is built under it (p2/29, p2/34, p2/35, p2/41, p2/45 `kn.split-view`). It needs none of
p8/24–32 or p8/34.

## 0. Why

The blocks to compose a good work screen exist. Nothing puts them together for an admin.

| # | Observation | Where |
|---|---|---|
| E1 | A new view starts empty: **New view** posts `EMPTY_DEFINITION`, no nodes. | `kn-shell/mfe/setup/src/blocks/builder/NewView.tsx`, `model.ts` |
| E2 | The only composed start is a record page: the collection's "Record page" step creates the page the core builds, with every field placed, and opens the builder. There is no other shape to choose. | `RecordPageStart.tsx` `recordPageView`; `kn-ui-core/crates/kn-ui-core/src/record_view.rs` `default_record_view` |
| E3 | A master list beside a detail is already composable (`kn.split-view`, `kn.record-list`'s `selectState`, `kn.record-detail` with `id: {"$state": …}`), but an admin must know the three parts and the state entry that joins them. | p2/45 R37, R38 |
| E4 | A view definition names its collection and fields literally. There is no way to write "this collection's stage field". | p2/29 binding tags (`$route`, `$message`, `$state`, `$source`, `$formula`) |
| E5 | The metadata already says which fields matter: the display field, the stage field (`picklist.stage`), `keyFields` and `relatedLists`. | `record_view.rs` `stage_field_of`, `highlight_fields_of`; p8/23 R1–R10 |
| E6 | With no `actions` prop, a record header draws the collection's `primary` data actions, in any view. A template therefore names no action. | `kn-ui-core` `models/record_page.rs` `header_model` |

## 1. Scope

Inventory row: `core.ui-meta.page-builder` (stays `partial`).

An admin starts a view or a record page from a **template**: chooses one, chooses a collection,
and gets an ordinary view, already composed and filled with that collection's fields. A template is
a row of data (`ui-view-templates`). One generic function fills any template; no template has code.
Two templates ship: a work queue (list beside record and activity) and a record page with a
summary strip, related tabs and a side rail.

Gate suites moved: `ui-runtime` (`page-templates`, `builder`), `api` `config`. Update the gate
lists' case counts.

## 2. Behavior to keep

### The template

| # | Rule |
|---|---|
| R1 | `ui-view-templates` is a tenant config type with natural key `name` (route-name grammar, as `ui-slot-assignments`; a user's rows start `tenant.`, a module's package apply may also create `<moduleId>.` names, p4/08 C13; other names come only from a package or a reset). Attributes: `label` and `description` (a text or a `setup` message key), `kind` (`view` or `detail.page`, closed), `definition` (`view-template.v1`), `sortOrder` (default 0), `active` (default true). Reads need `VIEW_SETUP`, writes `CUSTOMIZE_APPLICATION`. It goes through the generic record API, pipeline, history, outbox, export and apply. Quota `quota.ui-view-templates`, default 100. `agent: {read: true, write: "direct"}`, as `ui-views`. It is not a manifest input: no edit to the UI-input fence, the manifest or the realtime lists. |
| R2 | A `view-template.v1` definition is a `view.v1` definition with four additions: the value marker `{"$fill": "<selector>"}` wherever a literal prop or source member may stand; the node list marker `{"$nodes": "<selector>"}` as an item of a slot array; and the node members `when` / `unless` (one selector each) and `optional` (boolean). A template names no collection and no field. The schema checks these four and the `schemaVersion`/`nodes` envelope only and leaves every other member open: `view.v1` judges the filled view when it is saved, so a later slice that adds a view member needs no change here. |
| R3 | Value selectors are closed: `collection` (the chosen collection's name), `displayField` (when it is a field of the served definition), `stageField` (the field `record_view::stage_field_of` picks), `keyFields` (`record_view::highlight_fields_of`), `listColumns` (`displayField`, `stageField`, then `keyFields`, without repeats), `referenceField` (the first `LOOKUP` or `MASTER_DETAIL` key field, else the first such field that is not an audit field; for the queue's related-record chip). A selector with nothing to give is **empty**: `$fill` then removes its member. |
| R4 | Node selectors are closed, and `fields.key`, `fields.rest` and `fields.audit` never name the same field: `fields.key` (the `keyFields` that are not audit fields, in that order), `fields.rest` (non-audit fields not in `fields.key`), `fields.audit`, `fields.all` (every non-audit field: `fields.key` plus `fields.rest`), each a `kn.record-field` per field; and `relatedTabs` (one `kn.record-section` per served `relatedLists` entry holding its `kn.related-list`, with the section's count, **and the `related<n>` aggregate sources that feed the counts**, added to the definition's `sources`). They are the generated record page's own builders (`record_view.rs`, extracted, not copied). |
| R5 | `when` keeps a node only if its selector is not empty; `unless` only if it is empty. Every selector of R3 and R4 may be used. |
| R6 | A template write is refused with the generic `422` at the member's pointer when the definition does not match `view-template.v1` (an unknown selector included) or the name breaks R1. Nothing else is checked at save: a component the catalog lacks, or a prop left empty, is the fill's (R8) and the view save's to report. |

### The fill

| # | Rule |
|---|---|
| R7 | `kn-ui-core` fills: `fill(template definition, kind, collection definition, catalog) → {definition, omitted}` or `{unavailable, omitted}`. It is pure, deterministic and exported to WASM beside `defaultRecordView` (no FFI twin). It has no case for any template name. The collection definition is `GET /api/collection-definitions/{name}` as the author reads it, so a field the author cannot read is not placed. |
| R8 | **An unbuilt block never breaks a template.** A node whose component is not in the author's catalog at the template node's major version, or has no placement `view`, is, when `optional`, dropped with its subtree and listed in `omitted` with `reason: "component"`; otherwise the template is **unavailable** (the missing key). Each written node takes the catalog's current `componentVersion`. A `detail.page` fill that does not pass `core_views::is_record_page(definition, "kn.record-detail", collection)` is unavailable too (`reason: "root"`). |
| R9 | A node dropped by `when` or `unless` is listed in `omitted` with `reason: "selector"` and the selector. A container left with no children follows its block's own empty behaviour (p2/34 R4, R5): an empty `kn.record-detail` slot draws the default, an empty section draws nothing. |
| R10 | The filled definition is a plain `view.v1` with no marker left in it. The shipped templates pass the server's view check for any non-system collection, one with a single field and no display field included, within the `ui.views.*` limits. Over a limit (more related lists than `ui.views.max-sources`, say) the ordinary save refuses it, as it does the generated start; the fill never truncates. |
| R11 | Node ids are the template's; an expansion's ids are the generated page's (`field-<name>`, `related-<n>`, `related-list-<n>`). Filling the same inputs twice gives byte-equal output. |

### Starting, editing, keeping

| # | Rule |
|---|---|
| R12 | **New view** (`kn.view-new`) asks what to start from: **Blank** (today's, preselected) or an active `view` template, by `sortOrder` then `name`, with its label and description; and, for a template, a collection (non-system collections only). It then asks display name and name as today, creates one unpublished view of area `app` holding the filled definition, and opens the builder. A failed template read leaves Blank. |
| R13 | A collection's **Record page** step, when the collection has no assigned page and no own unassigned one (today's lookup, done first), offers **Generated page** (preselected) and the active `detail.page` templates, then creates on confirm. With no active `detail.page` template it does what it does today, with no question. The view takes the same name (`tenant.record-page.<collection>`, each character the config-item grammar refuses, `_` included, as `-`); opening the step again never makes a second view. Publish and assignment are p2/35 R16's. The record form step is unchanged. |
| R14 | Before creating, the chooser says what the fill leaves out, in words ("No stage field: no stage path"; "No related lists: no related tabs"; "No key fields: no summary strip"), and links to the collection's editor, where they are set (p8/23 R7). An unavailable template shows disabled with its reason. A failed create shows the server's diagnostic (a required renderer a block lacks, say) and leaves nothing behind. |
| R15 | **A filled view is the tenant's own.** It keeps no link to its template: `systemView` is false, a change to a template, an upgrade or a reset never changes it, and only new fills see the new template. Its blocks upgrade as any view's do (p2/29 R16, p2/35 R18). A field or related list added later shows where a slot is left to the default (R9), and not where the fill placed fields; the builder's palette adds it (p2/35 R16). |
| R16 | **Template rows** follow the package upgrade table and reset like any package row (p2/41): an unedited row updates, an edited one is kept and shows `packageUpdate`, a deleted one stays deleted until reset. A tenant edits its own or a shipped row through a seeded list at `/view-templates` (route and view `core.view-templates`, category `userInterface`, `CUSTOMIZE_APPLICATION`) over the generic editor, as `core.slot-assignments` (p2/34). There is no template designer. |

### The shipped templates

Both are rows of the platform package. Every record block passes
`routes: {list: "core.app.records", detail: "core.app.record", new: "core.app.record-new", edit: "core.app.record-edit"}`
(without them a view's detail has no Edit or Delete). Any copy in a definition is `$message`, and
only on a bindable prop.

| # | Rule |
|---|---|
| R17 | `core.templates.work-queue` (kind `view`): state `selected` (`{type: ["string","null"], maxLength: 64}`, default null); a `kn.page` with a `kn.page-header` (p8/35 R5) over a `kn.split-view` with `selectionState: "selected"`. **primary:** `kn.record-list` of the collection with `selectState: "selected"`, `columns: {"$fill": "listColumns"}`, `defaultSort: "-updatedAt"`. Its `routes` name no `new` page: the list opens none, and an optional `kn.button` in the page header's `actions` sets the state entry `creating`, which opens an optional `kn.drawer` holding a `kn.record-form` that selects what it saves (R19). The button shows whether or not the caller may create; the form refuses. **detail:** `kn.record-detail` with `id: {"$state": "selected"}`; `header`: `kn.record-header` (`statusField` from `stageField`, `highlightFields` from `keyFields`) and, `when: "stageField"`, `kn.stage-path`. `body`, `tabs` and `rail` are left empty, so the pane shows the record's fields, its opted-in related lists and the page's own Activity panel. No rail: its two-column layout follows the window's width, not the pane's (`RecordDetail.tsx`, `min-[960px]`). With nothing selected the pane reads nothing (p2/45 R38). The template sets no filter: which records are waiting is the admin's choice, made in the builder. It is a web screen until another renderer draws `kn.split-view`. |
| R18 | `core.templates.record-summary` (kind `detail.page`): `kn.record-detail` with `id: {"$route": "id"}`. `header`: `kn.record-header` (`statusField` only; the strip below shows the key fields) and, `when: "stageField"`, `kn.stage-path`. `body`: a four-column `kn.record-section` of `fields.key`, `when: "fields.key"` (the summary strip); a `kn.accordion` with one closed item (`key: "more"`, title `$message` `blocks.template.otherFields`) holding a section of `fields.rest`, `when: "fields.key"`; a `kn.record-section` of `fields.all`, `unless: "fields.key"`. `tabs`: `relatedTabs`. `rail`: `kn.timeline` with `activity: true`, and, `when: "fields.audit"`, a `kn.card` (`blocks.detail.recordInfo`) holding a one-column section of `fields.audit`. |
| R19 | Later slices add to these rows, in their own PRs, as `optional` nodes: the queue pager (p8/30, `kn.record-pager`) and peek card (p8/29, `kn.related-record`) in the queue's detail pane; the drawer (p8/28, `kn.drawer`) where a create or a related record should not leave the page; the composer (p8/25, `kn.record-composer`) in either. p8/24 adds a node member, not a block (R2 already passes it through). Drag scheduling (p8/31) and nested create (p8/32) may ship templates of their own. A slice that needs a new selector adds it to R3 or R4. A block not built when this slice is implemented is simply not in the rows. All four were built when this slice was: the queue holds the pager, the related-record chip, the composer (in the pane's footer) and the drawer; the summary holds the composer above its timeline. |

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
| A component or guard check when a template is saved | It needs the tenant's catalog in a new `core-authz` check; the fill and the view save already report both, to the same author. | R6, R8, R14 |

## 5. Decisions

All decided 2026-12-21 on Craig's delegation.

- **Q1. Where a template lives:** a new config type `ui-view-templates`. It holds markers `view.v1` must refuse, so it cannot be a valid `ui-views` row without widening the runtime's grammar and hiding the rows from every list, render and agent read.
- **Q2. Where the fill runs:** `kn-ui-core`. The builder is setup code that already calls the workspace core's `defaultRecordView`, and the fill reuses the same field, stage and related-list builders (R4). The cost is WASM every member loads: the committed build is 3,611,124 bytes against a 3,670,016 budget (p2/46 R56), so 58,892 bytes are free, and later slices also add to the core. The implementer reports the size. If the rebuilt WASM exceeds the budget, apply the phase rule ([README](README.md) → Core WASM size).
- **Q3. Filled views are detached** (R15). An "update from template" action with a diff waits until something asks for it.
- **Q4. The record page step asks** (R13), with Generated preselected. A silent step would put templates only behind **New view**, where an admin would have to bind `{"$route":"id"}` by hand.
- **Q5. Two templates ship** (R17, R18). A dashboard-and-list overview is the likely third; add it, as a row, when a walkthrough shows the need.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R6 | `acceptance/api/tests/config/ui-view-templates.spec.ts › natural key, name prefix, permissions, quota, bad shape and unknown selector refused, export and apply` | Kelta Next suite |
| R2 | `kn-protocol` valid and invalid fixtures of `view-template.v1`, protocol job | contracts |
| R3–R5, R7, R9, R11 | `kn-ui-core view_template::tests::{selectors, empty_selector_removes_member, when_unless, related_tabs_match_record_view, audit_key_field_not_placed_twice, unreadable_field_not_placed, deterministic}`; fixtures `kn-protocol/ui/conformance/template/*.json` | unit, conformance |
| R8 | `view_template::tests::{optional_unknown_component_is_omitted, required_unknown_component_is_unavailable, detail_page_without_record_root_is_unavailable}` | unit |
| R10, R17, R18 | `view_template::tests::shipped_templates_fill_and_admit` (the seeded rows themselves, over a bare collection and one with stage, key fields and related lists, through `admission`); `page-templates.spec.ts › both templates save for a one-field collection` | unit, suite |
| R6, R17, R18 | `core-metadata view_templates::tests::seeded_rows_pass` | unit |
| R12, R14 | `kn-shell` `NewView.test.tsx`; `acceptance/ui-runtime/tests/page-templates.spec.ts › new view from the work queue: pick, omissions, publish, open, select a row` | unit, suite |
| R13, R14 | `kn-shell` `RecordPageStart.test.tsx`; `page-templates.spec.ts › record page from the summary template, assigned and drawn; a second start makes no second view` | unit, suite |
| R15, R16 | `page-templates.spec.ts › editing a template leaves the filled view alone; reset restores the shipped row` | Kelta Next suite |
| R17 | `page-templates.spec.ts › the queue reads nothing with no selection; compact shows one pane and Back` | Kelta Next suite |
| R19 | `view_template::tests::optional_unknown_component_is_omitted` (each later slice adds its own case) | unit |
| C1–C3 | `ui-view-templates.spec.ts`, `page-templates.spec.ts` as above; C3 `record_view::tests` unchanged | suite, unit |

No running system was used to write R17 and R18. The implementer draws both on a stack at
compact, medium and expanded width before the PR, and fixes this spec if a rule does not hold.

## 7. Contracts touched and security paths

`kn-protocol`: new `schemas/ui/view-template.v1.schema.json`; the generated `ui-view-templates`
config type schema, package, types and agent/tree files; `ui/conformance/template/` fixtures. No
change to `view.v1`, `errors.yaml`, the render contract, component descriptors or any
member-facing endpoint.

`kn-core`: the collection and records JSON (`core-model` `CORE_FILES`), a migration (tenant
table with `tenant_isolation`), `core-metadata/src/view_templates.rs` (the validator), the quota.
Messages: `blocks.template.otherFields` (`kn-sdk-web/packages/blocks/src/view-runtime/messages.json`);
the chooser's copy (`kn-shell/mfe/setup/messages/en.json`); the seeded route and template labels.

`kn-ui-core`: `view_template.rs`; rebuild the committed WASM with `scripts/write-built.sh`.

Listed paths the PR touches (`.github/security-paths.yaml`):

- `kn-core/crates/kn-core/src/schema.rs` (the table lists), `…/wiring.rs` (the validator binding)
- `kn-core/metadata/system/platform/setting-definitions.json` (the quota)
- `kn-core/metadata/system/records/ui-routes.json` (`/view-templates`)
- `kn-ui-core/crates/kn-ui-core-wasm/` (the export)
- `kn-sdk-web/packages/mcp-view/` (its build inlines the WASM)
- `kn-protocol/modules/kn-mcp/`, `kn-mcp/crates/` (the generated grant and its version)
- `kn-protocol/generated/agent-surface.json`, `agent-tools.json`

Size, roughly: 35 hand-written files and 2,000 lines, a third of them tests, plus generated files.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (the fill), `kn-shell/CLAUDE.md` (the start screens),
`kn-core/docs/system-collections.md`, `config-types.md` and `ui-routes.md`, `specs/p2/35` (R2 and
R16 amended by R12 and R13; status line), `specs/p8/23` §9 row I (points here),
`specs/p8/README.md` (row 33), `inventory/features.yaml` (a note on `core.ui-meta.page-builder`).
