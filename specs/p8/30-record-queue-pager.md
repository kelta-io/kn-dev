# P8.30 — `kn.record-pager`: work a queue, next and previous beside its list

> **Status:** 🟡 Built, in review (2026-12-22). Q1–Q5 decided on Craig's delegation (§5). The black-box cases in `acceptance/ui-runtime` are not yet run on a stack. Slice E of
> [p8/23 §9](23-record-page-work-surface.md).
> **Depends on:** [p8/28](28-record-drawer.md) (its unsaved-work guard R8 and views-mode `selectState` R4a) and, through it,
> [p8/34](34-route-list-on-core.md) (a list page turn writes the address). Independent of p8/29.
> **Security:** touches listed paths (rule 10; §7). The implementing PR waits for Craig's review.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/` (`core-views` admission), `kn-ui-core/` (model, paging, guard),
> `kn-sdk-web/`, `kn-apple/` (**includes `kn.split-view`**, R18), `kn-mcp/` (view version), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta had no split view and no queue (p2/45 header).
> **Source checked:** kn-dev `main` at `a19c5e04b`.

## 0. Evidence

"Coverage to review" is a list of records, each worked on its own page. Today the user goes back to the list between each one.

| # | Fact | Evidence |
|---|---|---|
| E1 | The master-detail case exists: a `kn.split-view` with a `kn.record-list` `selectState` writes the chosen row's id and the detail binds it; compact shows one pane with Back. | p2/45 R37–R39; `kn-ui-core/crates/kn-ui-core/src/models/split_view.rs`; `record_list.rs` `with_selection`, `"open"` arm |
| E2 | Nothing moves to the next row. No block has a single-letter shortcut. | `kn-sdk-web/packages/blocks/src`: only the split divider, menus and inputs handle keys |
| E3 | The list keeps its page's rows and `meta.page` (`number`, `size`, `total`, `totalPages`) in the node, so neighbours are known without a read, except across a page edge. Grouped rows are consecutive slices of the same row order. | `record_list.rs` `pagination_model`; `record_list_views.rs` `groups_model` |
| E4 | A list holds its collection on the realtime socket and re-reads its page when it changes, so a record that leaves the queue after a write leaves the list. | `record_list.rs` `hold_collections`, `changed` |
| E5 | **`kn.split-view` has web renderers only** (`renderers: ["web"]`), although p2/45 R40 describes `NavigationSplitView` for Apple. A tenant that requires the Apple renderer cannot publish a split view. | `kn-sdk-web/packages/blocks/src/descriptors/split-view.ts`; `core-views` `portable`; no split view under `kn-apple/Sources` |
| E6 | At compact the primary pane's nodes stay mounted in the core (only the detail slot is left out, and only with no selection), so the list keeps its rows while the detail shows. | `project.rs` (`split_view::KEY, "detail"`) |
| E7 | A new `id` restarts `kn.record-detail` and `kn.record-form`, dropping an inline edit or dirty form with no question. One controller holds every node's unsaved state. | `models/blocks.rs` `restarts`, `restarts_on`; `controller.rs` `restart_block`, `locals` |

## 1. Scope

Inventory rows: `shell.split-view` (its Apple renderer, which the row's `complete` status does not have), `shell.record-pages` (extended). No
row changes status.

A view with a list beside a record gets **Previous**, **Next**, a position ("12 of 57") and `k` and `j`. After an action removes a record from
the queue, Next goes to the one that took its place. Gate suite moved: `ui-runtime` (`record-pager` cases).

Out of scope: a pager on the default record page or one reached from a list's row link, auto-advance after an action, paging a tree, calendar,
kanban or map.

## 2. Behavior to keep

Kept: p2/45 R37–R40 (split view, `selectState`, compact Back), p2/28 (list state and URL), p8/23 R18 (re-read after an action), p8/24's
`visibleWhen`. A view with no pager behaves as today, except R14.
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
| R4 | "Next" and "previous" are the list's own order: its current view, filters, search, sort and page size, as the user sees them. The pager builds no query of its own. A collapsed group's rows are still in the order. |
| R5 | Position is `(number − 1) × size + row index + 1` and the total is `total`, both from the list's `meta.page`, shown as "N of M". With no selection, Next selects the first row and Previous is off. |
| R6 | Within a page, a step writes the neighbouring row's id to `selectionState`, with no read by the pager. |
| R7 | At the end of a page, Next turns the list to the next page (the list's own page change, so the address follows where it does for a click) and selects its first row; Previous turns back and selects the last. Both buttons are busy until the rows arrive; a failed read leaves the selection and page as they were and shows the list's error. |
| R8 | Previous is off at the first row of the first page, Next at the last row of the last page. |
| R9 | **The record left the list** (worked, reassigned, deleted, or filtered out). The pager remembers the index of the selection from the last rows that held it: Next selects the row now at that index (the one that moved up), Previous the one before it. Position shows "— of M". If the page is now past the end, it goes to the last page. An empty list disables both; the detail keeps showing the record. |
| R10 | It works in `table` and `gallery` modes. A list in `kanban` or `calendar` mode, or with `hierarchy`, has no single line: the pager draws disabled with the reason in text. |

### C. Keys

| # | Rule |
|---|---|
| R11 | `j` is Next and `k` is Previous, only while keyboard focus is inside the split view that holds the pager (or, with no split view, inside the pager), not in a text input, textarea, select or editable text, and with no modifier key. Drawers, dialogs and popovers are outside that subtree, so the keys do nothing there. The scope meets WCAG 2.1.4 (active only on focus). |
| R12 | A key press is the same event as a button press. The model names the keys (`keys: {next: "j", previous: "k"}`) so web and Apple agree; each button shows its key as a hint on a hardware keyboard and names it with `aria-keyshortcuts`. |
| R13 | After a step, focus stays where it was; a polite live region says "Record 13 of 57: <display value>". |

### D. Unsaved work

| # | Rule |
|---|---|
| R14 | p8/28's guard (its R8: what counts as unsaved, the question, its texts) also covers a change of selection that would restart a block holding unsaved input (E7): a pager step, a list row choice, and the split view's Back, with or without a pager. Discard goes on; Keep leaves the record, the page and the edit. While the only such input is an inline edit being saved, the move waits for the answer (p8/28 R8a). A step that waited, for the save or the question, goes to the row it was aimed at, wherever the page holds it now; a row that left the page gives its position. |
| R14a | The browser's Back at compact removes the split view's history entry before the core can ask. The split view's model carries `unsaved`; when true the web renderer restores its entry before sending `back`, and drops it if the pane then leaves the detail. |

### E. Working the queue

| # | Rule |
|---|---|
| R15 | A record action, inline edit or save re-reads the record, its sources and the list (p8/23 R18, E4). The selection stays on the record until the user moves; R9 covers a record that left. |
| R16 | A successful action, edit or save in a view with a pager also makes the list read its page again, so the queue never needs a reload when no realtime frame arrives. A change made elsewhere to another collection that the list's filter depends on shows at the next read. |
| R17 | **Compact.** The split view shows one pane; the pager sits in the detail pane and works (E6). Steps add no history entry: Back returns to the list, as p2/45 R39, with the last chosen row focused. |

### F. Parity

| # | Rule |
|---|---|
| R18 | `kn.split-view` gains an Apple renderer (p2/45 R37–R40, with R39's compact collapse) and `renderers: ["web", "apple"]` in this slice, so the queue exists on iPad, Mac and iPhone (E5). The panes are drawn side by side by the split view's own width, not by `NavigationSplitView`: a view's content scrolls inside the workspace's own split view, where the system control neither nests nor follows the container's width (p8/02 R37). Apple's list draws the chosen row as selected. |
| R19 | The core computes position, availability, the next selection, the page turn, the unsaved question and the key names; renderers draw two buttons and map keys. Web and the MCP view app share the web renderer; a read-only session pages freely (reads only). Apple: the two buttons are drawn where the node is (as on the web), `j`/`k` with a hardware keyboard on iPad and Mac, the buttons alone on iPhone. Watch: none. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | A list row choice or split-view Back now asks before discarding unsaved detail work (R14), where p2/45 dropped it. | yes | A queue makes the loss easy. |
| C2 | `kn.split-view` becomes drawable on Apple (R18). | yes | p2/45 R40 said so; the catalog never did (E5). |

**Built narrower than a reading of the rules (2026-12-22):**
- A selection the list has never shown in a row (a deep link, or a list the user paged away from) reads "— of M": Next takes the first row and Previous is off (R9 needs a remembered place).
- A `kn.tree`'s own `select` write into the selection does not ask (R14 names the pager, a list row and Back).
- On Apple the back gesture does not clear a compact selection; the pane's Back button does.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A pager on the record page reached from a list | Needs the list's query carried in the address and re-read; the split view already covers the queue (Q1). | design |
| Claiming or locking the next record | A queue assignment is a flow or a record action, not the pager. | design |
| Other shortcuts, a command palette | p8/27 and the palette exist for navigation. | p8/27 |

## 5. Decisions

Decided 2026-12-21 on Craig's delegation.

- **Q1.** No pager on the record page opened from a list: queues are views with a split view.
- **Q2.** No auto-advance after an action: the user presses `j` and sees the action's result first. A pager prop later, if asked.
- **Q3.** Keys `j` and `k`, fixed: conventional and scoped to focus.
- **Q4.** The unsaved question also covers a plain list click and split-view Back (R14).
- **Q6** (2026-12-27). A step waits for an inline save (p8/28 R8a) and aims at a row, not a position: the save itself may take the record out of the list.
- **Q5.** The guard is p8/28's, not a second one.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R3 | `pager_needs_one_list_with_its_state` in `core-views/src/tests.rs`; corpus cases, mirrored by `check.rs` and `check.test.ts` | unit |
| R4–R9 | `position`, `step_in_page`, `page_turn`, `ends`, `record_left_list`, `empty`, `read_failure` in new `kn-ui-core/src/models/record_pager/tests.rs`; fixture `ui/conformance/render/models/kn.record-pager.json` | unit, conformance |
| R10 | `disabled_in_unordered_modes` in `record_pager/tests.rs` | unit |
| R11–R13 | `@kn/blocks` `RecordPager.test.tsx › keys only with focus in the pane, not in inputs, announces` | unit |
| R14, R14a | `dirty_detail_asks_first` (step, row choice, back) in `models/record_pager/tests.rs`; p8/28 R8a's tests; `SplitView.test.tsx › browser back with unsaved work keeps the entry`; `acceptance/ui-runtime/tests/record-pager.spec.ts › keep leaves the edit` | unit, suite |
| R15, R16 | `record-pager.spec.ts › mark one done, it leaves the queue, Next shows the one that moved up` | Kelta Next suite |
| R17 | `record-pager.spec.ts › compact: step in the detail pane, Back to the list` | Kelta Next suite |
| R18 | `kn-apple` render fixtures of `kn.split-view` and `kn.record-pager` (`RenderSnapshotTests`); `SplitViewTests` compact collapse and keys | unit |
| R19 | fixtures replayed by `render_fixtures.rs` and `conformance.test.ts`; `@kn/mcp-view` `host.test.ts` | conformance |
| C1, C2 | covered by R14, R18 | |

## 7. Contracts, security paths, size

**Contracts (`kn-protocol`):** descriptor `kn.record-pager` 1.0.0, `kn.split-view` 1.1.0 (its renderers, generated catalogs, `renderer-web.json`,
`renderer-apple.json`, the MCP view catalog), `render-models/kn.record-pager.v1`, `unsaved` on `render-models/kn.split-view.v1`,
`view-validation.v1` (`VIEW_PAGER_LIST`), view corpus and fixtures. `view.v1` and `errors.yaml` are unchanged.

**Listed security paths touched** (`.github/security-paths.yaml`): `/kn-apple/`; `/kn-protocol/ui/mcp-view/`; `/kn-sdk-web/packages/mcp-view/`;
`/kn-mcp/crates/` and `/kn-protocol/modules/kn-mcp/` (the version bump a rebuilt view needs). Not touched: `core-authz`, `egress/`,
`read_only.rs`, `ui-core/src/host/`, `kn-shell/src/views/`.

**Size:** one PR, about 30 files and 2,000 hand-written lines (much of it the Apple split view), plus generated catalogs and bundles.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (pager, guard), `kn-sdk-web/CLAUDE.md`, `kn-apple/CLAUDE.md`, `specs/p2/45` (R40's Apple renderer built here; R38's
choice gains R14), `specs/p8/23` (§9 row E), `specs/p8/README.md` (row 30), this status line.
