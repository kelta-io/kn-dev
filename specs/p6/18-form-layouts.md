# P6.18 — Form layouts: design a form from scratch, then fill and sign it (security)

> **Status:** ✅ Built. Part A (R1–R11, R23's grid tools in the document editor) was built on 2026-12-30 and passed the [Phase 6 Documents gate](../../reports/p6-documents-gate.json) on 2027-01-02: spike S1 is a **go** (§4), and §10 lists what the
> build changed in this spec. Part B (R12–R22, R24–R27) is built, 2027-01-02, in slice [p8/45](../p8/45-one-authoring-system.md), whose PR waits for Craig's review (Craig, 2027-01-01, in place of the 2026-12-30 decision to wait for a later phase); §11 lists what that changes here. The Phase 6 gate certifies existing forms and Part A layouts; the separate Part B implementation belongs to the Phase 8 gate. §5 is decided (Craig, 2026-12-30). The security reviewer bot
> reviewed it on kelta-io/kn-dev#1276 (1 blocker, 9 should-fix, 7 nits) and reviewed the fixes (6 should-fix, 4 nits); §9 answers each finding. §4 names what a scratch prototype proved and what it did not.
> **Security slice:** it adds a second source for the PDF a person signs, and changes the renderer every tenant's documents run
> on. Craig reviews the spec and its PRs (CLAUDE.md rule 10); the reviewer bot reviews the spec.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-shell/`, `acceptance/`, `inventory/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none. Today's Kelta has no document templates and no forms.
> **Source checked:** kn-dev `main` at `a88f9543a`, 2026-12-30.
> **Builds on:** p6/12 (documents), p6/17 (form documents). **Amends:** p6/12 C4, C6, C9, C15, C18, C20, C32; p6/17 R1, R2, R3, R7, R36, R37,
> R38, R39 and Contract A. Each gets a status-line note in the build PR.

Terms of p6/12 and p6/17 are used as defined there. "C6" alone is p6/12's; "p6/17 R7" is always written in full; "R1" alone is
this spec's.

## 1. Scope

Inventory rows: `documents.layout-blocks` (part A) and `documents.form-layouts` (part B), both new.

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
| R2 | **Cells fill the columns exactly.** Counting spans, every row covers each column once: anything else is `400 documentGridInvalid`, the first problem of the grid: `meta.reason` `overlap` (a cell runs into one that spans from above) or `span` (past the last column or row) at the cell, `gap` at the row's `cells`, since no cell is there to name. An empty cell is written, as `{"blocks": []}`. |
| R3 | **Row height** is absent (as tall as its content), `{min: mm}` (at least this) or `{exact: mm}`. A row never breaks across pages unless its height is absent, and a `pageBreak` inside a cell is a layout error at its pointer (`422 DOCUMENT_RENDER_FAILED`). **Content that does not fit is never lost silently.** The renderer reports every node of a grid whose **drawn extent** leaves its cell, in either direction, or leaves its page. The drawn extent is what is on the page, read from the laid-out page's items: a text run by the outlines of its glyphs, an image or an answer box by its bounds, a rule by its centre line. It is never a paragraph's or a line's own frame, which Typst caps at the width it was given, so a long word would not show. A cell is measured to its outer edge, padding included, with 0.1 pt of tolerance. A body cell that runs past the body area, over the footer, has left it too. Each node counts once. In a document that is the warning `cellOverflow` with the count, on the preview and on the generated document, as `missingGlyphs` is: the content is drawn whole, but may lie over or under its neighbours. In a form layout it refuses the save (R16). |
| R4 | **Borders, padding, fill.** `borders` has `top`, `right`, `bottom`, `left`, each `{width, color?}`, 0.25–6 pt, default none and the text colour. Where two cells share an edge and both name it, the later cell in reading order wins, so an edge is drawn once. `padding` is per side, 0–50 mm, default 1 mm. `fill` is `{color}`. Every colour is a theme token or `#rrggbb` under the key `color`, the only key core resolves tokens in (`core-documents/src/prepare.rs`). |
| R5 | **Two grids in a row touch.** A `grid` has no space above or below it; a `spacer` adds some. A form is a stack of grids with different columns, and any gap between them would break its rules. |
| R6 | **Text size.** `text` and `field` inlines take `size`, 4–72 pt. A cell takes `size`, `lineHeight` (1.0–2.0) and `spacing` (between its blocks, 0–50 mm) for everything in it. **Defaults in a cell:** `size` and `lineHeight` are the enclosing cell's, else the template's (`lineHeight` 1.35 when it sets none, today's spacing of lines); `spacing` 0 (paragraphs, headings and lists that follow each other keep the gap between lines, and `spacing` is added to it); `align` start; `verticalAlign` top. The compiler writes them all, so none is left to Typst. The template's own `style.size` keeps its 6–24. |
| R7 | **`checkbox` is an inline**: `{type: checkbox, when, size?}`, a square of 4–40 pt (default 8) with a cross when the condition `when` holds. `when` is p6/12's condition, with its checks (`400 documentConditionInvalid`) and its place in the fields used (C15). Its paths start where a `field` in the same place starts: at the root record, or at the row inside a `table` cell. A null value ticks it only through `isNull` or `not`, as in every condition of p6/12. |
| R8 | **`leader` is an inline**: dots that fill the rest of its line. Two on one line share the space. |
| R9 | **The font `arimo`** joins C20's vendored set in regular, bold, italic and bold italic: a free font with Arial's letter widths, so a form designed for Arial or Helvetica breaks its lines nearly alike. Pinned by `sha256`, its licence file beside it, and passed to the renderer only when a template uses it. |
| R10 | **The same guarantees.** C6's checks reach every inline inside a cell, at its own pointer. Every node counts toward `documents.templates.max-blocks`, a grid's rows and cells included, and toward depth 16. No text or value becomes Typst source (C19): the source holds numbers the compiler formats, its own words and indices. |
| R11 | **`document-templates` still never shows an encrypted field** (C6). A document that needs one is a form, whose PDF is sealed (p6/17 R31). |

### B. A form template with a layout

| # | Rule |
|---|---|
| R12 | **One source.** A `form-templates` item has exactly one of `source` (p6/17 R2) and `layout`: both or neither is `400 formSourceRequired`. `layout` has `page`, `style`, `theme`, `header`, `footer`, `firstPage` and `body`; its blocks and inlines are the closed `form` profile of a document's (Contract). `theme` is a reference to `ui-themes`, as a document template's is. Unlike `source` it is shown in history, diffs and exports as what it is, structured JSON. A template may change from one to the other: a new version, which touches no form already started (p6/17 R7). |
| R13 | **A layout is the same for everyone.** It may hold `heading`, `paragraph`, `list`, `image`, `grid`, `columns`, `spacer`, `divider`, `pageBreak`, `text`, `lineBreak`, `pageNumber`, `pageCount`, `leader` and the answer boxes of R14. Nothing that depends on a record, the reader or the time is in its schema: no `field`, `fields`, `table`, `richText`, `if`, `checkbox` or `generatedAt`. Nor is `link`, which a signed form cannot carry (p6/17 R20). Each is `400 schema` at its pointer. A record's value reaches the page as a form field with a `prefill`, `locked` when the signer may not change it, so it is frozen, checked and signed with the rest. |
| R14 | **Answer boxes.** `answer` (block): `{field, height, width?, border?}`, in mm, as wide as its cell by default. `border` is p6/17's `none`, `box` or `comb` (one cell per character). The field's own `align` places the text in it. `answerMark` (inline): `{field, option?, size?}`, a drawn square of 4–40 pt (default 8), for a `checkbox` or one option of a `choice`. `signature` and `signedOn` (blocks): `{height, width?}`. `statement` (inline): the template's `signature.statement`, so the page and the evidence hold the same words. Lines and boxes are otherwise the grid's. An answer box is never split across pages. |
| R15 | **Each thing has its one place.** Every field has exactly one `answer`, or one `answerMark` for a checkbox, or one `answerMark` per option of a choice; `signature` appears once, `signedOn` at most once, `statement` once. None may be in the header or footer, which repeat. Otherwise `400 formLayoutInvalid` with `meta.reason`: `unknownField`, `unknownOption`, `notPlaced`, `placedTwice`, `wrongKind`, `repeated`. With a `layout`, a field, an option and `signature` may not carry `place`, `datePlace` or `pdfField`: the same code, `meta.reason: placeNotAllowed`. A `comb` on a field that is not text with a `maxLength` is `combNeedsLength`, at the `answer`. With a `source`, a missing `place` that p6/17 requires is `400 formPlaceInvalid` with `meta.reason: missing`: the schema can no longer require it, and an answer without a place would silently never be drawn. |
| R16 | **The save lays it out** and refuses what a signer could not see. After R15's checks core draws the layout in the sandbox, in a preview slot, and answers: more pages than `documents.forms.max-pages` or a PDF over `documents.forms.max-source-bytes`, `400 formSourceTooLarge` at `layout`; **any** node, static text and the `statement` included, whose drawn extent (R3) leaves its cell, its margin (a header or footer) or its page, `400 formLayoutOverflow` at the node, `meta.reason` `cell`, `margin` or `page`; two answer boxes that intersect, `400 formLayoutInvalid`, `meta.reason: overlaps`; characters the font cannot draw, `400 formLayoutGlyphs` with their count; a layout the renderer cannot draw, `400 formLayoutNotDrawable`, `meta.reason` `limit` (fuel, memory or time), `image` or `layout`, at the node the renderer names, else at `layout`; a busy renderer, `503`, as for a `source`. Then it draws the blank form of p6/17 R25 over the result. **The render is the same for every reader:** the template's locale when it is `fixed`, else `en_US`; UTC; one constant title. Never a record's or a person's. |
| R17 | **What was checked is what is signed.** The save keeps its drawing: the laid-out source, each box's place, the page sizes and a digest of the render request. **It draws when, and only when, the write changes `layout`, `fields`, `signature` or `locale`** (or creates the template). Each is a tracked attribute, so a new drawing always comes with a new version, and one version never has two. A write that changes none of them, such as one that switches the template off, never calls the renderer and cannot be refused by it. The first start of a version draws no layout: in the one snapshot it reads the template and its version in, it reads the kept drawing, and copies the source into the revision of p6/17 R7, with its SHA-256, and a definition in which every field, option and the signature carry their `place` in PDF points. So a later edit of an image or theme, or a new renderer or font, neither moves a line of a started form nor stops a start. A template without its drawing is a fault of the platform, logged, and the start is `422 FORM_TEMPLATE_UNAVAILABLE`. The definition keeps `layout` for history only. |
| R18 | **After the revision, one path.** Prefill, answers, hints, review, content, digest, signature, writes, reading, keeping, audit and erasure are p6/17 R8–R35, unchanged and with no branch on where the source came from. The content's source SHA-256 (p6/17 R17) covers the wording, because the laid-out source holds all of it. |
| R27 | **Order, and failing closed.** `place` is optional in the parsed form, so every reader takes one of two paths. A save parses the item, checks it, lays it out and adds the places. A start and a preview add the places to the item, then pin it (p6/17 R7, which marks protected and currency fields). Pinning an item that does not parse is an error, not a definition without its marks, as `forms::pin` returns today: a field that lost its `protected` mark would be served and drawn in full, against p6/17 R13 and R38. |
| R19 | **The app sees no difference.** `include=form` answers the same `form-definitions`, places and page sizes included, and never says which kind of source the form has. `layout` is not in it; the blank PDF is. |
| R20 | **References.** An image in a layout is a reference to `document-assets`, with p6/12's asset limits and delete guard, which now counts `form-templates` too. Editing an asset or a theme changes no template and no drawing. To take the edit up, an admin redraws: `layout.redraw` is an optional whole number that means nothing but "draw again"; the editor's **Redraw** raises it, and so may a config change. It makes a version, as any change of the layout does. The preview of a saved `template` answers `drawingCurrent`, false when its render request (images and theme colours included) no longer has the kept digest, and the editor then says that people still get the drawing of the last save. A new renderer or font alone does not count. |
| R21 | **Values are drawn in Noto Sans**, as on an uploaded form (p6/17). What the organization wrote and what the person entered stay easy to tell apart. |

### C. Setup screens (kn-shell)

| # | Rule |
|---|---|
| R22 | **The New page has three choices** (p6/17 R36): **Design a document**, **Design a form** and **Use a PDF form**. **Design a form** asks for a name, the collection and the signer (as a PDF form does), and creates an inactive template that saves as it is: its name as a heading, one text field with its answer box, a signature and a date. Its statement is "I have read this form and my answers are true.", which the admin edits. |
| R23 | **Grid tools in both editors.** The palette gains grid, checkbox and leader. In a grid an admin adds, removes and resizes columns and rows, merges and splits cells, and sets borders, fill, padding, alignment, size and height for the selected cells together. All of it works by keyboard. Borders have presets: none, all, outside, bottom. |
| R24 | **`kn.form-template-editor` with a layout** shows the document editor's canvas in place of the page image, with p6/17's field list, field form, rules, writes, settings and history beside it. Unplaced fields come first in the list. Dragging a field onto the page, or **Place** by keyboard, puts its answer box in the selected cell: one mark per option for a choice, each with its label. Removing a box leaves its field in the list as unplaced. |
| R25 | **Preview** (p6/17 R38) accepts a `definition` with a `layout`, or a saved `template` that has one. It lays the form out anew, draws the sample values over it and answers the page images. A problem of R15 or R16 is answered at its pointer and shown at its block. |
| R26 | **A new edition** is a copy under a new key with its own dates (p6/17 R39's usual path). Uploading a PDF into a form with a layout is not offered. |

## 3. Contract

Written before any code (rule 9): `document-template.v1.schema.json` gains `grid`, `checkbox`, `leader`, `size` and `arimo`;
`form-template.v1.schema.json` gains `layout` and makes `source` one of two; the WIT goes to `kn:render/renderer@1.2.0` with part A (the warning) and to 1.4.0 with part B (the two lists below; 1.3.0 is p11/05's).

**The layout's schema is closed and generated.** `document-template.v1` is closed, so a cell using its `block` could hold no answer box, and adding
one there would admit it in every invoice. `form-template.v1` therefore holds `layoutBlock` and `layoutInline`, closed lists of
R13's and R14's nodes, whose cells and columns hold `layoutBlock`s. A script writes them from `document-template.v1`'s definitions and the `form`
profile (p8/45 R25), which takes R13's nodes, drops `link` from `text`, and adds R14's. Nobody edits them by hand, and the protocol check fails on a difference.
`page`, `style`, `color`, `marks` and borders are shared by `$ref`. `place` leaves the `required` lists of `field`, `option` and `signature`, and core asks for it (R15). The invalid
example `text-without-place` moves from the schema's vectors to kn-core's tests.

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

**The renderer.** Part A adds only the warning `cell-overflow`. With part B, `render` answers two more lists: `boxes`, each `{pointer, page, x, y, width, height}` in points from the page's top
left, for every answer box; and `overflows`, each `{pointer, reason}` with R16's `cell`, `margin` or `page`. A
document template is asked only about its grids (R3), a layout about every node. A layout is a `render` with no values; its result goes to `render-form` as `source`. The guest still imports
nothing and gains no export.

**Storage.** `form_template` gains `layout jsonb`, `source` becomes nullable, and a check holds exactly one of them. A new table
`form_template_drawing` (`tenant_id`, forced RLS and `tenant_isolation`; one row per template with a layout, deleted with it) holds
R17's source, places, page sizes and digest. **An effect hook on `form-templates` owns it** (`EffectHook`, core-metadata's stage 10b: after the row is
stored, in its transaction, with refusals as field errors). It draws once, refuses with R16's codes, which rolls the write back,
and writes the row; it removes the row when a template turns to a `source`. R15's checks stay in the validator, before any render.
A config apply and a revert go through the same hook. The build confirms that no path writes `form_template` around it. It holds no answer and no record's value, so nothing in it is sealed. It is derived, and no config read
or export shows it. `form_template_revision` keeps its columns: `source` holds the laid-out source, and `layout` joins the members
its definition keeps. `form-definitions` is built from a fixed list of members that `layout` does not join.

**Field error codes** (new): `documentGridInvalid`, `formSourceRequired`, `formLayoutInvalid`, `formLayoutOverflow`,
`formLayoutGlyphs`, `formLayoutNotDrawable`; `formPlaceInvalid` gains the reason `missing`. No new top-level code, route, permission, event or setting; the preview's answer gains `drawingCurrent`. A layout is bounded by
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
| D7 | **The drawing is kept at the save, not made at the first start.** | An earlier draft drew it at the start. An edited logo could then stop every start of an active template, with one answer for every cause and nothing shown to the admin. It also left a gap between what the save checked and what people sign. The cost is one derived row per template. Redrawing by a digest of images and themes was tried on paper and dropped: a save that only switched a template off could redraw and be refused, and a save that changed nothing could replace a drawing under the same version. |

**What a prototype showed** (2026-12-30; a scratch copy of `documents-render` at `a88f9543a`, not in the repository):

| Tried | Result |
|---|---|
| The worked example with today's blocks | All wording and values on one page, but no boxes, shading, small captions or leaders; checkboxes had to be images. |
| The same with a grid, sizes, a checkbox and a leader | Judged by eye, very close to the official page. 262 nodes, against `max-blocks` 2000. It rendered in about 0.04 s, natively, not in the sandbox. |
| The laid-out PDF as a form's source | `render-form` accepted both PDFs and drew a value over each. |
| Reading a box's place from the laid-out page | The page reported the position of all five drawn checkboxes, some inside nested cells. A mark that `render-form` drew at each position fell inside its box, by eye. Only the top left corner was read, not the size. |

The prototype used a Mac's Arial in place of Arimo, page 1 only, and no answer boxes, exact-overflow check or editor. **Spike S1**,
before any other code: in the sandboxed component, lay out a two-page form with every kind of answer box, nested two grids deep and
after a page break; compare each reported box with where `render-form` then draws a frame (within 0.5 pt); show that each of these is
reported: a row taller than the page, a column, image, nested grid or answer wider than its cell, a single word wider than its cell, a last line's descenders at padding 0, a header
taller than its margin;
render the example of §3; and measure fuel, memory and the guest's size with the change. No-go is a box whose reported place is wrong
in any nesting, or one of those cases going unreported.

**S1's result: go** (2026-12-30, in the sandboxed component; `kn-core/docs/documents.md` → Spike S1: answer boxes and overflow has the table).
Fourteen answer boxes of every kind, two grids deep, in columns, on page 1 and after a page break, lie at most **0.275 pt** from the
cell as drawn and from the frame `render-form` draws. The two-page form took 0.63 G of fuel (of 80 G), 20 MiB and 27 ms; §3's example
0.32 G, 18 MiB and 15 ms, with no overflow. The guest with the spike's code is 38.58 MB, 0.07 MB more. Every case listed above is
reported. The answer boxes are not in part A's PR.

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

## 5. Questions, decided (Craig, 2026-12-30)

Each was decided as recommended.

- **Q1. One slice or two?** Part A alone improves every invoice and letter. **Decided:** one spec, two PRs: A with the document
  editor's grid tools, then B. B needs all of A's renderer work. **B is now one part of p8/45's PR** (Craig, 2027-01-01).
- **Q2. May a form's running text hold a record's value ("I, Jordan Sample, agree…")?** Contracts need it. **Decided: not in this
  slice.** A value has its own box (R13). It becomes possible by laying out one source per form document in place of one per
  version, which is a spec of its own, with contract signing (p6/17 §4).
- **Q3. Should a layout be allowed for a form an authority publishes?** Kelta Next cannot tell. **Decided:** no check and no warning
  in the product. The setup guide says to upload the official PDF where one exists.
- **Q4. May Arimo's four font files join kn-core's binary?** The four Noto Sans files are 1.7 MB together. Without Arimo, forms use
  Noto Sans, which is wider, so text set for Arial needs a smaller size to fit. **Decided: yes.**

## 6. Test map

Black-box cases of part A go in `acceptance/automation/tests/documents.spec.ts` (`D ›`), those of part B in
`form-documents.spec.ts` (`F ›`), part A `forSlice('p6/18')`, part B `forSlice('p8/45')`, so that the Phase 6 gate keeps its cases. Fixtures are small made-up layouts; no official form is committed.

| Rule | Test |
|---|---|
| §3 | `documents_render::tests::the_example_renders` (kn-protocol's valid example, with no overflow) |
| R1, R4–R6, R8 | `D › preview › a grid draws its cells`; `documents_render::tests::{grid_spans_and_borders, a_shared_edge_is_drawn_once, stacked_grids_touch, sizes_apply_inside_a_cell, a_leader_fills_its_line, a_cell_has_its_own_defaults}`; `core_documents::prepare::tests::a_fill_token_resolves` |
| R2 | `D › templates › a grid with a gap, an overlap or a long span is refused at its cell`; `core_documents::templates::tests::grid_cover` (property test: random spans) |
| R3 | `D › generate › content taller than an exact row is a warning`; `documents_render::tests::{overflow_is_named_in_both_directions, a_min_row_grows, a_fixed_row_never_breaks}` |
| R7 | `D › preview › a checkbox follows its condition`; `› a checkbox in a table row reads its row`; `core_documents::templates::plan::tests::fields_used_cover_every_source` (extended) |
| R9 | `core_documents::fonts::tests::every_font_matches_its_digest` (extended) |
| R10 | `documents_render::compile::tests::no_input_text_reaches_source` (extended to every new node); `D › templates › an unknown path inside a cell is refused at its pointer`; `core_documents::templates::tests::grid_nodes_count` |
| R11 | `D › templates › an encrypted field cannot be merged inside a grid` |
| R12 | `F › layouts › exactly one of a PDF and a layout`; `› changing a template from a PDF to a layout leaves a started form as it was` |
| R13 | kn-protocol's invalid examples, one per refused node and one for `text` with a `link`; `F › layouts › a record value in the text is refused` |
| R14, R15 | `core_documents::forms::layout::tests::{every_box_once, a_layout_carries_no_place, a_comb_needs_a_length, a_layout_has_a_documents_limits}` (each `meta.reason`); `core_documents::forms::tests::a_place_belongs_to_a_source`; `F › layouts › an unplaced field is refused at the field` |
| R16 | `F › layouts › too many pages, an overflowing row and an unknown character are refused`; `› a statement off the page is refused`; `› overlapping answer boxes are refused`; `documents_render::tests::every_way_off_the_page_is_named` (S1's cases, kept); `core_documents::forms::layout::tests::{each_render_failure_has_its_code, what_a_signer_could_not_see_is_refused, a_layout_is_drawn_in_one_locale}`; `kn_core::form_documents::render::tests::the_vendored_renderer_draws_a_designed_form`; `kn_core::authz_it::form_documents::layouts::{switching_off_never_renders, a_refused_drawing_rolls_the_save_back}` (a layout cannot be saved with no renderer; a refusal stores nothing) |
| R17, R20 | `kn_core::authz_it::form_documents::layouts::{a_revision_copies_the_kept_drawing` (an edited image stops no start)`, redraw_makes_a_version_and_an_unchanged_save_does_not` (a locale redraws)`, switching_off_never_renders, a_refused_drawing_rolls_the_save_back, a_config_apply_keeps_a_drawing, turning_to_a_source_drops_the_drawing` (a used image is not deleted)`, a_start_races_a_save}`, on the fake renderer extended to answer boxes and to vary with its input; `documents_render::tests::boxes_match_where_a_form_draws` (S1's comparison, kept) |
| R27 | `F › layouts › an encrypted prefill is a hint in the form and dots in the preview`; `core_documents::forms::tests::an_item_that_does_not_parse_is_not_pinned` |
| R18 | `F › layouts › a form with a layout is prefilled, answered, reviewed, signed, written and downloaded` (an encrypted field and a write included); `F › sign › the signed PDF has no form fields, scripts or links` (a layout too); `kn_core::scans::form_paths_do_not_read_layout` (only the save's check and hook, the preview and the start's copy name it) |
| R19 | `F › layouts › the form definition is the same shape for both sources` |
| R21 | `documents_render::tests` of p6/17, unchanged |
| R22–R24, R26 | `F › layouts › the New page's first layout saves as it is`; kn-shell unit (`document-template-new.test.tsx`, `form-template-editor.test.tsx`, `form-layout-editor.test.tsx`, `layout.test.ts`, `grid-editor.test.tsx`: merge and split, keyboard only, place a choice, an unplaced field, no upload offered); `form-template-setup.spec.ts › setup › a form designed from scratch opens in its editor` |
| R20, R25 | `F › layouts › a preview says when an image changed since the drawing`; `› a preview of an unsaved layout stores nothing and hides protected values` |

## 7. Contracts touched

- **kn-protocol:** the two template schemas and their config-type wrappers, valid and invalid examples, `wit/kn-render/` 1.2.0,
  `openapi/core/form-documents.yaml` and `documents.yaml` (descriptions, the warning), `errors.yaml` (field codes), generated types.
- **kn-core:** `documents-render` (its version, digest and `BUILD.md`), the vendored guest, `core-documents` (`templates`, `forms`,
  `fonts/`), `core-wasm`'s renderer bindings, `form_documents/{setup,start,render}.rs`, one migration, the collection
  `form-templates`.
- **kn-shell:** `kn.document-template-editor`, `kn.form-template-editor`, `kn.document-template-new`.
- **p6/12 C9's delete guard** for assets, and `resolve_colors`, on `form-templates` too.
- **Security paths.** `core-documents/`, `documents-render/`, `core-wasm/`, `kn-core/src/documents.rs`, `documents/`,
  `form_documents.rs` and `form_documents/` are listed already. No new path.

**Threats, and what holds them.**

| Threat | Held by |
|---|---|
| A layout's text becomes Typst source | R10: text is an input, and the property test covers every new node |
| The page says one thing, the evidence another | R14's `statement`; the content's digest covers the laid-out source (R18) |
| Wording changes after a person starts | R17: the revision keeps the drawn PDF, not the recipe |
| The statement or other wording is off the page | R3, R16: every node's drawn extent is checked, not only answer boxes |
| A protected mark is lost on the new path | R27: pinning fails closed |
| An answer drawn over the wrong box | R15, R16, and S1's comparison as a standing test |
| Text hidden under other text | R3, R16: a node outside its cell refuses a form's save, so no cell can cover another. White text on white, or 4 pt text, is still possible, as in any uploaded PDF: the author is an admin with `CUSTOMIZE_APPLICATION`, and history names them |
| An encrypted value in an unsealed PDF | R11, R13: only a form field reaches one, and only sealed files hold it |
| A layout built to exhaust the renderer | The sandbox's fuel, memory and deadline (C21), the node and depth limits |

## 8. Docs to update

With the build: `kn-core/docs/documents.md` (blocks, form layouts, the spike), `config-types.md`, `errors.md`, `schema.md`;
`kn-core/CLAUDE.md` and `kn-shell/CLAUDE.md` where they list blocks; the status lines of p6/12 and p6/17; the inventory rows of §1;
this status line.

## 9. The review, and what each finding changed

Reviewer bot, 2026-12-30, on kelta-io/kn-dev#1276. All 17 findings of the first review are accepted.

| Finding | Answer |
|---|---|
| B1 wording off the page or covered | R3, R16: every node is checked against its cell, margin and page; answer boxes may not intersect; both are in S1 |
| S1 `pin` fails open | R27 |
| S2 schema and unreachable codes | Contract (own definitions), R13, R15 |
| S3 no answer when a layout fails to draw | R16, `formLayoutNotDrawable` |
| S4 locale of the layout render | R16 |
| S5 an edit elsewhere stops every start | R17, D7: the drawing is kept at the save |
| S6 the New page's template cannot be saved | R22 |
| S7 spacing defaults; the example overflows | R6. By arithmetic the example's 9 mm row now needs about 8.3 mm; `the_example_renders` proves it in the build |
| S8 a checkbox in a table row | R7 |
| S9 combs, two homes for `align` | R14: `border` added, `answer.align` dropped |
| N1 amended rules | Header |
| N2 a token as `fill` | R4: `fill` is `{color}` |
| N3 what an overflow looks like | R3 |
| N4 preview of a saved template | R25 |
| N5 where a revision keeps `layout` | Contract, Storage |
| N6 rules without a real test | §6 |
| N7 small gaps | R12, R13, R14 |

The second review checked these answers and found 10 more, all accepted. The fixes to them have had no review of their own.

| Finding | Answer |
|---|---|
| S1 a "frame" hides wide text and descenders | R3 and R16 measure the drawn extent; both cases join spike S1 |
| S2 an edited image can stop a template being switched off | R17: only a change of a drawn attribute renders |
| S3 a redraw without a version | R17: every drawing comes with a version; `layout.redraw` (R20) |
| S4 the locale is not in the digest | R17: `locale` redraws; the digest covers the render request; the title is constant (R16) |
| S5 a shared `text` admits `link` | Contract: the layout's own `text` |
| S6 no home for storing the drawing, or for the editor's warning | Storage: an effect hook; R20: `drawingCurrent` |
| N1 a comb without `maxLength` | R15: `combNeedsLength` |
| N2 "in one statement" | R17: one snapshot, and what a missing drawing answers |
| N3 a box for the `statement` | Contract: dropped; R16 checks it as any text |
| N4 `layout` left out by name | Storage |

## 10. What part A's build changed here

The fixes to the second review had no review of their own, so the build checked them against the code.

| Rule | Found | Now |
|---|---|---|
| R2 | A gap has no cell to name | `gap` is at the row's `cells`; one problem per grid |
| R3 | Measured by its font's ascent and descent, one line of 10 pt Noto Sans leaves a cell with the default 1 mm of padding, though nothing drawn does | Text is measured by its glyphs' outlines |
| R3 | A row that runs over the footer stays on its page | Leaving the body area counts |
| R3 | A `pageBreak` cannot stand in a cell | A layout error at its pointer |
| R6 | `spacing` 0 between two paragraphs would set their lines closer than one paragraph's own | The gap between lines stays, `spacing` is added |
| R7 | `isNull` is a condition too | A null ticks through `isNull` or `not` |
| Contract | `boxes` and `overflows` have no reader in part A | They come with part B, as WIT 1.4.0 |

One fault that was there before: a template with a divider in its header did not render, because the generated source used `rule` before
defining it. The definition now stands first.

## 11. What p8/45 changes in part B (2027-01-01)

Checked against `main` at `452464532`.

| Rule | Found | Now |
|---|---|---|
| R12, Contract | The layout's definitions were to be written by hand: 14 of their 19 nodes are a document's | Generated from a document's, by the `form` profile |
| Contract | `kn:render@1.3.0` is p11/05's `render-report` | Part B is 1.4.0 |
| R24 | The form editor had its own save, and no undo or draft | It uses p8/45's edit session and the block canvas with the `form` profile |
| A field's `format` | It was the document's own format | `value-format.v1` (p8/45 R16); a kept revision's formats are rewritten once (p8/45 R20), never its source, places or digests |
| §1 | The two inventory rows were never added | p8/45 adds them |
| Storage | "No path writes `form_template` around" the hook | One named exception: the migrate step that rewrites formats (p8/45 R20), which changes nothing that is drawn in a layout |
| R18 | Signing draws again from the revision, with no check that it is what was reviewed | A review made with another definition or renderer cannot be signed (p8/45 R20a), for both sources |
| §9 | The fixes to the second review had no review of their own; part A's build checked those of part A | p8/45's review (its §8) read part B's and found the hook, the pinning rule and the storage sound against the code. It did not check the overflow geometry of R14 to R16; the build did, and it holds. What leaves the header, footer or body area has the reason `margin` |
| R17 | | A start uses the page sizes of the kept drawing; it reads nothing of the layout (`kn_core::scans::form_paths_do_not_read_layout`) |
