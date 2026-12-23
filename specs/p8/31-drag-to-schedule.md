# P8.31 — Drag to schedule (security): move a record on a time axis, a calendar or a board in one write

> **Status:** 🟡 Built, in review (2026-12-22). Q1–Q4 decided on Craig's delegation (§5). The black-box cases in `acceptance/ui-runtime` are
> not yet run on a stack. Slice G of p8/23 §9. Written by an extractor session from a read of the code (§0).
> **Security slice:** listed paths (`.github/security-paths.yaml`) the PR touches, so it waits for Craig's review (rule 10): `kn-apple/` (the
> drag), `kn-core/crates/core-authz/` (`list_views.rs`, the `endDateField` check, R12), and `kn-sdk-web/packages/mcp-view/` +
> `kn-protocol/ui/mcp-view/` (the catalog regenerates with the `kn.interval-tree` descriptor). `kn-ui-core`'s `egress/` and `read_only.rs` and
> `@kn/ui-core`'s `src/host/` do not change. The reviewer bot reviews this spec.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (render models, schemas, view corpus, fixtures), `kn-core/` (`core-views` and
> `core-authz` checks, the served definition), `kn-ui-core/` (the move action), `kn-sdk-web/` (`@kn/blocks`), `kn-apple/`, `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Depends on:** p8/34 (the web list route draws the core's board and calendar; until it merges, the route page is the React list and R10–R12
> cannot work there). Build after it.
> **Size (estimate):** about 30 files, 2,500 lines with tests and fixtures.
> **Reference:** none needed. Today's Kelta drew a calendar and a board with no drag to reschedule (spec p2/28 → Not ported: "`endDateField`,
> week and day views, drag to reschedule"). **Source checked:** kn-dev `origin/main` at `a19c5e04b`.

"Spec pN/NN" names another slice and its terms are used as defined there.

## 0. Why

The job: schedule by dragging a shift onto a person or an hour, and see at once why it was refused. p8/23 §9 row G.

| # | What exists | Evidence |
|---|---|---|
| F1 | The board moves a card: web by HTML5 drop or a "Move to" menu, Apple by menu only (no drag anywhere in `kn-apple`). Both send `moveCard {key, lane}`; the core writes one `PATCH` of the lane field with `If-Match` and shows the card in its new lane until the next read. | `kn-ui-core/crates/kn-ui-core/src/models/record_list_views.rs` `move_card`, `prune_moves`; web `list/ModelBodies.tsx` `KanbanBody`; apple `ListViews.swift` `KanbanBoard` |
| F2 | A refused board move says only that it failed or was stale; the server's `detail` (which rule, which overlap) is dropped. | `record_list_views.rs` `move_failed`: `blocks.kanban.stale` or `blocks.kanban.failed` |
| F3 | The board sends no `If-Match` when the record has no `updatedAt`, so the move overwrites. It has no undo, and nothing stops a second move while one is in flight for another card. | `move_card`: the header is added only `if let Some(updated)` |
| F4 | The board offers moves of a lifecycle-bound field, and each one fails: the server refuses any `PATCH` of such a field (400, field code `transitionManaged`, p10/01 R11). The served definition does not say which fields are bound. | `kn-core` `lifecycles.rs`; `core-metadata/src/collection_schema.rs` |
| F5 | The calendar is a month grid on one date field and moves nothing. `calendar.endDateField` is reserved in p2/28 and is not in the schema. | `record_list_views.rs` `calendar_model`; `list-view-modes.v1.schema.json` (`calendar` has `dateField` only) |
| F6 | `kn.interval-tree` draws bars on an axis derived from the rows' own extent, groups by a display string, and dispatches only `selectRow`. A row has no field names, no record revision and no lane id. An empty lane (a person with no shift) is not drawn. | `models/interval_tree.rs` `layout`, `interval_tree_model`; descriptor in `kn-shell/catalog/components.json` |
| F7 | The server already enforces date overlap: a collection's `rangeKeys` (p2/48) answers `409 RANGE_OVERLAP`, also on a `PATCH`. Validation rules (p2/26), seal rules and the approval lock refuse the same way. A list read carries no `meta.approval`, so a locked row cannot be marked beforehand. | `core-metadata/src/range_keys.rs`; `kn-protocol/errors.yaml`; `authz_it/approvals.rs` `approval_meta_never_on_lists_includes_or_writes` |

So no new write is needed. What is missing is one generic move on the three surfaces, with field names as data.

## 1. Scope

Inventory rows: none change status. `shell.list-view-modes` and `shell.record-pages` gain this job.

A view author turns on moving on a `kn.interval-tree`; the list views' board and calendar modes gain it with no new setting. A user drags a
record to another time, day, person or stage, or does the same from a "Move…" dialog. The core turns it into one `PATCH` of that record with
`If-Match`, shows the result at once, offers Undo, and shows the server's own refusal. One PR (memory: land a slice as one PR). Gate suites
moved: `ui-runtime` `list-views`, a new `drag-schedule`.

Out of scope (§4): resizing a bar, week and day calendar views, moving several rows at once, creating by dragging on empty time, firing a
lifecycle transition by drag.

## 2. Behavior to keep

Kept: p2/28 kanban (lanes, counts, "—", edit permission, snap back with an error), p2/28 calendar (month grid, `+N more`, chip links), p2/45
and p4/16 G6 for the interval tree (without `move` it renders exactly as today, `selectRow` included), p8/13 and p2/26 (the server judges),
p3/12 C3 (approval lock), p10/01 R11.

### A. The move action (one for all three surfaces)

| # | Rule |
|---|---|
| R1 | The renderer sends `move {key, to}`. `key` is the record id the core projected. `to` has only what the surface can change: `{lane}` (board; `null` is the empty lane), `{day}` (calendar, `yyyy-mm-dd`), `{lane?, at?}` (interval tree; `at` is the new start as a fraction `0`–`1` of the drawn axis). The renderer computes no instant, field name or value. A `key` or `lane` the core did not project is ignored. `moveCard` is replaced by `move` (C1). |
| R2 | The core turns a move into **one** `PATCH /api/<collection>/<id>` of only the changed fields (a reference field as a relationship), with `If-Match` from the record's `updatedAt`. A move that changes nothing writes nothing. |
| R3 | A record is movable only when: the session is not read-only; the caller has the collection's `edit` permission; the collection is not `readOnly`; every field the surface would write is editable for the caller (`fields::is_editable`) **and is not lifecycle-bound** (R3a); and the record's `updatedAt` was served. The model marks each row, card or chip `movable`; a renderer offers no drag or Move on another. |
| R3a | The served definition (`collection-schema.v1`) marks a field bound by a lifecycle with `lifecycle: "<name>"` (built from the registry's `collection.lifecycles`). It survives the caller's field filtering. When the board's lane field or the timeline's `laneField` is bound, the block shows one note that the value changes only through a transition. Record forms are unchanged. |
| R4 | While the write runs, the record is drawn at its new place with `busy`. One move is in flight per block; a `move` for any row is ignored until it answers. |
| R5 | On success the block reads its source again and keeps the new place until the read shows it (`prune_moves`). Any `meta.validationWarnings` show as warning toasts, as a form save does. |
| R6 | **Refusal.** On any other answer the record returns to where it was, the block reads again, and the block shows an alert naming the record and the server's `detail` (else `title`): for example `RANGE_OVERLAP`, a validation rule's message, `RECORD_LOCKED`, `RECORD_SEALED`, `403`. `409 STALE_WRITE` says the record changed elsewhere (no retry: the user moves again). A `network` or timeout failure says the outcome is unknown. The alert is announced (`aria-live="assertive"`) and the next move dismisses it. |
| R7 | **Undo.** After a successful move the block's model carries `undo {text, label}` ("Moved <title>. Undo"), drawn by the block as a bar styled like a toast. `undoMove` sends one `PATCH` of the same fields' previous values with `If-Match` from the move's answer. A refused undo shows as R6 and drops the bar. The bar stays until the next move, `dismissUndo` or leaving the view; it does not time out. A move whose answer has no `updatedAt` offers no undo. |
| R8 | An undo is a new write. It passes every rule again, writes its own history version, and does not recall the events, notifications or flows the first write started. |
| R9 | **The keyboard and screen-reader path.** Each movable item offers "Move…" (a menu item). `moveOpen {key}` puts `moving {key, title, controls}` in the model, the controls built by the record form's control builder for exactly the fields R2 would write (lane; start, and end when it has one; the day). `moveChange {field, value}`, `moveConfirm` and `moveCancel` follow. Confirm runs R2–R8 with the chosen values. Focus returns to the item. The board keeps its "Move to" lane menu, which sends `move {key, to: {lane}}`. |

### B. Board (list views, mode `kanban`)

| # | Rule |
|---|---|
| R10 | `to.lane` writes the lane field (a picklist). Lanes, counts and order are unchanged. A lane field under a lifecycle draws the board with no drag and no Move (R3, R3a). |

### C. Calendar (list views, mode `calendar`)

| # | Rule |
|---|---|
| R11 | `to.day` writes the view's `dateField`. A `DATE` takes the day. A `DATETIME` keeps the record's time of day in the viewer's zone on the new day; a time that does not exist there takes the next valid instant, and an ambiguous one the earlier (`jiff` compatible disambiguation). |
| R12 | `modeConfig.calendar` gains `endDateField` (a config-graph reference, as `dateField`; checked in `core-authz` `list_views.rs`: `DATE` or `DATETIME`, the same type as `dateField`, not `dateField`; `invalid` at the member's pointer). While the drawn date field is the view's `dateField`, a drop moves the end by the same difference in the same `PATCH`; the end field must be editable or the record is not movable. An empty end stays empty. Saving a view keeps the member. The calendar draws no span: the chip stays on its start day. It is edited through the `list-views` record, with no new picker. |

### D. Interval tree (`kn.interval-tree`)

| # | Rule |
|---|---|
| R13 | New optional prop `move`: `{startField, endField?, laneField?, snapMinutes?, lanes?}`. It requires `source` to be a `query` source (its `collection` is the one written) and the new props `from` and `to` (instants, bindable), which fix the axis. With `move`, the props `start`, `end`, `duration`, `group` and `parent` are refused (the core derives the bars from the fields); `clockZone` defaults to `view`. |
| R14 | Saved and published views check R13 at the prop's pointer (`VIEW_PROP_INVALID`; unknown field `VIEW_FIELD_UNKNOWN`): `startField` is a stored, writable `DATE` or `DATETIME` field; `endField` the same type and not `startField`; `laneField` a `LOOKUP`, `MASTER_DETAIL` or `PICKLIST` field; `snapMinutes` 1–1440, default 15, ignored for `DATE`; `lanes` `{source, label?}` names a `query` source of the lane field's target collection (refused for a picklist); a source that already has 5 `include` entries, none of them a reference `laneField`, is refused. The checks are in `kn-core` `core-views` (the UI core gets them through its admission) and mirrored in `@kn/blocks` `view-runtime/check.ts`. |
| R15 | The core adds `startField`, `endField`, `laneField` and `updatedAt` to the source's `select`, and a reference `laneField` to its `include` (p8/15 R28–R30, which labels the lane of each row). |
| R16 | **Lanes.** With `laneField`, rows group by the lane's id or option value (not its label). Lanes are: the `lanes` source's records in its order, or a picklist's active options; then any other value present; then "Unassigned" (drawn when the field is not required, so a record can be unassigned by dragging). A lane with no rows is drawn. A `lanes` source cut short by its page says so. Without `laneField` there is one lane. |
| R17 | **Axis.** The axis runs from `from` to `to`. A bar partly outside is clipped; one wholly outside is not drawn. Five ticks as today. A row with no `endField` value draws a fixed-width marker at its start and a move changes the start only. |
| R18 | **The new time.** `start = from + at × (to − from)`, rounded to the nearest `snapMinutes` on the clock of `clockZone` (to a day for `DATE`). `end` moves by the same difference, so the duration is kept. |
| R19 | The model carries `movable` per row, `lanes[] {key, label}`, `from`, `to`, `snap`, `undo`, `error`, `moving`. A row's vertical place in its lane is the core's (`track`), so overlapping bars in one lane are drawn apart. |

### E. Read-only, preview and touch

| # | Rule |
|---|---|
| R20 | A read-only session (the MCP view app, p8/10 R14) has no `movable` item, no "Move…", no undo. `kn.record-list` views are not drawn there at all (p8/17 R17). `read_only.rs` needs no change: its guard already refuses a `PATCH`. A preview session (p2/35) reports a move `inert` and writes nothing. |
| R21 | **Touch.** Drag exists at medium and expanded sizes; at compact there is "Move…" only. A touch drag starts after a long press or from a visible handle, so a swipe still scrolls; a tap still opens or selects; a drag never also sends `selectRow` or follows the link. Web uses pointer events (HTML5 drag events are removed); Apple uses its drag gesture and drop targets. Targets are at least 44×44 pt. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `moveCard {key, lane}` becomes `move {key, to}`. | render models, fixtures | One action on three surfaces. Nothing is in production (no expand/contract). `kn.related-list`'s own `move {key, before}` (p8/15 R21) is another component's event and stays. |
| C2 | A refused move shows the server's reason. | yes | F2: "move failed" does not tell a scheduler that the person is already booked. |
| C3 | No `updatedAt`, no move. | yes | F3: a silent overwrite of a schedule. |
| C4 | Moves can be undone. | yes | A drag is easy to make by mistake. |
| C5 | `calendar.endDateField` exists and is moved (R12). | schema, yes | Moving only the start of a shift corrupts it. |
| C6 | `kn.interval-tree` gains `move`, `from`, `to`; a minor version. | catalog | Field names are data (rule 1); no schedule component. |
| C7 | A lifecycle-bound field is not offered for a move, and the served definition says which fields are bound. | schema, yes | F4: every such move fails today. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Resizing a bar (changing only the end) | The "Move…" dialog edits the end; a handle is a second gesture to design and test. Next slice if asked. | — |
| Firing a transition by dropping on a lane | Transitions take reasons and inputs and have no undo, and no record surface fires them yet. A later slice can use `meta.transitions` (`withTransitions=true`) and `POST /api/record-transitions`. | p10/01 R14, R19 |
| Week, day and resource calendar views | The interval tree with lanes is the day and resource view. | spec p2/28 → Not ported |
| Selecting and moving several rows | p8/26's selection is table-only; a bulk change is its mass edit. | p8/26 §4 |
| Drag on empty time to create | `create-related` (p8/23) and p8/32 create; a gesture can follow. | — |
| Client-side overlap prediction | The database is the judge (`rangeKeys`); a second rule would disagree with it. | F7 |

## 5. Decisions

All decided 2026-12-21 on Craig's delegation.

| Q | Decision |
|---|---|
| Q1. Ask before a move? | No confirmation, with Undo (R7). A confirm on every drag makes scheduling slow; a collection that needs one can be a later `confirm` member on `move`. |
| Q2. Do warnings block a move? | No. p2/26's split stays: an error rule refuses, a warning rule saves and toasts. |
| Q3. Lanes a lifecycle governs? | No move at all for a lifecycle-bound field (R3a). The extractor's first recommendation (let the server refuse, dim later) was unsound: every `PATCH` of a bound field is refused (F4). |
| Q4. Touch drag on phone-sized screens? | Medium and expanded only; "Move…" at compact (R21): a phone timeline is too small to drop onto an hour. |

**Design calls:** the undo bar is drawn by the block, not the host's toast (a toast action needs a new effect member and a callback in both
hosts, both security paths); the axis is fixed by `from`/`to` (a data-derived axis moves while dragging and has no room after the last shift);
the drop position is sent as a fraction so no renderer does time arithmetic.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R3 | `kn_ui_core::models::record_list_views::tests::{move_writes_one_patch_with_if_match, unknown_key_or_lane_ignored, not_movable_without_edit_or_updated_at}` | unit |
| R3a, R10, C7 | `core_metadata::collection_schema::tests::bound_fields_are_marked`; `authz_it` definition read keeps the marker for a member; `record_list_views::tests::bound_lane_field_is_not_movable`; `drag-schedule.spec.ts › a lifecycle board offers no move` | kn-core; unit; `acceptance/ui-runtime/tests/drag-schedule.spec.ts` (new) |
| R4–R5 | `kn-protocol/ui/conformance/render/models/kn.record-list.move.json` (busy, kept place, re-read, warnings, second move ignored) | conformance (WASM and native) |
| R6 | `kn.record-list.move.json` (detail shown; stale; network); `drag-schedule.spec.ts › an overlapping drop snaps back with the range key's message` | conformance; suite |
| R7–R8 | `kn.record-list.move.json` (undo patch and its `If-Match`; refused undo); `drag-schedule.spec.ts › undo restores the old time and person` | conformance; suite |
| R9 | `kn.interval-tree.move.json` (dialog controls); `kn-sdk-web/packages/blocks/src/interval-tree/IntervalTree.test.tsx › move from the dialog by keyboard`; `list/ModelBodies.test.tsx` (new) `› the board's menu` | conformance; vitest |
| R11 | `record_list_views::tests::datetime_keeps_wall_time_across_dst` | unit |
| R12, C5 | `authz_it/list_views.rs` (each refusal); `kn.record-list.move.json` (end moves; another picked date field leaves it); `drag-schedule.spec.ts › a calendar drop moves start and end` | kn-core; conformance; suite |
| R13–R14 | `core_views` tests `interval_tree_move_is_checked` (each refusal); `kn-protocol/schemas/ui/view-corpus.v1.json` cases | kn-core unit; corpus, `check.ts` |
| R15–R17 | `kn_ui_core::models::interval_tree::tests::{lanes_by_id_with_empty_and_unassigned, clipped_and_outside_bars}`; `kn.interval-tree.move.json` | unit; conformance |
| R18 | `interval_tree::tests::{snaps_on_the_zone_clock, keeps_duration, date_field_snaps_to_day}` | unit |
| R19 | `interval_tree::tests::overlapping_bars_get_tracks` | unit |
| R20 | `kn_ui_core::models::tests::read_only_has_nothing_movable`; `kn-sdk-web/packages/mcp-view/src/host.test.ts`; `controller/tests.rs › a preview move is inert` | unit; vitest |
| R21 | `drag-schedule.spec.ts › touch: long press drags, swipe scrolls, tap selects`; `› compact offers Move only`; `kn-apple/Tests/KeltaKitTests/Render/DragMoveTests.swift` (new: a drop dispatches `move`) | suite; XCTest |
| C1–C4, C6 | covered by the rows above | |

Parity: the core decides `movable`, lanes, positions, the write and every message; web and Apple draw the model and send `move` and the dialog
events; the MCP view app draws read-only. No renderer has move logic beyond mapping a pointer to `to`. The watch draws no record list or timeline.

## 7. Contracts touched

`kn-protocol`: `render-models/kn.interval-tree.v1` (lanes, `from`, `to`, `movable`, `track`, `undo`, `error`, `moving`), `kn.record-list.v1`
(`movable` on cards and chips, `undo`, `error`, `moving`, the note, event names), `collection-schema.v1` (field `lifecycle`),
`list-view-modes.v1` (`calendar.endDateField`), `view-corpus.v1.json`, conformance fixtures, the regenerated `ui/mcp-view/catalog.json`,
generated types; the `kn.interval-tree` descriptor (minor version) and `kn-shell/catalog/components.json`; `blocks.move.*` messages.
**No OpenAPI change**: every write is the existing `PATCH`.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (the move action), `kn-sdk-web/CLAUDE.md`, `kn-core/CLAUDE.md`, `kn-apple/CLAUDE.md`, `specs/p2/28` (moves,
`endDateField`), this status line, `specs/p8/README.md` row 31.

## Unverified

Needs a device: how a long-press drag behaves against scrolling in iPad Safari and in the iOS app. The implementer tries R21 on the iOS
Simulator (Safari and the app) and says in the PR what was and was not tried.
