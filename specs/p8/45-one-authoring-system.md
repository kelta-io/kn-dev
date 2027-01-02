# P8.45 — One authoring system: one edit session, one filter editor, one value format, designed forms and designed mail (security)

> **Status:** 🟡 Built, 2027-01-02; the PR waits for Craig's security review. The Phase 6 tag it also had to wait for (Q5) was set on 2027-01-02. §5 is decided (Craig, 2027-01-01). §9 lists what the build changed here.
> **Security slice:** it changes the renderer every document runs on, the source of a PDF a person signs, and how a mail's HTML is
> made. Craig reviews the spec and its PR (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-notify/`, `kn-sdk-web/`, `kn-shell/`, `kn-ui-core/`,
> `kn-apple/` (R17 only), `acceptance/`, `inventory/`. **One PR** (Q1) ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different one.
> **Reference:** none needed. This is stage 2 of [ops/simplification](../ops/simplification.md) (A1 to A7).
> **Source checked:** kn-dev `main` at `452464532`, 2027-01-01, by reading. Nothing was built.
> **Builds on:** p2/35, p3/13, p6/12, p6/17, p6/18, p11/04, p11/05, p2/07, p5/02. **Amends:** p6/12 C12 and C32, p6/17 R38, p6/18 part B (its
> own file, same PR), p2/07 → Templates, p3/13's draft rules, p11/04 R4 and R16, p11/05 R4. Each gets a status-line note in the build PR.

## 0. Why

| # | Observation | Where |
|---|---|---|
| E1 | Six editors change one stored document as a whole. Saving under `If-Match` and answering a conflict is written five times, the question before leaving five times, undo twice, drafts kept in the tab twice. The PDF and form template editors have no undo, no draft and no question before leaving: a wrong click loses the work. | `builder/store.ts`, `report-builder/store.ts`, `flows/FlowDesigner.tsx`, `documents/useTemplateDraft.ts`, `config/ConfigEditor.tsx` |
| E2 | The same conflict has three answers: flows and templates overwrite, the view builder and the config editor only reload, a report offers theirs or a copy. | same |
| E3 | Two filter editors write the same condition. The report's keeps its own table of which comparisons a type takes, so a change on the server reaches lists and not reports. | `list/FilterBuilder.tsx` (509 lines); `report-builder/Filters.tsx` and `filters.ts` (1,023), `operatorsFor` |
| E4 | Two outlines over one tree, and a second history panel over the config history routes. | `builder/Canvas.tsx`, `report-builder/Outline.tsx`; `builder/History.tsx` |
| E5 | Two formatters turn a value into text on the server, each with its own format language. So a PDF template cannot show a unit, a compact number or an accounting amount, which a report can. | `documents-render/src/format.rs`; `core-report-files/src/locale.rs` |
| E6 | Formatted text is written for paper twice. The report's way drops links. The page-picture preview is written three times on the web, and one of them does not check that it shows a PNG. | `compile.rs`, `report/page.rs`; `documents/Preview.tsx`, `FormPreview.tsx`, `report-builder/paper.ts` |
| E7 | A mail is raw HTML in a text field. An admin sees it only by sending a test. | `message-templates`; `notify/EmailTestSend.tsx` |
| E8 | p6/18 part B plans a second, hand-written copy of 14 blocks that PDF templates have. Its interface version, `kn:render@1.3.0`, was taken by p11/05. | p6/18 Contract; `wit/kn-render/render.wit` |

## 1. Scope

Inventory rows: `core.ui-meta.page-builder`, `documents.template-editor`, `documents.templates`, `documents.forms`,
`notify.email-templates`, and the two rows p6/18 names and nobody added: `documents.layout-blocks` (built) and
`documents.form-layouts`. Gate suites moved: `automation`, `ui`, `platform`.

After this slice: every editor saves, undoes, keeps a draft and asks before leaving in the same way; a filter is written with one
editor; a value prints the same in a report, a PDF and a form; an admin designs a form from scratch and people sign it (p6/18
part B); and an admin designs a mail from blocks and sees it before it is sent.

**Two document families stay two.** A screen (`view.v1`) is drawn live by `kn-ui-core`. A content document is a static block tree,
drawn once on paper or as mail. This slice adds **profiles** to the second: a closed list of the blocks each use allows.

| Profile | Used by | Drawn by |
|---|---|---|
| `paper` | `document-templates` | the Typst compiler |
| `form` | `form-templates.layout` (p6/18 part B) | the Typst compiler, then p6/17's signing path |
| `email` | `message-templates.body` | a small writer of mail HTML (R30) |
| `text` | `rich-text.v1` fields | as today |

## 2. Behavior

### A. One edit session

| # | Rule |
|---|---|
| R1 | **One `EditSession<T>`** in `@kn/blocks/design` holds a loaded value, its ETag, the draft, `design/history.ts`'s undo, and the states saving, refused and conflict. The view builder, the report builder, the flow designer, the PDF template, form template and mail template editors use it. It is a store with a React hook, not a plugin system: an editor gives it `load`, `save`, `changed` (what a save sends) and a key. |
| R2 | **Undo.** All six editors have undo and redo, by button and by `Mod+Z` / `Mod+Shift+Z`, 100 steps deep. Changes within 400 ms join one step; adding, moving, copying or removing a thing is always its own. A text field undoes its own typing with the browser's undo while it has focus; every other edit is the session's. |
| R3 | **Drafts.** An unsaved change is kept in the tab through the shell's `BlocksEditing.drafts`, keyed by editor, item and user, and sign-out clears it. Reopening the item offers the draft; the person restores or discards it. A draft that does not parse is no draft. A draft is dropped by a save and by discarding. It holds the changed members only, since a PDF form's source can be over a megabyte; when the tab's storage refuses it, it stays in memory and the editor says so. Discard in the leave question drops the draft; a reload keeps it. |
| R4 | **The config editor keeps no draft and has no undo.** Its forms may hold a secret a person just typed (a credential), and a secret is never written to the tab's storage. It uses the session's leave question and conflict answer only. The conflict answer lives in `RecordForm`. Use theirs cannot be undone there, and the dialog says so. |
| R5 | **Leaving.** With unsaved changes, going to another page or closing the tab asks first, with the shell's one dialog (`BlocksEditing.Leaving`). The five copies go. An editor inside a page that has its own steps (the field panel's `useDiscard`) keeps its `guard` and draws the same dialog. |
| R6 | **A conflict** (`409`) is first read again. When nothing this editor shows has changed since the edit began (only a share, a folder, a use count), the save is sent once more under the new ETag and the person sees nothing. |
| R7 | **Else the person chooses:** **Use theirs** (an undoable step, so their own work is one undo away), **Save mine**, or **Keep editing**. Save mine sends only the members this person changed, under the ETag just read, so the other person's other changes stay; a further conflict asks again. Config history holds the version that was replaced, and the dialog says so. |
| R8 | **A report offers a copy in place of Save mine,** as today (p11/04 R4): its versions are the owner's alone. |
| R8a | **The view builder saves more than one thing:** the page's words are `ui-messages` rows, written before the view so that a live page never names words that are not there. Its session value therefore includes the edited words: undo, the draft and the leave question cover them. A save reads the view's ETag first, when words were edited, and asks R7's question before it writes any word. Words are settled one by one: those written stay written when a later one is refused, and the conflict dialog says so. A save of words alone writes no version of the view. Publish with nothing else changed still saves. |
| R9 | **Refusals** (`400`, `422`) show at their block or field by JSON pointer, as each editor does now. Saving keeps what was typed while the request ran. |

### B. One filter editor, one outline, one history panel

| # | Rule |
|---|---|
| R10 | **The report's filter editor is the one,** moved to `@kn/blocks/filter` and free of the report store. It takes fields, a condition tree and options: `groups` (all or any, nested), `asks` (the reader is asked for a value), `bindings` and `names` (Setup's stored bindings and field names). A list uses it flat: one `all`, no groups, no asking. `kn.filter-builder` keeps its key, props, events and test ids. The record list's filter rows are the shared core's model; the same editor draws them and sends the core's events. The editor emits edits, and each owner gives its own words for the comparisons (`operatorLabel`). Giving `names` turns bindings on. |
| R11 | **Comparisons come from the server.** A field offers the operators it is served with, in their served order, and none else. `operatorsFor`'s table goes. Lists already have `field.operators`. A new report condition starts with the usual comparison where it is served (`within`, `in`, `icontains`), else the first served; a list's starts with `eq`. |
| R12 | **The report's source card** (`GET /api/report-sources/{collection}`) gains `operators` on each field: those `core_reporting::filter::admits` accepts, `within` included. For a money field they are the union of what it accepts on the field and on its `.amount`, and the editor keeps writing the amount's path. An operator the editor has no control for today (the hierarchy ones, those of many-valued fields) gets one in this slice, as the list's editor has. The **route** adds them, as it adds `start`. `sources::card` does not change: it is also what a question sends to the model, and a byte more there misses every recorded answer. |
| R13 | **Nothing a stored condition holds is lost.** One the editor cannot write (an operator no longer served, a binding) is shown as it is and kept until the person changes that row (p8/40 R8). |
| R14 | **One outline** in `@kn/blocks/design` over `StageHost`, for the view and report builders: the report's (menu, duplicate, focus after a delete). A builder adds to a row through `extras`: `Mark` (in the row), `Beside` (after it) and `actions` (in its menu). `StageHost.nameOf` names a node. Rows are buttons in a list with `aria-pressed`. An empty holder and the end of a list take a drop. The selection surface around the core's page is one too. |
| R15 | **`builder/History.tsx` goes.** The view builder shows `ConfigHistory`, as flows and templates do. Report versions stay their own (p11/02 R23). `ConfigHistory` is a page section; the view builder shows it in its dialog. |

### C. One value format

| # | Rule |
|---|---|
| R16 | **`value-format.v1` is the only format language.** `format` in `document-template.v1` and `form-template.v1` becomes a `$ref` to it. Members a type does not take are `400 documentFormatInvalid` at the member, as now; `age` is refused too, since paper has no "now". Without a format a value prints as it does today. |
| R17 | **It gains what templates had:** `digits` and `minDigits` to 10 (from 6); `dateForm` `short` and `long`; and `time`, a boolean for `datetime` only: the date in that form **with** hours and minutes. Today a `datetime` with any `dateForm` but `medium` prints its date alone, and that does not change without `time`. Every host draws them: web, Apple, the server and the fixture locale, each against new vectors in `ui/conformance/format/` (`value.json`, `specs.json`). `FormatControls` offers them everywhere a format is edited. `FormatControls` on paper leaves out `age`. Where the field a format belongs to is changed, a format the new type does not take goes, and a boolean gets its words (R18). |
| R18 | **The two words of a boolean are not a format.** `labels: {true, false}` takes the place of the `boolean` format, on a document's `field` inline and on a form's field (a text field may be prefilled from a boolean). A boolean without `labels` is `documentFormatInvalid`, as it is without a format today. |
| R19 | **One server formatter,** the new crate `kn-core/crates/kn-value-format`, in two parts. **The step from a format and a value to what is drawn** (default digits, rounding, `scale`, `dateForm`, bytes, durations) moves out of `kn-ui-core`'s `format.rs`, which then uses it from there: there must not be a second one. **The drawing with ICU4X** moves out of `core-report-files/src/locale.rs`, behind a feature that `kn-ui-core` does not turn on. The crate never depends on `kn-ui-core`, and passes both vector files. `core-report-files` keeps a thin `impl Locale`. The renderer's guest links it; a `datetime` reaches the guest in local time, as now, so the guest needs no zone data. And `documents-render/src/format.rs` keeps only what is not a value's text (the language and region, parsing, a list's joining). **Spike S1** decides this before any other renderer work (§4). |
| R20 | **Stored formats are rewritten once,** by the migrate step `document-value-formats`, over live `document_template` and `form_template` rows and every `form_template_revision` definition, by the table of §3. It runs again harmlessly, and touches no answer, no signed file and no digest. **It writes directly**, in each tenant's transaction, and changes formats only. The pipeline would run the forms' save check, which renders, and a migration has no renderer. This is the one named exception to p6/18's "no path writes `form_template` around" its hook. It makes no version, enqueues `ConfigChanged`, and restamps an unedited packaged row, so that it does not read as edited. An app that reads a started form's definition sees the new `format`. Config history is not rewritten: reverting a template to a version from before is refused at the format's pointer, and the admin sets it again. |
| R20a | **A person signs what they reviewed.** Signing draws the PDF again from the revision's definition, up to an hour after the review, and the digest covers no format and no renderer. So a changed format or renderer in between would put other text under the digest the person approved. A review now keeps, in its sealed content, the renderer's version and the SHA-256 of the definition it was drawn from. A signature whose review has others, or none, is answered as for a review that has ended, and the app reviews again. This holds for every later renderer too: the gap exists on `main` today. |
| R21 | **The text may change once, and the list is written down.** The build prints every golden document and form before and after. Where a text differs, the spec's §9 names it with its reason. An unexplained difference is a defect. |

### D. Formatted text on paper, and the picture preview

| # | Rule |
|---|---|
| R22 | **One way from `rich-text.v1` to paper.** A report's `text` block carries the same `richBlocks` that `core_documents::shape::rich` makes, and `compile.rs`'s writer draws both. Text in a report on paper then keeps its `https:` and `mailto:` links. Nothing else may become a link. |
| R23 | **One picture preview** in `@kn/blocks/design`: waits 600 ms, aborts the older request, turns pages, keeps the last picture while the next is made, and shows only `data:image/png` URIs. The three screens use it. The form's is still asked for by its button, since each request carries the PDF. The report's waits for a valid check and draws at once the first time. The PDF template's asks for one page a request, since `documents.preview.max-pages` may be 1. |

### E. Designed forms

| # | Rule |
|---|---|
| R24 | **p6/18 part B is built here** (Q3): its R12 to R22 and R24 to R27, as amended in that file. |
| R25 | **Profiles are generated, not copied.** `kn-protocol/schemas/documents/profiles.json` names, for each profile, the blocks and inlines it takes from the shared definitions, the members it drops, and its own. A script writes the closed definitions into `form-template.v1` and `message-body.v1`, and the protocol check fails when they are not the script's output. Each schema stays closed and static: an answer box still cannot stand in an invoice, and no validator learns what a profile is. `document-template.v1` is the source and does not change shape, but for R16 and R18. |
| R26 | **One block canvas.** The PDF template editor's canvas, inspector and text editor take a profile, and offer only its blocks. The form editor (p6/18 R24) and the mail editor (R37) use them. |

### F. Designed mail

| # | Rule |
|---|---|
| R27 | **A template has a `body` or `html`, never both** (Q2). `message-templates` gains `body` (`message-body.v1`); `html` becomes optional. Both or neither is `400 messageSourceRequired`. With a `body`, `text` is refused (`400 messageTextDerived`): the plain part is made from the same blocks, so the two cannot say different things. `subject`, `variables`, `channels`, `category` and locale variants do not change. |
| R28 | **The `email` profile:** `heading` (levels 1 and 2), `paragraph`, `list`, `divider`; its own blocks `button` `{label, href}`, `logo`, `image` `{src, alt, width?}` and `if` `{when, then, else?}`; the inlines `text` (marks, without colour or size), `lineBreak`, `link` `{text, href}`, whose `text` is a literal or `{variable}`, and `variable` `{name, fallback?}`. No raw HTML, no style, no page, no loop: a mail with a table of rows stays HTML (the report delivery mail does). At most 500 nodes, 8 deep. List items are not counted as nodes. Over a limit is `400 messageBodyTooComplex` at the node. |
| R29 | **Names.** `name` is a declared top-level variable whose type is a string, number, integer or boolean, or one of `tenant.name`, `tenant.brand.name`, `tenant.appUrl`, `recipient.email`. Another, or a variable whose schema names no single such type (`null` beside it is allowed), is `400 undeclaredVariable` at the node's `name` (`when/variable`, `text/variable`). A variable that is absent or null prints its `fallback`, else nothing, and never fails the send. This holds for the reserved names too: `tenant.brand.name` is null without a brand. |
| R30 | **The body becomes a template source, in one place.** A pure function in `core_metadata::message_templates` turns a body into the `html` and `text` sources of `kn-template`. The save compiles it and puts both through every check written sources go through today (syntax, declared names, secrets, 512 KiB: an error names the node, or `body`). The internal read that kn-notify sends from compiles it again and answers `html` and `text` as now, so **the contract with kn-notify does not change** and no compiled copy is stored that could be stale. |
| R31 | **What an author writes is text, never markup and never template code.** Every author string is HTML-escaped, and every `{` is written so that `kn-template` prints it (`&#123;` in HTML, a quoted literal in text). A property test feeds random strings, `{{`, `{%`, `{#`, quotes and tags included, through the compiler and the real renderer, for every author string (`text`, `fallback`, `label`, `alt`), and reads each back unchanged. A fallback is therefore written as template text in an `else` branch (`{% if x is defined and x is not none %}{{ x }}{% else %}…{% endif %}`), never as `default`'s argument, which would be escaped twice. In the text part everything from a string's first `{` to its last is one quoted literal. U+0000 is refused (`400 pattern`). |
| R32 | **Links.** `href` is a literal `https:` or `mailto:` URL without userinfo, or `{variable}` naming a declared string variable or `tenant.appUrl`. `image.src` is a literal `https:` URL without userinfo, and `alt` is required. Anything else is `400 messageLinkInvalid`. A button whose address is absent or empty when the mail is made is left out, label and all; a link then prints its text alone. An undeclared variable as an address is `messageLinkInvalid` too. A variable's value is not checked when the mail is sent, as in HTML. |
| R33 | **`if`** tests one variable. `{variable}` holds when it is present and, for a string, not empty, or for a boolean, true; a number that is present counts, `0` included. `{variable, equals}` compares: `equals` is a boolean, a number of zero or more, or a string of letters, digits, spaces, `_`, `.` and `-`, at most 100 long. An absent or null variable makes either false and never fails the send. Nothing else: no `and`, no order, no expression. `equals` is of the variable's own type, else `400 type` at `when/equals`: the template engine holds `1` and `true` equal. |
| R34 | **What is drawn** is mail-safe: a whole document with `<body>`, inline styles only, one column at most 600 px wide, no script, form, external sheet or font. `logo` draws the brand's logo when there is one. `button` takes the brand's primary colour and is a plain link without one, as the packaged mails do. In the text part a button is `label: address`, a link `text (address)` (once when they are the same), every list prints `- `, a divider `---`, a logo nothing, an image its `alt`. The packaged mails' look changes with this, and kn-notify's tests that pin their exact markup move with it. |
| R35 | **Secrets.** A secret variable may stand in a body as in HTML today, never in `subject` or a channel part. `packaged_secrets` applies unchanged. |
| R36 | **Preview:** `POST /{slug}/api/message-template-previews`, for who may write the type (`CUSTOMIZE_APPLICATION`). It takes an unsaved `template` (`subject`, `body` or `html`, `text`, `variables`) and optional `values`, and answers `subject`, `html`, `text` and the `values` it used. It makes the save's checks, then renders with the tenant's real brand **by the function that renders a send**: `kn_notify::template`'s pure part moves to `core_metadata::message_templates::render`, and kn-notify calls it there. A value not given is a sample: its first `examples` entry, else its first `enum` value, else by type: a string its `title` or name in brackets (`https://example.com/` for a `uri`), a number 1, a boolean true, an array one sampled item, an object its sampled members; a member with no type is a string. `recipient.email` is `person@example.com`. It sends nothing, stores nothing, and puts no value or source into a log, trace or error. It has a send's fuel and size limits; a failed part is `422 TEMPLATE_RENDER_FAILED` with `meta.part`. `values` may name only declared variables (`400 undeclaredVariable`), each fits its schema, and a refusal points at `/data/attributes/values/<name>`. The brand is the workspace's, never a node's. A preview has no key, so the secrets a packaged key must mark (`packaged_secrets`) are checked only by the save. For a `body` it also answers `source`, the `html` and `text` sources the body makes (R39). |
| R37 | **The editor,** `kn.message-template-editor`, replaces the generated form for this type: subject, blocks (R26), variables, and the preview beside them, as the HTML and the plain part, at a phone's and a desktop's width. The sample values can be changed; they are never saved. Name, category, channels and transactional are its settings. It uses R1's session. **Send a test** sends the saved version with the sample values, so a template with required variables can be tested; with unsaved changes it says so first. |
| R38 | **The preview is shown in the frame that can do nothing** (`html-document/frame.ts`: empty `sandbox`, its own CSP, no referrer), for a body and for raw HTML alike. Remote images load only when asked; the caller counts them, since no sanitizer ran. Asking opens the frame's own policy; the shell's `img-src` still decides which origins load (`edge.image-origins`, p2/05 D11), as for every mail frame. Mail is shown on light, as the frame is fixed to. No other sink takes a mail's HTML. |
| R39 | **HTML stays.** **New** starts with blocks. **Write HTML instead** starts from the `source` the preview answers, so its variables stay variables. Going back to blocks starts empty after a warning, since HTML cannot be read back. |
| R40 | **The packaged mails become bodies,** but `report.delivery`, and the rows that are pieces of a page (`notify.unsubscribe.*`, the stop page). Each keeps its key, subject and variables, and its HTML's words, links and conditions. The plain part is derived, so some of its wording changes, and §9 lists each. Two patterns are rewritten: a condition inside a sentence or a label becomes two whole blocks, and a long `elif` chain (`report.schedule_problem`) becomes one `if` with `equals` per case, side by side. kn-notify's module version goes up, since a registered version's content never changes. A tenant's override is a whole row and stays as it was written. A variable has no marks, so the `user.*` mails' bold words become plain text or a heading. Two mails that printed `None` without a brand name now name the workspace. |

## 3. Contract

Before any code (rule 9): `schemas/ui/value-format.v1` (R17); `schemas/documents/profiles.json` and its script; `document-template.v1`,
`form-template.v1` (p6/18, R16, R18); `form-render.v1` and `openapi/core/form-documents.yaml` (the field `format` and `labels` an app reads); `schemas/notify/message-body.v1`, `message-template.v1`, and the collection `message-templates`, whose `html` is no longer required; `report-render.v1` (`richBlocks`, in
place of `paragraphs`); the source card's `operators`; `openapi/core/message-template-previews.yaml`; `wit/kn-render` **1.4.0** (p6/18's
`boxes` and `overflows`); error codes `messageSourceRequired`, `messageTextDerived`, `messageLinkInvalid`.

```json
{
  "key": "loan.reminder", "locale": "en", "name": "Loan reminder",
  "subject": "Please return {{ item }}",
  "variables": {"type": "object", "required": ["item", "dueOn", "link"], "properties": {
    "firstName": {"type": "string"}, "item": {"type": "string"}, "dueOn": {"type": "string"},
    "late": {"type": "boolean"}, "link": {"type": "string", "format": "uri"}}},
  "body": {"blocks": [
    {"type": "logo"},
    {"type": "paragraph", "content": [
      {"type": "text", "text": "Hi "}, {"type": "variable", "name": "firstName", "fallback": "there"}, {"type": "text", "text": ","}]},
    {"type": "if", "when": {"variable": "late"},
      "then": [{"type": "paragraph", "content": [{"type": "text", "text": "This is overdue.", "marks": ["bold"]}]}]},
    {"type": "paragraph", "content": [
      {"type": "text", "text": "Please return "}, {"type": "variable", "name": "item"},
      {"type": "text", "text": " by "}, {"type": "variable", "name": "dueOn"}, {"type": "text", "text": "."}]},
    {"type": "button", "label": "See the loan", "href": {"variable": "link"}}]}
}
```

**R20's table.**

| Template format | `value-format.v1` |
|---|---|
| `decimal`, `minFractionDigits`, `maxFractionDigits`, `grouping` | `number`, `minDigits`, `digits`, `grouping`. An absent maximum is written as `digits: 6`, or the minimum when that is larger: a `number` without `digits` prints only 3 |
| `percent` with the same | `percent`, `scale: points`, the same, `digits: 6` included (a `percent` without it prints 1) |
| `currency`, `display`, `currency` | `currency`, `currencyDisplay`, `currency` (absent: the field's own code; with no code at all, `number` with two digits, as today) |
| `date`, `length` | `date`, `dateForm` of the same name |
| `datetime`, `length` | `datetime`, `dateForm` of the same name, `time: true` |
| `time`, `length` | `datetime`, `dateForm: time`: today every length shows hours and minutes only |
| `boolean`, `true`, `false` | no format; `labels` on the inline or the form's field |

**Storage.** `message_template`: `body jsonb`, `html` nullable, a check that exactly one is set, and that `text` is null with a `body`.
p6/18's `form_template` change and `form_template_drawing`. All in one migration.

## 4. Design calls, and what is not built

| # | Call | Why |
|---|---|---|
| D1 | **A body compiles to the template source, at the save and at the read.** | kn-notify keeps one input, one renderer and one set of limits, and every check on secrets and names stays where it is. Sending blocks to kn-notify would need a second renderer on a security path. Storing the compiled HTML would need a rule for when it is stale. |
| D2 | **Profiles are generated schema, not `$dynamicRef`.** | `$dynamicRef` says the same thing in the standard, but the type generators and editors here do not all follow it. A generated closed schema needs no support from any tool. The build may use `$dynamicRef` if all of them prove to. |
| D3 | **The preview is core's, not kn-notify's.** | The brand, the validator and the permission are core's. kn-notify can read a brand only through a stored key, which a new template has not got. |
| D4 | **Conflict: theirs or mine** (Q4). | The person who knows decides. History brings the other version back, and only changed members are sent. |
| D5 | **No merge of two people's changes inside one document.** | Nothing here can judge whether two halves of a page or a flow still make sense together. |
| D6 | **The two Typst writers stay two** (the second pass, F1). | About 700 of the report writer's 1,000 lines draw things a document never has. |

**Spike S1, before any other renderer work:** link `kn-value-format` into the guest. **Go** when the component still imports nothing,
every document and form test passes, the golden texts differ only as R21 allows, and the vendored file grows by less than 1 MB. p11/05
broke five tests by linking `kn-ui-core`, through shared crates with one feature set; this crate has none of those dependencies, but
nobody has tried it. **No-go** keeps `format.rs` and its formatter behind a mapping from `value-format.v1`; R16 to R18 and R20 still hold,
and only the saving is lost.

**The renderer is rebuilt once,** after R16 to R22 and p6/18's changes are in. Each rebuild adds up to 12 MB to git for good.

| Not built | Why |
|---|---|
| Undo and drafts for the generated config form | R4 |
| The PDF template's condition editor on the filter editor | Another grammar, evaluated on loaded data. It joins if the grammars do |
| Blocks for tables, loops and columns in mail | No packaged mail but one needs them, and that one stays HTML |
| Lexical for document text (first pass, F6) | The run editor works; a better one is its own slice |
| Uploaded images for mail | Needs a public address for an asset, which is a decision of its own |
| Reading HTML back into blocks | R39 |

## 5. Questions

- **Q1. One PR or three?** **Decided (Craig, 2027-01-01): one PR.** It is built in the order of §7, one commit per part, so a reviewer
  can read the security parts alone.
- **Q2. What do admins get for mail?** **Decided: blocks with a preview, and HTML kept.**
- **Q3. Designed forms now or later?** **Decided: now.** This replaces the 2026-12-30 decision to build them in a later phase.
- **Q4. What does a conflict offer?** **Decided: theirs or mine;** a report keeps the copy.
- **Q5. When does it merge?** **Decided (Craig, 2027-01-01): once Phase 6 is tagged.** The Phase 6 gate covers PDF templates and forms
  (ROADMAP) and is not finished, and this PR rebuilds the renderer and changes the forms' save. The build may start before the tag; its
  PR waits for it.

## 6. Test map

| Rule | Test |
|---|---|
| R1–R3, R6–R9 | `@kn/blocks` `design/session.test.ts` (each rule, with a fake port and clock); each editor's own tests keep passing on it |
| R2, R3, R5 | `acceptance/ui/tests/admin/editor-session.spec.ts › <editor>: undo, reload restores the draft, leaving asks, sign-out clears it`, one case each for the PDF template, form template and mail template; `design/EditSession.test.tsx`; `router/editing.test.tsx` |
| R4 | `config-editor.test.tsx › a typed credential is never in the tab's storage` |
| R7, R8 | `editor-session.spec.ts › <editor>: two people save: theirs is one undo away; mine keeps their other changes`; `report-builder` tests (a copy) |
| R10, R13 | the list's and the report's filter tests, moved onto the one editor; `filter/model.test.ts`; `filter/filter.test.tsx › a condition it cannot write stays as stored` |
| R11, R12 | `core_reporting::filter::tests::served_operators_are_the_admitted_ones` (every field kind); DB test `authz_it::reports::builder` (the route serves them); `core_reporting::ask::quality::replay` unchanged |
| R8a | `builder/store.test.ts` (a stale view writes no word; the draft holds the words); `builder/copy.test.tsx` |
| R14, R15 | `design/Outline.test.tsx` by keyboard; the view builder's history case in `acceptance/ui-runtime/tests/builder.spec.ts` |
| R16, R18 | kn-protocol's valid and invalid examples; `core_documents::templates::tests` (a member a type does not take); `documents/format.test.tsx` (the editor) |
| R17 | the shared vectors on web, Apple, the server and the fixture locale |
| R19, R21 | spike S1's checks, kept; `documents_render::tests` goldens |
| R20 | `migrate::value_formats::tests::every_old_format_has_its_new_form`; DB test `migrate::value_formats::tests::document_value_formats`: each row of §3's table, run twice, a revision, a tenant with an invalid template and an unedited packaged one, and a signed form whose digest and file do not change |
| R20a | DB tests `authz_it::form_documents::{a_changed_definition_ends_a_review, another_renderer_ends_a_review}`: review, change, the signature is refused, review again, sign |
| R22 | `core_report_files::paper::tests` (a link is kept, a `javascript:` one is not) |
| R23 | `design/page-preview.test.tsx` (order, abort, a URI that is not a PNG) |
| R24 | p6/18 §6, part B |
| R25 | kn-protocol `document-profiles.test.mjs`: output up to date; one invalid example per block a profile refuses |
| R26, R37, R39 | kn-shell unit; `documents/profiles.test.ts`, `mail/message-template-editor.test.tsx`, `mail/mail.test.ts`; `acceptance/ui/tests/admin/message-template-editor.spec.ts` |
| R27–R29, R32, R33 | `core_metadata::message_templates::body::tests` (the §3 example with every optional variable left out, included); `acceptance/platform/tests/email.spec.ts › a template's body: refused shapes, each at its node` |
| R30, R34, R40 | `body::tests::packaged_mails_keep_their_html_words_links_and_conditions`; `email.spec.ts › a designed mail arrives with HTML and text` |
| R31 | `body::tests::author_text_is_never_code` (property test, through `kn_template::render`) |
| R35 | `body::tests::a_secret_stays_out_of_the_subject`; the existing `packaged_secrets` tests |
| R36 | DB tests `authz_it::message_templates::{preview, a_designed_mail_is_answered_as_its_sources}` (permission, another tenant's brand never, nothing stored); `telemetry_it::a_mail_preview_leaves_nothing_in_a_span` (no value or source in a span); `message_templates::render::tests::the_preview_is_the_send` |
| R38 | `mail/message-template-editor.test.tsx` (the frame's document, `sandbox` and CSP); `mail/mail.test.ts` (a scan that no other file takes a preview's `html`) |

## 7. Contracts, order and docs

**Order inside the PR:** contracts (§3) · S1 · A and B (no security path but the manifests) · C and D · p6/18 part B · F · one
renderer build · acceptance.

**Security paths.** Listed already: `documents-render/`, `core-documents/`, `core-report-files/`, `core-wasm/`, `kn-notify/`,
`html-document/`, p6/18's. New entries in the same PR: `kn-core/crates/kn-value-format/` (the guest links it),
`core-metadata/src/message_templates.rs` and `message_templates/`, and the preview route.

**Threats, and what holds them.**

| Threat | Held by |
|---|---|
| Author text runs as template code or markup in a mail | R31, and no raw node in the profile (R28) |
| A reset link leaks through a preview, a log or a subject | R35, R36: a preview has samples only |
| The preview runs script or calls out in an admin's session | R38 |
| The preview shows something other than what is sent | R36: one render function |
| Another tenant's brand or template through the preview | R36: the caller's `TenantTx`; the template is in the request |
| A rewritten format or a new renderer changes what somebody signs | R20, R20a: no signed file is touched, and an open review made before the change cannot be signed |
| A draft with a secret stays in the tab | R4; sign-out clears the rest (R3) |
| Save mine hides another person's security change | R7: only changed members are sent; the write still needs the type's permission, and history names both |
| The new formatter brings an import into the sandbox | S1: the component imports nothing, checked at build and at start |

**Docs with the build:** `kn-core/docs/documents.md`, `config-types.md`, `errors.md`, `schema.md`; the mail template runbook; `kn-core/CLAUDE.md`,
`kn-shell/CLAUDE.md`, `kn-sdk-web/CLAUDE.md` where they list these parts; the amended specs' status lines; the rows of §1; stage 2 in
[ops/simplification](../ops/simplification.md); this status line.

**Size (an estimate from reading).** About 1,800 lines go and 900 come for A to D. Designed forms and designed mail add about 4,000
with tests. The gain of A to D is one behavior in six places, not a smaller tree.

## 8. Review

An independent security and design review by reading, 2027-01-01: 2 blockers, 11 should-fix, 5 nits. All are accepted. **The fixes have
had no review of their own**, so the build checks them against the code first. Not reviewed: R14, R15, R17 on Apple, R22, R23, R25, and
p6/18's overflow geometry.

| Finding | Answer |
|---|---|
| B1 a form reviewed before the change is signed as another PDF | R20a |
| B2 a rewritten `datetime` loses its time of day | R17 `time`; §3's table |
| S3 absent digits mean another number | §3's table |
| S4 `locale.rs` reads a resolved format, not the contract's | R19: the resolving step moves too, out of `kn-ui-core` |
| S5 booleans: no format is refused today; form fields have them | R18 |
| S6 the migrate step cannot use the pipeline | R20 |
| S7 a money field loses its comparisons | R12 |
| S8 a fallback is escaped twice; a null prints `none` | R29, R31 |
| S9 `if` on an absent variable fails the send | R33 |
| S10 a link without an address | R32 |
| S11 the packaged mails cannot keep every word | R28, R40 |
| S12 samples by type | R36 |
| S13 the view builder's words are saved apart | R8a |
| N14 to N18 | R40; §3; R34; R37, R38; R3, R37 |

## 9. What the build changed here

### Spike S1: go (2027-01-01)

`kn-value-format` is linked into the renderer's guest. Measured against the guest of `5d50fd0f7`, built on the same machine the same way:

| Checked | Result |
|---|---|
| Imports | None |
| Document and form tests, native and on the component | All pass; no expected text changed |
| The file | 38,764,404 to 39,350,662 bytes: **+586,258**, under the 1 MB of §4 |

The first build grew by 1,175,634 bytes, which was a no-go. Two thirds of that was ICU4X's names of units no format has: the
constructor `try_new_outlier` links every unit of a category. `try_new_core` holds every unit the contract has, and drew the same text
for all of them in 79 locales and all three widths. Week, month and year have no names in either, and keep their symbols.

### What changed

**Rules.** The unreviewed answers of §8 hold, with the corrections now written into the rules themselves: R2 to R4, R8a, R10, R11, R14,
R15, R17, R23, R28, R29, R31 to R34, R36, R39 and R40. R17 on Apple needed no change to the design: the shared vectors pass there. Beside
them:

- **R20, p6/18 R17.** The migrate step is the one path that writes `form_template` around its save hook. It raises `updated_at`, so an
  editor that was open gets a conflict, not a silent overwrite.
- **R37.** The list of mail templates is read with `VIEW_SETUP`, as before; New and the editor need `CUSTOMIZE_APPLICATION`.
- **The mail template runbook** did not exist. It is `kn-notify/docs/runbooks/message-templates.md`.

**What the first run on a stack found.** Every layout's save was refused: core sent the renderer `values` without the `root` it requires,
and the database tests draw with a stand-in that never parses them. `form_documents::render::tests::the_vendored_renderer_draws_a_designed_form`
now takes a layout through the vendored renderer: laid out, read back, and the blank form drawn over it.

**What people will notice in filters (R10, R11).** In a list's filter a picklist value is a choice and a reference value a record search.
A new number condition in a report starts empty, not at 0. A stored condition on a date and time is shown with its time; replacing it
takes a day.

**R21: the texts that changed on paper.** Every golden document, form and report was compared. Two differ:

| Where | Before | After | Why |
|---|---|---|---|
| A number that rounds to zero from below | `-0` | `0` | The platform's one rounding rule (R19) |
| A quotation in formatted text | A plain paragraph | Indented, with a line at its side | One writer for reports and documents (R22) |

In a report's formatted text, lists are now lists, headings are headings, bold is bold and links can be followed (R22): on paper they
were plain paragraphs. A `number` format with no `digits` prints 3 and not 6, so the migrate step writes `digits: 6` (§3), and no stored
template's text changes.

**R40: the plain texts that changed.** The HTML parts keep their words, links and conditions.

| Mail | Before | After |
|---|---|---|
| `user.invite`, `user.portal_invite` | `{url}` | `Accept invite: {url}` |
| `user.magic_link` | `{url}` | `Sign in: {url}` |
| `user.password_reset` | `Reset your {tenant} password`, then `{url}` | `Reset password: {url}`; the sentence was never in the HTML |
| `user.password_recovery` | `… account. Reset it here:`, then `{url}` | `… account.`, then `Reset password: {url}` |
| `user.email_verification` | `… account:`, then `{url}` | `… account.`, then `Verify my email: {url}` |
| `notify.destination_code`, `record.task_assigned` | `None` in a workspace without a brand name | The workspace's name |
| `report.file_ready` | Failed to send without the optional `address` | Sent without the link |
| `report.schedule_problem` | | Only the last empty line is gone |
