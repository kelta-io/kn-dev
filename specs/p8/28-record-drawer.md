# P8.28 — `kn.drawer`: a panel over the page, opened by state, action or URL

> **Status:** 🟡 Built, PR open for Craig's review (2026-12-22). Q1–Q8 decided on Craig's delegation (§5). Deviations: the PR description. Not run end to end when built: the Playwright acceptance specs and the Swift build and tests (PR description); `drawer.spec.ts` passed on a local all-in-one stack on 2026-12-23. Slice C of
> [p8/23 §9](23-record-page-work-surface.md); it resolves p8/23 Q6 ("the drawer of §9 later keeps the user on the page").
> **Depends on:** p8/23 (built, #1109, with #1113 and #1114) and [p8/34](34-route-list-on-core.md), which adds the `routeQuery` effect and
> input this slice extends (R13, R14). Build first of p8/28–30: p8/30 uses its unsaved-work guard (R8) and list selection fix (R4a).
> **Security:** touches listed paths (rule 10; §7). The implementing PR waits for Craig's review.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/` (`core-views` admission), `kn-ui-core/`, `kn-sdk-web/`
> (`@kn/ui` side panel, the block, the host), `kn-shell/`, `kn-apple/` (sheet), `kn-mcp/` (view version), `acceptance/` · **Extractor session:**
> the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta had record dialogs for quick-create; this copies the job, not the shape (rule 2).
> **Source checked:** kn-dev `main` at `a19c5e04b`.

## 0. Evidence

A view can already show any node in a modal, but not as a panel, not by state, and not by address.

| # | Fact | Evidence |
|---|---|---|
| E1 | Any node can be a dialog target. An `openDialog` or `closeDialog` action naming its id makes the core project it only while open; a `dialog {title}` member marks it. | `kn-ui-core/crates/kn-ui-core/src/controller.rs` (`dialog_targets`, built from the view's actions); `project.rs` `node_of` |
| E2 | A closed target is not projected, so its blocks do not mount. | `project.rs` `node_of` returns `None`; `controller.rs` `mount_blocks` mounts only shown blocks |
| E3 | The renderers draw it: web a Radix dialog, Apple a sheet; closing sends `$close`. | `kn-sdk-web/packages/blocks/src/view-runtime/CoreView.tsx` `DialogNode`; `core.rs` `"$close"`; `kn-apple/Sources/KeltaKit/Render/NodeView.swift` `DialogNode` |
| E4 | `kn.dialog` and `kn.popover` exist as code-only components: `placements: []`, so no view can place them. | `kn-sdk-web/packages/ui/src/descriptors/dialog.ts`, `popover.ts` |
| E5 | The open state is session memory. A dialog cannot be linked to, survives no reload, and the browser's Back leaves the page with it open. | E1; no history code in `CoreView.tsx` |
| E6 | The core reads the page query at `open`. The web passes none for a view route or the default record page (`recordPage` targets admit no `query`), and the core has no way to write it until p8/34. | `kn-shell/src/pages/ViewPage.tsx` `ViewHost`, `DefaultRecordView`; `kn-protocol/schemas/ui/core-input.v1.schema.json` `open.target`; p8/34 R2, R3 |
| E7 | The split view clears a compact selection on the browser's Back, through a history entry the renderer pushes. | `kn-sdk-web/packages/blocks/src/split-view/SplitView.tsx` |
| E8 | A `create-related` item is a link to the child's generic `kn.record-form` `new` route (only `component` rows are chosen) with `values` and `returnTo` in the query. The web route page is React `RecordForm`, which fills from `values` (#1113) and returns to the parent after saving (#1114); the core form block does the same. | `kn-ui-core/…/models/record_actions.rs` `new_route`, `"create-related"`; `record_form.rs` `url_values`, `return_to`; `kn-shell/src/pages/blocks.tsx` `RecordFormPage` |
| E9 | A form with no wired `saved` navigates after saving (to `returnTo` on a create, else `routes.detail`). | `models/record_form.rs` `saved`, `after_save` |
| E10 | A child's create page can be changed by a tenant in two ways the link honors: slot assignments `form.page` and `form.section`, and the props on its `new` route row. | `kn-shell/src/pages/blocks.tsx` `RecordFormPage`; manifest `slotAssignments` |
| E11 | In a views-mode list (`views: true`), rows ignore `selectState`: they keep their link and are never `selected`. | `models/record_list.rs` calls `with_selection` only on the plain list; `record_list_views.rs` does not |
| E12 | No renderer or core code asks before discarding unsaved input when a panel closes. | grep of `discard` in `kn-ui-core`, `@kn/blocks` |

## 1. Scope

Inventory rows: `shell.record-pages` (extended). No row changes status; `core.ui-meta.quick-actions` stays as p8/23 leaves it.

A view author places a `kn.drawer` holding any blocks (a `kn.record-detail`, a `kn.record-form`, a list). It opens from an action, from a
state entry such as a list's selection, or from its address. It is a side panel on wide screens and a full-height sheet on a phone. And a
data-defined `create-related` action opens its form in one, so adding a child record keeps the user on the parent.
Gate suite moved: `ui-runtime` (`drawer` cases).

Out of scope: more than one drawer at a time, resizing, a drawer on a module's `route` record action, drawers from the chrome (p8/27's New menu
still navigates), a guard on leaving the page or reloading with unsaved input (none exists today).

## 2. Behavior to keep

Kept: p2/29 (activation, visibility), `openDialog`/`closeDialog` on any node as today (E1), p8/23 R13–R19 (tokens, gates, read-only), p8/16
R21–R25 (`saved`).

### A. The block

| # | Rule |
|---|---|
| R1 | New runtime block `kn.drawer` 1.0.0, placements `view`, renderers `web` and `apple`. Props: `title` (text or `$message`, bindable; required), `size` (`sm`, `md` default, `lg`: the panel's width), `openState` (optional, `x-kn-state: string`). Slots: `children` (any block) and `footer` (buttons). |
| R2 | A drawer is a dialog target by being a drawer: it is projected only while open, and while closed nothing in it mounts or reads. |
| R3 | **One source of truth for "open".** With `openState`, the drawer is open while the entry is a non-empty string; closing writes `null`. Without it, an `openDialog` action naming the node opens it and `closeDialog` or a user close closes it. An `openDialog` or `closeDialog` naming a drawer with `openState` is refused at publish (`VIEW_DRAWER_STATE_AND_ACTION`); the author writes the state instead. |
| R4 | A `kn.record-detail` or `kn.record-form` inside binds its `id` from state (`{"$state": "<entry>"}`) as in any pane. No new binding and no new source kind. |
| R4a | A views-mode list with `selectState` behaves as the plain list does (p2/45 R38): table rows and gallery cards have no link, are `selected` when they match, and choosing one writes the id (fixes E11). Kanban and calendar cards keep their links. |
| R5 | At most one drawer is open in a view. Opening another closes the first (its `openState` is written `null`), after R8's question. A core dialog (confirm, conflict, delete) opens above a drawer and returns to it. A drawer inside a drawer is refused at publish (`VIEW_DRAWER_NESTED`). |

### B. Closing, focus, size

| # | Rule |
|---|---|
| R6 | A drawer closes by its close button, `Escape`, a click or tap outside it, the host's back gesture (R10) and, on a phone sheet, swipe down. All send `$close`. `Escape` goes to the innermost layer first (a menu, a picker, a peek, an inline editor), then the drawer. |
| R7 | It is a modal dialog (WAI-ARIA dialog, `aria-modal`), named by `title`. Focus moves in on open and is trapped. Closing returns focus to the element that had it at open, or to the page heading when there is none (a deep link). |
| R8 | **Unsaved work.** The core has one guard: input is unsaved when a form inside has a non-empty `dirty` set, an inline edit's value differs from the record's, or a line-grid row draft has changed fields. A user close (R6, R10) or R5's replacement then asks with the `confirm` effect (`blocks.unsaved.title` "Discard unsaved changes?", `.discard`, `.keep`; test id `unsaved`); Keep leaves the drawer and its values. A save, or a write or `closeDialog` by an authored action, never asks. |
| R8a | **An edit that is being saved.** Leaving an inline field saves it, so the click that leaves the page's record also starts the save. While the only unsaved input a move would drop is an inline edit whose save is in flight, the move waits for the answer and nothing is asked. Success: the move goes on. A refusal shown at the field or as the conflict dialog: the move is dropped and the user stays there. Any other refusal (a toast): R8's question. A form's or grid row's changes, and text typed after the save started, ask at once. A later move takes the place of one that waits. |
| R8b | **One inline edit at a time.** A field opened while another is being saved waits: it opens once the save succeeds and the record is read again, and it does not open if the save is refused, so the refused text stays in its field with the error. The last field asked for counts. Opening a field while another holds text that is not saved asks R8's question, named after the field that holds it. A refused save always shows at the open field: its own messages first, then those about another field behind that field's label, then those about the record (p2/26 C2). |
| R9 | At expanded and medium it slides from the inline end at `size`; at compact it is a full-height sheet with its own title bar and close button. The size class is the viewport's, since the drawer is above the page. |

### C. Address and Back

| # | Rule |
|---|---|
| R10 | Opening a drawer adds one browser history entry and the query `panel=<nodeId>`, with `panelValue=<value>` when it has an `openState`. Back removes the entry and closes the drawer before it leaves the page. Closing any other way removes the entry. Forward reopens it. |
| R11 | A page opened at such an address opens the drawer. An unknown `panel`, a node that is not a drawer, a `panelValue` that does not fit the state entry's schema, or a `panelValue` on a drawer without `openState` is ignored: the page draws with no drawer and no error. Closing a drawer opened this way replaces the entry rather than leaving the page. |
| R12 | A `panelValue` is a value the page's reads are run with as the caller: a record the caller cannot read shows the detail's own not-found state inside the drawer. It grants nothing (p2/29 R3, R9). |
| R13 | **The core decides, the host executes.** p8/34's `routeQuery` effect gains `history`: `replace` (default), `push` (open) or `pop` (close). A drawer's effect carries only `panel` and `panelValue`; the host changes those two and keeps every other parameter. `push` goes through the host's router with a mark in the entry's state; `pop` goes back when the current entry is marked, else replaces. The web host shell treats a change of only `panel` and `panelValue` on one path as the same page (no title announcement or heading focus, `router/effects.ts`). The split view's Back still works under an open drawer (E7). Apple ignores the effect. |
| R14 | When the address changes without the core (Back, Forward, an in-page link), the host sends p8/34's `routeQuery` input; the core validates it as at open (R11) and opens or closes. The session is not reopened, and a list compares only its own parameters, so a `panel` change neither resets nor re-reads it. When R8 applies to a close by Back, the core keeps the drawer, emits `push` to restore the address, and asks; Discard then closes it. |
| R14a | **Which session.** Only the page's own session (the route's view, its assigned page view, or the default record page) has an address: the host passes it the query at open (`recordPage` targets gain `query`, E6) and runs its drawer effects. A drawer in a slot-assigned view works, with no address. Apple passes a link's query at `open`; it has no history entry, and its back gesture closes the sheet. An MCP host has no address: R10–R14 do nothing there. |

### D. Create related stays on the page (p8/23 Q6)

| # | Rule |
|---|---|
| R15 | On a record page or a `kn.record-detail` in a view, a `create-related` item is a press (no `link`): it opens a drawer composed by the core, titled with the action's label, holding a `kn.record-form` of the child. The form's props are the child's `new` route row's `params` (bound as a component target binds them, p2/46 R37), and its starting values are the action's `values` and `field` = this record, with the same precedence as the link's `values`; nothing is read from the page's query. The composed nodes (`$drawer`, `$drawer-form`) are not part of the stored view, pass no publish check, and need no author work. `$` is outside the view's id grammar, so nothing collides. |
| R16 | On save the drawer closes, the toast `blocks.form.saved` shows, and the page's record, related lists and sources are read again (p8/23 R18). The form's Cancel closes it (R8) and has no link. Nothing navigates. |
| R17 | The action's gates are p8/23 R15's, unchanged. It stays p8/23's link when the child has an active `form.page` or `form.section` assignment for area `app` in the manifest: the core form cannot show a tenant's own create page or sections (E10). |
| R18 | The drawer's address is `panel=action:<name>&panelValue=<record id>` (`:` is outside the node id grammar). Reloading it opens the form again with the starting values, once the record is read and the action shows for the caller; otherwise it is ignored (R11). Typed values are not kept. |
| R19 | A read-only session or a preview draws the action inert (p8/23 R19); no drawer opens. |

### E. A form in an authored drawer

| # | Rule |
|---|---|
| R20 | A `kn.record-form` inside a drawer with no wired `saved` closes the drawer after saving instead of navigating (E9), and its Cancel closes the drawer. A wired `saved` runs as today and decides for itself (such as `closeDialog`, or writing `openState` to `null`). `savedState` is written first either way. |

### F. Parity

| # | Rule |
|---|---|
| R21 | The core owns openness, the discard question, the composed create panel and the URL validation. The render tree's `dialog` member gains `presentation: "drawer"` and `size`; a renderer that does not know them draws a dialog, which is correct if plainer. Web: a side panel in `@kn/ui` built on the Radix dialog it already uses (no new dependency). Apple: `.sheet` on iPhone, a form-width sheet or `.inspector` on iPad and Mac. MCP view app: the web renderer, open and close by state and actions; no write is possible (p8/10 R14). Watch: none. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | `create-related` opens a drawer instead of following a link (p8/23 R12a's "links the renderer follows" keeps `route` only, plus R17's fallback). | yes | Q6: stay on the page. |
| C2 | The dialog mechanism gains a second presentation and an optional state source, rather than a second overlay system. | no | One mechanism (E1). |
| C3 | A form in a drawer closes it instead of navigating (R20). | yes | Navigating from a panel loses the page under it. |
| C4 | A views-mode list honors `selectState` (R4a). | yes | p2/45 R38 says so; E11. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A placeable modal `kn.dialog` | Any node is already a dialog target (E1). | E4 |
| Stacked or nested drawers | A second level needs its own address and back order; no job asked for it. | R5 |
| Resizable or pinned side panels | `kn.split-view` is the permanent pane. | p2/45 R37 |
| Keeping typed values across reload | A draft store is a separate feature. | R18 |

## 5. Decisions

Decided 2026-12-21 on Craig's delegation.

- **Q1.** A block `kn.drawer`, not a `presentation` member on any dialog target: it has its own title, size, footer and `openState`, and an author finds it in the palette.
- **Q2.** `create-related` is always a drawer, with no setting, except R17. The draft's fallback ("the `new` route is a tenant's view") could never fire (E8); the overrides that exist are E10's.
- **Q3.** One drawer at a time.
- **Q4.** No `openIn: drawer` on lists: an author composes `selectState` + `openState` (R3, R4, R4a).
- **Q5.** Outside click closes, guarded by R8.
- **Q6.** One unsaved-work guard in the core, introduced here and extended by p8/30 to selection changes.
- **Q7.** History goes through the core's `routeQuery` (R13, R14), not renderer `pushState`: the router's location would go stale and the next list write would drop `panel`.
- **Q9** (2026-12-27). A move waits for an inline save instead of asking (R8a); a refused save drops the move, since moving on would hide the error.
- **Q10** (2026-12-27). A record page has one inline edit open at a time (R8b): two open edits would need two saves with one `If-Match`. A refusal about another field once stopped the whole core; now it is text at the open field.
- **Q8.** Drawers in slot-assigned views have no address: two sessions cannot share `panel`.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R3, R5 | `drawer_admission` (state and action both, nested, title required) in `core-views/src/tests.rs`; corpus cases in `kn-protocol/schemas/ui/view-corpus.v1.json`, mirrored by `@kn/blocks` `check.test.ts` and `kn-ui-core` `check.rs` | unit |
| R2, R3, R5 | `closed_drawer_reads_nothing`, `state_opens_and_close_writes_null`, `second_drawer_closes_first` in `kn-ui-core/src/controller/tests.rs`; fixtures `kn-protocol/ui/conformance/render/dialogs/drawer-*.json` | unit, conformance |
| R4, R4a | `acceptance/ui-runtime/tests/drawer.spec.ts › a row choice in a views list opens the record in a drawer`; fixture `render/models/kn.record-list.views-select.json` | suite, conformance |
| R6, R7, R9 | `@kn/blocks` `Drawer.test.tsx › traps focus, returns it, escape and outside click close`; `drawer.spec.ts › compact draws a sheet` | unit, suite |
| R8 | `dirty_drawer_asks_before_close` (form, inline edit, grid draft; save and action writes do not ask) in `controller/tests.rs` | unit |
| R8a | `split_move_waits_for_the_save`, `split_step_after_a_save_finds_its_row`, `split_move_stops_at_a_refused_save`, `split_typing_during_a_save_asks` in `models/record_list_views/split_tests.rs`; `inline_edit_in_a_drawer_is_unsaved_work` in `models/record_actions/tests.rs`; fixtures `render/models/kn.record-list.split-save.json`, `kn.record-list.split-save-refused.json`; `split-list.spec.ts › a valid edit is saved and Next goes on` | unit, conformance, suite |
| R8b | `inline_refusal_of_another_field_shows_at_the_open_one`, `inline_edit_opened_during_a_save_waits`, `inline_refusal_keeps_its_editor_over_the_waiting_one`, `inline_text_not_saved_asks_before_another_edit` in `models/record_list_views/split_tests.rs`; fixture `render/models/kn.record-list.split-edits.json`; `@kn/blocks` `RecordPage.core.test.tsx` (the three R8b cases) | unit, conformance |
| R10, R11, R13, R14, R14a | `drawer.spec.ts › back closes before leaving, deep link opens, bad panel ignored, list sort keeps panel, back with unsaved work asks`; `kn-shell` `router/effects.test.tsx › a panel change is the same page`; fixture `dialogs/drawer-route-query.json`; `ui-core` `host.test.ts` (push, pop, replace) | suite, unit, conformance |
| R12 | `drawer.spec.ts › a deep link to an unreadable record shows not found` | suite |
| R15–R19 | `create_related_opens_panel`, `assigned_form_stays_a_link`, `read_only_inert` in `models/record_actions/tests.rs`; `acceptance/ui-runtime/tests/record-actions.spec.ts › create related stays on the page and the list updates` | unit, suite |
| R20 | `saved_in_a_drawer_closes_it` in `models/record_form.rs`; fixture `models/kn.record-form.saved.json` case | unit, conformance |
| R21 | render fixtures replayed by `tests/render_fixtures.rs`, `@kn/ui-core` `conformance.test.ts` and `kn-apple`'s `RenderFixtureTests` | conformance |
| C1–C4 | covered by R15–R20, R2, R4a | |

## 7. Contracts, security paths, size

**Contracts (`kn-protocol`):** descriptor `kn.drawer` 1.0.0 (generated catalogs, `renderer-web.json`, `renderer-apple.json`, the MCP view
catalog); `ui/render-tree.v1` (`dialog.presentation`, `size`; `nodeId` also admits `$drawer` and `$drawer-form`); `ui/core-effect.v1`
(`routeQuery.history`); `ui/core-input.v1` (`recordPage.query`); `render-models/kn.record-form.v1` (`cancel` may be `{label, close: true}`, sent
as `$close`); `view-validation.v1` (the two diagnostic codes); view corpus and fixtures. `view.v1` and `errors.yaml` are unchanged.

**Listed security paths touched** (`.github/security-paths.yaml`): `/kn-apple/`; `/kn-protocol/ui/mcp-view/`; `/kn-sdk-web/packages/mcp-view/`
(registry and built bundle); `/kn-mcp/crates/` and `/kn-protocol/modules/kn-mcp/` (the version bump a rebuilt view needs, as #1109);
`/kn-sdk-web/packages/ui-core/src/host/` and `/kn-shell/src/views/CoreRuntimeProvider.tsx` (R13); `/kn-ui-core/crates/kn-ui-core/src/egress/`
if the effect is shaped there, as p8/34 expects. Not touched: `read_only.rs`, `kn-ui-core-{ffi,wasm}/`.

**Size:** one PR, about 40 files and 2,500 hand-written lines, plus generated catalogs and bundles.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (drawers, the unsaved guard, the composed create panel), `kn-sdk-web/CLAUDE.md` (`kn.drawer`, URL and Back),
`kn-shell/CLAUDE.md`, `kn-apple/CLAUDE.md`, `kn-mcp/docs/agents/views.md` (a drawer example), `specs/p8/23` (R12a, Q6, §9 row C),
`specs/p2/46` (`routeQuery.history`), `specs/p8/README.md` (row 28), this status line.

## 9. Not verified

p8/34 was not built when this was written. Read its built `routeQuery` effect, input and host code first and extend those; if a shape differs
from p8/34's text, R13 and R14's behavior holds. Nothing was run.
