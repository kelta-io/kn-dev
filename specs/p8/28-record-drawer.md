# P8.28 — `kn.drawer`: a panel over the page, opened by state, action or URL

> **Status:** ⚪ Draft (2026-12-20). Written by an extractor session from a read of the code (§0); not yet reviewed, §5 holds the decisions
> for Craig. Slice C of [p8/23 §9](23-record-page-work-surface.md); it resolves p8/23 Q6 ("the drawer of §9 later keeps the user on the
> page"). Build after p8/23 is merged (#1109, open when this was written).
> **Security:** expected to touch a listed path (rule 10): `kn-apple/` (the sheet renderer) and `kn-protocol/ui/mcp-view/catalog.json`
> (generated when a runtime block is added). The implementing PR waits for Craig's review. It touches nothing under
> `kn-ui-core/crates/kn-ui-core/src/egress/`, `read_only.rs`, `kn-ui-core-{ffi,wasm}/` or `packages/ui-core/src/host/` (§0 E6: no new effect).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (descriptor, render tree `dialog` member, fixtures), `kn-core/`
> (`core-views` admission), `kn-ui-core/` (open state, the create panel), `kn-sdk-web/` (`@kn/ui` side panel, the block, URL and Back),
> `kn-apple/` (sheet), `acceptance/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta had record dialogs for quick-create; this copies the job, not the shape (rule 2).
> **Source checked:** kn-dev `main` at `3113aae0e`, and the p8/23 PR branch for `record_actions.rs`.

## 0. Evidence

A view can already show any node in a modal, but not as a panel, not by state, and not by address.

| # | Fact | Evidence |
|---|---|---|
| E1 | Any node can be a dialog target. An `openDialog` or `closeDialog` action naming its id makes the core project it only while open; a `dialog {title}` member marks it. | `kn-ui-core/crates/kn-ui-core/src/controller.rs` (`dialog_targets`, built from the view's actions; `Some("openDialog")`); `project.rs` `node_of` |
| E2 | A closed target mounts nothing, so its `consumer` sources do not read. | `project.rs` `node_of` returns `None`; p2/29 activation. *Unverified by a test.* |
| E3 | The renderers draw it: web a Radix dialog, Apple a sheet; closing sends `$close`. | `kn-sdk-web/packages/blocks/src/view-runtime/CoreView.tsx:245` `DialogNode`; `core.rs:1522`; `kn-apple/Sources/KeltaKit/Render/NodeView.swift:30`, `:140` |
| E4 | `kn.dialog` and `kn.popover` exist as code-only components: `placements: []`, so no view can place them. | `kn-sdk-web/packages/ui/src/descriptors/dialog.ts:11`; `kn-shell/catalog/components.json` |
| E5 | The open state is session memory. A dialog cannot be linked to, survives no reload, and the browser's Back leaves the page with it open. | E1; no history code in `CoreView.tsx` |
| E6 | The core reads the page query once, at `open`. The web renderer, not the core, writes list URL state (`navigate` with `query`); the `navigate` effect has no query. | `core.rs` `open` (`query`); `kn-protocol/schemas/ui/core-input.v1.schema.json` `open.query`; `kn-sdk-web/packages/blocks/src/list/RecordListViews.tsx:138`; `core-effect.v1` `navigate` |
| E7 | The split view already clears a compact selection on the browser's Back, with a history entry the renderer pushes. | `kn-sdk-web/packages/blocks/src/split-view/SplitView.tsx:55-72` |
| E8 | p8/23's `create-related` is a link to the child's `new` route with a `values` query, which the child's create form reads; the user leaves the parent page. | PR branch `models/record_actions.rs` (`"create-related"`), `record_form.rs` `url_values`; p8/23 R12, R12a, Q6 |
| E9 | A form with no wired `saved` navigates to its `routes.detail` after saving. | `models/record_form.rs` `saved`, `after_save` |

## 1. Scope

Inventory rows: `shell.record-pages` (extended). No row changes status; `core.ui-meta.quick-actions` stays as p8/23 leaves it.

A view author places a `kn.drawer` holding any blocks (a `kn.record-detail`, a `kn.record-form`, a list). It opens from an action, from a
state entry such as a list's selection, or from its address. It is a side panel on wide screens and a full-height sheet on a phone. And a
data-defined `create-related` action opens its form in one, so adding a child record keeps the user on the parent.
Gate suite moved: `ui-runtime` (`drawer` cases).

Out of scope: more than one drawer at a time, resizing, a drawer on a module's `route` record action, drawers from the chrome (p8/27's New menu
still navigates).

## 2. Behavior to keep

Kept: p2/29 (activation, visibility), `openDialog`/`closeDialog` on any node exactly as today (E1), p8/23 R13–R19 (tokens, gates, read-only),
p8/16 R21–R25 (`saved`).

### A. The block

| # | Rule |
|---|---|
| R1 | New runtime block `kn.drawer` 1.0.0, placements `view`, renderers `web` and `apple`. Props: `title` (text or `$message`, bindable; required), `size` (`sm`, `md` default, `lg`: the panel's width), `openState` (optional, `x-kn-state: string`). Slots: `children` (any block) and `footer` (buttons). |
| R2 | A drawer is a dialog target by being a drawer: it is projected only while open, and while closed nothing in it mounts or reads. |
| R3 | **One source of truth for "open".** With `openState`, the drawer is open while the entry is a non-empty string; closing writes `null`. Without it, an `openDialog` action naming the node opens it and `closeDialog` or a user close closes it. An `openDialog` or `closeDialog` naming a drawer with `openState` is refused at publish (`VIEW_DRAWER_STATE_AND_ACTION`); the author writes the state instead. |
| R4 | A `kn.record-detail` or `kn.record-form` inside binds its `id` from state (`{"$state": "<entry>"}`) as in any pane. No new binding and no new source kind. |
| R5 | At most one drawer is open in a view. Opening another closes the first (its `openState` is written `null`). A core dialog (confirm, conflict, delete) opens above a drawer and returns to it. A drawer inside a drawer is refused at publish (`VIEW_DRAWER_NESTED`). |

### B. Closing, focus, size

| # | Rule |
|---|---|
| R6 | A drawer closes by its close button, `Escape`, a click or tap outside it, the host's back gesture (R10) and, on a phone sheet, swipe down. All send `$close`. |
| R7 | It is a modal dialog (WAI-ARIA dialog, `aria-modal`), named by `title`. Focus moves in on open and is trapped. Closing returns focus to the element that opened it, or to the page heading when there is none (a deep link). |
| R8 | **Unsaved changes.** A close while a form or inline edit inside it holds unsaved changes asks "Discard changes?" (the core's `confirm`); cancel keeps the drawer and its values. A close caused by `saved` never asks. |
| R9 | At expanded and medium it slides from the inline end at `size`; at compact it is a full-height sheet with its own title bar and close button. The size class is the viewport's, since the drawer is above the page. |

### C. Address and Back

| # | Rule |
|---|---|
| R10 | Opening a drawer adds one browser history entry and the query `panel=<nodeId>`, with `panelValue=<value>` when it has an `openState`. Back removes the entry and closes the drawer before it leaves the page. Closing any other way removes the entry. Forward reopens it. |
| R11 | A page opened at such an address opens the drawer. An unknown `panel`, a node that is not a drawer, a `panelValue` that does not fit the state entry's schema, or a `panelValue` without `openState` is ignored: the page draws with no drawer and no error. Closing a drawer opened this way replaces the entry rather than leaving the page. |
| R12 | A `panelValue` is a value the page's reads are run with as the caller: a record the caller cannot read shows the detail's own not-found state inside the drawer. It grants nothing (p2/29 R3, R9). |
| R13 | The web host writes and reads the query, as it does for list URL state (E6). It keeps `panel` when another block rewrites the query (a list's sort, filter or page), and it keeps the other history state (the split view's mark, E7). Apple passes a link's query to `open`; it has no history entry, and its back gesture closes the sheet. A read-only session in an MCP host has no address: R10–R11 do nothing there. |
| R14 | When the query changes while a session is open (Back, Forward, an in-page link to the same page), the host tells the core with a `$panel {nodeId, value}` or `$close` event on the drawer node; the core validates it as at open (R11). The session is not reopened. |

### D. Create related stays on the page (p8/23 Q6)

| # | Rule |
|---|---|
| R15 | On a record page or a `kn.record-detail` in a view, a `create-related` action opens the child's create form in a drawer composed by the core: title the action's label, a `kn.record-form` of the child collection with p8/23's starting values (`field` = this record, `values`). The composed nodes are not part of the stored view, pass no publish check of their own, and need no author work. Their ids (`action:<name>`) cannot collide with a view's node ids. |
| R16 | On save the drawer closes, the toast `blocks.form.saved` shows, and the page's record, related lists and sources are read again (p8/23 R18). Cancel closes it (R8). Nothing navigates. |
| R17 | The action's gates are p8/23 R15's, unchanged. The drawer is used only when the child's `new` route draws the generic `kn.record-form`; when it is a tenant's `view` route, the action stays p8/23's link, so a tenant's own create page is never skipped. |
| R18 | The drawer's address is `panel=action:<name>`. Reloading it opens the form again with the starting values; typed values are not kept. |
| R19 | A read-only session or a preview draws the action inert (p8/23 R19); no drawer opens. |

### E. A form in an authored drawer

| # | Rule |
|---|---|
| R20 | A `kn.record-form` inside a drawer with no wired `saved` closes the drawer after saving instead of navigating to `routes.detail` (E9). A wired `saved` runs as today and decides for itself (such as `closeDialog`, or writing `openState` to `null`). `savedState` is written first either way. |

### F. Parity

| # | Rule |
|---|---|
| R21 | The core owns openness, the discard question, the composed create panel and the URL validation. The render tree's `dialog` member gains `presentation: "drawer"` and `size`; a renderer that does not know them draws a dialog, which is correct if plainer. Web: a side panel in `@kn/ui` built on the Radix dialog it already uses (no new dependency). Apple: `.sheet` on iPhone, an inspector-width sheet or `.inspector` on iPad and Mac. MCP view app: the web renderer, open and close by state and actions; no write is possible (p8/10 R14). Watch: none. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | `create-related` is no longer a link (p8/23 R12a's "links the renderer follows" keeps `route` only, plus R17's fallback). | yes | Q6: stay on the page. |
| C2 | The dialog mechanism gains a second presentation and an optional state source, rather than a second overlay system. | no | One mechanism (E1). |
| C3 | A form in a drawer closes it instead of navigating (R20). | yes | Navigating from a panel loses the page under it. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A placeable modal `kn.dialog` | Any node is already a dialog target (E1). | E4 |
| Stacked or nested drawers | A second level needs its own address and back order; no job asked for it. | R5 |
| Resizable or pinned side panels | `kn.split-view` is the permanent pane. | p2/45 R37 |
| Keeping typed values across reload | A draft store is a separate feature. | R18 |

## 5. Decisions needed

For Craig, with the extractor's recommendation. The rules follow the recommendations.

- **Q1. A block, or a `presentation` member on any dialog target?** Recommend the block `kn.drawer` (R1): it has its own title, size, footer and `openState`, and an author finds it in the palette.
- **Q2. Is `create-related` always a drawer?** Recommend yes, with R17's fallback and no setting. Alternative: a `config.open: drawer | page` member on the action; add it only if a tenant needs the full page for a generic form.
- **Q3. One drawer at a time?** Recommend yes (R5).
- **Q4. Should a list row's detail route also be openable in a drawer by data** (a `kn.record-list` `openIn: drawer`)? Recommend not here: an author composes `selectState` + `openState` (R3, R4) with no new prop, and p8/30 covers the queue.
- **Q5. Dismiss on outside click?** Recommend yes, guarded by R8.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R3, R5 | `core-views::tests::drawer_admission` (state and action both, nested, title required); corpus cases in `kn-protocol/schemas/ui/view-corpus.v1.json`, mirrored by `@kn/blocks` `check.test.ts` and `kn-ui-core` `check.rs` | unit |
| R2, R3, R5 | `kn-ui-core controller::tests::{closed_drawer_reads_nothing, state_opens_and_close_writes_null, second_drawer_closes_first}`; fixtures `kn-protocol/ui/conformance/render/dialogs/drawer-*.json` | unit, conformance |
| R4 | `acceptance/ui-runtime/tests/drawer.spec.ts › a row choice opens the record in a drawer` | Kelta Next suite |
| R6, R7, R9 | `@kn/blocks` `Drawer.test.tsx › traps focus, returns it, escape and outside click close`; `drawer.spec.ts › compact draws a sheet` | unit, suite |
| R8 | `kn-ui-core controller::tests::dirty_drawer_asks_before_close` | unit |
| R10, R11, R13, R14 | `drawer.spec.ts › back closes before leaving, deep link opens, bad panel ignored, list sort keeps panel` | Kelta Next suite |
| R12 | `drawer.spec.ts › a deep link to an unreadable record shows not found` | Kelta Next suite |
| R15–R19 | `kn-ui-core models::record_actions::tests::{create_related_opens_panel, view_route_stays_a_link, read_only_inert}`; `acceptance/ui-runtime/tests/record-actions.spec.ts › create related stays on the page and the list updates` (rewrites p8/23's case) | unit, suite |
| R20 | `record_form::tests::saved_in_a_drawer_closes_it`; fixture `models/kn.record-form.saved.json` case | unit, conformance |
| R21 | render fixtures replayed by `tests/render_fixtures.rs`, `@kn/ui-core` `conformance.test.ts` and `kn-apple`'s fixture replay | conformance |
| C1–C3 | covered by R15–R20 | |

## 7. Contracts touched

`kn-protocol`: descriptor `kn.drawer` 1.0.0 (generated catalog, `renderer-web.json`, the MCP view catalog), `schemas/ui/render-tree.v1`
(`dialog.presentation`, `size`), `core-input.v1` (the `$panel` event, if it is not an ordinary renderer event), view corpus and conformance
fixtures. `view.v1` is unchanged (a component node). `errors.yaml` gains nothing: `VIEW_DRAWER_STATE_AND_ACTION` and `VIEW_DRAWER_NESTED` are
`meta.diagnostic` values of `VIEW_INVALID`.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (drawers, the composed create panel), `kn-sdk-web/CLAUDE.md` (`kn.drawer`, URL and Back), `kn-apple/CLAUDE.md`,
`kn-mcp/docs/agents/views.md` (a drawer example), `specs/p8/23` (R12a, Q6, §9 row C), `specs/p8/README.md` (row 28), this status line.

## 9. Not verified

- E2 (no reads while closed) rests on the projection code; no test was run.
- Whether composing nodes after admission (R15) fits the controller, which builds its node table from the admitted definition. If it does not,
  the alternative is a second core session in the host's drawer, opened with a local definition (p2/46 R37); the rules hold either way.
- Whether react-router tolerates a `pushState` it did not make, and whether the shell's focus-on-navigation (`kn-shell/src/router/effects.ts`)
  stays quiet for R10's entry.
- How a `detail.tab` slot's view target sees drawer and record context (p8/24 §9 notes the same gap).
