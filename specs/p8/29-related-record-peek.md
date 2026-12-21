# P8.29 — `kn.related-record`: the referenced record's card, and a peek on hover or focus

> **Status:** ⚪ Draft (2026-12-20). Written by an extractor session from a read of the code (§0); not yet reviewed, §5 holds the decisions
> for Craig. Slice D of [p8/23 §9](23-record-page-work-surface.md). Build after p8/23 (#1109): it reads its `keyFields`.
> **Security:** expected to touch a listed path (rule 10): `kn-apple/` (the card and peek) and `kn-protocol/ui/mcp-view/catalog.json`
> (generated when a runtime block is added). The implementing PR waits for Craig's review. No new effect and no change under
> `kn-ui-core`'s `egress/` or `read_only.rs`.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (descriptor, render model, fixtures), `kn-core/` (`core-views` admission),
> `kn-ui-core/` (model, lazy read), `kn-sdk-web/`, `kn-apple/`, `acceptance/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session.
> **Reference:** none needed. Today's Kelta showed a reference as a link only.
> **Source checked:** kn-dev `main` at `3113aae0e`.

## 0. Evidence

| # | Fact | Evidence |
|---|---|---|
| E1 | A reference on a detail shows the target's display value as a link to its record route. Nothing else of the target shows without navigating. | `kn-ui-core/crates/kn-ui-core/src/display.rs` `reference_of`, `record_route`; `kn-protocol/schemas/ui/render-models/kn.record-list.v1.schema.json` value `link` |
| E2 | A record detail already reads its record with `include` for up to 10 readable references, whole included resources, and labels them from that. | `models/record_detail.rs` `include_of`, `MAX_INCLUDE` (:37), `read`; `models/record_list.rs` `references_in` |
| E3 | An included resource is served under its own collection and field policy as the caller reads it; a hidden relationship exposes no linkage. | p2/24 R2. *How an include behaves for a target record the caller may not read (row level) is not verified.* |
| E4 | A reference not in the include (over the cap, or the include refused) is read in a follow-up `GET`; a refused one is marked and shows as unavailable. | `models/record_list.rs` `read_reference_targets`; value kind `unavailable`; `read_only.rs` `reference_refused` |
| E5 | No hover or focus preview exists. `kn.popover` is code-only (`placements: []`). | grep of `kn-sdk-web/packages/blocks/src` and `components.json` |
| E6 | p8/23 adds `keyFields` to a collection: at most 6 fields a user scans for, filtered to what the caller reads. | p8/23 R8, R9 (PR branch `record_view.rs`) |
| E7 | The record blocks refuse a `kn.record-field`, header or related list with no `kn.record-detail` ancestor. | `kn-core/crates/core-views/src/record.rs` `placement` |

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
| R2 | It must have a `kn.record-detail` ancestor (`VIEW_COMPONENT_PLACEMENT`, E7). |
| R3 | At publish and on an assigned view: `field` unknown, not a to-one reference, or a reference to a system collection with a sibling naming the target, is `meta.diagnostic` `VIEW_PROP_INVALID` at `…/props/field` (`VIEW_FIELD_UNKNOWN` for an unknown name); a name in `fields` unknown in the target is `VIEW_FIELD_UNKNOWN`, and a write-only or long one `VIEW_PROP_INVALID`, each at its pointer. The target collection is loaded into the check's catalog with the view's own (mirrored in `kn-ui-core` `check.rs` and `@kn/blocks` `check.ts`). |
| R4 | With no `fields`, the card shows the target's `keyFields` (E6). With neither, it shows the display value and the link only. A collection's choice is data; the block never guesses fields. |
| R5 | The card shows, in order: the title, the target's display value with its collection icon, then each chosen field with its label and value formatted as on a record page (p8/14 display, tones, flags), and **Open**, which follows the target's record route. A field with no value shows a dash. |

### B. What may be seen

| # | Rule |
|---|---|
| R6 | The target is read as the caller (E2, E3): owner scope, record authorization and field security apply. A field the caller may not read is left out of the card entirely (no label, no dash). |
| R7 | A null reference shows "None" and no link. A target the caller cannot read, or that is gone, shows the reference as **unavailable** with no field values and no link, and the same state for both: the card reveals nothing about which. |
| R8 | The page's own record does not change what the card reads: it uses the included resource when the detail read holds it (E2), otherwise one `GET` of the target, shared by every card and peek of that record on the page. A record edit, save or p8/23 action re-reads it with the page. |
| R9 | A card or peek records nothing in the user's recents (`ui.recent`, p8/27 R7): the user did not open the record. |

### C. The peek

| # | Rule |
|---|---|
| R10 | With `variant: chip` the block shows the display value as a link and, on pointer hover or keyboard focus, a popover holding R5's card. With `variant: card` the card is inline and there is no peek. |
| R11 | A reference value shown by a `kn.record-field` on a record detail offers the same peek, with no prop: its fields are the target's `keyFields` (R4). A target with no `keyFields` offers no peek. (§5 Q1) |
| R12 | The peek opens after 400 ms of hover or at once on focus. It stays while the pointer is over the chip or the popover or focus is inside it, closes 150 ms after both leave, and closes on `Escape` without moving focus (WCAG 1.4.13: dismissible, hoverable, persistent). Only one is open. It opens nothing on a click or tap: that follows the link, as today. |
| R13 | The popover is a non-modal `dialog` named by the display value, reachable by `Tab` from the chip; the chip carries `aria-describedby` while it is open. |
| R14 | A peek's read starts only when the peek opens (and only if R8's include lacks the record). While it loads the popover shows a skeleton; a failure shows R7's unavailable state. Closing cancels a pending read. |
| R15 | Touch with no hover has no peek on tap. On iPhone a long press shows the same content as a context-menu preview; iPad and Mac with a pointer hover. |

### D. Parity

| # | Rule |
|---|---|
| R16 | The core builds the card model (title, value, icon, rows with formatted values and tones, link, `status`: `ready`, `loading`, `unavailable`, `empty`) and the same object as the `peek` of a reference value; renderers draw it and handle pointer, focus and timing only. A renderer sends one event, `peek {field}`, to have the core read a target that is not yet held. |
| R17 | Web (and the MCP view app, which draws the web renderer): a Radix popover already in `@kn/ui`, no new dependency. Apple: a card view, a hover popover on Mac and iPad, a context-menu preview on iPhone. Watch: no card. In a read-only session the card and peek read as usual (`GET` only) and **Open** follows the host's link handling (p8/10). |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | A reference value on a record detail gains a peek (R11). | yes | "See the person on a shift without a click" (p8/23 §9 D), on pages nobody authored. |
| C2 | A detail now loads the target's definition for `keyFields` where it did not need it. | no | Labels already load it (E4). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Editing the target in the card | A card is a read; editing is its record page or a drawer (p8/28). | §1 |
| Peeks in list cells, the tree, the calendar | A list with 50 rows would need its own include and cap rules; later slice. | §1 |
| Actions on the card | p8/23 record actions belong to the record's own page. | design |

## 5. Decisions needed

- **Q1. Peek on every reference value of a record detail (R11), or only on the block?** Recommend R11: the default page is where nobody writes a view, and `keyFields` already says what to show. No is one rule removed.
- **Q2. Does `keyFields` double as the card's default, or should a collection name `peekFields`?** Recommend reuse (R4): one list of "what you scan for" (rule 1 with no new attribute).
- **Q3. A card for a reference field on the default record page's rail by opt-in?** Recommend not now: a view places the card; a `relatedRecords` collection attribute would be a second layout language.
- **Q4. Should the include cap of 10 (E2) rise?** Recommend no; R8's per-target `GET` covers the rest.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R3 | `core-views::record::tests::related_record_admission` (no ancestor, not a reference, bad target field, long type); corpus cases, mirrored | unit |
| R4, R5 | `kn-ui-core models::related_record::tests::{fields_prop, key_fields_default, title_only}`; fixture `render/models/kn.related-record.json` | unit, conformance |
| R6, R7 | `acceptance/ui-runtime/tests/related-record.spec.ts › hidden field absent; unreadable and deleted target look alike` | Kelta Next suite |
| R8, R14 | `models::related_record::tests::{uses_include, one_get_shared, peek_reads_once, close_cancels}` | unit |
| R9 | `related-record.spec.ts › a peek adds no recent` (after p8/27 builds `ui.recent`; skipped until then) | Kelta Next suite |
| R10–R13 | `@kn/blocks` `RelatedRecord.test.tsx › hover delay, focus opens, escape, one open, tap follows link` | unit |
| R11 | `related-record.spec.ts › the default page peeks a reference with key fields and not one without` | Kelta Next suite |
| R15 | `kn-apple` `KeltaKitTests` long-press preview from the shared fixture | unit |
| R16, R17 | fixtures replayed by `render_fixtures.rs`, `conformance.test.ts`, Apple's replay; `@kn/mcp-view` `host.test.ts › a peek sends only GET` | conformance, unit |
| C1–C2 | covered by R11 and R8 | |

## 7. Contracts touched

`kn-protocol`: descriptor `kn.related-record` 1.0.0 (generated catalog and MCP view catalog), `ui/render-models/kn.related-record.v1`,
the reference value of `kn.record-detail` / `kn.record-field` render models gains `peek`, view corpus and fixtures. `view.v1` is unchanged.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (the card model and lazy read), `kn-sdk-web/CLAUDE.md`, `kn-apple/CLAUDE.md`, `kn-mcp/docs/agents/views.md`,
`specs/p8/23` (§9 row D), `specs/p8/README.md` (row 29), this status line.

## 9. Not verified

- E3's row-level behavior of `include`: whether a target the caller may not read is omitted, marked or refuses the whole read. R7 holds either way, but R8's "uses the included resource" depends on it.
- Whether the Apple renderer can read hover on iPad with the tree model it has.
- Whether `describe_view_components` needs any change for the new block (p8/17 reads the catalog).
