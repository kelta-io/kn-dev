# P8.36 — Workbench: a sidebar frame, a split list, and calmer home, form and setup screens

> **Status:** 🟡 Built, in review. PR 1 (2026-12-26): parts A and B (R1–R20, C1, C5, C6). PR 2 (2026-12-27): parts C, D, E and F (R21–R47, C2, C3, C4, C7); §9 has what the build settled and measured. §5 answered by Craig, each as recommended.
> **Security slice:** PR 2 touches listed paths, and PR 1 does if it extends `@kn/shell-api` (§7). Such a PR waits for Craig's review (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-shell/` (app frame, setup screens), `kn-core/` (settings, seeded views, list-view
> mode, picklist sort), `kn-protocol/`, `kn-ui-core/`, `kn-sdk-web/`, `kn-apple/`, `kn-mcp/` (view version), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none. Today's Kelta has none of these screens to keep (CLAUDE.md rule 2, "same jobs, best design").
> **Design:** the Workbench canvas (Home, Queue, List, Form, Record, Setup, Fields; light and dark), private to Craig until shared.
> **Source checked:** kn-dev `main` at `4e480458b`, 2026-12-26. Read only; nothing was run.
> **Depends on:** ops/ui-ledger (the design system this builds on), p2/22, p2/28, p2/41, p2/43, p2/45, p8/23, p8/28, p8/30, p8/32, p8/34 (all built).

"Spec pN/NN" names another slice, and its terms are used as defined there.

## 0. Why, and what is already there

The canvas is a direction, not a second design system. Most of what it draws is already built by Ledger and p8/23–35. This slice is
the difference.

| # | On the canvas | On `main` today | Verdict |
|---|---|---|---|
| E1 | The menu is always visible, at the left, with icons and counts. | The app menu is behind one **Views** button in the top bar; the button shows the sum of the counts (`kn-shell/src/chrome/AppChrome.tsx`). `MenuItems` already draws a `sidebar` layout. | Gap: the frame (A) |
| E2 | In setup, the sidebar shows the setup pages. | Built for wide windows. Below the `lg` width the sidebar is hidden, and its menu button shows only on the flow designer and layout editor (`mfe/setup/src/chrome/blocks.tsx` `SetupFrame`; `flow-designer.css`). All category groups start open. | Gap: narrow, and one open group (B) |
| E3 | A list beside the chosen record, with next and previous. | The parts exist (`kn.split-view`, `selectState`, `kn.record-pager`, the work-queue template), but only in a view an admin builds. A collection's own list has Table, Board, Calendar and Gallery. | Gap: a list mode (C) |
| E4 | Groups and stages in process order. | A group's rows follow the field's sort, and a `PICKLIST` sorts by machine value (p2/15). A chart keeps source order, and `_aggregate` orders groups by count (`core-query/src/aggregate.rs`). | Gap: order (D) |
| E5 | Charts say "In review", not `in_review`. | **Bug.** p2/43 R12 says a picklist key shows its option label. The core labels time buckets only; its own header says picklist, reference, boolean and null keys "are not labelled here" (`kn-ui-core/src/normalize.rs`). | Fix (D) |
| E6 | Numbers in one open row, each with a line of context. | `kn.stat` always draws a bordered tile, with a comparison as its only second line. | Gap: two props (D) |
| E7 | Horizontal bars with the label beside each bar. | `kn.chart` draws vertical bars only. | Gap: one prop (D) |
| E8 | An approval strip over the record: who asked, why, Reject, Approve. | A "Pending approval" badge; Approve and Reject are entries of the record's actions, and each opens a dialog (p3/12 C2, C3). | Gap: the strip (C) |
| E9 | A form with a side summary and live totals. | Live derived values (p8/16) and draft line totals (p8/32 R8) exist, inside the form's column. No side column. | Gap: the summary (E) |
| E10 | The form warns that saving will need approval. | Not possible: the condition is on `approval-processes`, readable only with `MANAGE_APPROVALS` (p3/11 C1), and saving a record never submits it (p3/11 C3). | Not in this slice (§4, Q5) |
| E11 | Filters, chips, saved views, columns, density, selection and a bulk bar. | Built (p2/28, p8/26, p8/34). | Nothing to do |
| E12 | Record page: status, key fields, stage path, tabs with counts, side column. | Built (ops/ui-ledger R22–R24, p8/23). | Nothing to do beyond E8 |
| E13 | Setup home: every page as a plain link. | Cards per category with descriptions, group tabs, and two counts above. | Gap: layout (B) |
| E14 | Fields: the list at the left, the chosen field's editor at the right; drag to reorder. | A table; Add and Edit open `FieldDialog`. `fieldOrder` is stored and read, and nothing in the screen changes it. | Gap (B) |
| E15 | The canvas's own typeface and a bluer primary. | Ledger: system fonts, `primary #3554d1` light and `#8fa2ff` dark, approved 2026-12-03. | Ledger stays (Q2) |

## 1. Scope

Inventory rows: `shell.end-user-shell`, `shell.setup-hub`, `shell.list-view-modes`, `core.ui-meta.list-views`, `shell.split-view`,
`shell.record-pages`, `shell.chart`, `shell.stat`. All stay `complete`, each with a line for this slice. No new row.

A member sees the whole menu at the left of every page, works a list without leaving it, and reads charts in the words and order of their
process. An admin moves between setup pages at any window width and edits fields without a dialog over the list.

Five parts: **A** the app frame, **B** the setup screens, **C** the split list mode and the approval strip, **D** home blocks (stat, chart,
order), **E** the form summary. Two PRs (§7). Gate suites moved: `ui-runtime`, `ui`, `automation` (`approvals-ui`), `api` (list views,
sort). Update the gate lists' case counts.

**Existing tenant views do not change by themselves.** Parts A, B, C and the label and order fixes of D reach every tenant at once. The new
looks of a stat, a chart or a form are props an admin sets.

## 2. Behavior to keep

Kept: ops/ui-ledger R1–R20 and R22–R25 (tokens, type, components, record and list pages); p2/22's menus, regions, counts, last resort and
lockout guard; p2/41's setup chrome as a view with its fallback frame; p2/28 and p8/34 (a list's state is in the address); p8/26
(selection); p8/30 (pager, keys, unsaved work); p3/12 (who may decide, and every refusal).

### A. The app frame

| # | Rule |
|---|---|
| R1 | At a window width of 1024 px and more, the app chrome is a sidebar 232 px wide at the inline start and the page beside it. There is no top bar. Top to bottom the sidebar holds: the brand (p2/23 R11) and, with more than one menu, the app switcher; the search button with its shortcut; **New** (p8/27 R11); the active `app` menu; the `shell.header` slot; the `bar` region's links (p8/27 R14); the user menu, labelled with the caller's name. |
| R2 | The menu is p2/22's `MenuItems` in its `sidebar` layout: icon, label, count badge, the current item marked with `aria-current="page"` and Ledger's `primary` 8% fill. A group is a disclosure button, open by default. An item with no icon draws none, and labels in one list still align. Only the menu scrolls; the parts above and below it stay in view. |
| R3 | The **Views** button, its popover and the summed badge are removed. Each link's own count shows (`nav-count-<key>`), so p3/12 C10's rules apply unchanged: `ui.menus.max-counts` limits the badges, one read per link, no timer. |
| R4 | The user can collapse the sidebar to a 56 px rail: icons only, each named by its label and a tooltip; an item with no icon shows the first letter of its label; a count shows as a dot whose number is in the accessible name; a group opens its links in a popover. The choice is the own setting `ui.nav.collapsed` (R7) and follows the user. |
| R5 | Below 1024 px a 56 px top bar holds a menu button, the brand, search, the `bar` links and the user menu. The menu button opens the same sidebar as a modal panel from the inline start: named, focus trapped, closed by `Escape`, a press outside or a choice, with focus back on the button. New, the switcher and the header slot are in the panel. |
| R6 | One frame for area `app` and area `portal`. The landmarks stay: "Skip to content", "Skip to navigation" (`#main-navigation`), one `nav` named `shell.nav.objects`, one `main`. DOM and focus order are sidebar, then page. A sticky table header or panel inside the page measures from the top of the window at 1024 px and more, and from under the top bar below it. |
| R7 | New setting `ui.nav.collapsed`: boolean, default `false`, scopes `profile` and `user`, exposure `client`, `userEditable`. The first paint uses the boot settings, so the frame does not jump. |
| R8 | The hierarchy frame (`HierarchyFrame`, a home route with a tree) keeps its tree beside the page, inside the page area. At widths where the tree and the page would not both fit, it stacks as today. |
| R9 | Every color, radius and height comes from tokens and density. The sidebar's background is `bg` and the page's is `surface`, in both modes; a tenant theme changes both. No new token. |
| R10 | Banners (impersonation, safe mode) stay above the whole frame, full width, and the frame starts under them. |

### B. Setup

| # | Rule |
|---|---|
| R11 | Setup uses the same frame: `kn.setup-frame` 1.1.0 draws its `sidebar` slot as R1–R5 draw the app's, from the same component. The seeded view `core.chrome.setup` moves the brand, **Back to app**, search and the user menu to the sidebar, and keeps the breadcrumb above the page. The slot `header` stays; empty, it draws nothing. A tenant's own edit of the view is kept (p2/41's upgrade table) and still renders. |
| R12 | In the setup menu, only the group holding the current page is open; the user can open others, and the choice lasts for the page session. On the setup home all are closed. `kn.setup-menu` gains `openGroups`: `all` (default, today's) or `current`; the seeded view sets `current`. |
| R13 | Below 1024 px every setup page has the menu button of R5. The flow designer and layout editor, which hide the sidebar at every width, use the same button and panel, and their CSS exception is deleted. |
| R14 | `kn.setup-directory` 1.1.0 gains `layout`: `cards` (default, today's) or `links`. With `links`: the search box, pinned and recent as one line of links each, then the categories as columns that fill the width, each a heading and its pages as plain links in `sortOrder`. No card, no description, no group tabs. The seeded `core.setup` view sets `links` and drops `kn.setup-stats`. |
| R15 | Search still matches a page's description, and then shows that description under the link, so the reason for the match is visible. Pinning stays: the pin button of a link shows on hover and on focus, and always on a touch device. |
| R16 | **Fields.** At 1024 px and more, `kn.field-list-editor` shows the fields at the start and an editor panel at the end. Choosing a field or **Add field** fills the panel with today's `FieldDialog` form: the same inputs, checks, privileged confirmation and server errors at their inputs. Nothing chosen shows one line of help. A list too narrow for every column drops **Required**, then **Type**, which the panel shows. Below 1024 px the form opens in the dialog, as today. The collection wizard's draft mode keeps the dialog. |
| R17 | Leaving a changed field (another field, Add, another tab) asks p8/28 R8's discard question. A successful save keeps the field chosen and shows the stored values. A delete closes the panel. |
| R18 | The address holds the chosen field as `?field=<name>`. An unknown name, or an audit field, is ignored. |
| R19 | **Reorder.** Each non-audit field has a move handle: drag, or `Space` then the arrow keys, `Space` to drop, `Escape` to cancel, announced in a live region. A drop writes `fieldOrder` with one `PATCH /api/fields/{id}` for each field whose position changed, one after another, and reads the list again. When a write is refused, the ones before it are written back, the rows go back and the server's message shows. (Not one `POST /api/operations`: that route refuses `fields` with `403`, since a `fields` write can change what the caller may do, p10/02 → Built.) A caller who may not change fields sees no handle. The order is the one forms and generated pages already use. |
| R20 | `core.collections.detail` shows one tab row: **Fields**, **Rules**, **Record page**, **Record form**. The last two are links to today's routes (the builder's start, p2/35), drawn as links in the row and not as `role="tab"`. The two buttons they replace go. |

### C. The split list and the approval strip

| # | Rule |
|---|---|
| R21 | `split` is a fifth list mode, for every collection: in `list-views.mode`, `ui.list.mode-choices`, the address (`mode=split`) and the mode menu, after Table. It needs no field. Every rule of p2/28 about a mode applies (a view's own mode, the user's choice for a view). |
| R22 | The core composes it; no view is stored. The list becomes the primary pane and the chosen record the detail pane of a `kn.split-view` (p2/45 R37–R40), as p8/28 R15 composes `$drawer`: the nodes `$split`, `$split-pager`, `$split-header`, `$split-stage` and `$split-record` are outside the view id grammar. The user's pane width is stored as any split view's. |
| R23 | **Rows** have two lines: the display value with the stage field's badge at the end, then up to three more fields. `modeConfig.split.lineFields` names them (at most 3; checked as a view's `columns` are); without it, the first visible columns that are neither the display nor the stage field. |
| R24 | View picker, search, filters, chips, sort, group by, totals and the pager of pages work as in Table. The column chooser and density are not offered. Group headers show the label and the true count (p2/28 C5), and collapse. |
| R25 | **The detail pane** is the collection's generated record page (`record_view::default_record_view`) without its side column, under a bar with Previous, Next and the position (p8/30) and **Open full page**. It obeys the same permissions, locks and record actions as the record page. A collection with an assigned `detail.page` view shows the generated page here and its own page through **Open full page** (Q3). |
| R26 | The chosen record is in the address as `row=<id>`, written through p8/34's `routeQuery` with the list's other parameters (replace, not push). An address with an id the caller cannot read shows the detail's not-found state. With no `row`, nothing is chosen and nothing is read, at every width. |
| R27 | `kn.record-list` admits `mode: split` on the route list and on a `views: true` list that is not itself in a split view, drawer or dialog and has no `selectState`; there the mode is not offered, and a stored choice of it draws Table. |
| R28 | Split mode has no row checkboxes and no bulk bar: p8/26 R1 gives them to Table only. Changing to Split clears a selection. |
| R29 | Unsaved work in the detail asks before the record changes, by every way the user can change it, a mode change included (p8/30 R14). |
| R30 | A record that leaves the list after an action stays shown until the user moves on, and Next takes the one in its place (p8/30 R9). Nothing advances by itself. |
| R31 | **Approval strip.** While `meta.approval.pending` is set, `kn.record-detail` draws a strip under its header in place of the badge: "Waiting for approval", the step, who asked and when, and the submit comment. The core reads the request (`GET /api/approval-requests/{id}`, `pending.request`) for the comment and time; a refused read shows the strip without them. |
| R32 | When `pending.assignment` is set, the strip has **Reject** and **Approve**; otherwise it has the caller's Recall or Cancel, if any. They are p3/12 C2's actions, with their dialogs, comment and refusals, and they leave the actions menu while the strip shows them. The strip decides nothing itself. A host with no such action (Apple today) draws the strip with no buttons. |
| R33 | A decision is final (p3/11 C6: a decided assignment is `409 APPROVAL_NOT_PENDING`). There is no Undo; the dialog's button names the decision, and the toast says what was recorded. |

### D. Home blocks and order

| # | Rule |
|---|---|
| R34 | `kn.stat` 1.5.0 gains `variant`: `tile` (default, today's) or `plain` (no border, background or padding), and `caption` (text or `$message` with `values`), one line under the value. With a `compare`, the delta comes first and the caption after it. The accessible name reads label, value, delta, caption. |
| R35 | `plain` stats in a `kn.grid` read as one row: a 1 px `border` line separates neighbours and never starts or ends a line of the grid. |
| R36 | `kn.stat` gains `route` and `params`, as a card has (p2/44 R20): the label is the one link. A route the caller may not open draws no link. |
| R37 | **Key labels (the bug of E5).** p2/43 R12 holds in `kn-ui-core` for `aggregate` sources: picklist keys get their option label, reference keys the target's display value (one list read per reference field, as R12 says), booleans and null their copy. An unknown or inactive option shows its stored label, or else its value. The labels are at `["label", <field>]`, so a view that already names that path is fixed with no edit. |
| R38 | **A chart with no `xLabel` or `seriesLabel`** whose `x` or `seriesBy` is `["key", <field>]` uses `["label", <field>]` when the group has it. The drill-through still writes the raw key (p2/43 R20). |
| R39 | `kn.chart` 1.3.0 gains `orientation`: `vertical` (default) or `horizontal`, for `kind: bar` only (`VIEW_PROP_INVALID` otherwise). Horizontal bars have their label at the start and their value at the end of the bar, and no value axis. A label is never cut without its full text in a tooltip and the data table. |
| R40 | `kn.chart` gains `xOrder`: `source` (default) or `options`. With `options`, x values follow the picklist's option order, then unknown values, then null. On a field that is not a picklist it changes nothing. `maxPoints` cuts after ordering. |
| R41 | **A `PICKLIST` field sorts by its option order** wherever `sort` or `groupBy` orders records: by the option's position, then values outside the options by value, then null as today. Ascending is first option first. So a list's groups follow the process across pages. `MULTI_PICKLIST` still cannot be sorted. A dependent or global picklist uses its own list's order. |

### E. The form summary

| # | Rule |
|---|---|
| R42 | `kn.record-form` 1.7.0 gains `summaryFields` (at most 8 field names of the collection, no repeats) and a slot `rail` (any block). With either, the form has a side column at the expanded size class: the summary card, then the rail. At medium and compact both go under the fields, before Save and Cancel. |
| R43 | The summary card shows each field's label and **live** value, formatted as on the record page: typed values, live derived values (p8/16) and starting values. Under them it repeats each draft grid's totals (p8/32 R8). A field the caller cannot read, or that does not apply (p8/13), is left out. A value that only the server can know (a rollup, an auto-number) shows "Set when saved" on a create. It updates in the same frame as the form and is not a live region. |
| R44 | A block in `rail` may use `visibleWhen` over the form's live values (p8/24 R8). That is how an author warns before saving today: an alert with a condition. |
| R45 | Save and Cancel stay in view at the bottom of the window while the form is longer than it, at every width, and never cover the focused input (WCAG 2.4.11). |
| R46 | A collection's `keyFields` do **not** fill the summary by themselves: a generated form looks as it does today until an admin sets `summaryFields` in a `form.page` view or on the route's params. |

### F. Parity

| # | Rule |
|---|---|
| R47 | The core owns the split composition, its rows and address, the strip's text and order, chart order and labels, and the summary's values. Renderers draw them. Web and Apple draw C, D and E. On Apple the frame (A) stays the system's own sidebar and tab bar, and setup (B) does not exist. The MCP view app draws D, and C read-only (p8/10 R14): its read-only lists draw their own table (p8/17 R17), and a detail's strip has no buttons. The watch draws `caption`. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | The sidebar replaces Ledger R21's top app bar and p3/12's Views button, for every tenant and area, with no setting to go back. | yes | E1: one press less for every page change, and each count beside its link. One frame to maintain, as Ledger C3 decided for looks (Q1). |
| C2 | `split` joins the list modes, so "work a list" needs no view. The work-queue template stays, for a queue with its own layout. | yes | E3 |
| C3 | Sorting a `PICKLIST` follows option order; it was the machine value's (amends p2/15). | yes, on every API client | E4. Nobody sorts a status by the spelling of its key. |
| C4 | Charts label picklist, reference, boolean and null keys, also where a view named no `xLabel`. | yes | E5: p2/43 R12 was approved and is not built in the core. |
| C5 | The setup home loses cards, descriptions, group tabs and the two counts, in the seeded view only. | yes | E13: about 50 pages scan faster as names; the description shows when search needs it. |
| C6 | Field editing is a panel, not a dialog, on wide windows. | yes | E14: the list stays readable while editing. |
| C7 | The approval strip replaces the badge, and its actions leave the menu while it shows. | yes | E8 |

## 4. Not in this slice

| What | Why |
|---|---|
| Ledger's colors, fonts, type scale and radii | Approved 2026-12-03; the canvas's differ only because a drawing needs some (Q2). |
| "This will need approval" computed by the platform, and "Save and submit" | The condition is not readable by the caller (E10). It needs a server answer that reveals no condition: its own slice (Q5). |
| Undo of a decision | A decision may already have written fields and started the next step (p3/11 C7). |
| Gray bars for closed stages | A chart colors series, not single bars, and "closed" is not something an option says today. |
| Grouping by a computed value (the canvas's "Next step") | Group by a stored field: a picklist, or a derived field (p8/16). |
| A record's inline edit, tabs or side column redrawn | Built (E12). |
| Drag of the whole sidebar's width; pinned sidebar sections | No job asked for them. |
| Android | No renderer yet. |

## 5. Decisions

Decided by Craig, 2026-12-26: all six as recommended.

- **Q1. The sidebar replaces the top bar for everyone.** No placement setting: it would mean building, testing and theming two frames for
  good. The user can still collapse it (R4).
- **Q2. Ledger's colors and system fonts stay.** A tenant theme overrides them, and a web font needs a content-security-policy change in
  kn-edge. This slice changes layout only.
- **Q3. In the split list, a collection with its own record page shows the generated page**, with **Open full page** one press away (R25).
  Drawing the tenant's page in the pane needs one view inside another's session, which the core cannot do.
- **Q4. Every picklist sorts by option order, always (R41).** Order only when grouping would give one list two orders. The cost: the
  database can no longer use an index for that sort, so the implementer measures it first (§7).
- **Q5. The approval warning before saving is its own slice, after this one.** Until then an author adds an alert with `visibleWhen` (R44),
  which repeats the condition by hand.
- **Q6. Two PRs,** against the usual "one slice, one PR". Parts A and B are TypeScript in `kn-shell`; C, D and E rebuild the core WASM, the
  MCP view and Apple. They share almost no files, and the frame can be reviewed on its own.

## 6. Test map

New Kelta Next suites: `acceptance/ui-runtime/tests/app-frame.spec.ts` (frame) and `split-list.spec.ts` (split). "Fixture" is under
`kn-protocol/ui/conformance/render/models/`, replayed by the core, web and Apple.

| Rule | Test | Where |
|---|---|---|
| R1, R3, C1 | `app-frame.spec.ts › the menu is on the page with each link's count, and there is no Views button`; `approvals-ui.spec.ts › the menu counts what waits on me and follows it live` (rewritten); `menus.spec.ts` and `ui/support/pages.ts` helpers lose the popover step | suite |
| R2 | `kn-shell` `chrome/MenuItems.test.tsx › sidebar marks the current item and aligns items without an icon` | unit |
| R4, R7 | `app-frame.spec.ts › a collapsed sidebar follows the user to a new session`; `chrome/Sidebar.test.tsx › the rail names every item and says its count`; kn-core setting-definition snapshot | suite, unit |
| R5 | `app-frame.spec.ts › at 800 px the menu opens as a panel, traps focus and returns it` | suite |
| R6 | `ui/tests/shell/a11y.spec.ts` (axe, light and dark, wide, rail and narrow); `app-frame.spec.ts › a portal page has the same frame`; `› a sticky header sits at the top of the window` | suite |
| R8 | `ui/tests/tree/hierarchy-views.spec.ts › seeded hierarchy view: presets, scoped list, home tree` (the tree beside the page is checked in it) | suite |
| R9 | `themes.spec.ts › a tenant theme colors the sidebar`; `scripts/ui_portability.py` source guard | suite, CI guard |
| R10 | `chrome/ImpersonationBanner.test.tsx › sits above the frame` | unit |
| R11, R13 | `ui/tests/shell/setup-mfe.spec.ts › setup draws its menu in the sidebar`, `› at 800 px every setup page opens its menu, the flow designer included`; `mfe/setup` `host.test.tsx › an edited chrome view with a header still renders` | suite, unit |
| R12 | `mfe/setup` `chrome/blocks.test.tsx › only the current group is open` | unit |
| R14, R15, C5 | `ui/tests/shell/setup-hub.spec.ts › every page is a link under its category`, `› a description match shows the description`; `hub.test.tsx › the cards layout is unchanged` | suite, unit |
| R16–R18, C6 | `ui/tests/admin/collection-fields.spec.ts › editing beside the list`, `› a changed field asks before leaving`, `› the address opens a field`, `› below 1024 px the dialog opens`; `FieldListEditor.test.tsx › a server error lands on its input in the panel` | suite, unit |
| R19 | `collection-fields.spec.ts › reorder by keyboard changes the form's order`; `FieldListEditor.test.tsx › a refused reorder restores the rows` | suite, unit |
| R20 | `collection-fields.spec.ts › record page and record form are links in the tab row` | suite |
| R21, C2 | `api/tests/list-views.spec.ts › split is a mode and needs no field`; kn-core `list_views::tests::split_needs_no_field`; `split-list.spec.ts › the choice is kept for the view` | suite, unit |
| R22, R23 | kn-ui-core `record_list_views` tests `split_composes_list_and_record`, `split_line_fields`; kn-core `list_views::tests::line_fields_are_checked`; fixture `kn.record-list.split.json` | unit, conformance |
| R24 | `split-list.spec.ts › filter, group and page inside the split` | suite |
| R25 | `split-list.spec.ts › the pane shows the record's actions and opens the full page`, `› a collection with its own page shows the generated one` | suite |
| R26 | `split-list.spec.ts › a link opens the list with its record`, `› an unreadable id shows not found`; fixture `kn.record-list.split-route.json` | suite, conformance |
| R27 | kn-ui-core `split_is_not_offered_inside_a_split_or_drawer` | unit |
| R28 | kn-ui-core `split_has_no_selection_column` | unit |
| R29, R30 | `split-list.spec.ts › unsaved work asks before the next record and before a mode change`, `› a valid edit is saved and Next goes on`, `› a record that leaves the list stays until Next` | suite |
| R31–R33, C7 | `approvals-ui.spec.ts › the strip shows who asked and why, and approves` (rewrites the badge case), `› a reader sees the strip with no buttons`; fixture `kn.record-detail.approval-strip.json`; `actions.test.tsx › a strip action is not in the menu too` | suite, conformance, unit |
| R34–R36 | `Stat.test.tsx › plain has a caption and no frame`, `› the label is the one link`; fixture `kn.stat.caption.json`; browser baseline of a stat row | unit, conformance |
| R37, R38, C4 | kn-ui-core `normalize::tests::labels_picklist_reference_boolean_and_null`; `charts.spec.ts › bars show option labels and a choice still writes the key` | unit, suite |
| R39, R40 | kn-ui-core `chart::tests::horizontal_layout`, `::options_order`; `check.rs` and `check.test.ts` corpus case `chart-horizontal-line`; fixture `kn.chart.horizontal.json` | unit, conformance |
| R41, C3 | `api/tests/picklists.spec.ts › a picklist sorts by option order, then unknown values, then null`; kn-core `core_query::sql` test `picklist_sorts_by_position`; `list-views.spec.ts › groups follow the option order across pages` | suite, unit |
| R42, R43 | fixture `kn.record-form.summary.json`; `ui/tests/end-user/derived-values.spec.ts › the summary follows the form`; `nested-create.spec.ts › the summary repeats the line totals` | conformance, suite |
| R44 | `ui/tests/end-user/conditional-fields.spec.ts › an alert in the rail follows a live value` | suite |
| R45 | `ui/tests/end-user/record-crud.spec.ts › Save stays in view and never covers the focused input` | suite |
| R46 | kn-ui-core `record_view` test `generated_form_has_no_summary` | unit |
| R47 | `render_fixtures.rs`, `conformance.test.ts`, `kn-apple` `RenderFixtureTests` and `WorkbenchViewsTests`; `@kn/mcp-view` `host.test.ts` | conformance |

## 7. Contracts, security paths, order, size

**Contracts (`kn-protocol`):** `list-views` `mode` and `list-view-modes.v1` (`split.lineFields`) with their generated copies; render models
`kn.record-list.v1` (mode, split rows), `kn.record-detail.v1` (strip), `kn.chart.v1`, `kn.stat.v1`, `kn.record-form.v1` (summary); catalogs and the MCP view
catalog; the view corpus; the records API's text on picklist sort. No new route, permission or event.

**Settings (`kn-core`):** `ui.nav.collapsed` (new); `split` in `ui.list.mode-choices`.

**Catalog versions:** `kn.stat` 1.5.0, `kn.chart` 1.3.0, `kn.record-form` 1.7.0, `kn.record-pager` 1.1.0 (Open full page), `kn.list-mode-picker` 1.1.0, the next minor of `kn.record-list` and `kn.record-detail`; `kn.setup-frame`,
`kn.setup-menu`, `kn.setup-directory` and `kn.field-list-editor` 1.1.0.

**Listed security paths touched** (`.github/security-paths.yaml`). PR 1: `/kn-sdk-web/packages/shell-api/`, when the shell lends its sidebar to the
setup bundle through it. PR 2: `/kn-core/crates/core-authz/` (`list_views.rs`, the mode check), `/kn-core/crates/core-query/src/grammar.rs`, `sql.rs` and `sql/` (R41), `/kn-apple/`,
`/kn-sdk-web/packages/mcp-view/`, `/kn-protocol/ui/mcp-view/`, `/kn-protocol/modules/kn-mcp/` and `/kn-mcp/` (the version bump of a rebuilt view), the generated
agent files. No change to what a caller may read or write.

**Order:**

1. **The frame and setup** (A, B): `kn-shell`, two setting and view rows, `frame.css`, the setup descriptors.
2. **Lists, blocks and forms** (C, D, E): `kn-core`, `kn-ui-core`, `@kn/blocks`, `kn-apple`, the MCP view.

**Budgets, checked before the code grows:**

- **Core WASM.** The committed file is 4,024,994 bytes; the raw budget is 4 MiB (4,194,304; p8/README). About 169 kB is left for PR 2. Over it,
  the PR stops and asks; it does not raise the budget by itself.
- **End-user JavaScript (B5):** 1,403,673 bytes. PR 1 should come out near even, since the popover goes.
- **Picklist sort (R41).** Measure a sorted page of the largest seeded collection before and after, and put both numbers in the PR.

## 8. Docs to update

`kn-shell/CLAUDE.md` (chrome, setup host), `kn-ui-core/CLAUDE.md` (split, strip, labels), `kn-sdk-web/CLAUDE.md`, `kn-apple/CLAUDE.md`,
`kn-core/CLAUDE.md` (picklist sort); `specs/ops/ui-ledger.md` (R21 replaced here), `specs/p2/15` (sort), `specs/p2/22` (the Views popover), `specs/p2/28` (modes),
`specs/p2/41` (the seeded chrome and hub), `specs/p2/43` (R12 in the core), `specs/p3/12` (C3, C10), `specs/p8/README.md` (row 36); the inventory rows of §1;
`acceptance/ui/README.md`; this status line.

## 9. PR 2: what the build settled

- **R32, admins.** The strip holds Reject and Approve for a caller with an assignment. A Recall or Cancel that the same caller may
  also do stays in the actions menu.
- **R31, the standalone `RecordDetail`** (a host's own page, not a core-drawn view) keeps the badge.
- **R39.** A stacked horizontal bar ends with its series' values joined by " · ".
- **R29.** Leaving an inline field saves it, so in the generated page an edit is unsaved only once its save is refused. A move made while the save is in
  flight waits for the answer and asks nothing when it succeeds (p8/28 R8a, added after PR 2).
- **R42.** A block in `rail`, like one in `lines`, is not a form layout, so the generated fields stay (`core-views` `record.rs`). `summaryFields` and `rail` work in views and routes only; the standalone `RecordForm` has no side column. The card's test id is
  `form-summary-card`, since `form-summary` is the error summary.
- **R45.** On the web Save and Cancel are a sticky bar; on Apple they are pinned in the screen's bottom safe area.
- **R41, measured** (Postgres 15, 50 rows, median of 7; machine-value order, then option order). The largest seeded collection,
  `ui-messages` (1,848 rows): 0.12 ms, then 0.24 ms. 100,000 generated rows: 9.4 ms, then 18.8 ms. An index on the field and `id` served the
  old order in under 0.1 ms and cannot serve the new one (18.6 ms), so a large list sorted by a picklist now always sorts.
- **Core WASM:** 4,084,311 bytes raw, under the 4,194,304 budget.
