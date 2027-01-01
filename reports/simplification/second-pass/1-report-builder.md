# Second pass, area 1: the report builder against the other editors

Read on `origin/main` at `5700f045f`. Nothing was built or run. Line counts are `wc -l`; "product / test" splits
`*.test.*`, `*.stories.*` and `*.bench.*` from the rest. Every estimate of lines removed or added is from reading, not
from a trial change.

## 0. Summary

1. **The first plan's main fear did not happen.** It said p11/04 would write "a third undo" and a second drag-and-drop
   canvas. It wrote neither. The slice moved the view builder's stage out of the Setup bundle into a shared entry,
   `@kn/blocks/design` (1,092 / 105 lines), and both builders now edit through it: one overlay, one drop logic, one tree
   edit set, one undo stack. The layout tab **is** the view builder's canvas with report blocks, as the plan asked.
2. **What it did copy:** a second tab-draft store (after the flow designer's), a second nested filter editor in the
   same package as the list filter builder, a second outline tree, a second field tree, a fourth `canonical()`.
3. **There is still no editor shell.** Six editors hold five separate "save with `If-Match`, handle the 409" flows,
   five leave guards, two draft stores and two undo stacks. Two editors (PDF template, form template) have no undo, no
   draft recovery and no leave guard.
4. **A shell now costs little and saves little.** About 450 lines out and 250 in. The gain is one behaviour in six
   places and three missing capabilities, not a smaller codebase. The larger single saving in this area is the filter
   editor (about −200 net).
5. Charts, the formula editor, value formats and the conflict dialog are single paths. Report versions are a new store,
   for a recorded reason that holds.

## 1. What the report builder is made of

`kn-sdk-web/packages/blocks/src/report-builder/`: **10,562 product / 2,913 test** lines (TypeScript only; plus a
213-line JSON schema and 528 lines of messages inside the product count). Commit `8b2d69ff2` added 11,316 of them;
p11/05 added the PDF tab (+870), p11/07 "save as metric" (+1,542).

| Part | Files (product / paired test) | Reused or own |
|---|---|---|
| Stage: overlay, measuring, drop, tree edits | `design/StageOverlay.tsx` 425, `edits.ts` 149, `tree.ts` 245, `stageDrop.ts` 93 / 105 | **Shared with the view builder** (F1) |
| Undo and redo | `design/history.ts` 65; `draft.ts:21-25` wraps it with 100 steps | **Shared** (F1) |
| Adapter to the stage | `stage.ts` 150, `blocks.ts` 59 / 27 | Own, and right: it is the `StageHost` the design asks for |
| Layout tab | `LayoutScreen.tsx` 251, `layout.ts` 554 / 199 | Own page frame over shared stage and `CoreView` |
| Outline | `Outline.tsx` 252 | **Own copy** (F4) |
| Palette | inside `LayoutScreen.tsx:204-251` | Own, 45 lines, ten fixed blocks; fine |
| Block settings | `BlockInspector.tsx` 715 / 68 | Own; keep (§5) |
| Draft recovery | `draft.ts` 92 / 77, `kn-shell/src/router/editing.tsx` 52 / 78 | **Own; the pattern of `flows/draft.ts`, not its code** (F2) |
| Save and conflict | `store.ts:683-795`, `port.ts` 207 / 48; dialog is `RecordConflictDialog` | Logic own, dialog shared (F2) |
| Version history | `Versions.tsx` 186; server `reports/versions.rs` 328 | New store (F6) |
| Field list ("what there is") | `Sources.tsx` 243, `catalog.ts` 158 / 78 | **Own copy of the field tree** (F5) |
| Filter editor | `Filters.tsx` 647, `filters.ts` 376 / 182 | **Own; second in the package** (F3) |
| Calculated value | `Calculated.tsx` 138 → `FormulaEditor usedBy="report-value"` (`:126-127`) | **Shared** |
| Value format | `Inspector.tsx:7-9,158` → `field-display/FormatControls`, `format/value.ts` | **Shared** |
| Problems list | `problems.ts` 102 / 77, `Result.tsx` `Problems` | Own; pointers are per document, keep |
| State | `store.ts` 801 / 306, `model.ts` 635 / 233, `run.ts` 203 / 133, `actions.ts` 121 | Own; it is the new data tab |
| Data tab UI | `Inspector.tsx` 643 / 158, `DatasetMenu.tsx` 432 / 66, `Shelves.tsx` 247 / 83, `Result.tsx` 193, `Start.tsx` 159, `DataScreen.tsx` 147, `AskPanel.tsx` 275 | Own; new, as the plan expected |
| Frame | `ReportBuilder.tsx` 412 / 173, `Header.tsx` 140 | Own |

## 2. How many editors, and how many copies of each part

Six editors that edit one stored document as a whole:

| Editor | Where | Product / test |
|---|---|---|
| View builder (pages, record pages, record forms) | `kn-shell/mfe/setup/src/blocks/builder/` | 4,522 / 2,743 |
| Report builder | `kn-sdk-web/packages/blocks/src/report-builder/` | 10,562 / 2,913 |
| Flow designer | `kn-shell/mfe/setup/src/blocks/flows/` | 5,440 / 669 |
| PDF template editor | `…/blocks/documents/` | 3,709 / 754 |
| Form template editor (fields on an uploaded PDF) | `…/blocks/form-templates/` | 3,333 / 1,159 |
| Generic config editor (every other type, email templates included) | `…/blocks/config/ConfigEditor.tsx` | 364 (directory 4,327 / 1,949) |

There is no email template editor: only `notify/EmailTestSend.tsx` (174), a test send.

| Part | Implementations | Where |
|---|---|---|
| Undo stack | **2** | `design/history.ts:27` (view and report builder; time window, depth a parameter); `flows/draft.ts:57-91` (joins by field key, 100 steps). PDF, form and config editors: none |
| Draft kept in the tab | **2** | `report-builder/draft.ts:48-92` through the shell's `BlocksEditing.drafts`; `flows/draft.ts:93-146` straight to `window.sessionStorage` (`FlowDesigner.tsx:120-125`). View builder, PDF, form: none |
| Save under `If-Match` and the 409 | **5** | `builder/store.ts:514-556`; `report-builder/store.ts:721-747`; `FlowDesigner.tsx:341-377,767-790`; `documents/useTemplateDraft.ts:53-100` (PDF and form share it); `ConfigEditor` through the record form |
| "Leave with changes?" guard | **5** | `kn-shell/src/router/editing.tsx:9-37` (report builder); `ViewBuilder.tsx:56-67`; `FlowDesigner.tsx:227-232`; `ConfigEditor.tsx:243-249`; `pages/collections/useDiscard.tsx:20-33`. PDF and form: none |
| `canonical()` for "is it dirty" | **4** | `report-builder/draft.ts:28`, `flows/draft.ts:29`, `documents/model.ts:286`, `view-runtime/values.ts:262` |
| Version history panel | **4** | `config/ConfigHistory.tsx` 174 (flows, PDF, form, config); `builder/History.tsx` 123 (same three routes again); `report-builder/Versions.tsx` 186; `RecordHistory.tsx` 273 (records) |
| Filter / condition editor | **3**, plus raw JSON | `list/FilterBuilder.tsx` 509 (flat AND); `report-builder/Filters.tsx` 647 (groups, reader's values); `documents/editors.tsx:362-480` `ConditionEditor` (all/any/not; form rules use it). Flow choices: a JSON field (`flows/Inspector.tsx:427-470`) |
| Formula editor | **1** | `formula/FormulaEditor.tsx`, by `usedBy` |
| Field picker / field tree | **2** | `field-binder/FieldPicker.tsx` 329 + `model.ts` 279 (view builder, PDF editor, formulas, list); `report-builder/Sources.tsx` + `catalog.ts` |
| Outline tree | **3** | `builder/Canvas.tsx:54-258`; `report-builder/Outline.tsx:53-252`; the flow and PDF editors' own structure lists (different trees) |
| Drag-and-drop canvas | **2** | `design/StageOverlay.tsx` (view and report builder); `flows/FlowCanvas.tsx` 366 (a graph). PDF canvas has none. The builder's shelves have their own small drag (`dragging.ts` 21) |

## 3. Findings

### F1. The stage, the tree edits and undo are one — ALREADY REUSED
- **Evidence.** p11/04 R24 ("One stage"). `design/host.ts:52-74` is the one interface; the view builder implements it
  in `builder/edits.ts:49-63`, the report builder in `report-builder/stage.ts:58-128`. `builder/StageOverlay.tsx` is
  now 14 lines and `builder/model.ts` 67, re-exporting `@kn/blocks/design`. In `kn-shell/mfe/setup` the commit shows
  +119 −1,065. `report-builder/store.ts:3` imports `undo`/`redo` from `design/history.ts`; `draft.ts:24-25` passes its
  own depth to the shared `commit`.
- The report page is drawn by the shared core (`LayoutScreen.tsx:154-158`, `CoreView` with a `reportPage` target), the
  same way the view builder draws its draft (`builder/Preview.tsx:299-311`). Neither has a renderer of its own.
- **The plan must not say the builder copied the canvas or the undo.** Confidence VERIFIED.

### F2. One edit session for six editors — MERGE (small)
- **Evidence.** The table in §2: save and conflict five times, leave guard five times, draft twice, undo twice,
  `canonical` four times. The report builder's spec names the flow designer's file as "the pattern" (§0 table) and
  wrote it again. The two draft stores differ by accident: the report builder's goes through the shell and is cleared at
  sign-out (`kn-shell/src/auth/keys.ts:33-37`, `logout.ts:41`); the flow designer's key `kn.flow-draft:…`
  (`flows/draft.ts:94`) is not under that prefix, so **a flow draft outlives sign-out in the tab**. It is keyed by user,
  so nobody else is offered it, but p11/04 R4 gives the reason such drafts should go ("a draft can name what its author
  may read").
- **Single mechanism.** `@kn/blocks/design` gains one `EditSession<T>`: the existing `history.ts`; dirty by one
  `canonical`; the tab draft through `BlocksEditing.drafts`; save with `If-Match`; on 409 read again, save once more
  when only something else changed, else offer theirs (the report builder's rule, `store.ts:733-741`, is the best of the
  five); the shell's `Leaving` guard. **The report builder's store wins**, made generic over `T`. The flow designer
  keeps its graph and loses `draft.ts`; its undo moves from "same field" to the 400 ms window.
- **Capability at risk:** none. Gained: undo, draft recovery and a leave guard for PDF and form templates; draft
  recovery for the view builder; flow drafts cleared at sign-out; "overwrite" in the flow and template editors becomes
  the safer "theirs or a copy" only if the owner wants that, otherwise kept as an option of the session.
- **Lines (estimate, summed from the ranges in §2).** Removes about 450: `flows/draft.ts` ~110, flow save/guard ~55,
  `report-builder/draft.ts` ~60 and store save ~50, view builder save/guard ~45, `useTemplateDraft.ts` ~70, two
  `canonical` ~30, `ConfigEditor`/`useDiscard` guards ~30. Adds about 250. **Net about −200.**
- Effort M. Risk medium: five working editors, 8,000 test lines between them. Security path: no
  (`kn-shell/src/auth/keys.ts` is one, but it needs no change). Confidence VERIFIED for the copies, LIKELY for the sizes.

### F3. Two filter editors in one package write the same condition — MERGE
- **Evidence.** The list's condition is `{field, op, value}` with relative values (`list/state.ts:17-22`). The
  report's is the same leaf: `report.v1` `$defs.condition` says "a list operator the field's type admits", plus
  `within` and a reader's parameter, and "a relative value stands where a list view's may". A report filter is
  `{all|any: [...]}` around those leaves, so **a list filter is a report filter one level deep**.
  `list/FilterBuilder.tsx` (509 / 210) and `report-builder/Filters.tsx` + `filters.ts` (1,023 / 182) each have rows,
  an operator select and value inputs. The report side also rewrote small helpers that exist:
  `filters.ts:208-217,305` `daysFromToday`, `daysOf`, `isRelative` beside `relative.ts:342` `daysOf` and `isTagged`.
- **A real difference, and a rule-1 problem.** The list reads operators from the served schema
  (`list/query.ts:23-28`, `field.operators`). The report builder hardcodes them by type (`filters.ts:107-128`). A field
  type whose operators change on the server changes in lists and not in the builder.
- p11/04 records no reason for a second editor; R16 only describes it.
- **Single mechanism.** The report's editor wins (typed value controls, option and reference pickers, groups). It takes
  its fields and operators from an adapter; the list uses it flat (`all`, no groups, no "ask the reader") over the
  collection schema; the source card serves each field's operators, or the builder reads them with the card.
- **Keep apart:** the PDF template's `ConditionEditor` (`{path, op, value}`, camel-case operators, `not`; evaluated on
  loaded data, not compiled to SQL). It joins only if the grammars converge, which is another area's question.
- **Capability at risk:** the list's stored-binding value and setup names (`FilterBuilder.tsx:50-58`, `names`) become
  options of the one editor. Lists gain typed value controls.
- **Lines (estimate).** Removes about 330 of `list/FilterBuilder.tsx`, 30 of duplicated relative helpers and the
  20-line operator table. Adds about 170 (adapter, flat mode, operators on the card). **Net about −200.**
- Effort M. Risk medium: every record list uses it. Security path: no. Confidence VERIFIED that the leaf is the same,
  LIKELY for the sizes.

### F4. One outline and one stage surface in `@kn/blocks/design` — MERGE (small)
- **Evidence.** `builder/Canvas.tsx:54-258` and `report-builder/Outline.tsx:53-252` both walk the same `StageTree`,
  drag with the same `NODE_DRAG`/`COMPONENT_DRAG`, and move with Alt+arrows through the same `siblingPlace`, `outPlace`,
  `intoPlace`, `moveNode`, `removeNode`. Both builders also repeat the surface around the core's page: select on click
  capture and mark the selected node with a `MutationObserver` (`builder/Preview.tsx:205-221,275-289`;
  `LayoutScreen.tsx:113-131,142-152`).
- **Single mechanism.** `design/Outline.tsx` over a `StageHost`, with a row's name, icon and extra menu items given by
  the builder; `design/StageSurface.tsx` for the surface. The report builder's outline wins (menu, duplicate, focus
  after delete). The view builder's error badge and version upgrade become row extras.
- **Lines (estimate).** Removes about 300, adds about 200. **Net about −100.** Effort S. Risk low. Security path: no.
  Confidence VERIFIED.

### F5. Two field trees — KEEP APART for now
- `catalog.ts:79-111` and `field-binder/model.ts:126,216` both make a searchable tree that opens through references;
  each has its own `windowOf` at 200 rows (`catalog.ts:153`, `model.ts:258`).
- They read different things on purpose: the picker reads collection definitions; the builder reads the **source
  card** and nothing else (p11/04 R10), which lists metrics and only what this person may report on. The builder's list
  is a standing panel with drag, "in use" marks and a menu; the picker is a popover that returns one path.
- A shared row-window helper would save about 25 lines. Not worth a finding of its own. Confidence VERIFIED.

### F6. `report-versions` is a third version store — KEEP APART
- **Both sides.** Config history is `record_version` (`0003_kernel_metadata.sql:171`): written once, no foreign key,
  "history outlives the record", read through `_history`, `_diff`, `_revert` by anyone with `VIEW_SETUP`
  (`core-metadata/src/history.rs:1-8,112-116`). Record history is `data_record_version` (`0033`), the same shape for
  user collections. `report_version` (`0451`, 38 lines; `reports/versions.rs` 328; tests 241) has the opposite life: it
  is deleted with the report, cut to one row when the report changes hands (`versions.rs:85-93`), trimmed to a setting,
  erased with the workspace's records, and read by the owner alone, never by an administrator or a delegated caller.
- **The recorded reason** (p11/02 R23, p11/04 R7, §5 Q2): generic history is open to `VIEW_SETUP`, and an owner may have
  removed a name before sharing. That reason is sound. Putting these rows in `record_version` would need an owner rule
  on a generic read path and a delete path on a table designed never to delete.
- The UI differs for cause too: restoring is an undoable step in the builder, and the difference is said in words by
  the checker (`Versions.tsx:114,155`), not a field list.
- **One real copy nearby:** `builder/History.tsx` (123) repeats `config/ConfigHistory.tsx` (174) over the same
  `/_history`, `/_diff`, `/_revert` routes for `ui-views`. **DELETE** it and show `ConfigHistory` in the dialog, as
  the flow, PDF and form editors do: about −100, effort S, risk low. Confidence VERIFIED.

### F7. Chart geometry is one path — ALREADY REUSED
- **What it replaced.** `blocks/src/chart/layout.ts` (223), its test (99) and bench (34) were deleted; the pixel code
  left `Chart.tsx` and `HorizontalBars.tsx`. `kn-ui-core/crates/kn-chart` is about 1,043 product / 234 test lines:
  `geometry.rs` 625, `suggest.rs` 306, `json.rs` 156. p11/04 R32 pinned the old numbers in
  `ui/conformance/chart/geometry.json` before the move.
- **Who calls it.** The web through the WASM (`kn-ui-core-wasm/src/lib.rs:83-90`, `Chart.tsx:172`); paper
  (`core-report-files/src/chart.rs:5`); the automatic layout for `suggest` (`core-reporting/src/layout.rs:792`).
- **No second chart path on the web.** `Chart.tsx`, `Share.tsx`, `HorizontalBars.tsx` and `Patterns.tsx` are the only
  chart drawing in `kn-sdk-web` and `kn-shell`; `kn.stat` and the p2/43 blocks draw from the same model.
- **Swift.** Apple draws with Swift Charts from the same model, with no pixels (`ChartModel.swift:1-4`; R31 records
  the choice: touch and VoiceOver for free). What it repeats of the crate is small: the stack bases
  (`ChartModel.swift:180-210` beside `geometry.rs:250-295`) and the choice of a scale that fits
  (`ChartModel.swift:212-224` beside `geometry.rs:200-230`), about 60 lines. Putting each mark's two ends in the model
  would remove them; low value. KEEP as it is.
- **Not in my area but seen:** paper has its own drawer of the geometry, `core-report-files/src/chart.rs` (503), "with
  the web renderer's own choices". Geometry is shared; dashes, bar heights and ring layout are written twice. The p11/05
  reviewer should judge it.

### F8. Small things
- `report-builder/blocks.ts:31-42` keeps ten component versions by hand that the catalog already holds; a test keeps
  them in step (`blocks.test.ts`). The view builder reads `/api/components`. Acceptable while a member may not read the
  catalog; say so in the plan so nobody "fixes" it without checking the permission.
- `kn-shell/mfe/setup/src/blocks/reporting/` (788 / 440, p11/07) is a new hand-written Setup screen over permission
  rows and settings. It reuses `config/settings.ts`, `GrantMatrix` helpers and `useDiscard`, and adds its own unsaved
  store (`unsaved.ts` 53). It is one more of the bespoke Setup screens the first plan's stage 4 wanted as ordinary
  lists and forms.

## 4. What moved in `kn-shell/mfe/setup`

Across the eleven commits: 22 files, **+1,534 −1,068**, from two commits only.

- **p11/04 (`8b2d69ff2`): +119 −1,065.** The stage left for `@kn/blocks/design`: `builder/StageOverlay.tsx` 413 → 14,
  `stageDrop.ts` (94), its test (105) and `stageBox.ts` (38) moved, `builder/model.ts` lost its tree edits and undo
  (325 changed lines), `builder/edits.ts` became an adapter (207 changed). No behaviour changed (K5, R24).
- **p11/07 (`5700f045f`): +1,415 −3.** The Setup reporting screen (`blocks/reporting/`, six files), its descriptor,
  messages (+70) and compiled view (+28).

## 5. Right to keep apart

| Pair | Why |
|---|---|
| `BlockInspector.tsx` (715) and the view builder's schema-driven `Inspector.tsx` (415) | A member chooses "which data set, across, one line per"; the builder writes the paths (R22). A form generated from `propsSchema` would show paths |
| The data tab (shelves, chips, data sets, result) and anything else | New job; nothing like it existed |
| Flow canvas and the stage | A graph with positions, not a tree of slots. Share the edit session only (F2) |
| Uploaded-PDF field placement (`form-templates/PageCanvas.tsx`) and the stage | Free placement in points |
| `report-versions` and config history | F6 |
| Source card list and the field picker | F5 |
| Swift Charts and `kn-chart` | F7 |
| Problems lists | Each maps server pointers onto its own document (`problems.ts:23-40`, `flows/problems.ts`, `builder/model.ts:37-55`); the list component is a few lines |

## 6. What one shell costs now

**Plainly: the builder already shares the expensive part.** The overlay, drop logic, tree edits and undo were the
hard 1,100 lines, and they are one. What the first plan called "the editor shell" is now three small jobs:

| Step | Wins | Out | In | Effort | Risk |
|---|---|---|---|---|---|
| F2 edit session (undo, draft, save, conflict, leave) for all six | the report builder's store, made generic, in `@kn/blocks/design` | ~450 | ~250 | M | medium |
| F4 outline and stage surface for the two tree builders | the report builder's outline | ~300 | ~200 | S | low |
| F6 view builder history → `ConfigHistory` | `ConfigHistory` | ~120 | ~20 | S | low |
| F3 one filter editor (list and report) | the report builder's editor | ~380 | ~170 | M | medium |
| **Total** | | **~1,250** | **~640** | | |

Net about **−600 lines**, against the first plan's "removes 500–650, adds 300–400, avoids 800–1,200 in p11/04". The
avoided part is gone: p11/04 is built, and it avoided most of it itself.

Moving the **PDF template editor onto the stage** is a separate, larger step and a product gain more than a deletion:
it needs a `StageHost` over `document-template.v1` (as `stage.ts` is over report blocks, about 150 lines) and would
replace `documents/Canvas.tsx` (268) and part of `documents/model.ts` (326). It has no live page to lay the overlay
on (its preview is the rendered PDF), so it would use the outline and the tree edits, not the overlay. Do it only with
the plan's content-document work, not for its own sake.

**Order.** F6 and F4 first (small, no shared risk). F2 next, one editor per PR behind the same module. F3 last, with
the list's acceptance suite as the net.

## 7. What the plan should now say about p11/04

- Strike "p11/04 will add a third undo and its own layout screen": it shares both.
- Strike "hold p11/04" and "the shared shell and filter builder are made first": they were not, and the cost of doing
  it afterwards is the table in §6.
- Keep, reworded: one edit session (F2), one filter editor (F3). Add: one outline (F4), view builder history (F6),
  flow drafts at sign-out (F2).
- `report-versions` stays apart, as the first plan already said.
