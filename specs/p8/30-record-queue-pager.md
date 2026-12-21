# P8.30 — `kn.record-pager`: work a queue, next and previous beside its list

> **Status:** ⚪ Draft (2026-12-20). Written by an extractor session from a read of the code (§0); not yet reviewed, §5 holds the decisions
> for Craig. Slice E of [p8/23 §9](23-record-page-work-surface.md). Independent of p8/28 and p8/29.
> **Security:** expected to touch a listed path (rule 10): `kn-apple/` (the split view and pager renderers) and
> `kn-protocol/ui/mcp-view/catalog.json` (generated when a runtime block is added). The implementing PR waits for Craig's review.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (descriptor, render model, fixtures), `kn-core/` (`core-views` admission),
> `kn-ui-core/` (model, paging, unsaved guard), `kn-sdk-web/`, `kn-apple/` (**includes `kn.split-view`**, R18), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta had no split view and no queue (p2/45 header).
> **Source checked:** kn-dev `main` at `3113aae0e`.

## 0. Evidence

"Coverage to review" is a list of records, each worked on its own page. Today the user goes back to the list between each one.

| # | Fact | Evidence |
|---|---|---|
| E1 | The master-detail case exists: a `kn.split-view` with a `kn.record-list` `selectState` writes the chosen row's id and the detail binds it; compact shows one pane with Back. | p2/45 R37–R39; `kn-ui-core/crates/kn-ui-core/src/models/split_view.rs`; `record_list.rs` `with_selection`, `"open"` arm with `selectState` |
| E2 | Nothing moves to the next row. There are no keyboard shortcuts in the blocks or the core. | grep for key handling in `kn-sdk-web/packages/blocks/src`: only the split divider, menus and inputs |
| E3 | The list pages by `page[number]` and keeps its rows and `meta.totalCount` in the node, so the neighbours of the selection are known without a read, except across a page edge. | `models/record_list.rs` (`page`, `page[number]`) |
| E4 | A list holds its collection on the realtime socket and re-reads its page when it changes, so a record that leaves the queue after a write leaves the list. | `models/record_list.rs` (`hold_collections`; "The held collection changed") |
| E5 | **`kn.split-view` has web renderers only** (`renderers: ["web"]`), although p2/45 R40 describes `NavigationSplitView` for Apple. A tenant that requires the Apple renderer cannot publish a split view (`core-views` `required_renderers`). | `kn-shell/catalog/components.json`; `kn-core/crates/core-views/src/definition.rs:1082-1089`; no `split-view` under `kn-apple/Sources` |
| E6 | `kn.record-list` in views mode writes its page and filters to the URL, so a pager that turns a page shows in the address. | `kn-sdk-web/packages/blocks/src/list/RecordListViews.tsx:138` |
| E7 | Unsaved work is kept per node: an inline edit on a detail and a form's dirty set. Changing the selection today drops them with no question. | `models/record_detail.rs` (`editing`), `models/record_form.rs` (`dirty`). *The drop on a selection change is inferred, not tested.* |

## 1. Scope

Inventory rows: `shell.split-view` (its Apple renderer, which the row's `complete` status does not have), `shell.record-pages` (extended). No
row changes status.

A view with a list beside a record gets **Previous**, **Next**, a position ("12 of 57") and `k` and `j`. After an action removes a record from
the queue, Next goes to the one that took its place. Gate suite moved: `ui-runtime` (`record-pager` cases).

Out of scope: a pager on the default record page or one reached from a list's row link (§5 Q1), auto-advance after an action (§5 Q2), paging a
tree, calendar, kanban or map.

## 2. Behavior to keep

Kept: p2/45 R37–R40 (split view, `selectState`, compact Back), p2/28 (list state and URL), p8/23 R18 (re-read after an action), p8/24's
`visibleWhen`. A view with no pager behaves as today.
Overlap: p8/26 refuses a list that is both `selectable` and has `selectState` (`selectableWithSelectState`), so a queue list has no bulk selection.

### A. The block

| # | Rule |
|---|---|
| R1 | New runtime block `kn.record-pager` 1.0.0, placements `view`, renderers `web` and `apple`. One prop, `selectionState` (required, `x-kn-state: string`): the entry the list and the detail already share. |
| R2 | Publish refuses (`VIEW_PAGER_LIST`) a pager when the view does not have exactly one `kn.record-list` whose `selectState` is that entry. No node ids are named: the state entry joins them, as for a split view (p2/45 C6). |
| R3 | It draws **Previous**, the position and **Next**. It is usually in the split view's `detail` slot; it works anywhere in the view. |

### B. The order is the list's

| # | Rule |
|---|---|
| R4 | "Next" and "previous" are the list's own order: its current view, filters, search, sort and page size, as the user sees them. The pager builds no query of its own. |
| R5 | Position is `(page − 1) × size + row index + 1` and the total is the list's `meta.totalCount`, shown as "N of M". With no selection, Next selects the first row and Previous is off. |
| R6 | Within a page, a step writes the neighbouring row's id to `selectionState`, with no read by the pager. |
| R7 | At the end of a page, Next turns the list to the next page and selects its first row; Previous turns back and selects the last. Both buttons are busy until the rows arrive; a failed read leaves the selection and page as they were and shows the list's error. |
| R8 | Previous is off at the first row of the first page, Next at the last row of the last page. |
| R9 | **The record left the list** (worked, reassigned, deleted, or filtered out). The pager keeps the last index it saw: Next selects the row now at that index (the one that moved up), Previous the one before it. Position shows "— of M". If the page is now past the end, it goes to the last page. An empty list disables both and shows the split view's empty title. |
| R10 | It works in `table` and `gallery` modes. In `kanban`, `calendar`, `tree` or a `hierarchy` list, whose order is not one line, it draws disabled with the reason in text. |

### C. Keys

| # | Rule |
|---|---|
| R11 | `j` is Next and `k` is Previous, only while keyboard focus is inside the split view that holds the pager (or, with no split view, inside the pager) and not in a text input, textarea, select, editable text or an open dialog or drawer, and with no modifier key. The scope meets WCAG 2.1.4 (a single-character shortcut active only on focus). |
| R12 | A key press is the same event as a button press. The model names the keys (`keys: {next: "j", previous: "k"}`) so web and Apple agree; each button shows its key as a hint on a hardware keyboard and names it with `aria-keyshortcuts`. |
| R13 | After a step, focus stays where it was; a polite live region says "Record 13 of 57: <display value>". |

### D. Unsaved work

| # | Rule |
|---|---|
| R14 | A step, or a list row choice, while the detail holds an unsaved inline edit or a dirty form asks "Discard unsaved changes?" (`confirm`). Cancel keeps the record and the edit. The question is the core's, so every renderer asks it. |

### E. Working the queue

| # | Rule |
|---|---|
| R15 | A record action, inline edit or save re-reads the record, its sources and the list (p8/23 R18, E4). The selection stays on the record until the user moves; R9 covers a record that left. |
| R16 | Where the realtime socket cannot deliver a change (E4), a successful action or save in the view asks the list to re-read its current page, so the queue never needs a reload. |
| R17 | **Compact.** The split view shows one pane; the pager sits in the detail pane and works, since the list's rows stay in the core. Steps add no history entry: Back returns to the list, as p2/45 R39, with the last chosen row focused. |

### F. Parity

| # | Rule |
|---|---|
| R18 | `kn.split-view` gains an Apple renderer (p2/45 R40's `NavigationSplitView`, with R39's compact collapse) and `renderers: ["web", "apple"]` in this slice, so the queue exists on iPad, Mac and iPhone (E5). |
| R19 | The core computes position, availability, the next selection, the page turn, the unsaved question and the key names; renderers draw two buttons and map keys. Web and the MCP view app share the web renderer; a read-only session pages freely (reads only). Apple: toolbar buttons with keyboard shortcuts on iPad and Mac, toolbar buttons alone on iPhone. Watch: none. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | A list row choice now asks before discarding unsaved detail work (R14), where p2/45 dropped it. | yes | A queue makes the loss easy. |
| C2 | `kn.split-view` becomes drawable on Apple (R18). | yes | p2/45 R40 said so; the catalog never did (E5). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A pager on the record page reached from a list | Needs the list's query carried in the address and re-read; the split view already covers the queue (Q1). | design |
| Claiming or locking the next record | A queue assignment is a flow or a record action, not the pager. | design |
| Other shortcuts, a command palette | p8/27 and the palette exist for navigation. | p8/27 |

## 5. Decisions needed

- **Q1. Should the record page opened from a list also page?** Recommend no: queues are views with a split view. A seeded "queue" template for the view builder (p8/23 §9 I) then makes one in two steps. Yes would add the list's `filter`, `sort` and `view` to the record URL, a second read on the record page, and a rule for a queue that changed meanwhile.
- **Q2. Advance automatically after an action that removes the record?** Recommend no: the user presses `j`. Auto-advance hides the result of the action; add it later as a pager prop if asked.
- **Q3. Keys `j` and `k`, fixed?** Recommend fixed (R11): they are conventional and scoped to focus, so no per-user setting is needed.
- **Q4. The unsaved question also on a plain list click (R14)?** Recommend yes.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `core-views::record::tests::pager_needs_one_list_with_its_state`; corpus cases, mirrored by `check.rs` and `check.ts` | unit |
| R4–R9 | `kn-ui-core models::record_pager::tests::{position, step_in_page, page_turn, ends, record_left_list, empty, read_failure}`; fixture `render/models/kn.record-pager.json` | unit, conformance |
| R10 | `record_pager::tests::disabled_in_unordered_modes` | unit |
| R11–R13 | `@kn/blocks` `RecordPager.test.tsx › keys only with focus in the pane, not in inputs, announces` | unit |
| R14 | `record_pager::tests::dirty_detail_asks_first`; `acceptance/ui-runtime/tests/record-pager.spec.ts › cancel keeps the edit` | unit, suite |
| R15, R16 | `record-pager.spec.ts › mark one done, it leaves the queue, Next shows the one that moved up` | Kelta Next suite |
| R17 | `record-pager.spec.ts › compact: step in the detail pane, Back to the list` | Kelta Next suite |
| R18 | `kn-apple` fixture replay for `kn.split-view` and `kn.record-pager`; `KeltaKitTests` compact collapse | unit |
| R19 | fixtures replayed by `render_fixtures.rs` and `conformance.test.ts`; `@kn/mcp-view` `host.test.ts` | conformance |
| C1, C2 | covered by R14, R18 | |

## 7. Contracts touched

`kn-protocol`: descriptor `kn.record-pager` 1.0.0, `kn.split-view` renderers (generated catalog, `renderer-web.json`, the MCP view catalog),
`ui/render-models/kn.record-pager.v1`, view corpus and fixtures. `view.v1` is unchanged. `errors.yaml` gains nothing: `VIEW_PAGER_LIST` is a
`meta.diagnostic` of `VIEW_INVALID`.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (pager, unsaved guard), `kn-sdk-web/CLAUDE.md`, `kn-apple/CLAUDE.md`, `specs/p2/45` (R40's Apple renderer built here;
R38's choice gains R14), `specs/p8/23` (§9 row E), `specs/p8/README.md` (row 30), this status line.

## 9. Not verified

- E7's loss on a selection change, and whether one node can see another's unsaved state (R14); if not, the guard keeps a per-view "dirty" mark.
- Row order in a grouped table (group by): the pager follows the model's row order, unchecked for grouped rows.
- That a `kn.record-detail` bound by `{"$state": …}` drops its `editing` state on a new id.
- That E4's realtime re-read covers a fixed filter on a related field; R16 covers a missing frame but not a filter on another collection.
- That the core's primary pane nodes keep their rows at compact (`split_view.rs` skips only the detail).
