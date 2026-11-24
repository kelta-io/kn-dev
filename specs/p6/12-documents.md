# P6.12 — Documents: PDF templates, generation and the template editor (security)

> **Status:** ⚪ Draft, 2026-11-23. Craig asked for business documents (invoices, quotes, letters)
> as PDFs from tenant records, with a WYSIWYG template editor in the shell. This spec is the
> extractor's; a different session builds it. **Security slice:** generation reads records as its
> caller and turns tenant data into a file other users download, and tenant-authored templates are
> compiled by a typesetting engine. The reviewer bot reviews this spec on its PR before Craig does,
> and §9 will hold its findings and their answers. Its code PRs touch listed paths (kn-core's
> `core-wasm` and `core-authz`, kn-edge) and add new ones (§7 → Security paths). They wait for
> Craig's review (CLAUDE.md rule 10). §5 holds three product questions for Craig.
> **Repos:** kn-core (a new crate `core-documents`, the renderer guest `documents-render`, routes,
> migration, seeds), kn-protocol (two config types, the template schema, the renderer's WIT, OpenAPI,
> errors, events), kn-edge (two route entries), kn-shell (two catalog blocks), kn-dev
> (`acceptance/automation/`, inventory) (monorepo directories) · **Extractor session:** the p6/12
> extractor session, 2026-11-23 · **Implementer session:** a later session, not this one.
> **Reference:** `kelta-io/kelta` at `59f778dc9ad44e75049b04952a10b3c9cac960ae`. Trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02). Kelta Next read at kn-dev `e799d25f`.

Reference paths are relative to `kelta-worker/src/main/java/io/kelta/worker/`:

- `PTW` = `util/PdfTableWriter.java`, `RES` = `service/ReportExecutionService.java`,
  `REC` = `controller/ReportExecutionController.java`
- `MFR` = `service/campaign/MergeFieldRenderer.java`, `DES` = `service/email/DefaultEmailService.java`

"Spec p1/NN" to "p6/NN" are earlier slices, and their terms are used as defined there: config type,
config item, plan/apply, package, bundle, sidecar, `TenantTx`, record entry, field visibility,
owner scope, run identity, core tool, view, block, setup bundle, guest, fuel, hard cap. The Phase 6
README's design calls 1, 4 and 8 apply.

## 1. Scope

Inventory rows: `documents.pdf-rendering` (reworded, `change`), and three new rows:
`documents.templates`, `documents.template-editor`, `documents.generation` (§8).

A tenant's admin designs a document once: an invoice, a quote, a letter, a delivery note. They pick
the collection it is made from (invoices), lay out the page (size, margins, a header with the
logo, a footer with page numbers), write the text, drop in fields of the record and of the records
it points to (the customer's name and address), add a table of a related list (the invoice's
lines, one row each), the totals, and a section that shows only when a condition holds ("Paid"
when the balance is zero). A live preview beside the editor shows the real pages against a sample
record. Then a user opens an invoice, clicks **Generate PDF**, picks the template, and gets a PDF
that is kept with the record. A flow can do the same as a step, for example when an invoice is
approved. Numbers, amounts and dates are formatted for the document's locale and time zone; the
colours come from the tenant's theme.

Today's Kelta has none of this. Its only PDF writer turns a report's rows into a fixed table
(`PTW`, `RES:242-298`), and reports went with kn-analytics (not planned, Craig 2026-11-17). Its
merge fields are `${field}` substitutions in mail text (`MFR:14-41`, `DES:221`). So this slice
keeps the jobs those two did (a PDF of platform data, masked for the reader; fields merged from a
record) and builds the rest new.

The slice adds, all in core (C1):

- two config types (core system collections, `kind: config`): **`document-templates`**, whose
  layout is a block tree with a JSON Schema in kn-protocol (C3–C8), and **`document-assets`**, the
  images templates use (C9);
- **generation** as the caller: `POST /{slug}/api/documents` reads the record and its related
  records through the record entry, so record access and field security apply to every field the
  template uses (C10–C16);
- the **renderer**: Typst, compiled to a WebAssembly component that imports nothing, vendored and
  pinned like the JavaScript engine, and run by core's existing sandbox `core-wasm` under fuel,
  memory and deadline limits (C17–C21);
- **issued documents**, immutable, stored in core's own tables with their PDF and viewer page
  images; read access follows the record and every field the template used (C22–C28);
- the **flow tool** `document.generate` (C29), the record page block **`kn.documents`** (C30) and
  the setup block **`kn.document-template-editor`** with its live preview (C31–C33);
- permissions, settings, audit events and an event type (C34–C37).

Black-box cases: `acceptance/automation/tests/documents.spec.ts` with `support/documents.ts`,
`forSlice('p6/12')`: drafts that typecheck and list. Routes, attribute names and error codes are
this spec's; the implementer may correct a case in the slice's PR with the spec. Until built, the
slice waits in `acceptance/gate/p6.yaml`'s `notGated:`; when built it gets a gate group of its own
(`documents`, spec p6/11 D2) if a moving tenant needs it.

### Production usage (read 2026-11-23, aggregates only)

| What | Usage |
|---|---|
| Report export (`GET /api/reports/{id}/export`, CSV or PDF) | 0 requests in 30 days; 6 reports in 1 tenant (inventory `analytics.reports`, `drop`) |
| Document templates, generated documents | none: the reference has no such feature |
| Mail templates with `${…}` merge fields | the reference's `email_template` and campaigns; Kelta Next's `message-templates` replaced the syntax (spec p2/07 C4) |

So the slice is sized from the job, not from traffic: a tenant issues tens to hundreds of
documents a day, each a few pages and tens to hundreds of kilobytes.

### Terms

| Term | Meaning |
|---|---|
| template | A `document-templates` config item: the root collection, page setup, header, body and footer as a block tree (C3). |
| asset | A `document-assets` config item: one PNG or JPEG image a template shows by key (C9). |
| block tree | The template's layout: blocks (paragraph, table, image, condition, …) holding inlines (text, field, page number, …), checked by kn-protocol's `document-template.v1` schema (C4). |
| path | A dot path from the template's root record to a value: `number`, `customer.name`; inside a table, from the row: `product.name` (C5). |
| generator | The principal a generation runs as: the request's caller, or a flow run's identity (C10, C29). |
| snapshot | The values the generator read for one generation, held in memory for the render and never stored (C13). |
| fields used | The `(collection, field)` pairs a template's paths and conditions read; stored on each document (C15, C24). |
| renderer | The `documents-render` guest: Typst and the template compiler, run in `core-wasm` (C17). |
| document | One generated, immutable PDF of one record by one template version (C22). |

### The template (`document-templates`)

A core system collection, `kind: config`, `tenancy: tenant`, natural key `key`: a config type, so it
has generic JSON:API routes, history, revert, export, plan/apply, packages, bundles, MCP config
tools and CLI commands with no code of its own (spec p2/08). Read needs `VIEW_SETUP`; write needs
`CUSTOMIZE_APPLICATION`, as `message-templates`. `moduleWrite: user`, so a module
package may ship templates of its own collections (keys prefixed `<moduleId>.`).

| Attribute | Type | Rule |
|---|---|---|
| `key` | string | Required, `^[a-z][a-z0-9-]{0,62}$`, immutable. The natural key. |
| `label`, `description` | string | `label` required, 1–100; `description` ≤ 500. Shown in the template picker. |
| `collection` | reference | Required: the root collection's name (a `collections` reference, restrict on delete). |
| `active` | boolean | Default `false`. Only an active template generates; any template previews. |
| `permission` | reference or null | A permission the generator must hold besides `GENERATE_DOCUMENTS` (C34), for example a tenant permission `ISSUE_INVOICES`. |
| `fileName` | inline list | The document's name (C22): text and fields, no page numbers. Default: `label` and the record's display value. |
| `locale` | object | `{source: tenant \| generator \| field \| fixed, field?: path, value?: locale}`. Default `{source: tenant}` (C14). |
| `timeZone` | object | `{source: tenant \| generator \| field \| fixed, field?: path, value?: IANA zone}`. Default `{source: tenant}` (C14). |
| `theme` | reference or null | A `ui-themes` item whose colour tokens the template may name (C9). Default: the tenant's `ui.theme.active`. |
| `page` | object | `{size: A3 \| A4 \| A5 \| LETTER \| LEGAL \| {width, height}, orientation: portrait \| landscape, margin: {top, right, bottom, left}}`; lengths in millimetres, a custom size 50–1000, a margin 0–100. Default A4 portrait, 20 mm margins. |
| `style` | object | `{font: noto-sans \| noto-serif \| noto-sans-mono, size: 6–24 (pt), color, lineHeight: 1.0–2.0}`. Default Noto Sans 10 pt, colour `text`. |
| `header`, `footer` | block list | Repeated on every page; `firstPage: {header?: bool, footer?: bool}` (default both `true`) turns them off on page 1. |
| `body` | block list | Required, 1 block at least. |

### The block tree (kn-protocol `schemas/documents/document-template.v1.schema.json`)

Every node is `{type, …}`; the schema is closed (`additionalProperties: false`) at every level.

| Block | Members | Renders |
|---|---|---|
| `heading` | `level` 1–3, `content` (inlines), `align` | a heading |
| `paragraph` | `content`, `align` (`start`, `center`, `end`, `justify`) | a paragraph |
| `list` | `ordered`, `items: [{content}]` | a bullet or numbered list of static items |
| `fields` | `rows: [{label, value}]` (each inlines), `columns` 1–3 | a label and value grid (invoice number, dates, terms) |
| `table` | `source` (a to-many path, C5), `columns: [{header, cell, width, align}]`, `sort: [{path, direction}]`, `where` (a condition on the row), `empty` (inlines), `footer: [{cells: [{content, span, align}]}]`, `stripes` | one row per related record; the header row repeats on every page (R1); footer rows hold root fields such as totals (C12) |
| `columns` | `columns: [{width (fr), blocks}]` (1–4), `gap` | side-by-side layout (sender and recipient) |
| `image` | `asset` (a `document-assets` key), `width` (mm or %), `align` | an image |
| `richText` | `path` (a `RICH_TEXT` field) | the field's formatted text (C12) |
| `if` | `when` (a condition), `then`, `else` (block lists) | one branch |
| `spacer`, `divider`, `pageBreak` | `height` (spacer, mm) | vertical space, a rule, a new page |

| Inline | Members | Renders |
|---|---|---|
| `text` | `text` (1–10000 characters), `marks` (`bold`, `italic`, `underline`, `strike`), `color`, `link` (`https:` or `mailto:` only) | static text, never markup (C19) |
| `field` | `path`, `format` (C12), `empty` (text when null), `marks`, `color` | a formatted value |
| `pageNumber`, `pageCount` | — | the current page, the number of pages |
| `generatedAt` | `format` | the generation time in the document's time zone |
| `lineBreak` | — | a line break |

A **condition** is `{all: [c…]}`, `{any: [c…]}`, `{not: c}` or `{path, op, value?}` with the
operators of the record API's filter grammar that apply to the path's field type (spec p2/03:
`eq`, `ne`, `gt`, `gte`, `lt`, `lte`, `in`, `isNull`, `isNotNull`, `contains`), compared on the raw
value, never the formatted one. A **colour** is a theme token name (`primary`, `text`, `muted`, …,
spec p2/23's `COLOR_TOKENS`) or `#rrggbb`.

### The document (`documents`)

Rows of core's tables `document` (metadata), `document_content` (the PDF) and `document_page` (the
viewer images), each tenant-scoped (`tenant_id`, RLS enabled and forced, read and written only in a
`TenantTx`, rule 4). Served as JSON:API resources of type `documents` through dedicated routes
only, never the records API (C22).

| Attribute | Type | Rule |
|---|---|---|
| `name` | string | The template's `fileName`, cleaned as spec p6/04 cleans names (NFC, no path, no control or bidi characters), 1–200 characters, `.pdf` appended. |
| `template`, `templateVersion` | string, integer | The template's key and its config history version at generation. |
| `collection`, `record` | string | The root record. Immutable. |
| `locale`, `timeZone` | string | What the render used (C14). |
| `pageCount`, `byteSize`, `sha256` | integer, integer, string | Of the PDF. |
| `viewerPages` | integer | How many page images were kept (C27). |
| `warnings` | array | `[{code, count}]`, for example `missingGlyphs` (C20). Never a value. |
| `generatedBy` | object | `{type: user, id}`; `actorVia` when a delegated caller acted for the user (spec p5/01). |
| `generatedVia` | enum | `api` or `flow` (with `flowRun`, the run's id). |
| `createdAt` | timestamp | — |

Never served: the snapshot (never stored, C13), the fields used (C24), the idempotency key.

### Routes

Core routes in kn-core's one router (rule 7; the route-table snapshot changes), JSON:API 1.1
(rule 2) except the two binary answers. Every answer is `Cache-Control: no-store`.

| Method | Path | Needs | Does |
|---|---|---|---|
| POST | `/{slug}/api/documents` | `GENERATE_DOCUMENTS`, the template's permission, read of the record | Generate (→ Generate). `201` with the document and its `Location`. |
| GET | `/{slug}/api/documents?filter[collection]=…&filter[record]=…` | read of the record | The record's readable documents (C24), newest first, `page[size]` ≤ 100. Both filters are required (`400` at the missing parameter). |
| GET | `/{slug}/api/documents/{id}` | C24 | One document. |
| GET | `/{slug}/api/documents/{id}/file` | C24 | `200 application/pdf`, `Content-Disposition: attachment` (C26). |
| GET | `/{slug}/api/documents/{id}/pages/{n}` | C24 | One `document-pages` resource: `number`, `width`, `height` (px), `image` (a `data:image/png;base64,…` URI) (C27). |
| DELETE | `/{slug}/api/documents/{id}` | `DELETE_DOCUMENTS`, C24, update of the record | `204` (C28). |
| GET | `/{slug}/api/document-template-options?filter[collection]=…` | `GENERATE_DOCUMENTS` | The active templates of that collection the caller may use: `{key, label, description}` (C30). |
| POST | `/{slug}/api/document-previews` | `CUSTOMIZE_APPLICATION`, read of the sample record | Preview (→ Preview). `201`, not stored, no `Location`. |

There is no `PATCH` of a document: `405`. Access, for every document route: a document id that
does not exist, belongs to another tenant, or fails C24 is `404 NOT_FOUND`, and the checks run
before anything else about the document is used.

### Generate

`POST /{slug}/api/documents`, `{data: {type: "documents", attributes: {template, collection,
record, idempotencyKey?}}}`. Checks, in order; the first that fails answers, and nothing is written:

1. The body: a missing or ill-typed member is `400` at its pointer; `idempotencyKey` matches
   `^[A-Za-z0-9_.:-]{1,200}$`.
2. `GENERATE_DOCUMENTS` (`403 FORBIDDEN`).
3. The template: an active item of that key whose `collection` is the body's, else `422
   DOCUMENT_TEMPLATE_UNAVAILABLE` at `/data/attributes/template` (one answer for unknown, inactive
   and another collection's). Its `permission`, when set, held by the generator, else `403
   FORBIDDEN`. A path that no longer resolves against the collection metadata (C6) is `422
   DOCUMENT_TEMPLATE_STALE` with the template pointer.
4. The idempotency key: a document of this generator with this key answers `200` with that
   document and `meta.replayed: true` when its template and record are the body's, and `409
   IDEMPOTENCY_KEY_REUSED` otherwise.
5. The record and every field used, as the generator (C10, C11): a record that does not exist or
   that the generator cannot read is `404 NOT_FOUND`; a field used that is hidden from the
   generator, or a collection on a path that the generator cannot read, is `422
   DOCUMENT_FIELD_HIDDEN` with `meta.pointer`, the template pointer of the first such path (never
   the field's name).
6. The snapshot read (C13), in one read-only `TenantTx`: over `documents.max-table-rows` rows in a
   table, `query.include.max-resources` resources, or `documents.max-data-bytes`, it is `422
   DOCUMENT_DATA_TOO_LARGE` with `meta.limit` and `meta.reason` (`rows`, `resources`, `bytes`). The
   transaction is closed before the render.
7. The render (C17–C21), with no transaction open: a render slot (`503 DOCUMENT_RENDER_BUSY`,
   `Retry-After: 1`), then the guest. Fuel, memory or the deadline spent is `422
   DOCUMENT_RENDER_LIMIT` (`meta.reason`: `fuel`, `memory`, `deadline`); a layout error is `422
   DOCUMENT_RENDER_FAILED` with the guest's error code and the template pointer when it has one; more
   than `documents.max-pages` pages or more than `documents.max-pdf-bytes` bytes is `422
   DOCUMENT_TOO_LARGE` (`meta.reason`: `pages`, `bytes`; `meta.limit`).
8. In one `TenantTx` holding the tenant's document lock (`pg_advisory_xact_lock` class `0x6b6e646f`,
   `kndo`, and the tenant's key): the tenant's stored bytes plus this document's PDF and pages fit
   `documents.max-tenant-bytes`, else `422 DOCUMENTS_STORAGE_FULL` with `meta.limit`; then the
   three rows are inserted, the usage counter is raised, and the audit event and the
   `document.generated` event are written to the outbox (C36, C37). The document records the
   template version step 3 read, which is the version that rendered it (C7).

### Preview

`POST /{slug}/api/document-previews`, `{data: {type: "document-previews", attributes: {template?,
definition?, record, pages?, dpi?}}}`: exactly one of `template` (a saved key) or `definition` (an
unsaved template item, the editor's working copy, checked by the save validator, C6); `record` is a
record of the template's collection; `pages` is a list of 1-based page numbers (default `[1]`, at
most `documents.preview.max-pages`); `dpi` is 48–200 (default 96). It runs Generate's steps 5–7 as
the caller on the saved template (active or not) or the definition, with the same limits, and
stores nothing. The answer's attributes: `pageCount`, `pages:
[{number, width, height, image}]`, `values: [{pointer, text}]` (each field inline's formatted text,
by its template pointer, as the renderer placed it; for the editor's field inspector) and `warnings`.
An unknown or ill-typed path in `definition` is `400` with C6's codes.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A PDF of platform data with a title, a table whose header row repeats on every page, a new page when the current one fills, and the page number in the footer. | `PTW:79-99`, `:57-64` |
| R2 | What the PDF shows is masked for its reader: fields the principal may not see never reach the PDF. | `RES:250-283` (`maskedFieldsForReport`, `maskRows`) |
| R3 | Control characters and characters the font cannot draw never break the PDF. | `PTW:113-129` |
| R4 | Access to the source is checked before any output: an unreadable source answers `404`, never `403`. | `REC:181-185` |
| R5 | The PDF downloads as an attachment with a safe file name. | `REC:201-207` |
| R6 | Merge fields take values from a record by field name, including a related record's (`customer.name` style keys). | `MFR:14-41`; `DES:221` |
| R7 | The output is bounded: a report export pages through its rows and stops at the query's total. | `RES:276-293` |

## 3. Deliberate changes

### Where it lives

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Core, no module.** Documents are core: two config types, three tables and their routes in kn-core (crate `core-documents`, routes in `kn-core/src/documents.rs`, `documents/`), a core flow tool, and two kn-shell blocks. ROADMAP's `kn-documents` tenant module is not built. | no | README → Each module, design call 1, and what the module host can do (read 2026-11-23): (1) **generation must read as its caller and as a flow run's identity**, so field security and record access apply to every field; a tenant module acts as its own principal, a delegated token reaches only route calls (spec p5/01 D5), and a native module's record-access check admits no action call (spec p6/04 C6), so a module could not read as a flow's run identity without a new token kind; (2) **templates are configuration**, and only core defines config types: no package may add one (`core-modules/src/package.rs`); (3) the record entry, the config tree, flow tools and the wasm sandbox are core's already. Today's PDF writer was in the worker too (`PTW`). |
| C2 | **The renderer is a sandboxed guest, not a service** (C17). Typst runs in kn-core's process inside `core-wasm`, as ROADMAP's principle "computation is a library, not a network hop" asks, with the sandbox's limits instead of a process or a pod of its own. | no | A typesetting engine is untrusted computation on tenant input. `core-wasm` already bounds fuel, memory and wall clock, and a guest that imports nothing cannot reach a file, the network, a clock or randomness. A native renderer in core's process could not be stopped mid-compile (Typst has no cancellation) nor capped in memory. |

### Templates

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **`document-templates` is a config type** (kn-core `metadata/system/collections/document-templates.json`, beside `ui-themes.json`), with the attributes of → The template. History, revert, diff, export, plan/apply, bundles, packages, the generated admin editor (spec p2/19), MCP's config tools (spec p5/15) and the CLI's `kelta config document-templates …` (spec p5/20) come from the collection kind. A template is one JSON item file in the tree; it has no sidecar (the block tree is structured JSON, not text). | yes | Git-backed tenants: a template is configuration, reviewed as a pull request and applied per environment like a view (ROADMAP → tenant config as code). Rule 1: every layout choice is data. |
| C4 | **The layout is a block tree with its JSON Schema in kn-protocol** (`schemas/documents/document-template.v1.schema.json`, closed at every level; Rust and TypeScript types generated from it, rule 9). No template source language: no Typst, no minijinja, no `${…}`. The editor reads and writes the tree; the renderer compiles it. | yes | A WYSIWYG editor needs a structured model it can round-trip without parsing text, and a tree makes every value a typed field reference the validator can check (C6), so templates cannot inject markup (C19). ROADMAP's "Typst source as metadata" would make the editor a code editor, and every template a program. |
| C5 | **Paths.** A path is dot-separated field names from the root collection. A to-one hop is a `LOOKUP` or `MASTER_DETAIL` field; a to-many hop is a relationship's `inverseName` (spec p2/03's include names). Outside a table every hop is to-one; a `table`'s `source` ends in exactly one to-many hop, and its cells' paths start at the row and are to-one only. Depth is at most `query.include.max-depth` hops, and a template's distinct include paths at most `query.include.max-paths` (spec p2/03), checked at save. | yes | The paths are the record API's include grammar, so the snapshot is one ordinary include read (C13) with its limits. |
| C6 | **The validator runs at save** (a core-metadata hook, as `message_templates.rs` for mail; spec p2/07): the schema, then each path against the collection metadata the saving admin may read (`400 documentPathUnknown`; a to-many hop outside a table or a cell path that is not to-one, `400 documentPathNotAllowed`), each `field` inline's type (`JSON`, `ARRAY`, `GEOLOCATION`, `ENTITLEMENTS` are not mergeable: `400 documentFieldNotMergeable`), each `format` against the field's type (`400 documentFormatInvalid`), each condition operator against the field's type (`400 documentConditionInvalid`), each `asset` key (`400 reference`), each colour token, the template's size (`documents.templates.max-blocks` nodes, depth 16; `400 documentTooComplex`), and `permission` (`400 reference`). Every error carries the pointer into the item. A template's paths are references in the dependency graph (spec p2/08): deleting or renaming a field a template uses is refused or planned like any reference. A field that later becomes unmergeable or goes missing anyway makes generation answer `422 DOCUMENT_TEMPLATE_STALE` with the pointer. | yes | Today an unknown `${name}` stays in the output (`MFR:9-11`), and spec p2/07 C4 made mail templates strict for the same reason: a document with a silent gap is worse than none. |
| C7 | **Versions.** A template's config history version at generation is stored on each document (`templateVersion`), with the renderer's version (C17), so an issued document names exactly what made it. Editing a template never changes an issued document: the PDF is stored (C22). | yes | Craig's ask: an issued invoice never changes when its template does. |
| C8 | **No cache to broadcast.** Each generation reads its template in its own transaction (step 3). Nothing derived from configuration is kept between requests: the compile from tree to Typst runs inside each render (C18). | no | Rule 3 holds trivially: there is no registry or cache of configuration to refresh. The vendored renderer and fonts are code, not configuration. |
| C9 | **`document-assets` is a config type** for the images templates show: `key` (natural key, as a template's), `label`, `mediaType` (`image/png` or `image/jpeg`), `content` (standard base64, decoded at most `documents.assets.max-bytes`). The validator sniffs the bytes (PNG or JPEG signature, as spec p6/04 C10 sniffs), refuses anything else, SVG included (`400 documentAssetType`), and decodes the header to refuse an image over 8000 × 8000 pixels (`400 documentAssetTooLarge`). Same read and write permissions as templates. **Branding:** an asset is the logo; the template's `theme` gives the colour tokens; the fonts are the vendored set (C20). The theme's own `logo` is a URL for the browser (spec p2/23) and is never fetched by the server. | yes | Craig's ask: logo, colours and fonts. One logo serves every template. Fetching a tenant URL at render time would be an egress path (spec p6/10) for an image; a config item is reviewed and exported with the templates that use it. Base64 in the item because sidecars carry UTF-8 text only (spec p2/20 R5). |

### Generation

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **The generator is the caller, checked on every read.** A request's generator is its caller (an `INTERNAL` or `PORTAL` user; a delegated caller is the user it acts for, with `actorVia`, spec p5/01); a flow step's is the run's identity (spec p3 design call 6, p3/06 C2), checked as p3/06 C2 checks it. The snapshot is read through the record entry with a new `Origin::Documents` (as p6/09 C3's `Origin::Bulk`): read-only, every stage of a `GET` with `include` and sparse fieldsets: object grants, owner scope (spec p2/25), row predicates (spec p2/14), field visibility (spec p2/24). No platform reader, no `VIEW_ALL_DATA` lift. | yes | R2, R4. Who sees what is core's rule (README design call 4); a document is a view of a record. |
| C11 | **A hidden field fails the generation; it never renders blank.** Before the read, the fields used (C15) are checked against the generator's field visibility; a hidden one, or a collection on a path the generator cannot read, is `422 DOCUMENT_FIELD_HIDDEN` (step 5). Related **rows** the generator cannot read (owner scope, row predicates) are not in the snapshot, as they are not in the record page's related list. Totals come from the record's own fields (C12), so the document still says what the record says. | yes | R2. The include read drops what the caller cannot read silently (spec p2/03); for a document, a blank amount or a missing address is a wrong document. |
| C12 | **Formatting is the renderer's, by locale, from typed values.** Core passes each value typed: text, decimal (as a string, never a float), integer, boolean, date, datetime (UTC), currency (amount and its `<field>_currency_code`, spec p2/05), picklist (its label, spec p2/15), rich text (spec p2/05's sanitized HTML, parsed by core into an allow-listed tree: paragraphs, line breaks, bold, italic, underline, strike, lists, links, headings 1–3; anything else becomes its text). The renderer formats with CLDR data (ICU4X, compiled data in the guest): `format` is `{style: decimal, minFractionDigits, maxFractionDigits, grouping}`, `{style: percent, …}`, `{style: currency, display: symbol \| code \| name, currency?}` (the currency defaults to the field's code), `{style: date \| datetime \| time, length: short \| medium \| long \| full}`, or `{style: boolean, true, false}` (labels required: CLDR has no yes and no). Formula and rollup fields format as their result type. **Totals are fields:** a subtotal, tax or total is a `ROLLUP_SUMMARY` or `FORMULA` field of the record (specs p2/27, p2/16) placed in a table footer or anywhere else; a template does no arithmetic. | yes | Craig's ask: number, currency and date formatting by locale. Money math stays in one place, the record, with `rust_decimal`; a template that summed rows could disagree with the record's own total, and with C11's unreadable rows. |
| C13 | **One snapshot read, never stored.** Core derives the include paths and sparse fieldsets from the template (C5), reads the record with them in one read-only `TenantTx` (step 6), shapes the values (C12), and passes them to the renderer. The snapshot lives in memory for the request only: no table, log or event holds it, and the answer carries none of it. | no | The PDF is the record of what was issued (C22). A stored copy of the data would be a second, unprotected copy of every value the generator could read. |
| C14 | **Locale and time zone.** `tenant`: the tenant-scope values of `users.locale.default` and `users.timezone.default`; `generator`: the generator's own `locale` and `timezone`; `field`: a `STRING` or `PICKLIST` field of the root record holding a locale (`^[a-z]{2,3}(_[A-Z]{2})?$`) or an IANA zone; `fixed`: the template's `value`. A value that is empty or not a known locale or zone falls back to the tenant's, and the document's `warnings` say so (`localeFallback`, `timeZoneFallback`). A template's own text is in one language: a tenant with customers in several languages keeps one template per language and picks it (a flow chooses the key). | yes | Craig's ask; the platform's settings and user fields already hold both (spec p2/23). A per-language variant of one template is §4. |
| C15 | **Fields used are derived from the template**, never from the data: every path's fields, every condition's, every table's sort. They are checked at generation (C11) and stored on the document (C24). | no | One list serves both checks, and a reader's check needs no data. |
| C16 | **Idempotency and numbering.** `idempotencyKey` is unique per generator and tenant (a partial unique index); a repeat answers the stored document (step 4), and a concurrent repeat that loses the insert answers the winner's. A flow step needs no key: its document commits with the step (C29). A document has **no number of its own**: an invoice number is the invoice record's `AUTO_NUMBER` field (spec p2/27: per tenant, gap-free, assigned at create), placed in the template like any field. | yes | One numbering mechanism. The record is the business object a number identifies; regenerating its PDF after a correction gives a new document with the same number. A number assigned only when an invoice is issued (not when it is drafted) is §4. |

### Rendering

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **The renderer is a first-party guest of `core-wasm`.** Source: kn-core `crates/documents-render/` (Rust, target `wasm32-unknown-unknown`, built as a component with the WIT world `kn:render/renderer` in kn-protocol `wit/kn-render/`). It holds Typst (crate versions pinned exactly, `=x.y.z`), the tree-to-Typst compiler and the ICU4X formatter. The built component is **vendored** at `kn-core/crates/core-documents/engine/kn-render.wasm` with `kn-render.wasm.sha256`, exactly as `kn-js-engine` is (spec p4/11 → JavaScript): kn-core checks the digest at startup and refuses to start on a mismatch; CI's `Guards` job checks the vendored file equals the digest the source commits, and the `Wasm guests` job rebuilds it from source twice and compares, so a swapped binary cannot pass review as a binary diff. The renderer's version (`documents-render`'s crate version and the digest) is stored on each document. It is compiled once per process on the compile pool, when the first render needs it. | no | Reuses the one sandbox and its review (ROADMAP: "one sandbox with fuel metering, memory caps"). The same pinned bytes run in every replica and topology, so a document renders the same everywhere. |
| C18 | **It imports nothing.** The world exports one function, `render(request) -> result<output, error>`, and imports no interface: no WASI, no host function. `core-wasm`'s linker refuses a component that declares any import. The request carries everything: the template (validated JSON), the values (C12), the fonts the template uses (C20), its assets' bytes, the locale, the time zone, `now` (the generation time, which is also the PDF's creation date), and the output wanted (`pdf` with `viewerPages` and `dpi`, or `preview` with page numbers and `dpi`). The output is the PDF bytes and/or PNG page images, the page count, the `values` (preview) and the warnings. Inside, the Typst `World` serves `source` for the one generated main file only, `file` for `/assets/<key>` of the request only, `font` from the request's fonts only, and `today` from `now` in the document's time zone; a package import (`@preview/…` or any other) is an error, never a download. | no | Craig's ask: a World with no file system, network or package downloads, with bundled fonts. With no imports this holds by construction, and the output is a pure function of the request: the same request gives the same bytes. |
| C19 | **No value enters Typst source.** The compiler writes Typst source from the block tree's structure only. Every text the template authored and every value from the record reaches Typst as an entry of `sys.inputs` (a dictionary of strings, arrays and dictionaries the compiler builds), which the source places as text with `#sys.inputs.at("…")`-style access, never `eval`. A template or a record value such as `#panic()`, `$x$`, `*bold*` or `#import "@preview/…"` renders as those characters. Links are a `link` inline with an `https:` or `mailto:` URL the validator checked, passed as an input too. | yes | Craig's ask: field values inserted as escaped content, never concatenated into markup. Escaping is one bug away from injection; values that are never source cannot be injected. |
| C20 | **Fonts are vendored and finite.** `kn-core/crates/core-documents/fonts/`: Noto Sans, Noto Serif (regular, bold, italic, bold italic) and Noto Sans Mono (regular, bold), the OFL-1.1 licence beside them, each file pinned by `sha256` in `fonts.json`; included in kn-core's binary (`include_bytes!`) and passed to the renderer per call (only the families the template uses). Text the fonts cannot draw renders as the font's missing glyph and is counted in `warnings` (`missingGlyphs`), never fails (R3). No tenant font upload and no CJK font in this slice (§4). | yes | Craig's ask: bundled fonts. Fonts as inputs keep the vendored guest small, and font updates apart from Typst upgrades. Noto covers Latin, Greek and Cyrillic. |
| C21 | **Limits are settings, clamped by hard caps.** The renderer is a `core-wasm` capability `render` with p4/11's per-call limits (platform and tier scope; each schema maximum equals its constant in `core_wasm::caps`, a security path): `wasm.render.fuel` (1 000 000 000–300 000 000 000; default 20 000 000 000, about 2 s of guest work at spike c's rate), `wasm.render.memory-mib` (16–1024; default 256), `wasm.render.deadline-ms` (100–30 000; default 10 000), `wasm.render.max-input-bytes` (1 048 576–67 108 864; default 16 777 216: values, fonts and assets), `wasm.render.max-output-bytes` (1 048 576–134 217 728; default 33 554 432). The render counts toward `wasm.max-concurrent-per-tenant`, `wasm.fuel-per-second-per-tenant` and `wasm.max-memory-mib-per-tenant` like any call, and a tenant runs at most `documents.render.max-concurrent-per-tenant` renders at once per process; past either, it waits `documents.render.slot-wait-ms`, then `503 DOCUMENT_RENDER_BUSY`. The page and byte limits (`documents.max-pages`, `documents.max-pdf-bytes`) are checked on the output (step 7). | yes | Craig's ask: compile timeouts and page, size and memory limits as settings (rules 1 and 8). Fuel makes the limit deterministic, the deadline bounds wall clock, and the hard caps mean a seed edit cannot raise them. |

### Reading, storing and deleting

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C22 | **An issued document is immutable and stored by core.** At step 8 the PDF goes into `document_content` and the viewer pages into `document_page`, in the transaction that inserts the document, so a document exists exactly when its bytes do. No route or path updates them. Documents are core's rows reached only through C22's routes, not records of a collection and not kn-files attachments. | yes | Craig's ask: an issued invoice never changes. An attachment may be deleted by anyone who may edit its record (spec p6/04 Q1) and moves through `PENDING` and `DELETING`; a document is written once, whole, with its number and template version. Documents are small (tens to hundreds of kilobytes), so Postgres holds them with RLS, backups and the transaction for free. The tables are the seam: moving the bytes to the object store is one adapter when sizes call for it (§4). |
| C23 | **A byte budget per tenant.** `documents.max-tenant-bytes` (protected: a tenant-scope write needs the platform-admin grant; default 5 368 709 120, 5 GiB) bounds the PDF and page bytes a tenant stores, counted in `document_usage` under step 8's lock and lowered by every delete. | yes | Rule 1; spec p6/04 C4's budget for files. |
| C24 | **Who may read a document: a reader of its record who could read every field it used.** Every document route (and each row of the list) checks, as the reader: (1) the record's read decision, exactly as a `GET` of the record would get it (C10's stages); (2) the reader's current field visibility for every `(collection, field)` the document's stored fields-used list holds, and read access to each of those collections. A document failing either is `404`, and the list leaves it out. | yes | R2 for the reader, not just the generator: a PDF holds the values the generator saw, so a reader who may not see a salary on the record must not read it in a PDF of the record. The check needs no data, only metadata and one record decision, and it uses the reader's rights today, so taking a field from a profile hides that profile's documents that used it. |
| C25 | **Generation does not change the record.** It needs read access to the record, not update; a document is not a record write (no history row, no record event). Who may issue a template's documents is the template's `permission` (C34). | yes | Reading a record and printing it are the same right; an issuing permission per template is data (rule 1). |
| C26 | **The file is an attachment download.** `GET …/file` answers `200`, `Content-Type: application/pdf`, `Content-Length`, `Content-Disposition: attachment; filename="<ASCII fallback>"; filename*=UTF-8''<RFC 5987 encoding of name>` (spec p6/04 → Download's rules), `X-Content-Type-Options: nosniff`, `ETag: "<sha256>"`, and writes the `document.downloaded` audit event before the body. Any `Accept` that excludes `application/pdf` is `406`. There is no inline case. | yes | R5. A JSON:API error body remains for every failure; a file is not a JSON:API document, as spec p6/09 C12's CSV is not. |
| C27 | **Viewer pages.** At generation the renderer also rasterizes the first `documents.viewer.max-pages` pages (default 20) at `documents.viewer.dpi` (default 96) from the same layout, so a page image shows exactly what the PDF shows. `…/pages/{n}` serves page `n` as a `data:` PNG (the shell's CSP allows `data:` images, kn-edge `kn-edge-core/src/settings.rs`); a page past `viewerPages` is `404`. | yes | Craig's ask: view the document in the app. A PDF opened in the app's origin is a document format with its own scripting; images are inert. Rasterizing a PDF later would need a PDF renderer; rasterizing the layout at generation needs none. |
| C28 | **Delete.** `DELETE /documents/{id}` needs `DELETE_DOCUMENTS` (C34), C24's read and update access to the record (else `403 FORBIDDEN` when readable). In one `TenantTx` the three rows go, the usage falls and `document.deleted` is written (`reason: caller`). **A record's delete deletes its documents** in the record delete's transaction (a core effect stage of the delete pipeline, reason `record-deleted`), and a collection's delete deletes its collection's documents (reason `collection-deleted`). **Retention** is the type `core.documents.retention` (spec p3/04): it deletes documents older than `documents.retention.max-age-days` (platform, tier, tenant; null or 1–36 500; default null, keep), dry-run while `documents.retention.dry-run` holds (default `true`), in p3/04 C4's bounded batches; seeded as an active daily `scheduled-jobs` row. | yes | A document's access is its record's (C24): one without its record would be readable by no one. A tenant that must keep invoices for years keeps the invoice records (spec p3/04's legal hold and retention cover records). |

### Triggers

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C29 | **The flow tool `document.generate`** (a `flow-tools` row of core's package, `kind: core`, beside `record.create`; spec p3 design call 4). Config and input `{template, record, collection?}` (the collection defaults to the template's; a record trigger passes `record.$: "$.record.id"`); output `{id, name, pageCount, byteSize, sha256, template, templateVersion}`. It runs Generate's steps 2–8 as the run's identity (C10), as a step tool (spec p3/06 §10): `prepare` runs steps 2–7 outside the step's transaction under the task's deadline (the snapshot in its own read-only `TenantTx`, closed before the render), and `call` runs step 8 in a savepoint of the step's `TenantTx`, so the document commits with the step or not at all (spec p3/06 C7): a retried or resumed step never makes a second document, and needs no idempotency key. Like the read tools, it needs `flowAccess` `read` or `write` (spec p3/06 C12) on the root collection and on every collection a path of the template crosses: a literal `template` is a flow reference (`x-kn-ref` to `document-templates` by key, `onDelete: restrict`), so its collections are checked at the flow's save (`422 FLOW_PARAMETERS_INVALID`), and a dynamic one is checked when the step runs (`Document.Forbidden`). Errors: `Document.TemplateUnavailable`, `Document.Forbidden`, `Document.NotFound`, `Document.FieldHidden`, `Document.TemplateStale`, `Document.DataTooLarge`, `Document.TooLarge`, `Document.RenderFailed`, `Document.RenderLimit`, `Document.StorageFull` (each catchable), and `Document.Busy` (retried by the row's default `retry`: 3 attempts, 2 s interval, backoff rate 2). `timeoutSeconds` 30, `maxTimeoutSeconds` 60. Many documents (month-end invoices) are a flow whose `map` state calls the tool per record (spec p3/03, `flows.map.max-items`). | yes | Craig's ask; ROADMAP's `GENERATE_DOCUMENT`, named as core tools are. One tool, the same checks as the route. |
| C30 | **The block `kn.documents`** (kn-shell's catalog, `bundle: app`, `registerComponent` with its descriptor; props `collection` and `record`, bound from the record page): it lists the record's documents (name, template, generated by and when, pages); shows **Generate PDF** when `GET /document-template-options` answers a template (one picks it directly, several open a picker); generates; opens a document in a viewer dialog of its page images with paging and a **Download** button (the shell's API client fetches `…/file` and saves it, as p6/09 C17's Download does: a plain link would send no token); and deletes with a confirm when the caller holds `DELETE_DOCUMENTS`. No page seeds it: an admin places it in the builder on a record page (`detail.page` view or a slot, spec p2/34), as kn-files' attachments block. | yes | Craig's ask: the "Generate PDF" record action, viewing and downloading. A view's `flow` adapter needs `MANAGE_WORKFLOWS` to read the flow (spec p3/12 C13), so a member's click would fail; a block that calls the documents routes needs only the member's own rights. |
| C31 | **API, MCP and CLI.** Templates and assets are config types, so MCP's config tools (list, get, plan, apply, export) and the CLI's `kelta config document-templates|document-assets …` serve them for free. The documents routes are in kn-protocol's OpenAPI (C7), so the CLI's `kelta api` and the generated TypeScript client reach them. An agent generates a document through `run_flow` of a flow that uses `document.generate` (spec p5/16 C12). A dedicated MCP tool is §4. | yes | What the generated tooling gives for free, as asked. MCP's record tools serve collections; documents are not records (C22). |

### The editor

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C32 | **The setup block `kn.document-template-editor`** (kn-shell's catalog and kn-core's `metadata/system/records/components.json`, byte for byte, `bundle: setup`, `authorPermission: CUSTOMIZE_APPLICATION`, as the flow designer's blocks, spec p3/13 C2), placed by core's package on the seeded edit view of `document-templates` (spec p2/41: the admin pages are views); the list and the plain attributes stay the generated admin editor's. Non-admin browsers never load its code (setup bundle). It edits one template item and saves it with the config type's `PATCH` (`If-Match` on its version). Panels: **page setup** (size, orientation, margins, font, size, colour), **header / body / footer** regions on a page-sized canvas with the margins drawn, a **block palette** (C4's blocks), a **rich-text** editor (the catalog's Lexical, already in `@kn/blocks`, with custom nodes for field, page number and condition; the tree is the stored format, never Lexical's JSON), a **field picker** (the root collection's fields, to-one paths through lookups, to-many relationships for a table's source; from collection metadata the admin reads, so a field hidden from them is not offered), a **table editor** (source, columns from the related collection's fields, sort, filter, footer rows from root fields), a **condition builder** (the list views' filter builder, spec p2/28, with `any` and `not` added), an **image picker** of `document-assets` with an upload that creates an asset (`kn.file-input`, spec p6/09 C18), and **history** (the config type's versions and revert). | yes | Craig's ask: page setup, header and footer, page numbers, rich text, merge fields from the collection and related collections, tables bound to related lists, images, conditional sections. Admin UI is metadata: the page is a view, the editor a block of the catalog. |
| C33 | **Live preview against a sample record.** The editor's preview pane picks a sample record of the template's collection (the record search of spec p2/32) and, 600 ms after the last edit, posts the working copy to `/document-previews` (→ Preview); it shows the page images, the save validator's errors at their blocks, the warnings, and each field's formatted text when the pointer hovers it. The canvas shows the layout's structure; the preview shows the exact pages, from the same renderer, fonts and limits as the PDF, so what the preview shows is what generation prints. | yes | Craig's ask: a live preview. Rendering in the browser would need a second Typst build, the fonts shipped to every editor and a second formatter, and could drift from the PDF. |

### Permissions, settings and events

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C34 | **Two permissions** in core's catalog (`setupGrade`, spec p4/01 C18; `delegationGrantable`, spec p5/01): `GENERATE_DOCUMENTS` ("Generate PDF documents of records you can read"), category `Data & Reporting`, `setupGrade: false`, `delegationGrantable: true`, granted by core's package to every seeded `INTERNAL` profile; `DELETE_DOCUMENTS` ("Delete generated documents of records you can edit"), `setupGrade: false`, `delegationGrantable: false`, granted to `System Administrator` only. Neither widens access: C24 and the record's checks always apply. Templates and assets: read `VIEW_SETUP`, write `CUSTOMIZE_APPLICATION`; preview `CUSTOMIZE_APPLICATION`. | yes | Members generate from what they can read; deleting an issued document is an admin act an agent cannot take for a user. Reusing `CUSTOMIZE_APPLICATION` keeps document templates with mail templates. |
| C35 | **Settings** (`metadata/system/platform/setting-definitions.json`, namespace `documents`; `P T t` is platform, tier and tenant, marked `at-most-inherited` so a tenant may only lower the inherited value): `documents.max-table-rows` (P T t; 1–5000; default 1000), `documents.max-pages` (P T t; 1–1000; default 100), `documents.max-pdf-bytes` (P T t; 1 048 576–52 428 800; default 10 485 760), `documents.max-data-bytes` (P T; 65 536–16 777 216; default 4 194 304), `documents.max-tenant-bytes` (C23), `documents.viewer.max-pages` (P T t; 0–100; default 20), `documents.viewer.dpi` (P; 72–200; default 96), `documents.preview.max-pages` (P; 1–10; default 3), `documents.render.max-concurrent-per-tenant` (P T; 1–16; default 2), `documents.render.slot-wait-ms` (P; 0–30 000; default 2000), `documents.assets.max-bytes` (P T; 1024–2 097 152; default 1 048 576), `documents.templates.max-blocks` (P T; 10–10 000; default 2000), `documents.retention.max-age-days` and `documents.retention.dry-run` (C28); and C21's `wasm.render.*`. Each is read from the settings snapshot the request or step already holds; changes apply through `ConfigChanged` (rule 3). | yes | Rules 1 and 8. |
| C36 | **Audit events** in kn-protocol's catalog (`schemas/events/event-types.v1.yaml`, producers `["kn-core"]`), through core's outbox in the transaction of the change: `document.generated` (details `{template, templateVersion, collection, pageCount, byteSize, via}`), `document.downloaded` (`{template, collection}`), `document.deleted` (`{template, collection, reason}`). Actor: the generator, reader or deleter (`system` for a cascade or retention); target `{type: document, id}` and the record. No event carries a value, a name or the file. | yes | A downloaded invoice is a disclosure worth an audit line, as kn-files audits its links (spec p6/04 → Events). |
| C37 | **The event type `document.generated`** (an `event-types` row of core's package, triggerable, spec p3/09), payload `{document: {id, name, template, templateVersion, pageCount}, record: {collection, id}, generatedBy}`, published through the outbox with step 8, so a tenant flow can react to a generated document (notify someone, update the record's status). Delivery checks the subscriber's read of the record as event triggers do. | yes | The seam for mailing a document once notify can attach one (§4, Q3), with no change here. |
| C38 | **Two edge routes** (kn-edge `routes.json`, explicit entries for `POST` only, so the generic `/api` routes are not shadowed, rule 7): `POST /{slug}/api/documents` and `POST /{slug}/api/document-previews`, each `timeoutMs` 45 000 (above `wasm.render.deadline-ms`'s maximum plus the reads) and `maxBodyBytes` 4 194 304 (a preview carries a working copy with no asset bytes). | no | The generic route's timeout is shorter than a render may take. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Report PDF export (`GET /api/reports/{id}/export?format=pdf`) and `PdfTableWriter`'s fixed table | Reports went with kn-analytics (`analytics.reports` `drop`, Craig 2026-11-17). A PDF of a record's related list is a template's table (C4). | `REC:201-207`; 0 requests in 30 days |
| `${field}` merge fields, unknown names left in the text | Fields are typed tree nodes, checked at save (C4, C6). | `MFR:9-11`, `:35-37` |
| A raw Typst mode for advanced templates | Q2. The seam: a template `source` alternative compiled by the same guest under the same limits; C19's guarantee would then hold only for values, not for the author's code. | — |
| Mailing a document | Q3. `kn-notify.send` v1–v3 take no attachments (closed schemas; spec p3/10 lists attachments as not supported). What is missing: a send version with `attachments: [{name, mediaType, content}]` and a size cap, mail building with attachments in kn-notify, and the email step resolving a document id to its bytes as the run's identity (C24's check) before the call. `document.generated` (C37) is the trigger. | `kn-protocol/schemas/ports/kn-notify.send.v3.schema.json` |
| Customer-facing quote acceptance and e-signature | Q3. Needs a public, signed, expiring link to a document and an acceptance record; nothing in this slice exposes a document outside the tenant. | — |
| Images from record fields or kn-files (product photos per line) | `files.media-fields` is `later`, and core has no read path to kn-files' bytes. Images are `document-assets` (C9). | spec p6/04 §4 |
| Tenant-uploaded fonts, CJK fonts | Font files are code here (C20). A tenant font is a `document-assets`-like config type of font files passed the same way; CJK is one more vendored family (about 16 MiB per weight). | — |
| A number assigned when a document is issued | `AUTO_NUMBER` is assigned at create (spec p2/27). Numbering on a status change belongs to record lifecycles (ROADMAP Phase 8). | — |
| Per-language variants of one template | One template per language (C14). The seam: `locale` in the natural key, as `message-templates` has. | — |
| DOCX, HTML or e-invoice (UBL, Factur-X) output; PDF/A | Only PDF is asked for. The output kind is a member of the render request (C18). | — |
| A dedicated MCP tool `generate_document` | `run_flow` serves agents now (C31). One kn-mcp tool over the route when an agent needs it. | — |
| Bulk generation as a job | A flow's `map` (C29) covers month-end runs up to `flows.map.max-items`. | — |
| Moving document bytes to the object store | Postgres holds documents of this size (C22); the tables are the seam. | — |

## 5. Open questions

For Craig. Product calls only, each with the extractor's recommendation; every other call above is
a design call.

- **Q1. When is it built: as Phase 6 slice 12, or in Phase 8?** No tenant due to move uses document
  generation today (the reference has none), so it holds no tenant's move either way. Phase 6
  builds modules a moving tenant uses; Phase 8 holds enhancements. *Recommendation:* Phase 6 slice
  12, built now, as you did for 08 and 09: it is a product feature you asked for, its dependencies
  (config types, the wasm sandbox, flow tools, views) are built, and it waits in `notGated:` until a
  tenant needs it at its move.
- **Q2. A raw Typst mode for advanced templates?** It would let an admin write Typst directly for
  layouts the block tree cannot express, at the cost of an editor that is a code editor for those
  templates and of templates that are programs. *Recommendation:* not in this slice. Every layout
  in your ask fits the block tree; add a missing block when a tenant needs one (rule 1: data before
  code), and revisit raw Typst only if blocks keep falling short.
- **Q3. Mailing documents, and customer-facing quote acceptance or e-signature: now or later?**
  Mailing needs attachments in `kn-notify.send` (§4 lists what is missing); acceptance and signing
  need a public link to a document. *Recommendation:* both later, each its own slice: mailing as a
  small kn-notify and email-step slice right after this one if a tenant asks for it (its trigger,
  `document.generated`, is built here); acceptance and e-signature when a tenant sells quotes
  online.

## 6. Test map

### Black-box (`acceptance/automation/tests/documents.spec.ts`, `forSlice('p6/12')`)

Shortened `D ›` for `P6.12 documents ›`.

| Rule | Test |
|---|---|
| C3, C7 | `D › templates › a template is a config item with versions` |
| C6 | `D › templates › an unknown path is refused at save at its pointer` |
| C5, C6 | `D › templates › a to-many path outside a table is refused` |
| C6 | `D › templates › an asset that does not exist is refused` |
| C9 | `D › templates › an asset must be PNG or JPEG by its bytes` |
| C34 | `D › templates › a member cannot write a template` |
| C30, C34 | `D › templates › template options list only active templates the caller may use` |
| R1, C10, C22 | `D › generate › generating from a record stores a PDF document` |
| R5, C26 | `D › generate › the file downloads as a PDF attachment with the document's name` |
| C22 | `D › generate › the record's documents list newest first and need both filters` |
| C16 | `D › generate › an idempotency key repeats the same document, and another use of it is 409` |
| R4, C10 | `D › generate › a record the caller cannot read is 404, and anonymous is 401` |
| C3 | `D › generate › an inactive template or another collection's is 422` |
| C34 | `D › generate › a template's permission the caller lacks is 403` |
| R2, C11 | `D › generate › a field hidden from the generator is 422 and nothing is stored` |
| R7, C35 | `D › generate › more table rows than the setting is 422 DOCUMENT_DATA_TOO_LARGE` |
| C21, C35 | `D › generate › more pages than the setting is 422 DOCUMENT_TOO_LARGE` |
| C23 | `D › generate › the tenant byte budget is 422 and a tenant admin cannot raise it` |
| C19, R3 | `D › generate › values that look like markup render as text` |
| C33 | `D › preview › a preview renders an unsaved definition and stores nothing` |
| C12, C14 | `D › preview › values are formatted for the template's locale` |
| C14 | `D › preview › a datetime is shown in the template's time zone` |
| C12 | `D › preview › totals come from the record's rollup field` |
| C34 | `D › preview › a member cannot preview` |
| C6, C33 | `D › preview › an unknown path in a definition is 400 at its pointer` |
| R2, C24 | `D › read › a reader who cannot see a field the document used gets 404 and an unlisted document` |
| — | `D › read › another tenant's document is 404` |
| C27 | `D › read › a viewer page is a PNG image, and a page past the kept ones is 404` |
| C22 | `D › read › a document cannot be changed` (`PATCH` is `405`) |
| C28, C34 | `D › delete › delete needs DELETE_DOCUMENTS` |
| C28 | `D › delete › deleting the record deletes its documents` |
| C29 | `D › flows › a flow step generates the document as the run's identity` |
| C29, C11 | `D › flows › a hidden field raises Document.FieldHidden in the run` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | the route-table snapshot of kn-core; `kn_core::documents::tests::routes_are_core_only` | kn-core |
| C4 | `kn-protocol` schema vectors `schemas/documents/examples/{valid,invalid}/`; generated types compile in Rust and TypeScript | kn-protocol |
| C5, C6 | `core_documents::validate::tests::*` (each code and pointer; depth and size; graph references) | kn-core |
| C6 | `kn_core::metadata_it::document_templates::deleting_a_used_field_is_refused` | kn-core integration |
| C8 | `core_documents::tests::no_state_between_generations` (a template edit between two generations is seen by the second, on another replica's handle too) | kn-core |
| C10 | `kn_core::authz_it::documents::the_snapshot_is_the_get_decision` (owner scope, a row predicate, a hidden field, a delegated caller, beside the record route's own answer) | kn-core integration |
| C10, C29 | `kn_core::authz_it::documents::a_flow_generates_as_the_run_identity` (an inactive run-as user is refused) | kn-core integration |
| C11, C15 | `core_documents::fields::tests::fields_used_cover_paths_conditions_and_sorts` | kn-core |
| C12 | `documents_render::format::tests::*` (CLDR vectors: `en_US`, `nl_NL`, `de_DE`, `fr_FR`, `ja_JP` decimals, currencies with 0, 2 and 3 minor digits, dates, datetimes across a DST change, percent, booleans) | kn-core (guest, native test target) |
| C12 | `core_documents::shape::tests::rich_text_keeps_only_the_allow_list` | kn-core |
| C13 | `kn_core::documents::it::no_snapshot_is_stored_or_logged` (tables, outbox, logs, spans) | kn-core integration |
| C16 | `kn_core::documents::it::a_concurrent_repeat_answers_the_winner` | kn-core integration |
| C17 | `core_documents::engine::tests::a_vendored_renderer_with_another_digest_refuses_to_start`; CI `Guards` and `Wasm guests` (rebuild twice, compare) | kn-core, CI |
| C18 | `core_wasm::tests::a_renderer_with_any_import_is_refused`; `documents_render::world::tests::{no_file_outside_assets, a_package_import_is_an_error, today_is_the_request_now}`; `::same_request_same_bytes` | kn-core |
| C19 | `documents_render::compile::tests::no_input_text_reaches_source` (property test: arbitrary text and values; the generated source contains none of them) and `::markup_in_values_renders_as_text` | kn-core |
| C20 | `core_documents::fonts::tests::every_font_matches_its_digest`; `documents_render::tests::missing_glyphs_are_counted` | kn-core |
| C21 | `core_wasm::caps::tests::render_settings_match_their_caps`; `kn_core::documents::it::{fuel, memory, deadline}_is_render_limit` (a template that lays out a huge table under low limits) | kn-core |
| C21 | `kn_core::documents::it::a_tenant_over_its_slots_gets_busy` | kn-core integration |
| C22, C23 | `kn_core::documents::it::bytes_and_row_commit_together` (a failure at step 8 leaves nothing); `::usage_rises_and_falls` | kn-core integration |
| C24 | `kn_core::authz_it::documents::a_reader_needs_every_field_used` (a profile change hides the documents at once); `::missing_and_unreadable_answer_the_same` | kn-core integration |
| C28 | `kn_core::documents::it::a_collection_delete_deletes_its_documents`; `core_documents::retention::tests::*` (dry run, batches) | kn-core integration |
| C29 | `core_flows::tools::tests::document_generate_row_is_valid`; `kn_core::documents::it::a_retried_step_makes_one_document` | kn-core |
| C30 | kn-shell unit tests `documents.test.tsx`: `generate_shows_only_with_options`, `download_fetches_with_the_client`, `delete_shows_only_with_the_permission` | kn-shell |
| C32, C33 | kn-shell unit tests `document-template-editor.test.tsx`: `round_trips_every_block`, `offers_only_readable_fields`, `previews_after_600_ms`, `shows_errors_at_their_blocks` | kn-shell |
| C36 | `kn_core::documents::it::each_change_writes_its_audit_event_without_values` | kn-core integration |
| C37 | `kn_core::documents::it::generated_is_published_through_the_outbox` | kn-core integration |
| C38 | `kn_edge_core::routes::tests::documents_posts_have_their_timeout_and_cap` | kn-edge |
| rule 4 | `kn_core::documents::it::rows_are_tenant_scoped` (RLS: another tenant's `TenantTx` sees none) | kn-core integration |
| rule 5 | `kn_core::documents::it::no_value_or_file_in_any_log_or_span` | kn-core integration |

Every rule from §2 and every change from §3 has a test above.

## 7. Contracts touched

- kn-core `metadata/system/collections/document-templates.json`, `document-assets.json` (new), and
  core's package records:
  `permissions` (C34), `profile-system-permissions`, `flow-tools` (C29), `event-types` (C37),
  `job-types` and `scheduled-jobs` (C28's retention), `components` (C30, C32), the seeded edit view.
- `kn-protocol/schemas/documents/document-template.v1.schema.json` (new, C4) with
  `examples/{valid,invalid}/`.
- `kn-protocol/schemas/config/types/document-templates.v1.schema.json` and
  `document-assets.v1.schema.json` (generated from the collections, spec p2/08; the template's
  `header`, `body` and `footer` reference C4's schema).
- `kn-protocol/schemas/flows/tools/document.generate.v1.schema.json`: the tool's input and output
  (C29), as the record tools' (spec p3/06 §7).
- `kn-protocol/wit/kn-render/` (new): the world `kn:render/renderer`, its request, output and error
  records (C18).
- `kn-protocol/openapi/core/documents.yaml` (new): the routes, the `documents`, `document-pages`,
  `document-template-options` and `document-previews` resources, every error code.
- `kn-protocol/errors.yaml`: `DOCUMENT_TEMPLATE_UNAVAILABLE`, `DOCUMENT_TEMPLATE_STALE`,
  `DOCUMENT_FIELD_HIDDEN`, `DOCUMENT_DATA_TOO_LARGE`,
  `DOCUMENT_TOO_LARGE`, `DOCUMENT_RENDER_FAILED`, `DOCUMENT_RENDER_LIMIT`, `DOCUMENT_RENDER_BUSY`
  (`503`), `DOCUMENTS_STORAGE_FULL`, `IDEMPOTENCY_KEY_REUSED`; field codes `documentPathUnknown`,
  `documentPathNotAllowed`, `documentFieldNotMergeable`, `documentFormatInvalid`,
  `documentConditionInvalid`, `documentTooComplex`, `documentAssetType`, `documentAssetTooLarge`.
- `kn-protocol/schemas/events/event-types.v1.yaml`: the three `document.*` audit entries (C36).
- kn-core `metadata/system/platform/setting-definitions.json`: C35's `documents.*` and C21's
  `wasm.render.*`.
- kn-edge `routes.json`: C38's two entries.
- kn-shell `catalog/components.json`: `kn.documents` and `kn.document-template-editor`.

### Security paths

New entries in `.github/security-paths.yaml`, added by the PR that adds the files:

```yaml
  - path: /kn-core/crates/core-documents/
    spec: p6/12
    reason: "documents: the snapshot read as the generator, the fields-used and reader checks, the vendored renderer and fonts and their digests, the render call's limits (kn-dev spec p6/12 C10-C24)."
  - path: /kn-core/crates/documents-render/
    spec: p6/12
    reason: "the renderer guest: a Typst World with no imports, values only as inputs, never source (kn-dev spec p6/12 C17-C19)."
  - path: /kn-core/crates/kn-core/src/documents.rs
    spec: p6/12
    reason: "the documents routes: generation, the file and page downloads, delete (kn-dev spec p6/12 C22-C28)."
  - path: /kn-core/crates/kn-core/src/documents/
    spec: p6/12
    reason: "the documents routes' handlers and the record-delete cascade (kn-dev spec p6/12 C22-C28)."
```

`kn-core/crates/core-wasm/` (C17, C18, C21), `kn-core/crates/core-authz/` (C10, C24) and `kn-edge/`
(C38) are already listed.

## 8. Docs to update

- `kn-core/CLAUDE.md` and a new `kn-core/docs/documents.md`: the crates, the tables, the renderer
  and its rebuild (`documents-render/BUILD.md`, as `kn-js-engine`'s), the fonts and their licence.
- `kn-core/docs/config-types.md`: the two config types.
- `.claude/docs/ci.md`: the `Wasm guests` job and the `Guards` step gain the renderer.
- `kn-shell/CLAUDE.md`: the two blocks.
- `acceptance/automation/README.md`: the case file and its inventory rows.
- `inventory/features.yaml`: `documents.pdf-rendering` reworded and `change`; `documents.templates`,
  `documents.template-editor` and `documents.generation` added, `target.phase: 6` pending Q1, each
  `planned: slice p6/12`.
- `ROADMAP.md`: the document templates row, the module table's `kn-documents` row, the PDFBox row
  and the library picks say documents are core, a block tree compiled to Typst in the wasm sandbox.
- `specs/p6/README.md`: slice 12's rows; this status line.
