# P2.35 — View builder

> **Status:** ✅ Built (R25 and C9, the one design surface, are built (#1094), and so are R26's never-blank stage and R27's kept values; R29–R31 and R33 (the overlay, the toolbar, drag and drop on the stage, in-place text) are built; R26's samples (R28), R32 (empty-slot markers, which need the core's `designing` option), R34–R36 and C10, C12 are specified and not yet built: see [35-wysiwyg-plan](35-wysiwyg-plan.md)) in kn-sdk-web (#51, #53), kn-shell (#52, #53, #59, #832) and kn-core (#122). The builder cases pass: · R2 and R16 are amended by [p8/33](../p8/33-page-templates.md) R12 and R13 (view templates).
> the Phase 2 gate passed on both topologies (2026-11-11, `reports/p2-parity.md`: `core.ui-meta.page-builder` green, 14
> cases). On 2026-11-07, 11 of the 14 `builder.spec.ts` cases passed twice on a local all-in-one stack (`KN_PHASE=2
> KN_SLICES=p2/29,p2/35`, gate fixtures) and R24 passed on the p2/41 stack. R19's "Add a route" and R16's "Record page" step
> then failed from the product (the seeded `kn.view-builder` node set `openRoute` but no `addRouteRoute`; no seeded action drew
> the "Record page" link); kn-core's seed now sets `addRouteRoute` (`kn-core/metadata/system/records/ui-views.json`) and the
> suite follows the live design surface (#829, #832). The internal tests of R18 and R23 pass in kn-shell.
> On 2026-12-23 the 17 `builder.spec.ts` cases passed on a local all-in-one stack. The stage's toolbar (R30) had never worked
> with a pointer: it was placed at the window's corner, under the sticky header (every node's wrapper is `display: contents`
> and measures empty), the stage swallowed its clicks, and two quick tools were one undo step. All three are fixed.
> **Repos:** kn-sdk-web, kn-shell, kn-core · **Extractor session:** spec session of 2026-11-06 · **Implementer session:** not assigned; never the extractor.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Paths: `PB/` = `kelta-ui/app/src/pages/PageBuilderPage/`, `UI/` = `kelta-ui/app/src/`, `W/` = `kelta-worker/src/main/java/io/kelta/worker/`.
> **Kelta Next evidence:** read at `origin/main` on 2026-11-06: kn-shell `94c8897`, kn-sdk-web `a69fa3e`, kn-core `c30839a`, kn-protocol `16ebb01`.

## 1. Scope

Inventory row: `core.ui-meta.page-builder` (status `partial`; slice 09 did its catalog half).

An admin composes a page from the catalog's blocks with no code: place, nest, set props, bind data,
wire actions, preview, save, publish. Today's builder does this for custom pages (23 tenants, 23
pages). This slice generalizes it to edit **any `ui-views` row**, record pages included (p2/34),
with its palette and inspector driven by descriptors, and with the server's validator on every edit.
Its screens are views of blocks, and its blocks are `setup` bundle code: no member's browser loads
them. **Admin is metadata (p2/41; Craig, 2026-11-06):** the builder edits setup views like any
other, its own included. **p2/41 owns:** the seeded setup views (this one's too), reset and safe
mode. **This spec owns:** the builder's blocks and behavior.
Black-box cases: `acceptance/ui-runtime/tests/builder.spec.ts`. The reference has no browser test of
its canvas (`.claude/docs/status.md:103`), so these are the first.

What exists now: the `components` catalog is readable at `GET /api/components` (descriptors for 71
entries, each with `propsSchema`, `slots`, `events`). Nothing else: no `ui-views`, no validator, no
view runtime package, no `JsonSchemaForm` yet (19 builds it). The contracts this slice consumes are
p2/29's: `ui-views`, `POST /api/ui-view-validations`, upgrader preview, `definition` grammar. It adds
no definition grammar and no server endpoint.

Dependencies: 09, 09a, 19 (form generator, history), 29, 34 (record blocks; a record page is edited
here), 33 (the link to Routes & Navigation; the feature works without it).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | `core.views` at `/views`, a seeded view holding `kn.record-list`, lists views: display name, name, published, active, updated. Search and paging from `kn.record-list`. Row actions: edit, delete with confirm. Delete of a view in use shows `409 IN_USE` with its dependants. | `PB/PageBuilderPage.tsx:1316-1459` |
| R2 | New view asks display name and name (grammar p2/29) and creates an unpublished view. The route `core.views.edit` at `/views/:name/edit` is a seeded view holding the builder's blocks (palette, canvas, inspector, diagnostics), which an admin may rearrange. The deep link opens the builder, and refresh keeps it. Today refresh drops to the list. | `PB/PageBuilderPage.tsx:127-151`, `:756`; `UI/App.tsx:816` Amended by p8/33 R12: it first asks what to start from. |
| R3 | The palette lists every catalog entry with placement `view`, grouped by `category`, by `displayName`, with search (new). Click appends to the selection or root; drag drops into any slot at an index. An entry the slot cannot hold is refused at drop. | `PB/palette/Palette.tsx:21`, `PB/PageBuilderPage.tsx:823`, `PB/canvas/dnd/useCanvasDnd.ts:92` |
| R4 | The canvas shows the node tree in the runtime's layout. Select by click or keyboard, Escape deselects, reorder and nest by drag with a cycle guard, delete with no confirm (undo covers it). Each slot of a descriptor is a drop zone; `multiple: false` holds one. A hidden node stays shown, ghosted. New node ids are generated, unique in the view. **Every view opens on the live design surface** (Phase A of [35-wysiwyg-plan](35-wysiwyg-plan.md), Craig, 2026-12-15): the runtime's stage, drawn by the shared core over the draft, with the node tree in an Outline tool (`builder-outline`) and the palette in a Palette tool, each opened from the toolbar, and the inspector shown for a selection. There is no second renderer: the classic canvas (`builder-canvas`), which drew data blocks as name labels, is removed. The stage has the width and frame a member's page has (R25). The Outline opens only when the author asks: the stage is never blank (R26), which retires the rule of Craig, 2026-11-24 that opened it while the stage could not draw (kn-shell `recordPage.test.tsx` and `store.stageBlank` go with it). | `PB/canvas/SelectableNode.tsx:65-141`, `PB/canvas/Canvas.tsx:70`, `useCanvasDnd.ts:103` |
| R5 | The inspector is generated from the node's `propsSchema` by 19's form generator (`x-kn-order`, `x-kn-widget`, `x-kn-ref` pickers). A required prop is marked; a prop's default is shown, not written. | `PB/inspector/Inspector.tsx:74`; spec p2/09 → 35 |
| R6 | A prop with `x-kn-bindable` has a binding toggle: literal, `$route`, `$state`, `$source` with path picker, `$formula` with 16's shared editor and named inputs. A prop without it offers a literal only. Every node has `visible` (boolean or binding) with 29's mode check. | `PB/inspector/BindableField.tsx:61`, `Inspector.tsx:231` |
| R7 | Events come from the descriptor's `events`. Each lists ordered actions by id; the action editor covers 29's forms (`navigate`, `setState`, `openDialog`, `closeDialog`, `toast`, `submitForm`). `invoke` lists only installed adapters. Route picks by name. | `PB/inspector/fields/EventListField.tsx:26-134` |
| R8 | A page drawer edits `displayName`, `description`, `requiredPermission`, `state` (typed entries with defaults), and `sources` (`query`, `record`, with collection, fields, filter, sort, page size, activation). Limits come from `ui.views.*` settings, not constants; add is disabled at the limit. Today's computed variables are `$formula` bindings. | `PB/inspector/pageSettings/PageSettingsDrawer.tsx:61`, `DataSourcesSection.tsx:27`, `PB/model/computedVars.ts:7` |
| R9 | Every committed edit runs `POST /api/ui-view-validations` with the current definition, debounced 400 ms; only the newest answer counts. A failed request shows "not checked", never "valid". Validation runs in the server, never a second validator in the builder. | README row 35; 29 R5. Today the builder never calls it (`kelta-web/packages/cli/src/commands/pages.ts:177` is the only caller) |
| R10 | Diagnostics list severity, message and code; selecting one selects its node and field from the JSON pointer. A node with an error is badged. Publish is disabled while any error or unresolved reference exists. Warnings do not block. | Today: one toast (`PB/PageBuilderPage.tsx:657`) |
| R11 | Undo and redo cover the whole `definition`, 50 deep, reset on open, session only. Typing in a field coalesces within 400 ms; a whole act (a block added, moved, copied, removed or edited in place) is always its own step. Cmd/Ctrl+Z, Shift+Z, inert in inputs. | `PB/hooks/useEditorHistory.ts:30`, `PB/PageBuilderPage.tsx:1006` |
| R12 | Save is manual (button, Cmd/Ctrl+S) and sends one `PATCH` with `If-Match`. A draft with resolvable-later references saves with its diagnostics; one with schema or security errors is refused and the draft stays. A stale write opens `RecordConflictDialog`: reload, or keep the draft and compare. It never overwrites. Today the later save silently wins. | `kelta-web/packages/sdk/src/admin/AdminClient.ts:394`; 29 R5, R6 |
| R13 | Leaving with unsaved changes asks first: in-app by router blocker, and on unload. The title shows `*`. | `PB/PageBuilderPage.tsx:794-813` |
| R14 | Publish and unpublish are the attribute `published`, in the same `PATCH` as any pending change. There is no publish endpoint. Save-and-publish is one write, so a page never goes live half saved. | Today's buttons POST routes no worker serves (`PB/PageBuilderPage.tsx:682`) |
| R15 | Preview runs the real view runtime over the draft as the signed-in author, with ordinary reads, so bindings and visibility work. Reads and permissions are the author's, and the page says so. Mutating actions (`submitForm`, `invoke`) and `navigate` are inert and show a toast. Device widths: phone, tablet, desktop. It never goes through `shell.view`, and nothing renders to any other user. | Today preview has no scope (`PB/PageBuilderPage.tsx:245`, `PB/widgets/renderTree.tsx:28`) |
| R16 | Record pages. A collection's "Record page" action opens the builder on its assigned `detail.page` view, or starts one from `defaultRecordView(schema)` (p2/34). The palette adds the collection's fields as `kn.record-field`; a placed field is marked. Preview asks for a record to show. Publish offers to assign the page; the view write comes first, then the assignment. A failed assignment leaves a published unassigned view and says so. Forms work the same (`form.page`; "start from the detail page"). | `UI/pages/PageLayoutsPage/components/FieldPalette.tsx:125` Amended by p8/33 R13: with a template, the step asks first. Amended by p8/38 C2: Assign asks for whom (everyone or chosen profiles) and is there whenever the view is published. |
| R17 | History is slice 19's panel: versions, diff, revert as a new version, under `If-Match`. Restoring refreshes the draft after the unsaved-changes prompt. Today there is none. | `W/listener/RecordVersionHook.java:38`; p2/19 R6 |
| R18 | A node whose component is unknown or an old major stays visible with a placeholder and cannot be silently dropped. "Upgrade" calls 29's preview, shows the new definition and diagnostics, and applies through the normal `PATCH`. Nothing upgrades on its own. | 29 → Update; `PB/canvas/SelectableNode.tsx:59` |
| R19 | After publish, the builder offers "Open" (`/app/views/:view`) and "Add a route" (Routes & Navigation with the target filled). A menu entry is then by route (22). | `UI/pages/MenuBuilderPage/MenuBuilderPage.tsx:535` |
| R20 | Everything is keyboard operable: moves have buttons and keys (up, down, into, out), drag has a keyboard sensor with localized announcements, Delete removes the selection. Canvas and panels are labelled regions with translated names; axe reports no serious or critical violation. | `useCanvasDnd.ts:69`, `PB/canvas/dnd/announcements.ts:10`; hardcoded label `Canvas.tsx:72` |
| R21 | Who may open the builder comes from rows: the `permissions` of `core.views.*`, seeded `CUSTOMIZE_APPLICATION`, and the views' own `requiredPermission`. No block holds a permission. The server re-checks every write against the `ui-views` collection's `writePermission`, so a loosened route row grants no write. A view's secret-free definition holds no credentials; the builder offers no URL, header or code field. | `UI/App.tsx:811`; 29 R13; p2/41 |
| R22 | The builder's blocks and descriptors are block code in the `setup` bundle, in a lazy chunk loaded only on its routes. No descriptor enters end-user chunks (B9), and a member's walk requests nothing under `/ui/setup/`. New drag-and-drop code counts against the setup budget, not the end-user budget. A dependency added for it is its own manifest PR. Since p11/04 R24 the stage (overlay, measuring, drop targets) is `@kn/blocks/design`, which the report builder uses too; the setup bundle loads it, and no end-user page does. | 09a; p2/09 S3 |
| R23 | A view at the limits stays editable: 500 nodes on the canvas responds within one frame budget for selection, by virtualizing or collapsing. Limits come from settings. | 29 R17 |
| R24 | Setup views open in the builder like any view, including the view the builder is running in. Setup blocks show in the palette, marked for setup screens; placing one in an `app` view gets the server's `VIEW_SETUP_CODE` (p2/41) as a diagnostic. Saving the builder's own view goes through R12 and R9 and then follows 29's live update like any view, with the draft already stored. A save that breaks the builder is recovered by revert, reset or safe mode (p2/41), never by a guard here. | Craig, 2026-11-06 |
| R25 | The stage matches the page. The stage sits in the same frame the runtime gives a page (`layout-record`, density and theme tokens) with no builder border, padding or inset of its own, and its width is the device preset's (phone, tablet, desktop; desktop is the full width of the main column). The palette and inspector are collapsible side panels, so the stage has the width a member sees at the same viewport. Setup-bundle blocks draw through `ViewBlocks` as the preview does. A node the core cannot draw stays selectable and shows its own block error in place. | Craig, 2026-12-15 |
| R26 | **The stage is never blank.** A `$route` value the author has not given, a record page whose collection has no readable record, a refused or failed read: none stops the stage from drawing. The stage draws the whole draft with sample data (R28) for what cannot be read, so the layout is always the real one. The route-sample inputs and the record choice stay in the stage's tools, and each value the author gives replaces its sample at once. A read that ran and answered empty stays empty: an empty list shows the empty state a member sees. A record page waits for its record's choice before it draws, and a new choice or route value opens the page again with it. Until the sample record of R28 is built, a page that is only its record block says "There is no record to show" when the collection has none. | Craig, 2026-12-15 |
| R27 | **Samples persist.** The author's route samples and the record chosen for a record page are kept per view in the author's tab (`sessionStorage`, `kelta_builder_samples:<slug>:<view>`, as the flow designer keeps its drafts: names and values only, never a credential, gone with the tab), so reopening the view in the tab draws what it drew. A record page's first open picks the first readable record as today (R16). | Craig, 2026-12-15 |
| R28 | **Design samples are data** (built after R26 and R27: the stage draws without them today, with the real runtime's empty values). While the stage draws (the core's `designing` option, below), a bound prop whose binding has no value because its read cannot run (R26) takes its descriptor's sample: `x-kn-design-sample`, an object of prop name to a literal that validates against that prop's schema (a Stat's `value`, a Chart's `data`). A record page with no record gets a sample record built from the collection's definition, one value per field type, from kn-protocol `ui/design-samples.v1.json` (a catalog entry, not code, rule 1). A sampled node carries `data-design-sample` and the stage's note says that sample data is shown and how many nodes use it; a sample is never written to the draft, never saved and never shown outside the builder. Every `view` entry of category `data` with an `x-kn-bindable` prop declares a sample for it; `catalog.mjs --check` fails otherwise (S1). | Craig, 2026-12-15 |
| R29 | **The overlay.** Editing marks sit in one layer over the stage, outside the runtime's tree (`builder-stage-overlay`), so the page's layout is the runtime's alone: switching the overlay off moves no node. In design mode the layer takes the pointer, so a control inside a drawn block (a button, a link, a field) is inert and selects its node, as the click capture does today. It measures only the hovered node, the selected node and, during a drag, the drop targets, and measures again on a `ResizeObserver` of the stage, not on every render (R23). | Craig, 2026-12-15 |
| R30 | **Hover and selection on the stage.** Hover outlines a node and names it (its descriptor's `displayName`). A selected node is outlined and carries a toolbar (`builder-node-toolbar`): up, down, into, out, duplicate (a copy with new ids right after it) and delete, each the same edit as the inspector's button and key (R20), which stay. The toolbar sits inside the stage when the node touches its top edge. A node's rectangle is the box around what it draws: the runtime's own wrapper is `display: contents` and has none. Selecting from the stage and from the Outline is one selection. | Craig, 2026-12-15 |
| R31 | **Drag and drop on the stage.** A palette entry or a node dragged over the stage shows where it will land: an insertion line (`builder-drop-line`) at the index, and the slot outlined, found from the pointer and the nodes' and slots' rectangles. A slot that does not accept the key (R3, `accepts`) or a drop into the node's own subtree (the cycle guard, R4) shows as refused and toasts `core.builder.slotRefuses` on drop, changing nothing. The keyboard path and its announcements are R20's and do not change. The Outline keeps its drop gaps. | Craig, 2026-12-15 |
| R32 | **Empty slots and an empty page.** With `designing`, the core draws a marker (`data-design-slot="<node>/<slot>"`, a minimum height) in each empty slot of a drawn node and in an empty root, so the overlay can draw "Add block" (`builder-add-block`) there. Choosing it opens the Palette for that slot, and picking an entry inserts into it, as a click with that slot selected does (R3). The marker is never in a saved render or a member's page. | Craig, 2026-12-15 |
| R33 | **Inline text edit.** Double-clicking a node's text edits it in place when the prop is a literal string, or a `$message` binding, that its descriptor marks `x-kn-inline` (a heading's `title`, a button's `label`). Enter commits one undoable edit (R11), Escape cancels; a `$message` edit is the copy edit of p2/41 → Copy, saved as R12 says. A prop bound to state, a source or a formula is not edited in place: the double-click selects the node and focuses the prop in the inspector. | Craig, 2026-12-15 |
| R34 | **Breadcrumb and Outline.** Above the stage a breadcrumb (`builder-breadcrumb`) names the selected node's ancestors from the root, each a button that selects it, so a parent with no visible edge is reachable. The Outline stays (R4) and shares the one selection: selecting in either reveals the node in the other and scrolls the stage to it. A node the stage cannot reach (drawn in a portal, dialog or popover) is selected from the Outline or the breadcrumb. The overlay's toolbar, the breadcrumb and the Outline are keyboard operable and labelled (R20); axe reports no serious or critical violation with the overlay on. | Craig, 2026-12-15 |
| R35 | **An edit does not reopen the session.** A committed edit reaches the open stage session as a `definition` input (p2/46 R37), not a new session: sources whose id and definition are unchanged keep their data, state keeps the values its schema still takes, and the stage keeps its scroll position and selection, so the page does not flash, re-read or jump. A changed source reads again. At 500 nodes a selection or a prop edit paints within the frame budget of R23. | Craig, 2026-12-15 |
| R36 | **One renderer, kept by tests.** The builder holds no renderer of its own: its code never calls `createViewRegistry`, never imports a block's component to draw it, and has no `NodeBody` (Biome `noRestrictedImports` over `builder/`, B7's mechanism). A fixture corpus of seeded views (an app view with a stat, a chart and a choice input; a record page; a setup view; a view with tabs) is opened in the builder's stage and as a member's page at the same viewport, with the same author reads and no sampled node: the ordered `view-node-*` ids are equal and each node's width equals within 1 px and its text exactly. A block added to the catalog joins the corpus, or the case fails (S1 lists the keys the corpus draws). | Craig, 2026-12-15 |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Edits `ui-views`, not `ui-pages`; any view, not only custom pages. | yes | README row 35. |
| C2 | Palette and inspector read `GET /api/components`. Today they read a bundled registry while the API serves a one-way copy. | no | One catalog (p2/09 C1). |
| C3 | Server validation per edit, with diagnostics by pointer. | yes | README row 35. |
| C4 | `If-Match` on save; conflicts refused. | yes | Today last write wins. |
| C5 | Preview has data and honors visibility. | yes | Today's comment claims end-user parity that its code lacks. |
| C6 | Publish by attribute works. Today's three POST routes are not served. | yes | Reference bug. |
| C7 | Module and plugin components are placeable when catalogued with `view`. Today they are refused. | Phase 4 | 29 R7. |
| C8 | Deep links; palette search; history; upgrade. | yes | New in the generalized builder. |
| C9 | One design surface for every view; the classic canvas is removed. | yes | Two renderers could never match the page (Craig, 2026-12-15). |
| C10 | A stage that cannot read still draws, with sample data, instead of opening the Outline. | yes | A blank stage is not WYSIWYG (Craig, 2026-12-15). |
| C11 | Editing happens on the stage itself (selection toolbar, drop line, add-block, inline text), not beside it. | yes | Dashed drop boxes and name labels were the canvas's own drawing, which the stage no longer has (Craig, 2026-12-15). |
| C12 | The stage applies an edit to its open session and keeps its data, scroll and selection. | yes | Today every draft change opens a new session (`Preview.tsx` `revision`), which re-reads and flashes (Craig, 2026-12-15). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET /api/pages/widgets`, `/api/pages/config-schema` | Replaced by `GET /api/components` and the config type schema. | p2/09 C1 |
| The 33-widget registry | Each job returns with its block; only built components are catalogued. | p2/09 |
| Duplicate view | Today's button calls an unserved route; export and apply copy a view. | `PB/PageBuilderPage.tsx:708` |
| Node copy and paste, multi-select | Never built. | `.claude/docs/specs/page-builder-parity.md:303` |
| Autosave, locks, presence | Never built; `If-Match` covers the risk. | survey of `PB/` |
| `layoutType`, `path`, `slug` | Inert, or replaced by routes. | `PB/pageConfig.ts:50`, `W/service/PageRenderService.java:68` |
| Grid span resize handle | Use `span` in the inspector; a drag handle can follow if asked. | `SelectableNode.tsx:159` |
| "Edit config" JSON dialog | It marks unsaved edits as saved (reference bug). Authors with JSON use `kn config apply`. | `PB/PageBuilderPage.tsx:652` |

## 5. Product decisions

Resolved by Craig on 2026-11-06, as recommended.

**Q1. Preview uses the author's identity.** An admin cannot see what a member sees, because the
permission simulator moved to Phase 8 (README Q5), and the preview says so. Showing data as another
user would need that simulator.

No other product question: the rest follow p2/29's approved decisions.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `tests/builder.spec.ts › an admin creates a view and deep links to it` | ui-runtime |
| R3, R4, R5 | `tests/builder.spec.ts › palette and inspector come from the catalog` | ui-runtime |
| R6, R7, R8 | `tests/builder.spec.ts › a binding and an action round trip through save` | ui-runtime |
| R9, R10 | `tests/builder.spec.ts › server diagnostics select the node and block publish` | ui-runtime |
| R11, R13 | `tests/builder.spec.ts › undo and the unsaved guard` | ui-runtime |
| R12 | `tests/builder.spec.ts › a stale save never overwrites` | ui-runtime |
| R14, R19 | `tests/builder.spec.ts › publish is one write and offers the page` | ui-runtime |
| R19 (Add a route) | `tests/builder.spec.ts › publish offers a route for the view` (`forSlice('p2/33')`) | ui-runtime |
| R15 | `tests/builder.spec.ts › preview shows real data and runs no mutation` | ui-runtime |
| R16 | `tests/builder.spec.ts › a record page starts from the generated view and is assigned`, `› the stage draws the previewed record on a first visit` | ui-runtime |
| R17 | `tests/builder.spec.ts › history restores as a new version` | ui-runtime |
| R20 | `tests/builder.spec.ts › the builder works by keyboard and passes axe` | ui-runtime |
| R21, R22 | `tests/builder.spec.ts › a member reaches no builder and loads no builder code` | ui-runtime |
| R24 | `tests/builder.spec.ts › the builder edits a setup view and its own view` | ui-runtime |
| R4, R25 | `tests/builder.spec.ts › the design stage draws the same page as the app` (a seeded app view with a stat, a chart and a choice input: each node's `view-node-*` order and bounding width equal the page's at one viewport; no `builder-canvas`) | ui-runtime |
| R26, R27, R28 | `tests/builder.spec.ts › the stage draws with samples when a read cannot run` (a view bound to `$route` with no value, and a record page of an empty collection: every node drawn, sampled nodes marked, nothing saved; a value given replaces its sample; reopening keeps the samples; an empty answer is not sampled) | ui-runtime |
| R29, R30 | `tests/builder.spec.ts › the stage selects, outlines and edits through its toolbar` (hover names the node; the toolbar moves, duplicates and deletes with undo; the stage's node rectangles are equal with the overlay on and off; a button inside a block is inert) | ui-runtime |
| R31, R32 | `tests/builder.spec.ts › a block is dropped on the stage, into an empty slot, and a refused slot says so` | ui-runtime |
| R33 | `tests/builder.spec.ts › a heading and a message are edited in place` | ui-runtime |
| R34 | `tests/builder.spec.ts › the breadcrumb selects a parent and the Outline follows` (axe on the stage with the overlay on) | ui-runtime |
| R35 | `tests/builder.spec.ts › an edit keeps the stage's data, scroll and selection` (no second read of an unchanged source; a changed source reads again) | ui-runtime |
| R36 | `tests/builder.spec.ts › the stage draws the page the app draws` (the corpus above; replaces the single-view case under R4, R25) | ui-runtime |
| R35, R36 (internal) | kn-shell: `builder_has_no_renderer` (the Biome rule's failing fixture), `edit_sends_definition_input_not_reopen`, `builder_500_nodes_stay_responsive` (R23, now on the stage) | kn-shell |
| R29, R31 (internal) | kn-shell: `overlay_measures_only_active_nodes`, `drop_target_from_pointer` (index and slot from rectangles, `accepts`, the cycle guard), `overlay_leaves_layout_unchanged` | kn-shell |
| R28 (catalog) | `check-catalog.test.mjs`: a `data` descriptor with a bindable prop and no sample fails S1; a sample failing its prop's schema fails S2 | kn-shell |
| R18, R23 | Internal (required before Built): setup `builder_keeps_unknown_nodes`, `builder_upgrade_uses_preview_and_patch`, `builder_500_nodes_stay_responsive`, `builder_stale_validation_is_ignored` | kn-shell |

## 7. Contracts and handoff

No new protocol contract. Seeded rows: `core.views` (sortOrder 10 is the existing plan for
`userInterface` pages; the implementer takes the free slot), `core.views.new`, `core.views.edit`,
each targeting a seeded view (p2/41); descriptors for the builder's blocks in
`mfe/setup/src/descriptors/`; entries in `exposes.json`.
`@kn/view-runtime` (29) exports the runtime with a `preview` mode: inert actions come from that mode,
so the builder holds no second renderer. Test ids: `builder-palette`, `builder-canvas`, `builder-outline` (the live design surface's outline),
`builder-inspector`, `builder-diagnostics`, `builder-node-<id>`, `builder-save`, `builder-publish`,
`builder-preview`, `builder-history`, and on the stage `builder-stage-overlay`, `builder-node-toolbar`, `builder-drop-line` and `builder-add-block` and `builder-breadcrumb`.

**Contract changes of R26–R36** (made by the implementing PR, kn-protocol first, rule 9): `component.v1` gains the annotations `x-kn-design-sample` (a descriptor's prop-to-literal map, R28) and `x-kn-inline` (a string prop editable in place, R33), neither changing what validates; kn-protocol gains `ui/design-samples.v1.json` (R28); p2/46 R37's `designing` option (R28, R32) and its `definition` input (R35). No endpoint changes.
