# 2.44 — Layout and display controls: tabs, accordion, card, alert, stage path, timeline, progress

> **Status:** ✅ Built (2026-11-30): §5 answered (Craig, 2026-11-30); built in one PR, with the
> implementation notes of §9.
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell, acceptance · **Extractor session:** this
> PR's (started by the UI portability planning session, plan W4) · **Implementer session:** the p2/44 build session (2026-11-30)
> **Reference:** `kelta-io/kelta` at `0e1bb42b`. Its jobs come from four places:
> - the page builder's widgets: `kelta-ui/app/src/pages/PageBuilderPage/widgets/builtins/tabs.tsx`
>   (a `tabs` node owning `tab-panel` children matched by `value`) and `layout.tsx` (`card`);
> - the shadcn primitives the record pages use: `kelta-ui/app/src/components/ui/{accordion,alert,
>   card,tabs}.tsx`;
> - the record timeline: `kelta-ui/app/src/components/ActivityTimeline/ActivityTimeline.tsx`
>   (spec p2/30 R21–R24);
> - stages: today a stage is a picklist shown as a badge (`RecordHeader.tsx`) or a kanban column
>   (`KanbanBoard/`). Kelta has no stage path; the job comes from tenants whose model nests
>   process → stage → task (spec p2/42's source).
>
> Kelta Next's own parts it builds on: the view runtime (p2/29), the builder (p2/35), record pages
> (p2/34), activity sources (p2/30), the portability contract (ops/ui-portability), and p2/43's
> paths, formats and logic-module pattern.

"Spec pN/NN" names another slice, and its terms are used as defined there. Spec p2/45 (input and
composite controls) is this slice's sibling and uses §2.A's shared rules.

## 1. Scope

**Inventory rows**
- New: `shell.tabs`, `shell.accordion`, `shell.card`, `shell.alert`, `shell.stage-path`,
  `shell.timeline`, `shell.progress`.
- Changed: `shell.activity-timeline` (the record timeline becomes placeable as `kn.timeline`).

**What this slice makes work.** An author places seven layout and display controls on any view,
from data alone, and the same view renders on every host. It has three parts:

1. **Shared control rules** (§2.A): size classes, slot `accepts`, test ids, state writes, the
   builder's canvas and portability. Spec p2/45 uses them too.
2. **Four layout controls** that hold other nodes: `kn.tabs`, `kn.accordion`, `kn.card` and
   `kn.alert`.
3. **Three display controls** that read data: `kn.stage-path` (a record's stage, and moving it),
   `kn.timeline` (a record's activity, or any source's dated rows) and `kn.progress` (a value
   against a maximum).

Every control's logic (selection, ordering, grouping, tones, size class) is a pure function in a
`@kn/blocks` logic module with shared vectors, so the native renderers reuse it (ops/ui-portability
R16, plan W3). No gate suite moves: this slice adds cases to `acceptance/ui-runtime`.

## 2. Behavior to keep

Jobs today's Kelta does for users, and the rule that keeps each.

| # | Rule | Reference |
|---|---|---|
| K1 | A page groups content under tabs; one panel shows at a time, chosen from a tab list. The first tab is the default. | `widgets/builtins/tabs.tsx` |
| K2 | A tab or a panel that the author removes leaves no orphan: a panel without a tab does not render. | `tabs.tsx` (`readTabs`, panel lookup by `value`) |
| K3 | A card is a bordered surface around a block of content. | `layout.tsx` `card` |
| K4 | Content can be collapsed under a header and expanded again. | `ui/accordion.tsx`, `RecordSection.tsx` |
| K5 | A message box with a tone (info, warning, error) sits inline on a page. | `ui/alert.tsx` |
| K6 | A record's timeline shows its activity newest first: five entries, then "Show more"; "No activity yet." when empty. | p2/30 R21–R24 |
| K7 | A record's stage is a picklist value. Its label, not its value, is shown. | `RecordHeader.tsx`; p2/05 picklists |

New rules (this slice).

### A. Shared rules for every control (this slice and p2/45)

| # | Rule |
|---|---|
| R1 | **Portability.** Every new descriptor is `surface: runtime`, `renderers: ["web"]`, `placements: ["view"]` (ops/ui-portability R1, R2, R14: no native renderer is claimed until one ships). No prop is named `className`, `style` or `html` (R15 there). Every rule below that decides data (order, grouping, selection, tones, size class) is a pure function in a logic module under the source guard (R16 there), with vectors in `kn-protocol/ui/conformance/<control>/`. Only the `.tsx` renderers are web-only. |
| R2 | **Size classes.** A control lays out by the width of its own container, not the window: **compact** below 600 logical points, **medium** from 600 to 839, **expanded** from 840. A pure function `sizeClass(width)` in `@kn/blocks/src/layout/size-class.ts` decides it, with vectors at each boundary. The web host feeds it from a `ResizeObserver` through the host's size port (p2/43 R22); Apple maps its horizontal `compact` to compact and `regular` to medium or expanded by width; Android uses the same widths (Material 3 window size classes). Plan W5 (responsive pages) builds on this function and may only add classes, not move these boundaries. |
| R3 | **Slot `accepts`.** `component.v1`'s slot gains an optional `accepts`: a unique list of 1–20 component keys. A node in that slot whose `type` is not listed is `422 VIEW_SLOT_INVALID` at its pointer (kn-core `core-views` and `check.ts`, corpus cases), and the builder's palette offers only listed keys when the drop target is that slot. A slot without `accepts` takes any `view` key, as today. |
| R4 | **State writes.** A control that writes view state names the entry in a prop marked `x-kn-state` (p6/06 C17). `x-kn-state` gains the values `boolean`, `integer` and `string-array` (an array of strings with `maxItems`, without or with `null`) beside `string`; the checker's `VIEW_STATE_UNRESOLVED` and `VIEW_STATE_ASSIGNMENT` rules apply to each. A write is one state commit, so dependent sources refetch once. A control that reads the same entry shows its current value, so two controls on one entry stay in step. |
| R5 | **Text only.** Every text a control draws (titles, labels, descriptions, timeline entries, stage names, values) is a text node from a literal, a `$message`, a binding or a formatted value. No prop renders HTML or Markdown, and no data reaches an attribute that loads a URL (p2/43 K9). |
| R6 | **Copy.** Every fixed string is a `core.ui-messages` key under `kn.<control>.*`, in the six bundled locales; directional glyphs (chevrons, arrows) mirror in RTL. |
| R7 | **Test ids.** Each control's root is `kn-<control>`, and its parts are named in the descriptor's `testIds` (listed per control below). Repeated parts carry `data-key` with the item's key, as text. |
| R8 | **Builder.** Each control is in the palette (its descriptor's `category`, `icon`, `displayName`), and the inspector edits its props from `propsSchema` with no control-specific code. The canvas renders layout controls as the runtime does, with two exceptions so every slot is a drop zone: `kn.tabs` and `kn.accordion` show every panel, each under its tab or item title, and a dismissed alert shows. A descriptor marks this with the new annotation `x-kn-design: "expand-all"` on the slot (an annotation; it never changes what validates). |
| R9 | **Errors and pending.** A control that reads a source shows the node's pending skeleton at its final size and the node's error with retry (p2/29 R8); a sibling still renders. |

### B. `kn.tabs` and `kn.tab`

| # | Rule |
|---|---|
| R10 | `kn.tabs` 2.0.0 props: <ul><li>`label` (text or `$message`, required): the tab list's accessible name;</li><li>`state` (optional, `x-kn-state: string`): the entry the selected tab's key is written to and read from;</li><li>`defaultTab` (optional, a child's `key`);</li><li>`fit`: `start` (default) or `fill`.</li></ul> Slot `tabs` (`accepts: ["kn.tab"]`, 1–20 children). `kn.tab` 1.0.0 props: `key` (required, `^[a-z][a-z0-9-]{0,39}$`, unique among siblings: `VIEW_PROP_INVALID`), `label` (text or `$message`, required), `badge` (optional binding to a number or text, shown after the label), `icon` (optional, an icon name). Slot `children`. |
| R11 | **Selection** is a pure function, `selectedTab(keys, visibleKeys, stateValue, defaultTab)`: the state value when it names a visible tab, else `defaultTab` when visible, else the first visible tab. A `kn.tab` whose `visible` rule is false is left out of the list. When the selected tab becomes hidden, the selection moves by the same function and is written back to `state`. Only the selected panel is mounted, so a hidden panel's sources do not start (their `activation` is the panel's mount). |
| R12 | **Accessibility:** the WAI-ARIA tabs pattern with **manual activation**. `role="tablist"` named by `label`; each tab `role="tab"`, `aria-selected`, `aria-controls`; the panel `role="tabpanel"`, `aria-labelledby`, `tabindex="0"`. Left and Right move focus (mirrored in RTL), Home and End go to the ends, Enter or Space selects. Manual activation because selecting a tab may start a panel's reads. |
| R13 | **Size classes.** <ul><li>compact: the tab list scrolls horizontally with the selected tab scrolled into view; past 5 tabs, the list becomes one labelled select ("Section: <label>", `kn-tabs-select`).</li><li>medium and expanded: the tab list in full; with `fit: fill`, tabs share the width.</li></ul> |
| R14 | Test ids: `kn-tabs`, `kn-tabs-tab` (with `data-key`, `aria-selected`), `kn-tabs-panel`, `kn-tabs-select`. Renderers: **apple** a segmented `Picker` up to 5 tabs, else a `Menu`, over the panel (not `TabView`, which is app-level navigation); **android** Material 3 `PrimaryTabRow` or `ScrollableTabRow`. |

### C. `kn.accordion` and `kn.accordion-item`

| # | Rule |
|---|---|
| R15 | `kn.accordion` 1.0.0 props: `label` (optional text or `$message`: a group name for assistive technology), `multiple` (default `false`: opening one item closes the others), `persist` (default `false`). Slot `items` (`accepts: ["kn.accordion-item"]`, 1–50). `kn.accordion-item` 1.0.0 props: `key` (as `kn.tab`'s), `title` (text, `$message` or binding, required), `summary` (optional binding shown beside the title, such as a count), `defaultOpen` (default `false`), `headingLevel` (2–6, default 3). Slot `children`. |
| R16 | **Open state** is a pure function over the items' keys, `defaultOpen` and the stored state. With `persist: true`, the open keys are stored per user through the `UserPrefs` port in the existing value `ui.layout.collapsed` (ops/ui-portability R20), under `<view>/<node>/<key>`, so the state follows the user to other devices. A closed item's children are not mounted, so their sources do not start. With `multiple: false`, at most one item is open; a stored state with more opens the first. |
| R17 | **Accessibility:** the WAI-ARIA accordion pattern. Each title is a `button` inside a heading of `headingLevel`, with `aria-expanded` and `aria-controls`; the panel is `role="region"` labelled by the button (omitted past 6 items, as the pattern advises). Enter or Space toggles. Down and Up move between headers, Home and End go to the ends. |
| R18 | **Size classes:** the same at every class; at compact the summary moves under the title. Test ids: `kn-accordion`, `kn-accordion-item` (with `data-key` and `data-open`), `kn-accordion-trigger`. Renderers: **apple** `DisclosureGroup`; **android** a Material 3 list item with an expand icon and `AnimatedVisibility`. |

### D. `kn.card`

| # | Rule |
|---|---|
| R19 | `kn.card` 2.0.0 (the existing code-only descriptor gains `placements: ["view"]`, its props and the root test id `kn-card`; K8 counts the new root test id as breaking, and no stored view names the code-only 1.0.0, so the major costs no migration) props: `title` (text, `$message` or binding), `description` (same), `headingLevel` (2–6, default 3), `route` and `params` (optional: the title becomes a link to that route, as `kn.action-button` names one), `emphasis`: `outline` (default) or `filled`. Slots: `children`, `actions` (buttons in the header), `footer`. |
| R20 | A card with `route` has exactly one link, its title; the rest of the card is not clickable, so nested buttons stay their own targets. The link navigates by `{route, params}` through `BlocksNavigation` (ops/ui-portability R22). A card is `section` labelled by its title when it has one, else a plain group. Size classes: at compact the header's actions wrap under the title. Test ids: `kn-card`, `kn-card-title`, `kn-card-actions`. Renderers: **apple** a `GroupBox`-styled container; **android** Material 3 `OutlinedCard` / `Card`. |

### E. `kn.alert`

| # | Rule |
|---|---|
| R21 | `kn.alert` 1.0.0 props: `tone` (`info` default, `success`, `warning`, `danger`), `title` (text, `$message` or binding), `description` (same; at least one of `title` and `description`: `VIEW_PROP_INVALID`), `dismissible` (default `false`), `dismissState` (optional, `x-kn-state: boolean`), `persistDismiss` (default `false`). Slot `actions` (`accepts`: `kn.button`, `kn.action-button`, `kn.route-link`, `kn.module-route-button`). |
| R22 | **Roles.** `info` and `success` are `role="status"`; `warning` and `danger` are `role="alert"`. An alert present at page load is announced by neither (a live region announces only changes): only one that appears afterwards, through its `visible` rule, is announced. The tone is never shown by colour alone: each tone has its own icon with a text alternative (`kn.alert.tone.<tone>`). Tone colours are theme tokens (`info`, `success`, `warning`, `danger`) with at least 4.5:1 text contrast. |
| R23 | **Dismissal.** With `dismissible`, a close button (`kn-alert-dismiss`, named `kn.alert.dismiss`) hides the alert and, with `dismissState`, writes `true` there. With `persistDismiss`, the dismissal is stored per user through `UserPrefs` in a new value `ui.layout.dismissed` (an object from `<view>/<node>` to the dismissal's time; scope user, visibility `client`, `userEditable`, default `{}`; the newest 500 kept, as R20 there), and the alert stays hidden on every device. Focus moves to the alert's next sibling, or its parent's heading. |
| R24 | Size classes: at compact the actions stack under the text. Test ids: `kn-alert` (with `data-tone`), `kn-alert-title`, `kn-alert-dismiss`. Renderers: **apple** a tinted `Label` row in a rounded container; **android** a Material 3 `Card` with a leading icon (Material has no inline banner component). |

### F. `kn.stage-path`

| # | Rule |
|---|---|
| R25 | `kn.stage-path` 1.0.0 shows where a record is in an ordered set of stages and, when allowed, moves it. Props: <ul><li>`field` (required): a field of the record in context (a `kn.record-detail` or `kn.record-page-provider` ancestor), or of the record named by `record` (a `record` source, p2/29);</li><li>`record` (optional, a source name);</li><li>`terminal` (optional): the stage values that end the path, such as a won and a lost stage, shown apart after the others;</li><li>`editable` (default `true`);</li><li>`confirm` (default `false`): ask before moving;</li><li>`guidance` (optional): a field name of the stage rows (lookup stages) whose text shows under the path for the selected stage.</li></ul> |
| R26 | **Stages are data.** <ul><li>For a `PICKLIST` field, the stages are its active options in their order, labelled by option label (p2/05).</li><li>For a `LOOKUP` field, the stages are the rows of the target collection, read as the signed-in caller: `stageFilter` (the list grammar's fixed filters, with bindings, such as `{process: {eq: {$source: "task", path: ["data", "attributes", "process"]}}}` over a `record` source of the record), sorted by `stageSort` (required with a lookup, a field name), labelled by the target's display field, at most 30 (more: the node's error `kn.stage-path.too-many`).</li><li>Any other field type is `VIEW_PROP_INVALID` at `field` (the checker knows the type once the collection resolves).</li></ul> So a process → stage → task model shows a task's stages of its own process. |
| R27 | **The path model** is a pure function, `stagePath(stages, current, terminal) → {steps[{key, label, status}], currentIndex}` in `@kn/blocks/src/stage-path/model.ts`. `status` is `complete` for a stage before the current one, `current`, `upcoming`, or `terminal` for the terminal stages. A current value that is a terminal stage marks every non-terminal stage `complete`. A current value that is not among the stages (an inactive option, an unreadable row) shows as an extra `current` step labelled by its value or id, first. A null value marks every stage `upcoming`. |
| R28 | **Moving.** With `editable` and when the caller may edit the field (field security, p2/24; the record's update permission), choosing a stage selects it and shows the button **Move to <stage>** (`kn-stage-path-move`). The button sends one `PATCH` of that field with the record's `If-Match` (p2/34). <ul><li>Success refreshes the record context and fires `change`.</li><li>`409` shows the record conflict dialog (`kn.record-conflict-dialog`).</li><li>`422` (a validation rule, a required field for that stage) shows the errors inline under the path, with each field error's label.</li></ul> Without edit, the path is read-only and shows no button. The path never skips the server's rules: whether a stage may be skipped is a validation rule on the collection, not a prop. |
| R29 | **Accessibility:** a `nav` named `kn.stage-path.label` ("Stage") holding an ordered list. The current step has `aria-current="step"`. Each step's status is text, visually hidden ("completed", "current", "not started"), not colour or a check glyph alone. With edit, each step is a `button` with `aria-pressed` for the selected one; Left and Right move between steps (roving tab index, one tab stop for the path), mirrored in RTL. The move result is announced in a polite live region. |
| R30 | **Size classes.** <ul><li>compact: the current step only, as "<label> · Step 3 of 7", with a button opening the full list as a sheet (web: a dialog) where a stage is chosen.</li><li>medium: the steps as chevrons; labels that do not fit are truncated with the full label as the step's accessible name, and the list scrolls with the current step in view.</li><li>expanded: every step with its full label.</li></ul> |
| R31 | Test ids: `kn-stage-path`, `kn-stage-path-step` (with `data-key` and `data-status`), `kn-stage-path-move`, `kn-stage-path-guidance`. Events: `change` (after a successful move). Renderers: **apple** a horizontal `ScrollView` of capsule steps, at compact a `Menu`; **android** a `LazyRow` of Material 3 `FilterChip`s, at compact an `ExposedDropdownMenuBox`. |

### G. `kn.timeline`

| # | Rule |
|---|---|
| R32 | `kn.timeline` 1.0.0 has two data modes, exactly one of which is set (`VIEW_PROP_INVALID`): <ul><li>`activity: true`: the record in context's activity, from its `activity-sources` (p2/30), merged newest first, exactly as the record page's timeline (p2/30 R21–R24 and C11). The record page's built-in timeline is rendered by this block.</li><li>`source` with `rows` (paths, as p2/43 R13): any source's rows. Each row is one entry, read by paths: `time` (required, an RFC 3339 instant or a date), `title` (required), `detail`, `actor` (a user id, shown by its label as p2/30 does), `tone` (`info`, `success`, `warning`, `danger` or `neutral`), `icon` (an icon name), `key` (default `["id"]`).</li></ul> Common props: `order` (`desc` default, `asc`), `limit` (default 5, 1–200), `step` (default 5), `groupByDay` (default `true`), `selectState` (optional, `x-kn-state: string`: choosing an entry writes its key). |
| R33 | **The entry model** is a pure function, `timelineEntries(rows, props, now, timeZone) → {groups[{day, label, entries[]}], more}` in `@kn/blocks/src/timeline/model.ts`. Entries sort by time (ties by key), group by the local day in the runtime's zone (p2/43 R10), and the day label is "Today", "Yesterday" or the localized date. An entry shows its relative time ("3 h ago") and its absolute time as the `datetime` of a `time` element and as its accessible description. A row whose `time` is missing or unparsable is left out and counted in `more.invalid`, never shown at the epoch. |
| R34 | "Show more" (`kn-timeline-more`) shows `step` more entries locally. In `activity` mode it reads the next page of the sources, as p2/30 does; in `source` mode it never reads, so a source's page size bounds what the timeline can show, and the toggle hides when all rows show. Empty: `kn.timeline.empty` ("No activity yet."). |
| R35 | **Accessibility:** an ordered list (`ol`) named by the node's heading or `kn.timeline.label`; day groups are list items holding a heading and a nested list. The tone is shown by an icon with a text alternative, never colour alone. With `selectState`, each entry is a button; otherwise entries are not focusable, and "Show more" is the only control. New entries that arrive (realtime refetch of the source) are not announced, so the list does not chatter. |
| R36 | **Size classes:** compact puts time under the title and hides the rail; medium and expanded show the rail with the time on the leading side. Test ids: `kn-timeline`, `kn-timeline-entry` (with `data-key`), `kn-timeline-day`, `kn-timeline-more`, `kn-timeline-empty`. Renderers: **apple** a `List` with section headers per day; **android** a `LazyColumn` with sticky day headers. |

### H. `kn.progress`

| # | Rule |
|---|---|
| R37 | `kn.progress` 1.0.0 props: `label` (text or `$message`, required), `value` (binding, required), `max` (binding or number, default 100), `min` (default 0), `kind`: `bar` (default) or `ring`, `semantics`: `progress` (default, a task's progress) or `meter` (a measurement in a range, such as quota used), `format` (p2/43 R33; default a percent of the range), `thresholds` (optional, 1–4 of `{from, tone}`, `from` a fraction 0–1 of the range, ascending), `showValue` (default `true`). |
| R38 | **The model** is a pure function, `progressModel(value, min, max, thresholds) → {fraction, tone, state}` in `@kn/blocks/src/progress/model.ts`, exact in decimal (p2/43 `decimal.ts`). `fraction` is clamped to 0–1; `state` is `indeterminate` when the value is null or pending, `invalid` when `max ≤ min` or a value is not a number (shows `—` and `kn.progress.not-a-number`). The tone is the highest threshold with `from ≤ fraction`, else `neutral`. |
| R39 | **Accessibility:** `semantics: progress` is `role="progressbar"`, `meter` is `role="meter"`, each with `aria-valuemin`, `aria-valuemax`, `aria-valuenow` (absent when indeterminate) and `aria-valuetext` from `format` ("72 %", "7.2 GB of 10 GB"); named by `label`. A threshold tone is also stated in text when it is `warning` or `danger` (`kn.progress.tone.<tone>`). Size classes: a `ring` at compact keeps its size, and its label moves beside it. Test ids: `kn-progress` (with `data-state`, `data-tone`), `kn-progress-value`. Renderers: **apple** `ProgressView` / `Gauge`; **android** `LinearProgressIndicator` / `CircularProgressIndicator`. |

### I. Performance and budget

| # | Rule |
|---|---|
| R40 | A view with 20 tabs and 50 accordion items mounts only the selected panel and the open items (R11, R16): its reads on load equal those of the visible content. A timeline of 200 entries renders under 16 ms on the CI runner (`timeline.bench.ts`). The seven web renderers add no new runtime dependency (the Radix primitives under `@kn/ui` are reused), and the end-user budget B5 (p2/09a, `kn-shell/scripts/check-bundles.mjs`) still holds. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Tabs own their panels.** A `kn.tab` child carries its key and label, instead of a `tabs[]` array matched to `tab-panel` children by `value`. The code-only primitive of `@kn/ui` keeps its API under the renamed key `kn.tab-list` 1.0.0 (code-only, `placements: []`); `kn.tabs` 2.0.0 is the placed block. No stored view names `kn.tabs` today (it had no placement), so the major costs no migration. | yes (view authors) | One list, no drift: today's model can hold a tab without a panel or a panel without a tab (K2 had to guard both). |
| C2 | **Manual tab activation** (R12), not automatic. | yes | A panel may start reads; arrowing across tabs must not fire them. |
| C3 | **Collapsed and dismissed state roams with the user** (R16, R23) through `UserPrefs`, not `localStorage`. | yes | ops/ui-portability R20: a phone shares no browser storage. |
| C4 | **A stage path is a new block over existing fields.** No new field type or "process" config: a `PICKLIST` field, or a `LOOKUP` to a stages collection filtered by the record (R26). | yes | Rule 1: process → stage → task is a tenant's model, met by metadata. |
| C5 | **Stage rules live on the server.** The path does not enforce order or skipping; validation rules do (R28). | yes | One rule for every host, every API client and every flow, not only this block. |
| C6 | **`kn.timeline` renders any dated rows**, not only record activity (R32). | yes | The same job (what happened, when) appears for flow runs, approvals and module events; one block serves them. |
| C7 | **Slot `accepts`, `x-kn-state` values and `x-kn-design`** join `component.v1` (R3, R4, R8). | yes (descriptor contract) | Composite controls need typed children; inputs need typed state; the canvas needs every slot visible. All three are annotations or checks of data. |
| C8 | **Size classes by container width** (R2), not by window or user agent. | no | A control in a narrow split-view pane must lay out as compact on a wide screen. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The `tabs` widget's `defaultTab` by array position and its `tabs[]` prop | C1 | `tabs.tsx` |
| Colour-only timeline entries (`ActivityTimeline` colour codes) | R35: a tone is an icon with text | `ActivityTimeline.tsx` |
| Vertical tabs, closable tabs, drag-reordering tabs at run time | Not done today; each is a later prop | — |
| A process designer (stages with entry criteria, durations, SLAs) | Not done today. Stage rules are validation rules (C5); SLAs are flows (p3). | — |
| Markdown or rich text in an alert or card description | R5. A rich text field shown by `kn.record-field` covers formatted content. | — |

## 5. Open questions

Answered by Craig on 2026-11-30; both recommendations accepted.

1. **Who may move a stage from the path?** R28 lets anyone who may edit the field move it. Some
   tenants want "only forward" or "only by approval". **Recommendation:** keep R28. "Only
   forward" is a validation rule over the old and new value. p2/26's language has no prior-value
   function yet, so that is a small slice of its own; approvals are p3/11. Neither needs a path
   prop.
   **Craig (2026-11-30): accepted.** Anyone who may edit the field moves the stage; "only forward"
   is a later validation-rule slice, and approvals stay with p3/11.
2. **Should a dismissed alert come back when its content changes?** R23 stores the dismissal's
   time only. **Recommendation:** not in this slice. An author who wants an alert to return
   changes the node id (a new alert); a version key can be added later as an optional prop
   without breaking stored values.
   **Craig (2026-11-30): accepted.** A dismissal stores only its time; to bring an alert back,
   the author changes the node id. A version key can come later.

Design calls taken here, not questions:
- `kn.tab` children over a `tabs[]` array (C1), and renaming the code-only primitive.
- Manual tab activation (C2).
- Container-width size classes with Material 3's boundaries (R2).
- `accepts` on slots rather than per-block checker code (R3).
- One `kn.timeline` for activity and any source (C6).
- Stages from a picklist or a lookup, with server-side rules (C4, C5).
- `role="meter"` versus `progressbar` as a prop (R37), not inferred.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `scripts/ui_portability.py` (descriptor lint, renderer coverage) and the Biome guard over `layout/`, `stage-path/`, `timeline/`, `progress/`, `tabs/`, `accordion/` | CI (protocol job) |
| R2 | `blocks/src/layout/size-class.test.ts` against `kn-protocol/ui/conformance/size-class/boundaries.json` (599, 600, 839, 840) | kn-sdk-web unit |
| R3 | `view-corpus.v1.json` cases `slot-accepts-refused`, `slot-accepts-ok`, run by kn-core `core_views::corpus` and `view-runtime/corpus.test.ts`; `builder.test.tsx › the palette offers only accepted keys in a slot with accepts` | kn-core + kn-sdk-web unit; kn-shell unit |
| R4 | `view-corpus.v1.json` cases `state-boolean-ok`, `state-integer-mismatch`, `state-string-array-ok`; `component-contract-vectors.json` cases for the new `x-kn-state` values | kn-core + kn-sdk-web unit |
| R5 | `acceptance/ui-runtime/tests/controls-layout.spec.ts › markup in a title renders as text` | Kelta Next suite |
| R6 | `blocks/src/messages.test.ts › every kn.<control> key exists in the six locales` | kn-sdk-web unit |
| R7, R8 | `kn-shell/mfe/setup/.../builder.test.tsx › tabs and accordion show every panel on the canvas`; `kn-shell/scripts/check-catalog.test.mjs` (test ids declared) | kn-shell unit |
| R9 | `controls-layout.spec.ts › a stage path whose stages cannot be read shows the node's error and its siblings render` | Kelta Next suite |
| R10, R11 | kn-ui-core `models::layout::tests::tabs_vectors` against `conformance/tabs/*.json` (hidden selected tab, unknown state value, default); render fixture `render/keys/kn.tabs.json` (only the selected tab's children project) | kn-ui-core unit; four runners |
| R10, R11, R12 | `controls-layout.spec.ts › tabs: arrows move focus, Enter selects, only the selected panel reads` | Kelta Next suite |
| R10 | corpus case `tabs-duplicate-key` | kn-core + kn-sdk-web unit |
| R13 | `blocks/src/layout/Layout.test.tsx › past five tabs at compact the list is a select` | kn-sdk-web unit |
| R15, R16, R17 | `controls-layout.spec.ts › accordion: one open at a time, persisted open state follows the user` | Kelta Next suite |
| R16 | kn-ui-core `models::layout::tests::accordion_vectors` (multiple false with two stored keys opens the first), `collapsed_entries_replace_their_keys` | kn-ui-core unit |
| R19, R20 | `controls-layout.spec.ts › a card with a route has one link, its title` | Kelta Next suite |
| R21, R22, R23 | `controls-layout.spec.ts › an alert has its tone's role and icon text; a persisted dismissal holds in a new context` | Kelta Next suite |
| R21 | corpus case `alert-needs-title-or-description` | kn-core + kn-sdk-web unit |
| R22, R23 | kn-ui-core `models::layout::tests::alert_roles`, `dismissals_keep_the_newest` | kn-ui-core unit |
| R25, R26, R27 | kn-ui-core `models::stage_path::tests::stage_path_vectors` against `conformance/stage-path/*.json` (terminal current, unknown current, null) | kn-ui-core unit |
| R26, R28, R29 | `controls-layout.spec.ts › stage path over a picklist moves the record with one PATCH and marks the current step` | Kelta Next suite |
| R26 | `controls-layout.spec.ts › stage path over a lookup shows the stages of the record's own process` | Kelta Next suite |
| R28 | `controls-layout.spec.ts › a caller who cannot edit the field sees no move button`; `layout/Layout.test.tsx › 422 errors show under the path` (a `409` is the record detail's conflict, p2/34) | Kelta Next suite; kn-sdk-web unit |
| R30 | `layout/Layout.test.tsx › compact shows the current step and a list to choose from` | kn-sdk-web unit |
| R32, R33, R34 | kn-ui-core `models::timeline::tests::timeline_vectors` against `conformance/timeline/*.json` (day groups across DST, invalid time, ties) | kn-ui-core unit |
| R32, R34, R35 | `controls-layout.spec.ts › a timeline over a query source groups by day and shows more locally` | Kelta Next suite |
| R32 (activity) | `acceptance/ui/tests/end-user/record-history.spec.ts` stays green with the record page rendering `kn.timeline` | Kelta Next suite |
| R37, R38 | kn-ui-core `models::layout::tests::progress_vectors` against `conformance/progress/*.json` | kn-ui-core unit |
| R39 | `controls-layout.spec.ts › progress has its role, values and a threshold tone in text` | Kelta Next suite |
| R40 | `controls-layout.spec.ts › tabs: … only the selected panel reads` (the request count); `kn-shell/scripts/check-bundles.mjs` (B5) | kn-sdk-web bench; suite; kn-shell CI |
| K1–K7 | covered above (K1: R11; K2: C1, R10; K3: R19; K4: R16; K5: R21; K6: R32 activity, R34; K7: R26) | — |
| C1 | `kn-shell/scripts/check-catalog.test.mjs › kn.tab-list is code-only; kn.tabs 2.0.0 is placed` | kn-shell unit |
| C2–C8 | covered by R12, R16/R23, R26, R28, R32, R3/R4/R8 and R2 | — |

The black-box cases are written with this spec: `acceptance/ui-runtime/tests/controls-layout.spec.ts`,
each describe `forSlice('p2/44')`.

## 7. Contracts touched

**New**
- `kn-protocol/ui/conformance/{size-class,tabs,accordion,stage-path,timeline,progress}/` (vectors).

**Changed**
- `kn-protocol/schemas/ui/component.v1.schema.json`: slot `accepts`; `x-kn-state` values
  `boolean`, `integer`, `string-array`; the slot annotation `x-kn-design`.
- `kn-protocol/schemas/ui/view-validation.v1.schema.json` and `errors.yaml`: `VIEW_SLOT_INVALID`.
- `kn-protocol/schemas/ui/view-corpus.v1.json` and `component-contract-vectors.json`: the cases of §6.
- The settings catalog: `ui.layout.dismissed` (R23).
- The catalog: `kn.tabs` 2.0.0, `kn.tab`, `kn.accordion`, `kn.accordion-item`, `kn.alert`,
  `kn.stage-path`, `kn.timeline`, `kn.progress` 1.0.0, `kn.card` 2.0.0, each `surface: runtime`,
  `renderers: ["web"]`, `placements: ["view"]`; `kn.tab-list` 1.0.0 (code-only), in
  `kn-sdk-web/packages/{ui,blocks}/src/descriptors/`, `view-runtime/compiled.json`,
  `kn-shell/catalog/components.json`, `kn-shell/catalog/renderer-web.json` and kn-core's vendored
  catalog.
- `core.ui-messages`: `kn.tabs.*`, `kn.accordion.*`, `kn.alert.*`, `kn.stage-path.*`,
  `kn.timeline.*`, `kn.progress.*`.

**Renderers.** Each control's apple and android notes are in its §2 rows. Nothing is claimed until
a manifest ships (ops/ui-portability R14). **desktop:** the web renderer in the embedded shell
(plan W7).

**Security paths.** One: the user setting `ui.layout.dismissed` (R23) is a row of
`kn-core/metadata/system/platform/setting-definitions.json`, which `.github/security-paths.yaml`
lists, so the build PR waits for Craig's review. The rest (`@kn/blocks` blocks, the view runtime's
checker, `component.v1`, kn-ui-core's models outside `egress/`) is not listed.

## 8. Docs to update

**Specs and inventory**
- `inventory/features.yaml`: the seven new rows and `shell.activity-timeline`'s notes.
- p2/30 → UI: the record page's timeline is `kn.timeline` (`activity: true`).
- This spec's status line.

**Directory docs**
- `kn-sdk-web/CLAUDE.md`: the `layout/`, `tabs/`, `accordion/`, `stage-path/`, `timeline/` and
  `progress/` models; slot `accepts` and the new `x-kn-state` values.
- `kn-shell/CLAUDE.md`: the builder's `x-kn-design: expand-all`.

**Phase index**: `specs/p2/README.md` slice table, row 44.

## 9. Implementation notes (the implementer, 2026-11-30)

Design calls made while building, each recorded here so the next reader need not reopen the code.

- **The models are the shared core's.** p2/46 moved every control model into kn-ui-core, so R10,
  R16, R22, R27, R33 and R38's "pure functions in `@kn/blocks`" are Rust:
  `kn-ui-core/crates/kn-ui-core/src/models/layout.rs` (tabs, tab, accordion, accordion item, card,
  alert, progress), `stage_path.rs` and `timeline.rs`, each with a `render-models/<key>.v1`
  schema. The vectors of `kn-protocol/ui/conformance/{tabs,accordion,stage-path,timeline,progress}/`
  run there; R2's `size-class/` runs in `@kn/blocks` (`layout/size-class.ts`), since a size class
  is measured by the host. Each key also has a render fixture in `ui/conformance/render/keys/`
  (`runners: ["core"]`).
- **Copy keys.** The texts are `blocks.tabs.*`, `blocks.accordion.*`, `blocks.alert.*`,
  `blocks.stagePath.*`, `blocks.timeline.*` and `blocks.progress.*` in `@kn/blocks`'
  `messages.ts`, the core's message namespace for every block (p2/46), not `kn.<control>.*`.
  English ships; the other locales follow the catalog's translation pass like every other
  `blocks.*` key.
- **Renamed primitives.** `@kn/ui`'s `Tabs` is `TabList` (`kn.tab-list`, code-only, C1), and its
  `Card` is `Surface` (`kn.surface`, code-only): the placed `kn.card` 2.0.0 is `@kn/blocks`' `Card`,
  whose props (title, route, tone) are not a `div`'s.
- **`kn.card` is 2.0.0, not 1.1.0.** K8 now takes a key's released baseline from whichever
  package's catalog released it (`kn-sdk-web/scripts/catalog-versions.ts`: keys are one namespace),
  so `kn.tabs` and `kn.card`, which move from `@kn/ui` to `@kn/blocks`, are compared with their
  `@kn/ui` releases. A root test id where 1.0.0 had none is a breaking change there, so the card
  takes the major, as the tabs do (C1); the released 1.0.0 had no placement, so no stored view
  names it.
- **The `info` tone** uses the theme's `primary` colours: the theme has no `info` token, and a new
  token is a theme contract change of its own (p2/23).
- **The stage field's type** (R26) is checked when the stages are read, not at admission: the
  admission check has no collection schema. A field that is neither a `PICKLIST` nor a `LOOKUP`
  draws the node's error (`blocks.stagePath.notAStage`); siblings render (R9).
- **Where a stage path's record comes from.** Only its `kn.record-detail` ancestor; a `record`
  source is a later prop. A lookup's stage label is the stages collection's display field, else
  its first text field, else the id.
- **The timeline's activity mode** (`activity: true`) draws `RecordActivity` through the record
  page's `RecordContext` (p2/30), lazily, rather than a second activity reader in the core.
- **The canvas** (R8): with no core model (the builder's design canvas) tabs and accordion draw
  every panel. The core's preview keeps runtime behaviour; `x-kn-design: expand-all` is the
  catalog's mark of which slots the canvas expands.
- **Compact stage path** (R30) is the step count line with a "Choose a stage" toggle that opens
  the step list inline, not a sheet dialog: the list is short and stays in the reading order.
- **The builder** (R3) offers only accepted keys in the palette for a slot with `accepts`, clicks
  add to the first slot with room that takes the key, and a drop or move to a slot that refuses
  the key toasts `core.builder.slotRefuses` and changes nothing.

- **`stageFilter`'s shape** (R26) is `{field: {operator: operand}}`, the example above: the
  descriptor's schema takes that, with each operand bindable. The first build reused the list
  views' `{field, op, value}` condition there, which refused R26's own example; the black-box run
  found it.
- **Edit rights reach the core from the shell** (R29). The core decides `editable` from
  `manifest.principal.permissions`, as its fixtures always fed it; the served manifest has no
  principal, so kn-shell's `coreManifest` adds the caller's `principal-permissions` beside the
  client settings. Before, every collection read as editable in the web host.
- **The black-box run** (2026-11-30): `controls-layout.spec.ts` on a local all-in-one stack of
  this branch's images through `scripts/gate.sh` with `KN_GATE_LOCAL_IMAGES=1` (evidence, not a
  gate pass). A lookup value in the fixture is a relationship (spec p2/40), so `createRecord`
  takes `relationships`. The first full run passed 9 of 11; the two stage-path failures are the
  two fixes above, and the read-only case passed on its own after the first.
