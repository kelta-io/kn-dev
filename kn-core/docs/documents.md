# Documents (spec p6/12)

PDFs of records, rendered from `document-templates` by kn's own renderer. This file is the
renderer's operating record: what it is, how it is built, and the measurements the render limits
are set from (C39). The slice's later parts (the routes, the flow tool, the shell blocks) add
their sections as they land.

## Templates and assets (C5, C6, C9)

`document-templates` and `document-assets` are config types (`docs/config-types.md` → Document
templates and assets). Their save checks live in `core-documents`:

- `templates` (`Rules::bind`): the schema first, then the rules of C6 in order: the root
  collection (a tenant's own `data` collection, else `documentCollectionNotAllowed`), the size
  (`documents.templates.max-blocks` nodes, depth 16: `documentTooComplex` with `meta.reason`),
  each table source, then each path (`documentPathUnknown`, `documentPathNotAllowed`), each
  `field` inline's type and protection (`documentFieldNotMergeable`, `meta.reason: protected` for
  an encrypted, server-only or secret field, its companions, and a formula or rollup that reads
  one), each grid's cover (`documentGridInvalid`, below), each `format` (`documentFormatInvalid`), each condition (`documentConditionInvalid`), the
  assets (count and decoded bytes) and the render input bound (`wasm.render.max-input-bytes`,
  `meta.reason: inputBytes`). A path starts at the record, or at the row inside a table's cells,
  `sort` and `where`; a to-many hop may only be a table's source. A missing asset is the
  reference guard's `400 reference`, one error at its pointer. `fields_used` lists every
  collection and field a template names (C15); the `fields` delete guard
  `document-template-field` uses it.
- `assets` (`Rules`): `content` is standard base64, at most `documents.assets.max-bytes` decoded
  (checked on the encoded length before any decode); the bytes are sniffed (PNG IHDR, JPEG SOF),
  anything else is `documentAssetType`, SVG included, as is a `mediaType` the bytes disagree
  with; an image over 4096 pixels wide or tall is `documentAssetTooLarge`.

The settings (`documents.*`, C35) are seeded in `core_settings::seed`; the two permissions
`GENERATE_DOCUMENTS` and `DELETE_DOCUMENTS` (C34), and the audit events `document.generated`,
`.downloaded`, `.viewed`, `.deleted` (C36) are in core's package and kn-audit's catalog.

## Layout blocks (spec p6/18, part A)

A template can be as closely ruled as a printed form. kn-protocol's `document-template.v1` holds the
shapes, and `examples/valid/ruled.json` is a small one.

- **`grid`** is a static block: 1–24 column widths (`mm` or `fr`) and rows of cells, each cell a list
  of any blocks. A cell takes the first free column of its row; `colSpan` and `rowSpan` count. Every
  row must cover each column once: `documentGridInvalid` with `meta.reason` `overlap` or `span` at the
  cell, or `gap` at the row's `cells`. One problem per grid, the first in reading order. Rows count
  one node and one level of depth, and so do cells.
- **What a cell sets** is written out by the compiler, never left to Typst: `size` and `lineHeight`
  from the enclosing cell, else the template (1.35), `padding` 1 mm, `spacing` 0, `align` start,
  `verticalAlign` top. Text blocks (paragraph, heading, list) keep the line's own gap between them,
  and `spacing` is added to it.
- **Two grids in a row touch.** Rules are drawn as lines over the grid, so an edge two cells name is
  drawn once, as the later cell says, and corners close.
- **Row height**: absent (its content's), `{min}` or `{exact}`. Only a row with no height may break
  across pages. A `pageBreak` inside a cell is a layout error at its pointer.
- **`checkbox`** is an inline square with a cross when its `when` holds: p6/12's condition, read from
  the root record or, in a `table` cell, from the row. A null value ticks it only through `isNull`
  or `not`. **`leader`** fills the rest of its line with dots.
- **`size`** on `text` and `field` (4–72 pt), and the font **`arimo`** (Arial's widths).

**Nothing is cut silently** (R3). `documents-render`'s `extent` walks the laid-out pages and measures
what was drawn against the cell that holds it, its outer edge plus 0.1 pt, and against the page: a
text by the outlines of its glyphs, an image by its bounds, a rule by its centre line. A body cell
past the body area, which would lie over the footer, counts too. What does not fit is drawn whole and counted
once per node in the warning `cellOverflow`, on the preview and on the document. Only grids are
measured: a template without one pays nothing.

## Value formats (kn-dev spec p8/45, part C)

A `field` inline's and a form field's `format` is `value-format.v1`, the one format language of views, reports, templates, forms and
mail. A member the value's type does not take is `documentFormatInvalid` at the member, and so is `age`: paper has no "now". Without
a format a value prints as its type does.

- **One server formatter**, `crates/kn-value-format`: report files and the renderer print the same text for the same value. Its
  parts that need locale data are the feature `icu`. Which members a type takes is `core_views::value_format`'s.
- **`time: true`** prints hours and minutes beside a `datetime`'s `dateForm`; without it only the medium form has them.
- **Yes and no** have a `labels` pair beside the format; a form's answer and its review send the same words.
- **The step `document-value-formats`** (`migrate::value_formats`) rewrote the formats stored before p8/45, in `document_template`,
  `form_template` and every kept `form_template_revision`, and nothing else of a row: no source, place or digest.
- **Rich text on paper** is one mapping, `kn-rich-text`'s `paper` (the renderer's `richBlocks`), for documents and reports: real lists
  and headings, links kept, a quote with a rule at its side.

## The renderer

| Part | Where |
|---|---|
| Source: Typst 0.15.1, the block-tree compiler, the ICU4X formatter, the `World` | `crates/documents-render/` (its own workspace, [`BUILD.md`](../crates/documents-render/BUILD.md)) |
| The contract: four exports (`render`; `render-form` and `inspect` for official PDF forms, spec p6/17; `render-report`, kn-dev spec p11/05), no import | kn-protocol `wit/kn-render/render.wit` (`kn:render/renderer@1.4.0`) |
| The build, reproducible | `scripts/build-renderer.sh build` (CI: `Wasm renderer`, two builds, one digest) |
| The vendored component and its digest | `crates/core-documents/engine/kn-render.wasm`, `.sha256` (CI: `Guards`) |
| The committed digest the source builds | `crates/documents-render/kn-render.wasm.sha256` |
| The fonts, each pinned (Noto Sans, Noto Serif, Noto Sans Mono and, spec p6/18 R9, Arimo; a render gets only the faces its template uses) | `crates/core-documents/fonts/`, `fonts.json`, `OFL.txt`, `OFL-Arimo.txt` |

**No value is ever Typst source** (C19). The compiler writes source from the tree's structure;
every text the template authored and every value of the record is an entry of `sys.inputs.s`,
which the source reads by index (`s.at(12)`) and places as text. Conditions, a table's `where` and
its `sort` are evaluated in Rust on the raw values.

**Nothing to reach** (C18). The component imports nothing, so kn-core instantiates it through an
empty linker. Inside, the `World` serves the generated main file, `/assets/<key>` of the request
(PNG or JPEG bytes only), the request's fonts and `today` from the request's `now`; anything else,
a package import included, is an error. A render is a pure function of its request: the same
request gives the same bytes and spends the same fuel.

**What kn-core does before the render** (the WIT's `request.template`): it replaces every colour
token with its theme's light `#rrggbb`, sets the theme's `fg` as `style.color` when the template
sets none, and sets a `fileName` when the template sets none (its label and the record's display
value). The renderer answers the `fileName` texts in a PDF's `values`: the document's name.

**Rounding.** A decimal shown with fewer fraction digits than it has is rounded half away from zero
(`2.5` is `3`, `-2.5` is `-3`). A currency is shown with its CLDR digits.

## Running a render (C18, C21)

- **Before ready**, the startup task `document renderer check` proves the vendored component's
  digest, its shape against the pool's maxima and that it imports nothing, without compiling it.
  A digest mismatch refuses the start.
- **After ready**, the background task `document renderer warm-up` compiles it once (about 30 s,
  one compile thread). `core_documents::engine::Renderers::ready()` is `None` until then: a
  render answers `503 DOCUMENT_RENDER_BUSY`.
- **A render** is `core_wasm::Sandbox::render`: its own pool instances (`KN_RENDER_SLOTS`,
  `KN_PREVIEW_SLOTS`), its own threads, its whole `wasm.render.memory-mib` from
  `KN_RENDER_MEMORY_MIB` at admission, at most half of a kind's slots for one tenant, aborted when
  its future drops. The limits are `wasm.render.*` (`core_documents::settings`), clamped by
  `core_wasm::caps::RENDER_*`. Runbook: `docs/runbooks/wasm.md` → Bootstrap.

## Generating and reading documents (C10–C16, C22–C28)

Module `crates/kn-core/src/documents.rs` and `documents/` (security path). Routes, all
`Cache-Control: no-store`, behind the edge rows `core.documents.generate` (`POST /api/documents`,
`readMs` 30000, `maxBodyBytes` from `documents.max-request-bytes`) and `core.documents`
(`/api/documents/**`), both `auth: required` with `API_ACCESS`:

| Method | Path | Does |
|---|---|---|
| POST | `/{slug}/api/documents` | Generate (`documents/generate.rs`): `201` with `Location`, or `200` with `meta.replayed` for a repeated key |
| GET | `/{slug}/api/documents?filter[collection]=…&filter[record]=…` | The record's readable documents, newest first, `page[size]` 1–100, `page[after]` |
| GET | `/{slug}/api/documents/{id}` | One document |
| GET, HEAD | `/{slug}/api/documents/{id}/file` | The PDF, `attachment`, `nosniff`; audit `document.downloaded` (not on `HEAD`); `406` to an `Accept` without `application/pdf` |
| GET | `/{slug}/api/documents/{id}/pages/{n}` | One `document-pages` resource (a PNG data URI); `document.viewed` once per reader, document and window |
| DELETE | `/{slug}/api/documents/{id}` | `DELETE_DOCUMENTS` and update of the record; usage lowered, `document.deleted` |
| PATCH | `/{slug}/api/documents/{id}` | `403 DOCUMENT_IMMUTABLE`, after the access check |

- **Ids** (kn-dev spec p10/09). Every id is a wire id, in and out: a document `gdo_…` (`documents::wire`), a preview `dpv_…`,
  the record's as its own routes serve it (`documents::record_wire`), users, the flow run and the snapshot. A bare UUID is refused:
  an unknown document in a path, `400 INVALID_ID` for a body's `record`, `400 INVALID_QUERY` for `filter[record]`,
  `Document.NotFound` in a flow step. The audit rows keep the stored ids.
- **Who.** Only a user (`INTERNAL` or `PORTAL`, or a delegated caller acting for one):
  `documents::access::user_of`. A service principal is `403`.
- **Generate** runs spec Generate steps 1–8 under one deadline (`documents::deadline_of`: the
  smaller of `documents.generate.deadline-ms` and the shutdown deadline less 2 s, at least 5 s),
  `504 DOCUMENT_GENERATION_TIMEOUT` past it. The snapshot is the record API's `GET`
  (`core_api::records::documents_read`, origin `Origin::Documents`), shaped by
  `core_documents::shape::values` and placed by `core_documents::prepare`. The rates
  (`document_attempt`, two advisory locks, `store::spend`) are spent just before
  `Sandbox::render` and refunded when it is busy or out of memory. Step 9 (`store_rendered`) runs
  outside the timeout, its statements bounded by the deadline: the tenant's document lock, the
  storage check, the rows, the usage and `document.generated` in one `TenantTx`.
- **Access (C24)** is `documents::access::decide`, for every route: a reader reads a document only
  when it can read the root record, every field used (`document_field`, by field id; a missing
  field fails closed) and every record used still present (`document_record`; a deleted one hides
  nothing from a reader of its collection with no row restriction). Every refusal is `404`.
- **Storage.** `document` (one row per PDF), `document_content`, `document_page`, `document_field`,
  `document_record`, `document_view`, `document_attempt`, `document_usage` (migration `0111`,
  `docs/schema.md`). `documents/store.rs` is the only Rust that names them.
- **Tests.** DB tests `authz_it::documents` (the test service never compiles the renderer, so a
  generation past its checks is `503`); the full render is the acceptance suite's.

## Template options, preview, the cascade and retention (C28, C30)

- **Template options** (`documents/preview.rs` `options`, edge row
  `core.document-template-options`): `GET /{slug}/api/document-template-options?filter[collection]=…`
  needs `GENERATE_DOCUMENTS` and lists the collection's active templates whose `permission` the
  caller holds, sorted by label then key, as `document-template-options` resources (`id` = key;
  `key`, `label`, `description`). A collection the caller cannot read is an empty list.
- **Preview** (`documents/preview.rs` `preview`, edge row `core.document-previews`, `readMs`
  30000): `POST /{slug}/api/document-previews` needs `CUSTOMIZE_APPLICATION`. The body names a
  saved `template` (active or not: the editor's draft) or an unsaved `definition` (checked by the
  template save validator, errors under `/data/attributes/definition`), a `record`, `pages`
  (default `[1]`, at most `documents.preview.max-pages`) and `dpi` (48–200, default 96). It runs
  Generate's steps through the render (`generate::build`, the same snapshot read and checks) with
  `OutputKind::Preview`, holds a share of the render slots no larger than
  `documents.preview.max-concurrent-per-tenant`, and answers `201` with `pageCount`, the pages as PNG data
  URIs, the placed `values` (`pointer`, `text`) and `warnings`. It stores nothing, spends no rate
  and writes no audit. A newer preview of the same user cancels the older one (`documents::Documents.previews`),
  which answers `503 DOCUMENT_RENDER_BUSY`.
- **The cascade (C28)** (`documents/cascade.rs`): two delete guards. `document-record-delete` is
  bound on every collection (`HooksBuilder::delete_guard_every`, system collections skipped) and
  deletes the documents whose root is the record; `document-collection-delete` is bound on
  `collections` and deletes the collection's documents. Both run in the delete's transaction,
  lower `document_usage` and write `document.deleted` with `reason` `record-deleted` or
  `collection-deleted`, actor `system`. A document that only used the record (a `document_record`
  row) stays; C24 hides nothing for it from a reader of the collection with no row restriction.
- **Retention** (`documents/retention.rs`, job type `core.documents.retention`, seeded schedule
  `documents-retention` at `13 4 * * *`): each run deletes `document_attempt` rows older than an
  hour, then, when `documents.retention.max-age-days` is above 0, the documents older than that.
  With `documents.retention.dry-run` it only counts. Batches of 200, at most 50 per run; each
  deleted document lowers usage and writes `document.deleted` with `reason: retention`, actor
  `system`. Output `{dryRun, cutoff, matched, deleted, remaining}`.
- **Tests.** DB tests `authz_it::documents` (`template_options_list_the_usable_templates`,
  `a_preview_checks_its_body_and_template`, `a_record_delete_deletes_its_documents`, `a_master_detail_cascade_deletes_its_documents`,
  `a_collection_delete_deletes_its_documents`, `retention_deletes_old_documents_and_attempts`) and
  unit tests `documents::preview::tests`; a rendered preview is the acceptance suite's.

## The flow tool `document.generate` (C29)

`record_tools/documents.rs` (security path), a `flow-tools` core row (category `documents`,
`timeoutSeconds` and `maxTimeoutSeconds` 30, default `retry` on `Document.Busy`: 10 tries, 5 s,
backoff 1.5). Input `{template, record, collection?}` (`record` a wire id), output `{id, name, pageCount, byteSize,
template, templateVersion}`.

- **Identity.** `record_tools::run_identity_for_documents`, the record tools' run identity (spec
  p3/06 C2). An inactive run-as user, or one without `API_ACCESS`, is `Record.ActorUnavailable`;
  without `GENERATE_DOCUMENTS` it is `Document.Forbidden`.
- **Steps.** `prepare` runs Generate steps 2–8 (`generate::template`, `check_reads`, `build`,
  `render`, shared with the route) under the smaller of the task's deadline and the documents
  deadline. `call` runs step 9 (`generate::store_in`) in the step's savepoint, and
  `document.generated` (actor the run's identity, correlation id the run tree's root) commits
  with the step. A step has no idempotency key: a retried step stores nothing twice.
- **Rates.** One unit of the tenant's admission (`record_tools::spend`, as the record tools) and
  the flow tenant rate `documents.generate.max-flow-per-tenant-per-hour` (`Via::Flow`), never the
  per-user or the requests' tenant rate.
- **Flow access.** Every run checks `flowAccess` read on the root collection and every collection
  the template's paths cross (`Document.Forbidden`). A literal `template` is checked at the
  flow's save by `record-tool-literals` (`422 FLOW_PARAMETERS_INVALID` at
  `…/parameters/template`).
- **Errors.** The documents codes by their tool names (`Document.TemplateUnavailable`,
  `.Forbidden`, `.NotFound`, `.FieldHidden`, `.RecordHidden`, `.TemplateStale`, `.DataTooLarge`,
  `.TooLarge`, `.RenderFailed`, `.RenderLimit`, `.StorageFull`, `.RateLimited`, `.Busy`), plus
  `Record.ActorUnavailable` and `States.Timeout`.
- **Tests.** Unit tests `record_tools::documents::tests`; DB tests
  `authz_it::documents::{a_flow_generates_as_the_run_identity,
  document_generate_checks_flow_access_at_run}` and
  `authz_it::event_triggers::a_document_generated_trigger_needs_manage_users`. A generation that
  renders is the acceptance suite's.

## Form documents (spec p6/17)

A tenant maps an official PDF as a `form-templates` item; a person fills, reviews and signs it through the public API in the
tenant's own app; core stores the signed PDF and writes the answers in one transaction. Contract:
`kn-protocol/openapi/core/form-documents.yaml`. The shell has setup screens only.

- **Pure rules** (`core-documents` `forms`): the save check (`forms::hook`, with the sandbox behind the `Source` port), the path
  closure that finds a protected field, `values` (prefill under answers, hints), `content` (the RFC 8785 content with its salt and
  digest, the placed items, the problems of a review), `pattern` (the RFC 9485 subset).
- **Routes** (`form_documents.rs`, `form_documents/`, a security path): `start` (R8–R11, shared with `form.start`), `read` (the form, the
  lists, the blank PDF, the delete), `answer` (R12–R14), `review` (R15–R17), `sign` (R19–R24), `setup` (inspection and preview),
  `resolve` (the prefill read as the signer), `cascade` (record, collection and erasure rules). `form_documents/store.rs` is the only
  Rust that names the `form_*` tables; `form_documents/seal.rs` is the only place that seals or opens their bytes.
- **Who signs.** `in_person`: an `oidc` session of the signer, or an `app` token of an active connected app with `signsDocuments`. A
  delegate, an impersonation, a PAT and a service principal are `403 SIGNATURE_NOT_ALLOWED`.
- **The signature.** The PDF is drawn first with no transaction open. Then one `TenantTx`, bound as the template's `runAs` (with no
  `writes`, as the signer) at the root record's node, locks the form's row, checks everything again, stores the document and the evidence, creates the `writes` records
  through the record entry and enqueues the events. A transaction has one binding, so with `writes` the
  signer's own read of the record is checked just before the PDF is drawn and not again: an accepted limit (R21). With no `writes` the
  binding is the signer's, and the read is checked again inside.
- **Sealed columns** (R31): `form_document.answers`, `form_review.content` and `.pdf`, `form_evidence.evidence` and
  `document_content.sealed`, under the tenant's data key of purpose `documents`, each bound to its tenant, table, row and part.
  `protection status`, `rewrap` and the in-use check count them (`docs/runbooks/field-keys.md`).
- **The renderer** draws items over the source's pages (`render-form`) and reads a PDF's pages and fields (`inspect`); `scans::no_crate_links_a_pdf_reader`
  keeps every PDF parser out of this process. A finished form PDF is read back and refused if it holds a form field, script, action,
  attachment or link.
- **Kept documents** (R33): `document.keep_until` is the start of the day after the last kept day, in the document's zone.
  Until then the document, its record and its collection are `409 DOCUMENT_KEPT`, retention and an erasure skip it, and an org-node
  purge is blocked by a `keptDocument`. Retention's output adds `formDrafts` `{matched, deleted}`: the unsigned forms of R34.
- **Tests.** `core_documents::forms::tests`, DB tests `authz_it::form_documents` (the renderer is `form_documents::render::fake`),
  `records_it::form_documents`, `protection::it::documents_key_covers_every_form_column`; the drawn PDFs are the acceptance suite's
  (`acceptance/automation/tests/form-documents.spec.ts`).

### Forms designed as a layout (spec p6/18, part B)

A form template holds either `source`, an uploaded PDF, or `layout`, a block tree of `form-template.v1#/$defs/layout`; never both and
never neither (`formSourceRequired`). The layout has a document's static blocks and the form's own: `answer` (a field's box, `border`
`none`, `box` or `comb`), `answerMark` (a checkbox's or an option's square), `statement`, `signature` and `signedOn`. It holds
no record value: two people sign one source.

- **A layout becomes a source PDF; signing does not learn about layouts** (D1). The renderer draws the static page and answers where
  each box stands (`boxes`). From there a layout is an uploaded PDF with places: `definition` and `source` of a revision have one
  shape, and so has everything an app reads.
- **The save draws it once.** `core_documents::forms::layout` is pure: `problems` (every box once, no place in the item, a comb's
  length: `formLayoutInvalid` with `meta.reason`), `Request` (what the renderer is asked, in the template's fixed locale or
  `en_US`, never a person's) with its `digest`, `draw` and `accept` (too many pages, `formLayoutOverflow` for every node that leaves
  its cell, margin or page, `formLayoutGlyphs`, two answer boxes that meet, `formLayoutNotDrawable`). kn-core's effect hook
  `form-template-drawing` (`form_documents/layouts.rs`) runs it in the save's transaction and keeps the PDF, the places, the page
  sizes and the digest in `form_template_drawing`. A refusal rolls the save back; a busy renderer is `503 DOCUMENT_RENDER_BUSY`.
- **Only a change of what is drawn draws:** `layout`, `fields`, `signature` or `locale`. Switching a template off needs no renderer.
  An image or a theme edited later changes no form: people get the drawing of the last save. To take the new image, raise
  `layout.redraw`; the preview of a saved template says so (`drawingCurrent: false`).
- **A start copies the kept drawing**, read in the snapshot that read the template's version. A layout without one is
  `422 FORM_TEMPLATE_UNAVAILABLE` and an error in the log, never a form without boxes.
- **Only the save, the preview and the start's copy name a layout**: the scan `kn_core::scans::form_paths_do_not_read_layout`.
- **A review binds what it was drawn with** (spec p8/45 R20a): a review made under another definition or renderer version is
  `409 FORM_REVIEW_ENDED`, for both kinds.

### The flow tool `form.start` (R29)

`record_tools/forms.rs`, a `flow-tools` core row. Input `{template, record, collection?}`, output `{id, status, signer, created}`. It starts a
form as the run's identity; an open form is returned with `created: false`. The run needs flow access to every collection the template
reads. No tool answers, reviews or signs.

## In the app: the block `kn.documents` (C30)

No page seeds it: an admin places kn-shell's view block `kn.documents` on a record page (a
`detail.page` view or a slot) and binds its `collection` and `record` props to the route. It calls
the routes above as the member: the list, `document-template-options` (only with
`GENERATE_DOCUMENTS`), `POST /documents` with a fresh `idempotencyKey` per click, `…/pages/{n}` for
the viewer, `…/file` through `@kn/sdk`'s `download` with `Accept: application/pdf` (a plain link
would send no token), and `DELETE` (shown only with `DELETE_DOCUMENTS`). The server stays the judge
of every check; the block only hides what would be refused.

## In setup: the template editor `kn.document-template-editor` (C32, C33)

Core's package seeds three setup routes in the `userInterface` category, each needing
`CUSTOMIZE_APPLICATION`: `core.document-templates` (`/document-templates`, a `kn.record-list` of
`document-templates`), `core.document-templates.new` (kn-shell's setup block `kn.document-template-new`:
a name, a collection and a key made from the name; it creates an inactive template whose body is one
paragraph holding the name, then opens the editor; spec p6/17 R36) and `core.document-templates.edit`
(`/document-templates/:id`, kn-shell's setup block `kn.document-template-editor` with
`template: {"$route": "id"}`). Assets have no page of their own: the generic config page
(`/config/document-assets`) lists them, and the editor's image picker uploads one.

**Grid tools** (spec p6/18 R23). A selected `grid` shows a map of its cells beside the canvas. A click or
an arrow key selects a cell, Shift extends, and the tools change every selected cell: add and remove
rows and columns, merge and split, widths and heights, border presets (none, all, outside, bottom),
fill, padding, alignment and text size. The map is one tab stop, so all of it works by keyboard. The rules
are pure functions in kn-shell's `grid.ts`: every change writes rows that cover their columns.

The editor reads the template with `GET /api/document-templates/{id}` and saves one `PATCH` of the
changed members with `If-Match`; the server's save validator (C6) is the only judge, and its `400`
pointers mark their blocks. The preview pane posts the working copy as `definition` to
`/document-previews` 600 ms after the last edit, aborting the older request; the field picker reads
`collection-definitions` as the admin, so a field hidden from them is not offered.

## In setup: the form editor `kn.form-template-editor` (p6/17 R36–R39)

`/document-templates/new` also takes a PDF form, and `/form-templates/:id` is kn-shell's block `kn.form-template-editor`. Boxes and field
names come from `POST /form-template-inspections`, never from the uploaded file in the browser; the preview is a button that posts to
`/form-template-previews` for a sample record (the first 10 pages, protected values as `•`).

- **Unmapped fields** are listed for the page shown; a switch lists every page's.
- **Pickers** (shared with the document editor) list `systemMaintained` fields last, under "System fields".
- **What the editor sets for the admin to change:** a field made `money` gets `format` `{kind: number, digits: 6, minDigits: 2}` and `align` `end`;
  the signature and the date go to the nearest spot clear of the PDF's boxes. None of it touches a stored field.
- **An unfinished write** is still refused by core; the editor replaces that refusal's text with the record, the field and what is missing.
- **Time zone.** With none set, Settings shows `users.timezone.default` from `/api/admin/settings`, or says only that the workspace's is
  used when the admin may not read it.

## Reports on paper (kn-dev spec p11/05)

`render-report` typesets one page document, kn-protocol `documents/report-render.v1`, into a PDF or page
pictures. The document is made before it, outside the sandbox, by `core-report-files` (`page`): it opens
the saved report in the shared UI core (`kn-ui-core`, natively, on a blocking thread with its own bound),
reads the core's tree once, and writes what it finds as headings, rows, tables and chart shapes
(`kn-chart`). So there is one reading of a layout, and the component knows nothing of reports. Its source
is `documents-render/src/report/`. As everywhere in the renderer, every text is an entry of `sys.inputs`
and never source.

- A table repeats its heading row, is set smaller down to 7 pt, then goes on in further strips with the row
  names repeated. Rows have a fixed height, so a long table does not cost a second layout.
- The PDF is tagged (headings, tables, the language, a sentence for each chart).
- Nothing is cut: more pages than `reports.files.max-pages`, or a table that runs out of memory or fuel,
  is `REPORT_FILE_TOO_LARGE`.

**Measured** 2027-01-01 on an Apple M5 Pro as in C39's record below, with one table per report (rows x
columns). Limits: 80 G of fuel, 384 MiB.

| Table | Pages | Fuel | Peak memory | Time | PDF |
|---|---|---|---|---|---|
| 30 x 4 | 1 | 0.16 G | 16 MiB | 12 ms | 36 KB |
| 1,150 x 6 | 20 | 4.79 G | 88 MiB | 0.32 s | 1.2 MB |
| 5,900 x 4 | 102 | 15.6 G | 265 MiB | 1.02 s | 4.5 MB |
| 5,900 x 5 | 102 | 20.2 G | 322 MiB | 1.33 s | 5.4 MB |
| 4,500 x 6 | 78 | 18.8 G | 307 MiB | 1.23 s | 4.9 MB |
| 6,000 x 6 | | | out of memory | | `REPORT_FILE_TOO_LARGE` |

So about 30,000 cells is the end of a PDF; Excel has no such end. The component grew by 242 KB to
38.87 MB, and its serial compile took 18.3 s against 23.7 s for the old one on the same Mac minutes apart:
the difference is the machine's load, not the change. **What was tried first and dropped:** linking
`kn-ui-core` and `kn-chart` into the component, as the spec first had it, made it 44.7 MB, and five of its
66 tests of existing documents failed, because Typst and the core then share feature flags of the crates
they both use.

## Spike: the numbers the limits are set from (C39)

Measured on worker-01 (x86-64), 2026-11-24, with the vendored component
(`88c74aee…`, 38 365 621 bytes, 11.8 MB gzipped) in wasmtime 50.0.3 configured with kn-core's pool
maxima and an empty linker: `documents-render-host`'s test `the_c39_record`. Fuel is deterministic:
the same request spends the same fuel on any machine. Wall time is this machine's.

| Render | Pages | Fuel | Peak memory | Wall |
|---|---|---|---|---|
| A one-page letter, one viewer page at 72 dpi | 1 | 0.29 G | 18 MiB | 23 ms |
| An invoice of 1000 one-line rows, no viewer page | 39 | 4.8 G (4.8 M per row) | 81 MiB | 0.75 s |
| The same, 20 viewer pages at 96 dpi | 39 | 27.7 G (1.14 G per page image) | 96 MiB | 2.3 s |
| **C39's invoice:** 1000 rows of about five lines over 97 pages, 20 viewer pages at 96 dpi | 97 | **40.8 G** | **201 MiB** | **3.8 s** |

**The component's shape** against kn-core's per-instance maxima (`core_wasm::caps`): one memory
(170 pages, 10.6 MiB, to start), one table of 11 082 elements (cap 100 000), one core instance
(cap 32), instance metadata within `CORE_INSTANCE_BYTES`. It fits the pool as it is
(`the_renderer_fits_the_pool_maxima_and_renders`).

**Compile.** kn-core's wasmtime compiles without parallelism (spec p4/11): **28.7 s** serial on this
machine (2.7 s with parallel compilation), about 98 MB of compiled code held in memory once per
process. A compile that long cannot run before the process reports ready without slowing every
rollout by half a minute, nor on the one-thread compile pool without stalling every module compile
behind it.

**Size.** 38.4 MB: the Typst crates are about 7 MB of code; Typst's bibliography (hayagriva and its
CSL data) about 4.4 MB, its syntax highlighting (two-face) 1.9 MB and its hyphenation patterns
(hypher) 1.2 MB, none of which a document uses but Typst 0.15 cannot leave out; ICU4X's compiled
data with the currency and percent formatters about 6 MB. `wasm-opt` saves about 10 % and nothing at
compile time, so the build does not use it.

**What the numbers set** (kn-core's settings land with the sandbox's render entry point and the
config types; spec p6/12's build notes record each):

| Limit | Provisional | Set | From |
|---|---|---|---|
| `wasm.render.fuel` | default 20 G, cap 60 G | **default 80 G, cap 200 G** | C39's invoice at 40.8 G, twice; the cap covers 100 viewer pages (114 G) and the layout |
| `wasm.render.memory-mib` | default 256 | **default 384** (cap 512, a pool slot) | C39's invoice at 201 MiB, about twice |
| `wasm.render.deadline-ms` | default 10 000, cap 20 000 | unchanged | 3.8 s here for C39's invoice; 80 G of fuel is about 7.5 s at this machine's rate |
| `KN_RENDER_MEMORY_MIB` | default 1024 | **default 2048** | two generations and two previews at 384 MiB each |
| `documents.viewer.max-pages` | default 20 | unchanged | 20 page images are 23 G, more than half of C39's invoice: the viewer is the cost to watch |

**Plugins.** `typst-library` 0.15.1 depends on `wasmi` (Typst's plugin runtime) unconditionally;
the spec asked for a build without it. It stays, unreachable: a plugin needs a `.wasm` file, and
the `World` serves none (only sniffed PNG and JPEG assets), and the compiler never writes `plugin`.
Leaving it out would need a Typst fork.

## Spike S1: answer boxes and overflow in the sandbox (spec p6/18)

**Go**, 2026-12-30, in the sandboxed component (built on an Apple M-series Mac, the spike's code included), not natively.

| Measured | Result |
|---|---|
| 14 answer boxes (answer, signature, date, marks), two grids deep, in columns, on page 1 and after a page break: the reported place against the cell as drawn and against `render-form`'s frame | at most 0.275 pt apart (limit 0.5), under a pixel at 200 dpi |
| The same marks with the place moved 1 pt, as a control | 0 pixels differ in place, 49–70 when moved |
| The two-page form | 0.63 G fuel of 80 G, 20 MiB, 27 ms |
| Spec p6/18 §3's example, one page | 0.32 G fuel, 18 MiB, 15 ms, no overflow |
| `render-form` drawing the 14 frames at 200 dpi | 10.9 G fuel, 72 MiB |
| The guest | 38,581,549 bytes with the spike's code, 38,513,692 before |
| Overflow | every case of the spec's list is reported, a header taller than its margin and a word off the page outside any cell included |

The cases stay as tests: `documents_render::tests::{overflow_is_named_in_both_directions, every_way_off_the_page_is_named,
boxes_match_where_a_form_draws}` and, in the component, `a_grid_reports_what_leaves_its_cell`.

## Spike S1: official PDF pages in the renderer (spec p6/17)

**Go.** The guest can draw each page of an uploaded PDF as an image, place text and a signature over it,
and list the PDF's form fields. It still imports nothing. The fallback (a content-stream overlay) was not
tried, because embedding did not fail. The build must follow the seven rules at the end of this section.

Measured 2026-12-28 on an Apple M5 Pro with a throwaway copy of `documents-render` that had two more
exports, a form render and `inspect`. It ran as in C39's record: wasmtime with kn-core's pool maxima, an
empty linker, 80 G of fuel and 384 MiB. It did not run inside a kn-core process. The machine was busy, so
wall times are upper estimates; fuel and memory do not depend on load.

**Cost.** Every field filled, no page images unless stated:

| Source | Pages | Source → PDF bytes | Fuel | Peak memory | Wall |
|---|---|---|---|---|---|
| The 8-page official form (Form W-4, 2027), blank | 8 | 230 832 → 87 193 | 0.18 G | 15 MiB | 17 ms |
| The same, 98 fields filled | 8 | 230 832 → 94 587 | 0.30 G | 16 MiB | 29 ms |
| The same, with 8 page images at 96 dpi | 8 | the same bytes | 18.9 G | 54 MiB | 1.2 s |
| One page image of it at 200 dpi | 1 | – | 4.7–10.0 G | 62 MiB | 0.6–1.1 s |
| Form I-9, 128 fields | 4 | 524 095 → 566 160 | 0.52 G | 20 MiB | 49 ms |
| Form 1040, 207 fields | 2 | 279 773 → 98 044 | 0.36 G | 18 MiB | 35 ms |
| A publication near the source size limit, blank | 48 | 1 776 844 → 1 549 828 | 1.6 G | 30 MiB | 0.11 s |
| A publication over the limit, blank | 72 | 3 389 552 → 1 879 476 | 4.4 G | 51 MiB | 0.25 s |

`inspect` took 0.02–0.12 G and at most 16 MiB on the forms. Page images are the whole cost: about 2.3 G each
at 96 dpi, twice a text page's. Fifty of them would need about 117 G, over the default fuel.

**The component** grows by 24 KB, to 38 389 265 bytes. The PDF reader is already linked; naming `hayro-syntax`
as a direct dependency adds one line to the lock file. Serial compile is unchanged (19.0 s here for both).

**Same page.** Source against the drawn blank form at 200 dpi, annotations off in both:

- Quartz, every page of six forms (23 pages): no channel differs by more than 3 of 255.
- PDFium, the first 12 pages of eleven documents: at most 0.011 % of a page's pixels differ by more than 64, on glyph edges.
- A rotated page and a cropped page also match, and text placed from `inspect`'s boxes lands in them.
- The guest's own page images differ from Quartz on glyph edges only, as two rasterizers do (about 4 % of pixels on
  page 1). They were compared by eye.

**Text** stays selectable, the placed text included. PDFium finds every word of eleven documents (about 67 000
words), in the same order.

**Nothing active is carried over from the real forms.** The W-4 has 98 widgets, 3 scripts and XFA, and the
I-9 has 24 scripts and 21 links. None is in the output, nor is an annotation, action or form field.

**Fields.** Ten real forms: every widget was found, with its page and its box. Names are unique. Real radio groups were
read from two (VA 21-526EZ, 6 groups; VA 10182, 2 groups), each box with its own value.

### What broke, and the rule for the build

| Found | Rule |
|---|---|
| Only page content is drawn. What a form draws with its widgets is lost: on the I-9 one checkbox's square, on the 1040 the comb boxes of the bank numbers. | The editor's page image is core's, so the admin sees what is missing. A place can have a `border` (`box` or `comb`), offered from the widget's own border. |
| The page's resources are copied with everything they reach. A made-up file whose resources point at its own page carried that page's script into the output. It is dead data, but it is a script in the file. | After the export the guest reads its own PDF and refuses one with an action, annotation, embedded file, optional-content group or PostScript object. In the spike it caught all three such files and passed the ten real forms. It costs under 0.12 G on a form. Match on `Type`, `Subtype` and `S`, not on resource names. |
| Hidden layers become visible: the catalog that hides them is not copied. | Refuse a source with optional content (`has_optional_content_groups`). The same check catches it. None of the forms has any. |
| Four made-up files pass `inspect`, then fail when drawn: a stack overflow, a panic in `hayro-write`, a 600 MB stream that hits the memory limit (13 G of fuel, 1.0 s), and one with no pages, which gives an empty page. Each stayed in the sandbox. | A template's save draws the blank form, not only `inspect`, and a trap is the same `400` as a damaged file. No pages is refused. |
| A PDF 2.0 source is refused by the exporter, whose default is 1.7. | Export as 2.0 when the source is 2.0. Tried: it works. |
| A file locked only by an owner password (no password to open it) opens and draws, and the reader does not say it was encrypted. One that needs a password to open is refused. | The spec now says so. |
| With tagging on, as p6/12 exports, Apple's PDFKit no longer finds running headers and footers (`Form W-4`, `Page 1 of 4`): the source marks them as artifacts. PDFium does. With tagging off both find every word. | Export forms with `tagged: false` (tried in the native build only). No tagging of the source survives either way. |

**Radio groups.** The IRS forms have none. Their "choose one" boxes are separate checkboxes with names that differ
in the last index and with different on values (`c1_1[0]`, `c1_1[1]`, `c1_1[2]`: `1`, `2`, `3`). In all 19 such sets the
values were distinct; four sets on the VA forms that share a name but not a choice repeat one value. That tells them apart
well enough for a suggestion, not for a silent merge: the spike did not check each set's meaning on the page.

**Labels.** The IRS forms and New York's IT-2104 carry no tooltips, and their field names mean nothing (`f1_01[0]`); the I-9,
California's DE 4 and the VA forms describe every field. The editor cannot count on a label from the PDF.

**Fitting.** Shrinking to 6 pt works in the guest, but a value that still does not fit wraps out of its box. The guest must
report it, since only the guest can measure text.
