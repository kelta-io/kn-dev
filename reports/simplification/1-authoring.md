# 1. Authoring: layouts, templates, their editors and renderers

Read in a checkout of `origin/main` at `9f2b65e48` (2026-12-31). Paths below are relative to it. Nothing was built, run or edited. Line counts are `src / test`, from a counting script that separates test files and inline `#[cfg(test)]` modules. Every "lines removed/added" figure is an **estimate**, with its basis stated.

## Answer in short

**Can the form builder, email and PDF templates and report builder be the same thing with parts turned on or off?** Mostly yes, as **two** schemas and **one** editor, not one schema for everything.

- The platform has two families, not five.
  - **Screens**: pages, dashboards, record pages, record forms and report layouts. These are already one schema (`view.v1`), one block catalog and one core (`kn-ui-core`). Reports already reuse it. Keep it.
  - **Documents**: PDF templates, form layouts, email bodies and plain rich text. These are four separate vocabularies today or as specified. They should be **one content document with a profile per use**.
- All of them, plus the flow designer's draft handling, should sit on **one editor shell**.
- **Three unbuilt specs would add a parallel copy each** unless amended now: p11/05 R3 (a second tree-to-Typst writer), p6/18 R13 (a second declaration of the same blocks) and p11/04 R4 (a third undo). Changing these costs spec edits only, so it is the most urgent item here.
- The signing path, the uploaded-PDF field placer and the report data engine are right to stay separate.

## 1. Comparison matrix

### 1a. What each thing is

| Authored thing | Schema (lines) | Owner | Editor, src / test | Renderer | Preview | Versions |
|---|---|---|---|---|---|---|
| Page, dashboard, record page | `view.v1` (565), `view-template.v1` (68) | kn-core `core-views` 5,368 / 3,925 | `kn-shell/mfe/setup/src/blocks/builder` 5,387 / 2,859 | `kn-ui-core` 74,478 / 16,503, then web, Apple or MCP | live stage is the real `CoreView`; `ui-view-validations` | config history |
| Record form | the same `view.v1` (`kn.record-form`, `kn.record-control`) | same | same builder, `recordPage.ts` 487 | same | same | same |
| Report | `report.v1` (1,265); its `layout.nodes` **are** `view.v1` nodes | `core-reporting` 12,813 / 5,219 (`layout.rs` 1,029) | none; p11/04 unbuilt | `kn-ui-core` (`report.rs` 1,226 and models) | `report-previews` | config history; p11/04 R7 adds `report-versions` |
| Report paper | `paper` on `report.v1`, **unbuilt** p11/05 | planned | planned tab | planned `render-report` | planned `report-paper-previews` | with the report |
| PDF template | `document-template.v1` (1,555) | `core-documents` 5,490 / 2,103; kn-core glue 4,318 / 228 | `blocks/documents` 3,723 / 757 | `documents-render` 4,750 / 2,448 (`compile.rs` 1,266) | `document-previews` | config history |
| PDF form on an upload | `form-template.v1` (787); already `$ref`s the document schema for file name, locale, zone, format and condition | `core-documents` `forms.rs` 1,300 and `values.rs` 651; glue 4,932 / 156 | `blocks/form-templates` 3,349 / 1,162 | `documents-render/forms.rs` 542, `inspect` 387, `readback` 201 | `form-template-previews` | config history; a start pins its revision |
| Designed form | `layout` with its own `layoutBlock` and `layoutInline`, **unbuilt** p6/18 part B | same | planned on the document canvas | `compile.rs`, then the uploaded-PDF path | same | same |
| Email | `message-template.v1` (149): raw `html` up to 512 KiB, `text`, `subject`, `variables` | row in kn-core, render in kn-notify `template.rs` 328 / 692, `kn-template` 299 / 271 | generic config editor, a raw HTML field, and `EmailTestSend.tsx` 174 | minijinja | **none**, only a test send | config history |
| Rich text field | `rich-text.v1` (476) | `kn-rich-text` 1,303 / 126, TS mirror `richText.ts` 628 | Lexical `RichTextEditor.tsx` 480 | `RichTextView.tsx` 136; core `rich_text.rs` 37 | — | with its record |

### 1b. Blocks

Y = has it. P = specified, unbuilt. "kn.*" = a catalog component with the same job.

| Block | PDF template | Form layout (P) | Rich text | Email today | Screen / report |
|---|---|---|---|---|---|
| heading, paragraph, list | Y | P | Y | raw HTML | `kn.text` (P, p11/04 R33), which draws `rich-text.v1` |
| text marks, line break | Y | P | Y (`break`) | raw HTML | via `kn.text` |
| link | Y | refused (p6/17 R20) | Y | raw HTML | Y |
| image | Y | P | — | `<img>` of a brand URL | Y |
| columns | Y | P | — | raw HTML | `kn.grid` |
| static grid | Y | P | — | raw HTML | `kn.grid` (not the same: responsive) |
| table over rows | Y | refused (R13) | — | `{% for %}` | `kn.data-table`, `kn.pivot` |
| fields, field inline | Y | refused (R13) | — | `{{ var }}` | `kn.record-field` |
| if | Y | refused (R13) | — | `{% if %}` | `visibleWhen` |
| spacer, divider | Y | P | — | raw HTML | layout props |
| page break, page number and count, leader | Y | P | — | n/a | n/a |
| checkbox, generatedAt | Y | refused (R13) | — | — | — |
| answer, answerMark, signature, signedOn, statement | — | P | — | — | — |
| chart, stat, pivot | — | — | — | p11/06 R17 wants a picture of one | Y |

Fourteen of the form layout's nineteen nodes are nodes the document template already has. They cover the same jobs as most of the rich text and email content.

### 1c. Small languages

| Concern | Variants found |
|---|---|
| Binding a value | `view.v1` `$source/$state/$route/$message/$formula`; view template `$fill/$nodes`; document `{type: field, path}`; form `prefill` path and field name in rules; email `{{ var }}` (minijinja); LLM prompt `{{name.path}}` with its own parser (`core-llm/src/template.rs`, 150); flow JSONPath; ICU `{name}` |
| Condition | document `all/any/not` with `ne`, `isNull`, `isNotNull`; form rules reuse that grammar with **a second evaluator**; record API and report use `neq`, `isnull`; derived and default values use `eq/neq/in/notNull`; formulas; minijinja `if` |
| Value format | document `{style: …}` (`documents-render/format.rs` 524) and `value-format.v1` `{kind: …}`, used by fields, views and reports |

## 2. Target shapes

### Shape A: one schema for everything, with profiles

Add paper, form and email nodes to `view.v1`; turn them on per surface.

- **For:** one schema, one tree model, one palette.
- **Against:**
  - A `view.v1` node is a *versioned runtime component* with props, slots, state, events and actions, drawn live per viewer by web, Apple and MCP. Each of those renderers would have to draw or refuse every paper and signing node.
  - A document block is static data. That is what lets the server check every path and list every field used before anything renders (p6/12 C6, C15). A `view.v1` source is an arbitrary query.
  - Documents end as fixed bytes, and signed ones as evidence. Screens are responsive.
  - It rewrites `compile.rs`, the document validators and every stored template into component props, and deletes little.

### Shape B: two schemas, one editor shell (recommended)

1. **`view.v1` stays the screen tree**, including record forms and report layouts.
2. **One content document** for prose and paper: a shared `$defs` library of blocks and inlines, with a small closed schema per profile.
3. **One editor shell**: draft, save, conflict, undo, history, problems, outline, palette and preview frame.
4. **Two bridges**: `kn.text` puts content on a screen; a report's drawn tree is *lowered* into content blocks for paper.

| Profile | Adds | Leaves out |
|---|---|---|
| `paper` (PDF template) | page, head and foot, field, fields, table, if, checkbox, generatedAt | answer boxes |
| `form` (designed form) | page, head and foot, answer, answerMark, signature, signedOn, statement | everything record-dependent, and links (p6/18 R13) |
| `email` | button, brand logo, `if` and lists over `variables` | page, millimetre sizes, page numbers, leader |
| `text` (`rich-text.v1`, `kn.text`) | — | everything but headings, paragraphs, lists, marks, links |

**Why B:** it removes the real copies, keeps each schema closed (so an answer box still cannot appear in an invoice, which is p6/18 D3's stated reason for a separate schema), and leaves the largest working piece, `kn-ui-core`, alone. A profile is an allow-list in the schema, not a runtime framework.

**What must stay specific to a surface:** the signing evidence path; email-client HTML (tables, inline styles, a text part); pagination; report datasets and their access checks; PDF-point placement on an uploaded form.

## 3. Findings, ranked by value

### F1. Report paper should reuse the document compiler, not add a second one
**Verdict: CHANGE UNBUILT SPEC** (p11/05 R1, R2, R3, R4, R9, R28)

- **Evidence.**
  - p11/05 R3: the renderer component links `kn-ui-core` and `kn-chart`, gains `render-report`, and "turns the core's tree into Typst". `kn-core/crates/documents-render/src/compile.rs` (1,266) already turns a block tree into Typst, with a repeating table head and foot (`:496`), a grid with spans, borders and fills (`:640`), and the rule that no input text enters the source (C19).
  - R1's `paper` repeats the document schema's `page`. R2's foot repeats footer, `pageNumber`, `pageCount` and `generatedAt`. R28 adds a preview route beside `document-previews`.
  - R3's goal, no second reading of a layout, is right. It does not require the core to run *inside* the sandbox: `kn-mcp` already runs it natively (`open.rs`), as the spec itself says.
  - **Cost the spec does not mention.** The vendored renderer is a 38,632,691-byte file committed to git, and CI fails unless it is exactly the build of its source (`.github/workflows/ci.yml:250-261`, `documents-render/BUILD.md`). It was re-vendored in 4 commits since 2026-11-30. In the same period 64 commits touched `kn-ui-core` or the three kn-core crates it depends on. Linking the core into the component would force a new 38 MB binary for most of those.
- **Single mechanism.** kn-core opens the report page in `kn-ui-core` natively, **lowers** the tree to document blocks, and calls the existing `render`. The compiler gains three general features: header rows in `grid`, a vector `drawing` block for `kn-chart` paths, and "shrink, then continue columns on the next page" for wide tables (R6). PDF templates gain all three.
- **At risk and how kept.**
  - *Same texts on paper and screen*: R3's test still holds; the texts still come from the core's tree.
  - *Locale text*: the core needs a native `Locale`. Today the only Rust implementation is `FixtureLocale` (`kn-ui-core/src/format.rs:58`). Move `documents-render/src/format.rs` into a small crate used by both the guest and kn-core; R4's conformance test applies unchanged.
  - *Resource limits*: building the tree would no longer be covered by the sandbox's fuel. It needs a row and time bound, checked in the R9 spike.
  - *Table size*: `grid` is capped at 500 rows, so a long report table needs the `table` path with supplied rows, or a higher cap for lowered input.
- **Lines (estimate).** Avoids about 1,200–1,800 new lines of Typst writer, export, WIT and host code (basis: `compile.rs` is 1,266 for a comparable node set). Adds about 600–900 (lowering and the three features).
- **Effort M, risk medium, security path yes.** Confidence: VERIFIED for the duplication and re-vendoring cost; LIKELY that lowering covers every report block. Nothing was measured. kn-core would also gain `kn-ui-core` in its build and affected set.

### F2. A designed form should be a profile of the content document
**Verdict: CHANGE UNBUILT SPEC** (p6/18 part B, R12, R13 and Contract)

- **Evidence.** R12 says the layout's "blocks and inlines are its own closed definitions". Fourteen of those nodes exist in `document-template.v1`. Together with the block, inline and grid-part definitions they use, they are 598 formatted lines of that schema. D3 already says the definitions, compiler and canvas are shared, so the spec half-agrees with itself.
- **Single mechanism.** Move the block and inline definitions to a shared file in `kn-protocol/schemas/documents/`. `document-template.v1` and the form layout each list the ones they allow. The validator takes the same allow-list.
- **At risk and how kept.** Closedness (D3) holds: the allow-list is in the schema, and R13's "one invalid example per refused node" tests stay. D1, D2, D7 and R16–R18 (a layout becomes a source PDF; the drawing is kept at save; signing never learns about layouts) are good and **must not change**.
- **Lines (estimate).** Avoids about 480 of the 598 schema lines, plus duplicate validator and TypeScript model branches (a further 200–400). Adds about 120.
- **Effort S, risk low, security path yes** (documents and forms). Confidence VERIFIED.

### F3. One editor shell for every builder
**Verdict: MERGE**, and **CHANGE UNBUILT SPEC** p11/04 R4, R24

- **Evidence.**
  - *Undo, twice, with a third planned.* `builder/model.ts:272-330` (50 steps, 400 ms), `flows/draft.ts` (146; 100 steps, `sessionStorage`), and p11/04 R4 (100 steps, 400 ms, `sessionStorage` "as the flow designer does"). The document and form editors have **no undo at all**.
  - *Save, `If-Match`, 409, reload or overwrite, three times*: `documents/useTemplateDraft.ts` (102), `builder/store.ts:530-555`, `flows/FlowDesigner.tsx:341-403` with its dialog at `:767-790`.
  - *Copied chrome*: a diff of `DocumentTemplateEditor.tsx:180-215` against `FormTemplateEditor.tsx:225-262` shows the same header, conflict bar and problem count, differing mainly in test ids, a copy dialog and a back button.
  - *History panels*: `config/ConfigHistory.tsx` (174) serves four editors; `builder/History.tsx` (123) is a second one for the same config history.
  - *`canonical()`* is written three times: `documents/model.ts:286`, `flows/draft.ts:29`, `view-runtime/values.ts:262`.
- **Single mechanism.** p11/04 R24 already creates `@kn/blocks/design` for the stage overlay. Widen it to hold: one generic history, one draft and save hook, the conflict bar, problems by pointer, the history panel, and the frame of palette, outline, canvas and inspector. Base the history on `flows/draft.ts` with the builder's `whole` flag.
- **The report builder's Layout tab should be the view builder's stage, palette, outline and inspector** with the report's allowed blocks and sources. `core-reporting/src/layout.rs` already checks report layouts against the same component descriptors. Its Data tab is genuinely new.
- **At risk and how kept.** Live stage (`CoreView`, p2/35), copy editing, assignments and form geometry stay in their own editors and plug in. Do not turn this into a plugin framework: it is a handful of hooks and components.
- **Lines (estimate).** Removes 500–650 existing lines (sum of the ranges above, less what stays). Adds 300–400. Avoids perhaps 800–1,200 in p11/04 (basis: overlay, outline, inspector and palette are about 1,500 lines in the builder). Documents and forms gain undo and a draft that survives a reload.
- **Effort M, risk medium** (four working editors; their 5,455 test lines help). **Security path: only** the `kn-sdk-web/**/package.json` manifest, for the new entry point. Confidence VERIFIED for the copies, LIKELY for the p11/04 saving.

### F4. One value format and one condition language
**Verdict: MERGE**

- **Formats.** The document `format` and `value-format.v1` describe the same things. `documents/editors.tsx` has its own `FormatEditor` beside `@kn/blocks` `field-display/FormatControls.tsx` (267), which the field binder already reuses. `value-format.v1` wins. It must gain true/false texts and the document's date lengths; "15 is 15%" is already its `scale: points`. Do it with p11/05 R4, which needs the same formatter to speak `value-format.v1`.
- **Conditions.**
  - *Grammar*: documents and form rules use `ne/isNull/isNotNull`; the record API and reports use `neq/isnull`. Keep `all/any/not` and adopt the record API's names.
  - *Evaluators*: `documents-render/src/condition.rs` (about 195 non-test lines) and `core-documents/src/forms/values.rs:563-625` evaluate the same grammar separately, with separate checks at `core-documents/src/templates.rs:832` and `values.rs:516`. Put one evaluator over typed values in a crate both use. The form one's rules for unticked boxes and blank values must survive as typed inputs.
  - *Editors*: documents has its own `ConditionEditor` because the list `FilterBuilder.tsx` (509) writes another grammar; p6/12 records this as a deviation from C32, which wanted the filter builder extended. p11/04 R16 now needs groups and nesting too. Build that one editor once and use it in lists, reports, documents and form rules.
- **Keep formulas separate.** `visibleWhen`, rules and derived values are a typed expression language with live inputs, not a filter.
- **Lines (estimate).** Removes 500–700 (format enum and editor, one evaluator and checker, `ConditionEditor`). Adds 200–300. Avoids a further filter editor of roughly 400–500 in p11/04.
- **Effort M, risk medium** (form rules decide whether a form may be signed), **security path yes.** Confidence VERIFIED for the duplication, LIKELY for a clean single evaluator.

### F5. Email bodies made of content blocks
**Verdict: EXTEND EXISTING.** This adds capability more than it removes code.

- **Evidence.** An admin edits raw HTML in a text field and can only send a test. The 22 packaged rows total 8,201 bytes of HTML and use only `p`, `h2`, `img` and `a` inside `html` and `body`, with two kinds of `if`. p11/06 R17 (unbuilt) needs a richer email: figures, a chart picture, a button and a foot. Without this, it will be hand-written HTML.
- **Single mechanism.** `message-templates` gains a `body` in the `email` profile. A shared Rust renderer writes email-safe HTML **and** the text part, and a preview route shows both. Convert the packaged rows.
- **At risk and how kept.** `variables` with `x-kn-secret`, locale variants, subject rules, the other channels' parts (p10/13) and render limits stay. **Decision for the owner:** keep raw `html` as an escape hatch, or drop it. I recommend keeping it, since a tenant may bring a designed email from elsewhere.
- **Lines (estimate).** Adds 600–900 (renderer, profile, preview route). Removes about 100. Avoids the one-off HTML for p11/06.
- **Effort M, risk medium, security path yes** (`kn-notify/` whole). Confidence VERIFIED for the state today, LIKELY for the design.

### F6. Edit text in one way
**Verdict: MERGE**, after F2

- **Evidence.** Rich text fields use Lexical (`RichTextEditor.tsx` 480). Documents edit text as a list of run rows (`documents/editors.tsx`, 570 with the format and condition editors). p6/12 C32 asked for Lexical with field nodes; its build notes record "Inline runs, not Lexical". In the renderer, rich text has a second paragraph, heading and list path: `compile.rs:977-1042` beside `:332-467`, with its own `RichBlock` and `RichInline` types (`values.rs:107-148`) and about 145 schema lines in `render-values.v1`.
- **Single mechanism.** Lexical with nodes for field, page number, answer box and email variable. Align names (`children` or `content`, `break` or `lineBreak`), so a rich text value becomes ordinary blocks before rendering.
- **At risk and how kept.** Per-run size, colour tokens and field formats must round-trip; `round_trips_every_block` already tests that for documents.
- **Lines (estimate).** Removes 350–500, adds 250–350. The gain is a better editor more than less code.
- **Effort M, risk medium, security path yes** for the renderer part. Confidence VERIFIED for the two paths, LIKELY for the saving.

### F7. One image asset type
**Verdict: EXTEND EXISTING**, small

- **Evidence.** PDF templates use `document-assets` (checked PNG or JPEG bytes). Themes have their own logo, and emails use `tenant.brand.logoUrl`. p6/18 part B extends the delete guard from document templates to form templates.
- **Proposal.** Rename to a general image asset, and let email blocks reference it once F5 exists. Emails need a public URL, so this needs a deliberate "public" flag.
- **Effort S–M, risk medium** (public exposure), **security path likely.** Confidence GUESS on the details: I did not read the theme logo's storage.

## 4. Keep apart

| Pair | Why the separation is right |
|---|---|
| Signing and evidence path (`render-form`, read-back, revisions, seal) and the block compiler | It draws values over a fixed source PDF and proves what was signed. p6/18 D1 protects this well. |
| Uploaded-PDF field placer (`form-templates/model.ts` 776, `PageCanvas`) and the block canvas | Free placement in PDF points is a different job. Official forms need it. |
| `view.v1` and the content document | Section 2, shape A. |
| `table` and `grid` | One row per related record against fixed cells (p6/18 D4). |
| Report datasets and checks, and any layout | They are a query engine with access rules. |
| `report-versions` (p11/04 R7) and config history | An owned report is personal; its history must not be readable by admins. |
| Flow designer's graph and the other editors | Share draft, undo and conflict only. |
| The 15 kn-identity HTML pages | Code, not authored content. Only brand tokens vary. |
| LLM prompt substitution (150 lines) and `kn-template` | Prompts are substitution-only on purpose. Merging saves almost nothing. |

## 5. Order of work

0. **Now, spec edits only:** amend p11/05 (F1), p6/18 part B (F2), and p11/04 R4, R16, R24 (F3, F4). The two p11 specs were approved on 2026-12-30 and p6/18 part A is built, so the owner must agree to the changes.
1. **Shared content definitions, one format, one condition language** (F2, F4), while only documents and forms use them.
2. **The editor shell** (F3): move the view builder's pieces first, then flows, documents and forms.
3. **p11/04, the report builder**, on that shell.
4. **p6/18 part B, designed forms**, as the `form` profile.
5. **p11/05, report paper**, through the one compiler (F1). Start with the R9 measurement, redone for the lowering design.
6. **The `email` profile with preview** (F5), then p11/06's report email on it.
7. **Lexical for document text** (F6) and assets (F7), when convenient.

Steps 3 and 4 do not depend on each other. Step 1 can begin with F2 alone if F4 is postponed.

**Overall size (estimate).** In existing code the net reduction is modest: roughly 300–1,100 lines across F3, F4 and F6, and F5 then adds 500–800, so existing code ends about level. The real gain is about 2,000–3,700 net lines that the three unbuilt specs would otherwise add (F1 to F4), and one place to fix each thing afterwards.

## 6. Not looked at

- `kn-apple/`, the MCP view app's internals, and the out-of-tree modules.
- `kn-ui-core`'s record form and composer models in depth; p2/34, p8/13 and p8/16 were only partly read.
- kn-campaigns, kn-notify's channel senders, the theme editor and theme logo storage.
- The flow designer beyond its draft, save and path input.
- Acceptance suites: I did not count what each finding would change there.
- Whether p11/05's component would in fact exceed its limits. No build or measurement was made.
