# View builder → true WYSIWYG: plan (draft, not yet a spec)

> Extends [p2/35](35-view-builder.md) R4, R15, R23. Needs Craig's review before any code (spec first).

## 1. Why the two screenshots differ

The builder has two surfaces (`kn-shell/mfe/setup/src/blocks/builder/Canvas.tsx`):

| Surface | Used for | How it draws |
|---|---|---|
| **Live design** (`useLiveDesign`: setup views and `detail.page` drafts) | a handful of views | the real `CoreView` from `Preview.tsx`, `designing`, with click-to-select overlay; the node tree is a separate Outline tool |
| **Classic canvas** (every other view, e.g. `cpq.home`) | all app views | its own `NodeBody`: only blocks with no bundle, no role, no children and a non-`data` category render with the runtime component. **Everything else (Stat, Chart, Choice input, Data table…) is a text label**, and slots are dashed boxes |

So the gap in the screenshots is not a styling gap. The classic canvas is a second renderer that
draws a node tree, and the real page is drawn by the core from data. Layout, spacing, widths,
chart sizes and data can never match while two renderers exist. The Live design surface already
solves the hard part (one renderer, the core) but is gated to two kinds of view, has no
drop targets on the stage, and blanks when a route sample or record is missing.

## 2. Principle

**One renderer.** The stage is the real `CoreView` over the draft, always. The builder adds only
an overlay (selection, hover, drop indicators, handles) that never changes layout. Delete the
classic canvas's second renderer.

## 3. Phases (each one PR, fewer-bigger-PRs; each leaves the builder usable)

### Phase A: make the live stage the only surface
- `useLiveDesign()` returns true for every view. Remove the classic `NodeBody`/`live()`/`Boundary`
  path in `Canvas.tsx`; keep `NodeList` for the Outline only.
- The stage fills the main column; palette and inspector become collapsible side panels so the
  stage gets the width a member would see (today the canvas gets what is left of
  `14rem | 1fr | 20rem`). Device width presets (phone/tablet/desktop) stay and set the stage's
  container width, so container queries match.
- Chrome parity: render the stage inside the same frame the runtime uses (`layout-record`,
  density, theme tokens, `@kn/ui` frame rules) with no extra border/padding (the screenshot's
  gray inset box). Test: stage's computed width/padding equals a member's page at the same
  viewport.
- Setup-registry blocks (`builder`-category) draw through `ViewBlocks area` as the Preview does.

### Phase B: data on the stage, never blank (specified: p2/35 R26–R28, C10; p2/46 R37)
- Stage reads with the author's identity (already R15). Remove the "stage blank → open Outline"
  fallback for the common cases; where a read genuinely cannot run (a `$route` sample or record
  missing), draw the block's **skeleton/sample** instead of nothing: each descriptor may declare
  `x-kn-design-sample` (data, rule 1) and the core draws it when `designing`. Route samples
  persist per view in the builder's draft state (they are asked on every open today).
- Mutating actions and navigation stay inert (R15).
- A block that errors draws its `BlockError` in place; the node stays selectable.

### Phase C: direct manipulation on the stage (specified: p2/35 R29–R33, C11; resize handle stays not ported)
Overlay layer positioned from `getBoundingClientRect` of `[data-testid=view-node-<id>]`, rendered
outside the runtime tree so layout is untouched:
- Hover outline with node name chip; selected outline with a floating toolbar (move up/down, in/out,
  duplicate, delete), replacing the inspector's Move buttons.
- **Drop indicators on the stage**: while dragging from the palette or a node, compute the target
  slot/index from pointer position against node rects (insertion line, slot highlight; refused slots
  show `slotRefuses`). Replaces the dashed `Gap` boxes.
- Empty slot / empty page: a real "+ Add block" placeholder drawn by the overlay at the slot's rect,
  needing no empty-state markup in the runtime.
- Drag handle on the selection chip; keyboard moves and announcements unchanged (R20).
- Hidden (`visible: false`) nodes: render ghosted via a designing flag to the core, not removed.
- Layout blocks with `span`/columns: resize handle follows once drag works (was "not ported").
- Inline edit: double-click a text/heading/`$message` prop edits in place (existing copy path).

### Phase D: outline, breadcrumbs, and fidelity checks (specified: p2/35 R34–R36, C12; p2/46 R37 `definition` input)
- Outline tool stays (tree view, same selection), plus a breadcrumb of ancestors above the stage
  for selecting a parent that has no visible padding.
- **Fidelity test** in `acceptance/ui-runtime/tests/builder.spec.ts`: open a seeded view in the
  builder and in the app, screenshot the stage content vs the page at one viewport, assert the
  rendered text/geometry of each node matches within a tolerance (and the DOM `view-node-*`
  order is equal). This is the guard against a second renderer creeping back.
- Perf: R23 (500 nodes) stays. The overlay measures only the hovered and selected node, plus rects
  for drop targets while a drag is active; it re-measures on a ResizeObserver, not per render.

## 4. Core / contract changes (kn-ui-core, kn-protocol)
- `designing: true` option in the core's `options` (beside `preview`): ghosted hidden nodes,
  design samples, `data-node-id` and slot markers on every node, expand-all for `x-kn-design`
  slots (tabs/accordion, already in R8), and stable empty-slot rects.
- `x-kn-design-sample` in `component.v1` descriptor schema; generated into `components.json`.
- No new endpoint; no definition grammar change.

## 5. Spec amendments (p2/35)
- R4: the live surface is the one surface; the classic canvas is removed.
- R15/R4: add the "never blank" rule and the fidelity rule.
- New rules: drop indicators on the stage, selection toolbar, inline text edit.
- Test map: the fidelity test and an overlay-DnD test.

## 6. Risks and open questions
- **Native renderers (kn-apple)** share the core; the `designing` option must be harmless there.
- Blocks that render in portals/dialogs/popovers: the overlay can't reach them; select via Outline.
- Drag-and-drop library: HTML5 DnD on the stage can swallow events from real controls inside the
  runtime; the overlay should capture pointer events in design mode (as `onClickCapture` does now).
- Setup budget (R22): overlay and DnD code count against the setup bundle, not end-user chunks.
- Product question for Craig: should unpublished/hidden nodes (`visible: false`) show ghosted by
  default? (Recommend yes, as R4 says today.)

## 7. Suggested order
A → B (one PR: stage everywhere and never blank) → C (the editing layer) → D (fidelity test can
land with A to guard it). Phase A alone closes most of the visual gap in the screenshots.
