# P6.18 — Form layouts: design a form from scratch, then fill and sign it (security)

> **Status:** ⚪ Draft (2026-12-30), for Craig's review. Nothing is built. §5 has four questions. The security reviewer bot has
> not reviewed it. §4 names what a scratch prototype proved and what it did not.
> **Security slice:** it adds a second source for the PDF a person signs, and changes the renderer every tenant's documents run
> on. Craig reviews the spec and its PRs (CLAUDE.md rule 10); the reviewer bot reviews the spec.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-shell/`, `acceptance/`, `inventory/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none. Today's Kelta has no document templates and no forms.
> **Source checked:** kn-dev `main` at `a88f9543a`, 2026-12-30.
> **Builds on:** p6/12 (documents), p6/17 (form documents). **Amends:** p6/12 C4, C18, C20, C32; p6/17 R1, R2, R3, R7, R36, R37,
> R38, R39 and Contract A. Each gets a status-line note in the build PR.

Terms of p6/12 and p6/17 are used as defined there. "C6" alone is p6/12's; "p6/17 R7" is always written in full; "R1" alone is
this spec's.

## 1. Scope

Inventory rows: new `documents.layout-blocks` and `documents.form-layouts` (§8).

**The job.** An organization must collect and keep a signed form, and nobody hands it a usable PDF: the form is its own, or it
wants its own version of a known one. It designs the form in Kelta Next, as closely ruled and boxed as an official form, and the
person fills and signs it as they would any other.

**Two parts.**

- **A. Layout blocks.** p6/12's block tree can print a letter or an invoice, but not a ruled form. It gains a static grid, text
  sizes, a checkbox, a dot leader and a font with Arial's widths. Every document template gets them, not only forms.
- **B. Form layouts.** A form template takes a `layout`, a block tree with answer boxes in it, in place of an uploaded PDF.
  Everything after that is p6/17: start, prefill, answer, review, sign, write, keep, download.

**The idea in one line.** Core draws the layout once into a blank PDF, reads where each answer box landed, and from then on that
PDF **is** the form's source. So no rule about answers, protected values, reviews or signatures changes.

**Worked example.** Page 1 of the US Form W-4 (2027), rebuilt from blocks: ruled and shaded sections, six amounts, one choice of three,
two checkboxes, an encrypted number and a signature. It is the measure of part A because it is hard, not because a tenant should
rebuild it: where an official PDF exists, p6/17's upload is the better source, and a rebuilt government form may have to meet the
issuer's rules for substitutes. That is for the tenant's counsel. Nothing about this form is in code or in the repository.

### Terms

| Term | Meaning |
|---|---|
| layout | A form template's block tree: page setup, style, header, footer and body, with answer boxes. |
| answer box | A place in a layout reserved for one form field, one option of a choice, the signature or its date. |
| laid-out source | The PDF core draws from a layout, with every answer box empty. |

## 2. Behavior

### A. Layout blocks, for every document template

| # | Rule |
|---|---|
| R1 | **`grid` is a block** of fixed columns and rows: `{type: grid, columns, rows}`. It holds the template's own cells and never repeats per record; `table` stays the block for related records. `columns` is 1–24 widths, each `{mm}` or `{fr}`. A row is `{cells, height?}`. A cell is `{blocks, colSpan?, rowSpan?, borders?, padding?, fill?, align?, verticalAlign?, size?, lineHeight?, spacing?}`, and its `blocks` are any blocks, a grid included. |
| R2 | **Cells fill the columns exactly.** Counting spans, every row covers each column once: a gap, an overlap or a span past the last column or row is `400 documentGridInvalid` at the cell, with `meta.reason` `gap`, `overlap` or `span`. An empty cell is written, as `{"blocks": []}`. |
| R3 | **Row height** is absent (as tall as its content), `{min: mm}` (at least this) or `{exact: mm}`. A row never breaks across pages unless its height is absent. Content taller than an `exact` row is **never cut silently**: it is drawn whole, over what follows, and named. In a document it is the warning `cellOverflow` with the count, as `missingGlyphs` is, on the preview and on the generated document; in a form layout it refuses the save (R16). |
| R4 | **Borders, padding, fill.** `borders` has `top`, `right`, `bottom`, `left`, each `{width, color?}`, 0.25–6 pt, default none and the text colour. Where two cells share an edge and both name it, the later cell in reading order wins, so an edge is drawn once. `padding` is per side, 0–50 mm, default 1 mm. `fill` is a colour (a theme token or `#rrggbb`). |
| R5 | **Two grids in a row touch.** A `grid` has no space above or below it; a `spacer` adds some. A form is a stack of grids with different columns, and any gap between them would break its rules. |
| R6 | **Text size.** `text` and `field` inlines take `size`, 4–72 pt. A cell takes `size`, `lineHeight` (1.0–2.0) and `spacing` (between its paragraphs, 0–50 mm) for everything in it. The template's own `style.size` keeps its 6–24. |
| R7 | **`checkbox` is an inline**: `{type: checkbox, when, size?}`, a square of 4–40 pt (default 8) with a cross when the condition `when` holds. `when` is p6/12's condition on the root record, with its checks (`400 documentConditionInvalid`) and its place in the fields used (C15). A null value never ticks it. |
| R8 | **`leader` is an inline**: dots that fill the rest of its line. Two on one line share the space. |
| R9 | **The font `arimo`** joins C20's vendored set in regular, bold, italic and bold italic: a free font with Arial's letter widths, so a form designed for Arial or Helvetica breaks its lines nearly alike. Pinned by `sha256`, its licence file beside it, and passed to the renderer only when a template uses it. |
| R10 | **The same guarantees.** C6's checks reach every inline inside a cell, at its own pointer. Every node counts toward `documents.templates.max-blocks`, a grid's rows and cells included, and toward depth 16. No text or value becomes Typst source (C19): the source holds numbers the compiler formats, its own words and indices. |
| R11 | **`document-templates` still never shows an encrypted field** (C6). A document that needs one is a form, whose PDF is sealed (p6/17 R31). |

### B. A form template with a layout

| # | Rule |
|---|---|
| R12 | **One source.** A `form-templates` item has exactly one of `source` (p6/17 R2) and `layout`: both or neither is `400 formSourceRequired`. `layout` has `page`, `style`, `theme`, `header`, `footer`, `firstPage` and `body`, with `document-template.v1`'s definitions and part A. Unlike `source` it is shown in history, diffs and exports as what it is, structured JSON. A template may change from one to the other: a new version, which touches no form already started (p6/17 R7). |
| R13 | **A layout is the same for everyone.** It may hold static text, images, `grid`, `columns`, `list`, `spacer`, `divider`, `pageBreak`, `pageNumber`, `pageCount`, `leader` and the answer boxes of R14. It may not hold anything that depends on a record, the reader or the time: `field`, `fields`, `table`, `richText`, `if`, `checkbox`, `generatedAt`, or a `link`, which a signed form cannot carry (p6/17 R20). Each is `400 formLayoutInvalid` at its pointer, `meta.reason: notAllowed`. A record's value reaches the page as a form field with a `prefill`, `locked` when the signer may not change it, so it is frozen, checked and signed with the rest. |
| R14 | **Answer boxes.** `answer` (block): `{field, height, width?, align?}` in mm, as wide as its cell by default. `answerMark` (inline): `{field, option?, size?}`, a drawn square, for a `checkbox` or one option of a `choice`. `signature` and `signedOn` (blocks): `{height, width?}`. `statement` (inline): the template's `signature.statement`, so the page and the evidence can never disagree. An answer box draws nothing itself but `answerMark`'s square: lines and boxes are the grid's. It is never split across pages. |
| R15 | **Each thing has its one place.** Every field has exactly one `answer`, or one `answerMark` for a checkbox, or one `answerMark` per option of a choice; `signature` appears once, `signedOn` at most once, `statement` once. None may be in the header or footer, which repeat. Otherwise `400 formLayoutInvalid` with `meta.reason`: `unknownField`, `unknownOption`, `notPlaced`, `placedTwice`, `wrongKind`, `repeated`. With a `layout`, a field, an option and `signature` may not carry `place`, `datePlace` or `pdfField`: the layout says where they are. |
| R16 | **The save lays it out**, when `layout`, `fields` or `signature` changed. After those checks, core draws the layout in the sandbox, in a preview slot. More pages than `documents.forms.max-pages` or a PDF over `documents.forms.max-source-bytes` is `400 formSourceTooLarge`. A box that does not lie wholly on its page is `400 formPlaceInvalid`. Content taller than its `exact` row is `400 formLayoutOverflow` at the row. Characters the font cannot draw are `400 formLayoutGlyphs` with their count, since a form somebody signs may not show empty squares. Then it draws the blank form of p6/17 R25 over the laid-out source, as a save with a `source` does. A busy renderer is `503`, as there. |
| R17 | **The first start freezes it.** The revision of p6/17 R7 stores the laid-out source as its `source`, that file's SHA-256, the page sizes, the blank PDF, and a definition in which every field, option and the signature carry the `place` read from the layout, in PDF points. A later release of the renderer, a font or an image asset therefore never moves a line of a form already started. The start draws the layout anew, so an image edited since the save shows. If the result no longer passes R16, the start is `422 FORM_TEMPLATE_UNAVAILABLE`, as p6/17's is for a limit lowered since. The revision keeps `layout` too, for history; nothing reads it again. |
| R18 | **After the revision, one path.** Prefill, answers, hints, review, content, digest, signature, writes, reading, keeping, audit and erasure are p6/17 R8–R35, unchanged and with no branch on where the source came from. The content's source SHA-256 (p6/17 R17) covers the wording, because the laid-out source holds all of it. |
| R19 | **The app sees no difference.** `include=form` answers the same `form-definitions`, places and page sizes included, and never says which kind of source the form has. `layout` is not in it; the blank PDF is. |
| R20 | **References.** An image in a layout is a reference to `document-assets`, with p6/12's asset limits and delete guard. Editing an asset or a theme never changes a revision, and makes no new version of the template. So once a version has been started, the edit shows only after the template is saved with a change; the editor says so. |
| R21 | **Values are drawn in Noto Sans**, as on an uploaded form (p6/17). What the organization wrote and what the person entered stay easy to tell apart. |

### C. Setup screens (kn-shell)

| # | Rule |
|---|---|
| R22 | **The New page has three choices** (p6/17 R36): **Design a document**, **Design a form** and **Use a PDF form**. **Design a form** asks for a name and the collection, and creates an inactive template with a one-column layout: its name as a heading, the statement, a signature and a date. |
| R23 | **Grid tools in both editors.** The palette gains grid, checkbox and leader. In a grid an admin adds, removes and resizes columns and rows, merges and splits cells, and sets borders, fill, padding, alignment, size and height for the selected cells together. All of it works by keyboard. Borders have presets: none, all, outside, bottom. |
| R24 | **`kn.form-template-editor` with a layout** shows the document editor's canvas in place of the page image, with p6/17's field list, field form, rules, writes, settings and history beside it. Unplaced fields come first in the list. Dragging a field onto the page, or **Place** by keyboard, puts its answer box in the selected cell: one mark per option for a choice, each with its label. Removing a box leaves its field in the list as unplaced. |
| R25 | **Preview** (p6/17 R38) accepts a `definition` with a `layout`. It lays the form out, draws the sample values over it and answers the page images. A problem of R15 or R16 is answered at its pointer and shown at its block. |
| R26 | **A new edition** is a copy under a new key with its own dates (p6/17 R39's usual path). Uploading a PDF into a form with a layout is not offered. |

## 3. Contract

Written before any code (rule 9): `document-template.v1.schema.json` gains `grid`, `checkbox`, `leader`, `size` and `arimo`;
`form-template.v1.schema.json` gains `layout` and makes `source` one of two; the WIT goes to `kn:render/renderer@1.2.0`.

```json
{
  "key": "equipment-loan", "label": "Equipment loan agreement", "collection": "loan", "signer": "borrower.user",
  "fields": [
    {"name": "borrower", "label": "Borrower", "type": "text", "prefill": "borrower.name", "mode": "locked", "required": true},
    {"name": "taxNumber", "label": "Tax number", "type": "text", "prefill": "borrower.taxNumber", "required": true, "hintLength": 4},
    {"name": "term", "label": "Term", "type": "choice", "required": true, "options": [
      {"value": "month", "label": "One month"}, {"value": "year", "label": "One year"}]}],
  "signature": {"statement": "I have received the equipment and will return it in the same condition."},
  "layout": {
    "page": {"size": "LETTER", "margin": {"top": 12, "right": 12, "bottom": 12, "left": 12}},
    "style": {"font": "arimo", "size": 9},
    "body": [
      {"type": "grid", "columns": [{"fr": 3}, {"fr": 1}], "rows": [
        {"height": {"exact": 9}, "cells": [
          {"size": 7, "borders": {"top": {"width": 1}, "right": {"width": 0.5}, "bottom": {"width": 0.5}}, "blocks": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Borrower"}]},
            {"type": "answer", "field": "borrower", "height": 4.5}]},
          {"size": 7, "borders": {"top": {"width": 1}, "bottom": {"width": 0.5}}, "blocks": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Tax number"}]},
            {"type": "answer", "field": "taxNumber", "height": 4.5}]}]},
        {"cells": [{"colSpan": 2, "blocks": [
          {"type": "paragraph", "content": [
            {"type": "answerMark", "field": "term", "option": "month"}, {"type": "text", "text": "  One month    "},
            {"type": "answerMark", "field": "term", "option": "year"}, {"type": "text", "text": "  One year"}]}]}]}]},
      {"type": "paragraph", "content": [{"type": "statement"}]},
      {"type": "columns", "columns": [
        {"width": 3, "blocks": [{"type": "signature", "height": 10}, {"type": "divider"}]},
        {"width": 1, "blocks": [{"type": "signedOn", "height": 10}, {"type": "divider"}]}]}]}
}
```

**The renderer.** `render` answers two more lists, both empty for a document template without the new nodes: `boxes`, each
`{pointer, page, x, y, width, height}` in points from the page's top left, and `overflows`, the pointers of `exact` rows whose
content is taller. A layout is a `render` with no values; its result goes to `render-form` as `source`. The guest still imports
nothing and gains no export. `warning-code` gains `cell-overflow`.

**Storage.** `form_template` gains `layout jsonb`, `source` becomes nullable, and a check holds exactly one of them. No other table
changes: `form_template_revision.source` holds the laid-out source.

**Field error codes** (new): `documentGridInvalid`, `formSourceRequired`, `formLayoutInvalid`, `formLayoutOverflow`,
`formLayoutGlyphs`. No new top-level code, route, permission, event or setting. A layout is bounded by
`documents.templates.max-blocks` and `max-assets`, and by p6/17's `documents.forms.*`.

## 4. Design calls, and what is not built

| # | Call | Why |
|---|---|---|
| D1 | **A layout becomes a source PDF; the signing path does not learn about layouts.** | The alternative is one render that places static text and answers together. That needs a second way to draw the review and the signed PDF, a second content definition and a second proof that they agree, on the most sensitive path of the slice. Here the only new thing before the revision is a PDF core made itself, and after it there is nothing new (R18). |
| D2 | **A layout holds no record values.** | With values in it, two people would sign two different sources under one template version, and a revision could no longer be frozen once. A `locked` field does the job where a value has its own box. Running text around a value ("I, …, agree") is the case it does not cover: Q2. |
| D3 | **`layout` is an attribute of `form-templates`, not a link to a `document-templates` item.** | A link would let an edit elsewhere change what a form says, and the two allow different nodes (R13). The schema definitions, the compiler and the editor's canvas are shared. |
| D4 | **A static `grid` beside `table`.** | `table` is one row per related record, with a header that repeats. Merged cells, exact heights and borders per side make no sense for it, and a table that is sometimes static would be two blocks with one name. |
| D5 | **Exact heights exist, and overflow is always named.** | Ruled forms need them. The prototype showed the danger: a caption one word too long was drawn over the next row, and only a person looking would have seen it. |
| D6 | **Arimo, not Arial or Helvetica.** | Those are not free to vendor. The build confirms the licence of the exact files it pins. |

**What a prototype showed** (2026-12-30; a scratch copy of `documents-render` at `a88f9543a`, not in the repository):

| Tried | Result |
|---|---|
| The worked example with today's blocks | All wording and values on one page, but no boxes, shading, small captions or leaders; checkboxes had to be images. |
| The same with a grid, sizes, a checkbox and a leader | Judged by eye, very close to the official page. 262 nodes, against `max-blocks` 2000. It rendered in about 0.04 s, natively, not in the sandbox. |
| The laid-out PDF as a form's source | `render-form` accepted both PDFs and drew a value over each. |
| Reading a box's place from the laid-out page | The page reported the position of all five drawn checkboxes, some inside nested cells. A mark that `render-form` drew at each position fell inside its box, by eye. Only the top left corner was read, not the size. |

The prototype used a Mac's Arial in place of Arimo, page 1 only, and no answer boxes, exact-overflow check or editor. **Spike S1**,
before any other code: in the sandboxed component, lay out a two-page form with every kind of answer box, nested two grids deep and
after a page break; compare each reported box with where `render-form` then draws a frame (within 0.5 pt); and measure fuel, memory
and the guest's size with the change. No-go is a box whose reported place is wrong in any nesting.

| Not built | Why, and the seam |
|---|---|
| Calculated fields (a total of two amounts) | p6/17 has none either: an uploaded form has the same need. A formula on a form field is its own slice, for both sources. |
| Sections that show or hide by an answer | The page is fixed once started (D1). An app can hide its own inputs, and a rule can refuse a combination. |
| Rows the signer adds (a list of dependants) | Needs repeating answers in p6/17's fields. Designed rows cover a fixed maximum. |
| Several signers | p6/17 §4: `signature` becomes a list there first. |
| Turning an uploaded PDF into a layout | Would guess at structure. The upload already works as it is. |
| Outlined text, rotated text, free placement at x and y, background images | No form needed them beyond ornament; an image covers a logo or a stylized year. |
| Tenant fonts | C20 and p6/12 §4. |
| Accessible (tagged) output | As p6/17 §4: the app's form is the accessible path. |

## 5. Questions for Craig

- **Q1. One slice or two?** Part A alone improves every invoice and letter. **Recommendation:** one spec, two PRs: A with the
  document editor's grid tools, then B. B needs all of A's renderer work.
- **Q2. May a form's running text hold a record's value ("I, Jordan Sample, agree…")?** R13 says no: a value has its own box.
  Contracts need it. **Recommendation:** not in this slice. It becomes possible by laying out one source per form document in place
  of one per version, at start. That is worth its own spec, with contract signing (p6/17 §4).
- **Q3. Should a layout be allowed for a form an authority publishes?** Kelta Next cannot tell. **Recommendation:** no check and no
  warning in the product; the setup guide says to upload the official PDF where one exists.
- **Q4. Arimo adds four font files to kn-core's binary (the four Noto Sans files are 1.7 MB together). Accept?** Without it, forms use Noto Sans, which is wider, so text set
  for Arial needs a smaller size to fit. **Recommendation:** yes.

## 6. Test map

Black-box cases of part A go in `acceptance/automation/tests/documents.spec.ts` (`D ›`), those of part B in
`form-documents.spec.ts` (`F ›`), both `forSlice('p6/18')`. Fixtures are small made-up layouts; no official form is committed.

| Rule | Test |
|---|---|
| R1, R4–R6, R8 | `D › preview › a grid draws its cells`; `documents_render::tests::{grid_spans_and_borders, a_shared_edge_is_drawn_once, stacked_grids_touch, sizes_apply_inside_a_cell, a_leader_fills_its_line}` |
| R2 | `D › templates › a grid with a gap, an overlap or a long span is refused at its cell`; `core_documents::templates::tests::grid_cover` (property test: random spans) |
| R3 | `D › generate › content taller than an exact row is a warning`; `documents_render::tests::{exact_overflow_is_named, a_min_row_grows, a_fixed_row_never_breaks}` |
| R7 | `D › preview › a checkbox follows its condition`; `core_documents::templates::plan::tests::fields_used_cover_every_source` (extended) |
| R9 | `core_documents::fonts::tests::every_font_matches_its_digest` (extended) |
| R10 | `documents_render::compile::tests::no_input_text_reaches_source` (extended to every new node); `D › templates › an unknown path inside a cell is refused at its pointer`; `core_documents::templates::tests::grid_nodes_count` |
| R11 | `D › templates › an encrypted field cannot be merged inside a grid` |
| R12 | `F › layouts › exactly one of a PDF and a layout`; `› changing a template from a PDF to a layout leaves a started form as it was` |
| R13 | `core_documents::forms::tests::a_layout_holds_nothing_that_varies` (each refused node); `F › layouts › a record value in the text is refused` |
| R14, R15 | `core_documents::forms::tests::every_box_once` (each `meta.reason`); `F › layouts › an unplaced field is refused at the field` |
| R16 | `F › layouts › too many pages, an overflowing row and an unknown character are refused`; `kn_core::authz_it::form_documents::a_layout_save_with_no_slot_is_busy` |
| R17, R20 | `kn_core::authz_it::form_documents::{a_revision_keeps_its_laid_out_source, an_edited_asset_leaves_a_revision, a_layout_that_no_longer_fits_does_not_start}`; `documents_render::tests::boxes_match_where_a_form_draws` (S1's comparison, kept) |
| R18 | `F › layouts › a form with a layout is prefilled, answered, reviewed, signed, written and downloaded` (an encrypted field and a write included); `F › sign › the signed PDF has no form fields, scripts or links` (a layout too); `kn_core::scans::form_paths_do_not_read_layout` (only the save, the preview and the first revision name it) |
| R19 | `F › layouts › the form definition is the same shape for both sources` |
| R21 | `documents_render::tests` of p6/17, unchanged |
| R22–R24, R26 | kn-shell unit (`document-template-new.test.tsx`, `form-template-editor.test.tsx`, `grid-editor.test.tsx`: merge and split, keyboard only, place a choice, an unplaced field); `form-template-setup.spec.ts › setup › a form designed from scratch opens in its editor` |
| R25 | `F › layouts › a preview of an unsaved layout stores nothing and hides protected values` |

## 7. Contracts touched

- **kn-protocol:** the two template schemas and their config-type wrappers, valid and invalid examples, `wit/kn-render/` 1.2.0,
  `openapi/core/form-documents.yaml` and `documents.yaml` (descriptions, the warning), `errors.yaml` (field codes), generated types.
- **kn-core:** `documents-render` (its version, digest and `BUILD.md`), the vendored guest, `core-documents` (`templates`, `forms`,
  `fonts/`), `core-wasm`'s renderer bindings, `form_documents/{setup,start,render}.rs`, one migration, the collection
  `form-templates`.
- **kn-shell:** `kn.document-template-editor`, `kn.form-template-editor`, `kn.document-template-new`.
- **Security paths.** `core-documents/`, `documents-render/`, `core-wasm/`, `kn-core/src/documents.rs`, `documents/`,
  `form_documents.rs` and `form_documents/` are listed already. No new path.

**Threats, and what holds them.**

| Threat | Held by |
|---|---|
| A layout's text becomes Typst source | R10: text is an input, and the property test covers every new node |
| The page says one thing, the evidence another | R14's `statement`; the content's digest covers the laid-out source (R18) |
| Wording changes after a person starts | R17: the revision keeps the drawn PDF, not the recipe |
| An answer drawn over the wrong box | R15, R16, and S1's comparison as a standing test |
| Text hidden under other text | R3, R16: overflow refuses a form's save. White text on white, or 4 pt text, is still possible, as in any uploaded PDF: the author is an admin with `CUSTOMIZE_APPLICATION`, and history names them |
| An encrypted value in an unsealed PDF | R11, R13: only a form field reaches one, and only sealed files hold it |
| A layout built to exhaust the renderer | The sandbox's fuel, memory and deadline (C21), the node and depth limits |

## 8. Docs to update

With the build: `kn-core/docs/documents.md` (blocks, form layouts, the spike), `config-types.md`, `errors.md`, `schema.md`;
`kn-core/CLAUDE.md` and `kn-shell/CLAUDE.md` where they list blocks; the status lines of p6/12 and p6/17; the inventory rows of §1;
this status line. The inventory rows are added once §5 is decided, not with this draft.
