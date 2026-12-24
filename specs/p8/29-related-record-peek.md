# P8.29 — `kn.related-record`: the referenced record's card, and a peek on hover or focus

> **Status:** 🟡 Built, in review (2026-12-22). Q1–Q4 decided on Craig's delegation (§5). Black-box cases in `acceptance/ui-runtime` not yet run on a stack. Slice D of
> [p8/23 §9](23-record-page-work-surface.md).
> **Depends on:** p8/23 (built, #1109): it reads `keyFields`. No hard dependency on p8/28; built after it, a peek also works inside a drawer.
> **Security:** touches listed paths (rule 10; §7). The implementing PR waits for Craig's review. No new effect.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/` (`core-views` admission, `core-authz` check catalog),
> `kn-ui-core/` (model, lazy read), `kn-sdk-web/`, `kn-apple/`, `kn-mcp/` (view version), `acceptance/` · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta showed a reference as a link only.
> **Source checked:** kn-dev `main` at `a19c5e04b`.

## 0. Evidence

| # | Fact | Evidence |
|---|---|---|
| E1 | A reference on a detail shows the target's display value as a link to its record route. Nothing else of the target shows without navigating. | `kn-ui-core/crates/kn-ui-core/src/display.rs` `reference_of`, `record_route` |
| E2 | A record detail reads its record with `include` for up to 10 readable references, whole included resources. A reference not covered is read in a follow-up list read by id, whose whole rows are kept (`refs`). | `models/record_detail.rs` `include_of`, `MAX_INCLUDE`; `models/record_list.rs` `read_reference_targets`, `references_in` |
| E3 | An included resource is served under its own collection and field policy. A target the caller may not read by row, or that is gone, is absent from `included` and from the follow-up read, with no error; the linkage stays on the record. A denied collection runs no query. A hidden relationship exposes no linkage. | `kn-core/crates/core-query/src/include.rs` `run` (each level queries with its scope); `core-api/src/records.rs` `compound`; p2/24 R2 |
| E4 | Such a reference already draws as **unavailable** (empty text, no link), the same for every cause. A null reference draws as empty. | `display.rs` `"reference"` |
| E5 | A target's definition is read only for a label the server did not give, so a detail does not always hold it. | `record_list.rs` `read_reference_targets` (`displayLabel` rows read none) |
| E6 | No hover or focus preview exists. `kn.popover` is code-only (`placements: []`); `@kn/ui` has a `Popover` on Radix. | `kn-sdk-web/packages/ui/src/overlays.tsx` |
| E7 | A collection's `keyFields`: at most 6 fields a user scans for; the core drops names the served definition lacks, write-only fields and long types. | p8/23 R8, R9; `kn-ui-core/…/record_view.rs` `highlight_fields_of` |
| E8 | The record blocks refuse a `kn.record-field`, header or related list with no `kn.record-detail` ancestor. The publish check loads each named collection's field facts in `core-authz`; the facts do not say write-only or long. | `kn-core/crates/core-views/src/record.rs` `placement`, `record_collections`; `core-authz/src/views.rs` |

## 1. Scope

Inventory rows: `shell.record-pages` (extended). No row changes status.

A record page says who or what a record points at without a click: a card with the chosen fields of the referenced record, or a compact chip
that opens that card on hover or focus. Read as the caller; nothing is shown that the caller could not open. Gate suite moved: `ui-runtime`
(`related-record` cases).

Out of scope: a to-many card (that is `kn.related-list`), a card outside a record detail, editing the target, a reference column in a list or
table getting a peek, polymorphic references (p8/25's `record` field).

## 2. Behavior to keep

Kept: the reference link and its route (E1); `kn.record-field`'s editing; p8/14's value display; p8/10's read-only session.

### A. The block

| # | Rule |
|---|---|
| R1 | New runtime block `kn.related-record` 1.0.0, placements `view`, renderers `web` and `apple`. Props: `field` (required: a to-one reference field, `LOOKUP` or `MASTER_DETAIL`, of the enclosing record's collection), `fields` (optional, up to 6 field names of the target), `title` (optional; default the field's label), `variant` (`card` default, or `chip`). |
| R2 | It must have a `kn.record-detail` ancestor (`VIEW_COMPONENT_PLACEMENT`, E8). |
| R3 | At publish and on an assigned view: an unknown `field` is `VIEW_FIELD_UNKNOWN`, one that is not a to-one reference with a fixed target is `VIEW_PROP_INVALID`, both at `…/props/field`; a name in `fields` unknown in the target is `VIEW_FIELD_UNKNOWN` at its pointer. The check's catalog therefore also loads the target of each such field (`core-authz`, mirrored in `kn-ui-core` `check.rs` and `@kn/blocks` `check.ts`). Write-only and long fields are not refused; R6 drops them, as for `keyFields`. |
| R4 | With no `fields`, the card shows the target's `keyFields` (E7). With neither, it shows the display value and the link only. A collection's choice is data; the block never guesses fields. |
| R5 | The card shows, in order: the title, the target's display value with its collection icon, then each chosen field with its label and value formatted as on a record page (p8/14 display, tones, flags), and **Open**, which follows the target's record route. A field with no value shows a dash. |

### B. What may be seen

| # | Rule |
|---|---|
| R6 | The target is read as the caller (E2, E3): owner scope, record authorization and field security apply. A field absent from the served definition (the caller may not read it), write-only or of a long type is left out of the card entirely: no label, no dash. |
| R7 | A null reference shows "None" and no link. A target the caller cannot read, or that is gone, shows the reference as **unavailable** (E4) with no field values and no link, one state for both: the card reveals nothing about which. A hidden `field` shows the block as nothing. |
| R8 | The core uses the record the detail already holds: the included resource, else the `refs` row (E2). With neither, one `GET /api/<target>/<id>`, shared by every card and peek of that record on the page; none when the caller has no read on the collection. A record edit, save or p8/23 action re-reads it with the page. |
| R9 | A card or peek only reads. It writes nothing, and so records nothing in the user's recents (p8/27 R7): the user did not open the record. |

### C. The peek

| # | Rule |
|---|---|
| R10 | With `variant: chip` the block shows the display value as a link and, on pointer hover or keyboard focus, a popover holding R5's card. With `variant: card` the card is inline and there is no peek. |
| R11 | A reference value in a record detail's field list, or in a `kn.record-field`, offers the same peek with no prop: its fields are the target's `keyFields`. A target with none offers no peek. Header highlights offer none. To know, the detail reads each referenced collection's definition once (E5, batched and cached); the link draws at once and gains the peek when it arrives. |
| R12 | The peek opens after 400 ms of hover or at once on focus. It stays while the pointer is over the chip or the popover or focus is inside it, closes 150 ms after both leave, and closes on `Escape` without moving focus, before any drawer under it (p8/28 R6) (WCAG 1.4.13: dismissible, hoverable, persistent). Only one is open. A click or tap follows the link, as today. |
| R13 | The popover is a non-modal `dialog` named by the display value, reachable by `Tab` from the chip; the chip carries `aria-describedby` while it is open. |
| R14 | R8's `GET` for a peek starts only when the peek opens. While it loads the popover shows a skeleton; a failure shows R7's unavailable state. Closing cancels a pending read. |
| R15 | Touch with no hover has no peek on tap. On iPhone a long press shows the same content as a context-menu preview; iPad and Mac with a pointer hover. |

### D. Parity

| # | Rule |
|---|---|
| R16 | The core builds the card model (title, value, icon, rows with formatted values and tones, link, `status`: `ready`, `loading`, `unavailable`, `empty`) and puts the same object as `peek` on a record detail's reference field; renderers draw it and handle pointer, focus and timing only. A renderer sends `peek {field}` to have the core read a target it does not hold, and `peekClose {field}` to cancel. |
| R17 | Web (and the MCP view app, which draws the web renderer): `@kn/ui`'s popover, no new dependency. Apple: a card view, a hover popover on Mac and iPad, a context-menu preview on iPhone. Watch: none. In a read-only session the card and peek read as usual (`GET` only) and **Open** follows the host's link handling (p8/10). |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | A reference value on a record detail gains a peek (R11). | yes | "See the person on a shift without a click" (p8/23 §9 D), on pages nobody authored. |
| C2 | A detail reads the definitions of referenced collections it did not need before. | no | R11 needs `keyFields`. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Editing the target in the card | A card is a read; editing is its record page or a drawer (p8/28). | §1 |
| Peeks in list cells, the tree, the calendar | A list with 50 rows would need its own include and cap rules; later slice. | §1 |
| Actions on the card | p8/23 record actions belong to the record's own page. | design |

## 5. Decisions

Decided 2026-12-21 on Craig's delegation.

- **Q1.** Peek on every reference value of a record detail (R11), not only on the block: the default page is where nobody writes a view.
- **Q2.** The card's default is `keyFields` (R4); no separate `peekFields`.
- **Q3.** No card on the default page's rail by opt-in: a view places the card.
- **Q4.** The include cap stays 10 (E2); R8 covers the rest.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R3 | `related_record_admission` (no ancestor, unknown field, not a reference, unknown target field) in `core-views/src/tests.rs`; a `core-authz` views test that the target is loaded; corpus cases in `view-corpus.v1.json`, mirrored by `check.test.ts` and `check.rs` | unit |
| R4, R5 | `fields_prop`, `key_fields_default`, `title_only` in new `kn-ui-core/src/models/related_record.rs`; fixture `ui/conformance/render/models/kn.related-record.json` | unit, conformance |
| R6, R7 | `acceptance/ui-runtime/tests/related-record.spec.ts › hidden field absent; unreadable target unavailable; deleted target none` | Kelta Next suite |
| R8, R14 | `uses_included_then_refs`, `one_get_shared`, `no_read_without_permission`, `peek_reads_once`, `close_cancels` in `models/related_record.rs` | unit |
| R9 | `related-record.spec.ts › a card and a peek send only GETs` | Kelta Next suite |
| R10, R12, R13 | `@kn/blocks` `RelatedRecord.test.tsx › hover delay, focus opens, escape, one open, tap follows link` | unit |
| R11 | `related-record.spec.ts › the default page peeks a reference with key fields and not one without` | Kelta Next suite |
| R15 | `kn-apple` `KeltaKitTests` long-press preview from the shared fixture | unit |
| R16, R17 | fixtures replayed by `render_fixtures.rs`, `conformance.test.ts`, `RenderFixtureTests`; `@kn/mcp-view` `host.test.ts › a peek sends only GET` | conformance, unit |
| C1–C2 | covered by R11 | |

## 7. Contracts, security paths, size

**Contracts (`kn-protocol`):** descriptor `kn.related-record` 1.0.0 (generated catalogs, `renderer-web.json`, `renderer-apple.json`, the MCP view
catalog), `render-models/kn.related-record.v1`, `peek` on the field model of `kn.record-detail.v1` and `kn.record-field.v1` (not on the shared
`display` shape), view corpus and fixtures. `view.v1` and `errors.yaml` are unchanged. `describe_view_components` reads the catalog; no change.

**Listed security paths touched** (`.github/security-paths.yaml`): `/kn-core/crates/core-authz/` (R3); `/kn-apple/`; `/kn-protocol/ui/mcp-view/`;
`/kn-sdk-web/packages/mcp-view/`; `/kn-mcp/crates/` and `/kn-protocol/modules/kn-mcp/` (the version bump a rebuilt view needs). Not touched:
`core-query`, `egress/`, `read_only.rs`, `ui-core/src/host/`.

**Size:** one PR, about 30 files and 1,500 hand-written lines, plus generated catalogs and bundles.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (the card model and lazy read), `kn-sdk-web/CLAUDE.md`, `kn-apple/CLAUDE.md`, `kn-mcp/docs/agents/views.md`,
`specs/p8/23` (§9 row D), `specs/p8/README.md` (row 29), this status line.
