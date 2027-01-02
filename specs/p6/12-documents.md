# P6.12 — Documents: PDF templates, generation and the template editor (security)

> **Amended by [p6/17](17-form-documents.md) (2026-12-28):** C6 and C24 (a form's encrypted prefill), C18 (two more guest exports), C22 (`kind`, `keepUntil`), C28 (kept documents).
> **Amended by [p6/18](18-form-layouts.md) (2026-12-30), its part A:** C4 (the blocks and inlines `grid`, `checkbox`, `leader`, and `size` on text), C6 (`documentGridInvalid`), C15 (a checkbox's paths), C18 (the warning `cell-overflow`, WIT 1.2.0), C20 (the font `arimo`), C32 (the grid tools).
> **Amended by [p10/09](../p10/09-wire-ids.md) (2026-12-29):** every id of the documents API and of `document.generate` is a wire id, a document's `gdo_…`; a bare UUID is refused (p10/09, "Wire ids in the documents API"). The suite's `CURRENCY` field is `MONEY` (p10/03); it has 40 cases, which passed twice on a local test stack on 2026-12-29.
> **Amended by [p8/45](../p8/45-one-authoring-system.md) (2027-01-02):** C12 (a value's format is `value-format.v1`, and a boolean's two words are `labels`), C32 (the editor's undo, draft, conflict answer and shared block canvas).
> **Status:** ✅ Built and formally gate-tested (2027-01-02; [Documents gate evidence](../../reports/p6-documents-gate.json)). Implementation, 2026-11-24: the contracts (kelta-io/kn-dev#838), the renderer (§10, B1, kelta-io/kn-dev#839) and the render entry point (§10, B2), the config types (§10, C1), the documents routes (§10, C2), template options, preview, the cascade and retention (§10, C2b) the flow tool (§10, C3), the record page block `kn.documents` (§10, D1) and the template editor `kn.document-template-editor` (§10, D2) are built, and the 39 cases of `acceptance/automation/tests/documents.spec.ts` pass on a local test stack (§10, E); Craig approved the existing capabilities for the Phase 6 gate on 2026-12-30. Amended 2026-12-28 by spec p6/17 R36: the New page is the block `kn.document-template-new` (§10, D3). Drafted 2026-11-23; §5 decided 2026-11-24. Craig asked for business documents (invoices, quotes, letters)
> as PDFs from tenant records, with a WYSIWYG template editor in the shell. This spec is the
> extractor's; a different session builds it. **Security slice:** generation reads records as its
> caller and turns tenant data into a file other users download, and tenant-authored templates are
> compiled by a typesetting engine. The reviewer bot reviewed this spec on kelta-io/kn-dev#827
> (7 blockers, 15 should-fix, 22 nits) again on kelta-io/kn-dev#835 (2 blockers, 15 should-fix,
> 11 nits) and twice on kelta-io/kn-dev#836 (1 blocker, 8 should-fix, 7 nits; then 2 blockers,
> 10 should-fix, 7 nits); §9 holds every finding and its answer. Its code PRs touch
> listed paths (kn-core's `core-wasm`, `core-authz`, `core-api/src/records.rs`, `record_tools/`,
> `permissions.json`, `setting-definitions.json`) and add new ones (§7 → Security paths). They
> wait for Craig's review (CLAUDE.md rule 10). Craig decided §5's three product questions as recommended (2026-11-24).
> **Repos:** kn-core (a new crate `core-documents`, the renderer guest `documents-render`, a render
> entry point in `core-wasm`, routes and `routes.json` entries, migration, seeds), kn-protocol (the
> template schema, the renderer's WIT, OpenAPI, errors, events), kn-shell (two catalog blocks),
> kn-dev (`acceptance/automation/`, inventory, the `Wasm renderer` CI job) (monorepo directories) ·
> **Extractor session:** the p6/12 extractor session, 2026-11-23 · **Implementer session:** a later
> session, not this one.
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
  pinned like the JavaScript engine, and run by core's sandbox `core-wasm` through a new render
  entry point with its own admission, caps and limits, apart from the write hooks' (C17–C21, C39);
- **issued documents**, immutable, stored in core's own tables with their PDF and viewer page
  images; read access follows the record and every field the template used (C22–C28);
- the **flow tool** `document.generate` (C29), the record page block **`kn.documents`** (C30) and
  the setup block **`kn.document-template-editor`** with its live preview (C31–C33);
- permissions, settings, audit events (one of them a flow trigger) and the routes' registry
  entries (C34–C38).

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
| fields used | The ids of every field a template reads, from every source C15 lists; stored on each document (C15, C24). |
| records used | The `(collection, id)` of every record the snapshot read, as rows of `document_record`, at most `documents.max-records-used` per document; stored with each document, never served (C24). |
| renderer | The `documents-render` guest: Typst, the template compiler and the formatter, run by `core-wasm`'s render entry point (C17). |
| document | One generated, immutable PDF of one record by one template version (C22). |

### The template (`document-templates`)

A core system collection, `kind: config`, `tenancy: tenant`, natural key `key`: a config type, so it
has generic JSON:API routes, history, revert, export, plan/apply, packages, bundles, MCP config
tools and CLI commands with no code of its own (spec p2/08). Read needs `VIEW_SETUP`; write needs
`CUSTOMIZE_APPLICATION`, as `message-templates`, with `fieldGrants: false` as it has. `moduleWrite:
user`, so a module package may ship templates of its own collections (keys prefixed `<moduleId>.`).

| Attribute | Type | Rule |
|---|---|---|
| `key` | string | Required, `^[a-z][a-z0-9-]{0,62}(\.[a-z][a-z0-9-]{0,62})?$` (a module's keys carry its `<moduleId>.` prefix), immutable. The natural key. |
| `label`, `description` | string | `label` required, 1–100; `description` ≤ 500. Shown in the template picker. |
| `collection` | reference | Required: the root collection's name (a `collections` reference, restrict on delete), a collection of kind `data` only (`400 documentCollectionNotAllowed`): a PDF of a `users` or `credentials` row is a copy no job needs. |
| `active` | boolean | Default `false`. Only an active template generates; any template previews. |
| `permission` | reference or null | A permission the generator must hold besides `GENERATE_DOCUMENTS` (C34), for example a tenant permission `ISSUE_INVOICES`. |
| `fileName` | inline list | The document's name (C22): text and fields, no page numbers. Default: `label` and the record's display value. |
| `locale` | object | `{source: tenant \| generator \| field \| fixed, field?: path, value?: locale}`. Default `{source: tenant}` (C14). |
| `timeZone` | object | `{source: tenant \| generator \| field \| fixed, field?: path, value?: IANA zone}`. Default `{source: tenant}` (C14). |
| `theme` | reference or null | A `ui-themes` item whose colour tokens the template may name (C9); the PDF uses its light map (spec p2/23). Default: the tenant's `ui.theme.active`. |
| `page` | object | `{size: A3 \| A4 \| A5 \| LETTER \| LEGAL \| {width, height}, orientation: portrait \| landscape, margin: {top, right, bottom, left}}`; lengths in millimetres, a custom size 50–1000, a margin 0–100. Default A4 portrait, 20 mm margins. |
| `style` | object | `{font: noto-sans \| noto-serif \| noto-sans-mono \| arimo, size: 6–24 (pt), color, lineHeight: 1.0–2.0}`. Default Noto Sans 10 pt, colour `text`. |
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

Rows of core's tables `document` (metadata), `document_content` (the PDF), `document_page` (the
viewer images), `document_field` and `document_record` (the fields used and the records used, C24)
`document_view` (C27's audit window) and `document_attempt` (the generation rates, Generate step 8),
each tenant-scoped (`tenant_id`, RLS enabled and forced, read and written only in a
`TenantTx`, rule 4). Served as JSON:API resources of type `documents` through dedicated routes
only, never the records API (C22).

| Attribute | Type | Rule |
|---|---|---|
| `name` | string | The template's `fileName`, cleaned as spec p6/04 cleans names (NFC, no path, no control or bidi characters), 1–200 characters, `.pdf` appended. |
| `template`, `templateVersion` | string, integer | The template's key and its config history version at generation. |
| `collection`, `record` | string | The root record, its id as its own routes serve it (spec p10/09 R14). Immutable. |
| `locale`, `timeZone` | string | What the render used (C14). |
| `pageCount`, `byteSize`, `sha256` | integer, integer, string | Of the PDF. |
| `viewerPages` | integer | How many page images were kept (C27). |
| `warnings` | array | `[{code, count}]`, for example `missingGlyphs` (C20). Never a value. |
| `generatedBy` | object | `{type: user, id}` (only users generate, C10); `actorVia`, that caller's service user, when a delegated caller acted for the user (spec p5/01). |
| `generatedVia` | enum | `api` or `flow` (with `flowRun`, the run's id). |
| `createdAt` | timestamp | — |

Never served: the snapshot (never stored, C13), the fields used and the records used (C24), the
idempotency key.

### Routes

Core routes in kn-core's one router (rule 7; the route-table snapshot changes), JSON:API 1.1
(rule 2) except the two binary answers. Every answer is `Cache-Control: no-store`. Four rows of
kn-core's `metadata/system/routes.json` serve the seven paths below (C38), each with `auth: required`
and no method list, so no method on any documents path falls to the guest row `core.api`, and no
route admits a guest. A `HEAD` is answered as its `GET` with no body and writes no audit event.
**Reserved names:** the static routes reserve `documents`, `document-template-options` and
`document-previews` as collection names (kn-core `wiring.rs` `reserved_segments`), so `kn migrate`'s
`check-reserved-collection-names` refuses a tenant with a user collection of one of those names.
Before the build PR merges, no moving tenant, seed or bundle may have one; an operator renames such a
collection before the deploy. The caller is a user (`INTERNAL` or `PORTAL`, or a delegated caller acting for one):
a service principal or a connected app's machine token is `403 FORBIDDEN` on every route (C10).

| Method | Path | Needs | Does |
|---|---|---|---|
| POST | `/{slug}/api/documents` | `GENERATE_DOCUMENTS`, the template's permission, read of the record | Generate (→ Generate). `201` with the document and its `Location`. |
| GET | `/{slug}/api/documents?filter[collection]=…&filter[record]=…` | read of the record | The record's readable documents (C24), newest first (`createdAt` descending, then `id` descending), `page[size]` ≤ 100. Both filters are required (`400` at the missing parameter). A record that does not exist or that the caller cannot read is `404 NOT_FOUND`, one answer for both. All three of C24's checks are predicates of the list query, before paging, so a page is never short of readable documents. |
| GET | `/{slug}/api/documents/{id}` | C24 | One document. |
| GET | `/{slug}/api/documents/{id}/file` | C24 | `200 application/pdf`, `Content-Disposition: attachment` (C26). |
| GET | `/{slug}/api/documents/{id}/pages/{n}` | C24 | One `document-pages` resource: `number`, `width`, `height` (px), `image` (a `data:image/png;base64,…` URI) (C27). |
| DELETE | `/{slug}/api/documents/{id}` | `DELETE_DOCUMENTS`, update of the record, C24 | `204` (C28). |
| GET | `/{slug}/api/document-template-options?filter[collection]=…` | `GENERATE_DOCUMENTS` | The templates of that collection the caller may use: active ones whose `permission` the caller holds, of a collection the caller may read; each `{key, label, description}` (C30). |
| POST | `/{slug}/api/document-previews` | `CUSTOMIZE_APPLICATION`, read of the sample record | Preview (→ Preview). `201`, not stored, no `Location`. |

A document cannot change: `PATCH /documents/{id}` is `403 DOCUMENT_IMMUTABLE` (JSON:API 1.1: an
unsupported update is `403`), after the access check. Access, for every document route: a
document id that does not exist, belongs to another tenant, or fails C24 is `404 NOT_FOUND`, and
the checks run before anything else about the document is used.

**Pointers.** A save error points at the offending member, as JSON:API's `source.pointer` does
(`/data/attributes/body/0/content/1/path`). A generation error's `meta.pointer` and a preview's
`values[].pointer` point at the template node, relative to the item (`/body/0/content/1`).

### Generate

`POST /{slug}/api/documents`, `{data: {type: "documents", attributes: {template, collection,
record, idempotencyKey?}}}`. Checks, in order; the first that fails answers, and nothing is written.
Every step runs under one deadline, started when the request arrives: the smaller of
`documents.generate.deadline-ms` and `service.shutdown.deadline-ms` less 2000 ms, never below
5000 ms (C38). With a shutdown deadline under 7000 ms the floor holds and a rolling deploy may cut a
generation; kn-core logs a warning at startup and on that setting's `ConfigChanged`. Past it,
before step 9 sends `COMMIT`, the answer is `504 DOCUMENT_GENERATION_TIMEOUT`, the render is aborted
(C21: its slots and memory come back), and nothing is stored. Once `COMMIT` is sent it is never
cancelled: core answers what the commit decided, so core never answers `504` for a stored document.
The edge can, when a commit runs past the 2 s margin to its `readMs`; the client then finds the
document by its idempotency key (C30 sends one per click) or in the record's list.

1. The body: a missing or ill-typed member is `400` at its pointer; `idempotencyKey` matches
   `^[A-Za-z0-9_.:-]{1,200}$`.
2. The caller: a user (else `403 FORBIDDEN`), holding `GENERATE_DOCUMENTS` (`403 FORBIDDEN`). For a
   delegated caller this and every later check is spec p5/01 C11's two-sided decision: the user's
   grants and the install's delegated grants.
3. The template: an active item of that key whose `collection` is the body's and whose
   `permission`, when set, the generator holds, else `422 DOCUMENT_TEMPLATE_UNAVAILABLE` at
   `/data/attributes/template`: one answer for unknown, inactive, another collection's and a
   permission not held, so a caller cannot tell a gated template from a missing one. A client that
   retries after a lost answer and finds the template deactivated in between gets this `422`
   although its document exists; it finds the document in the record's list. Each path is resolved against the full collection metadata, not the generator's
   view of it: a field that no longer exists, became unmergeable (C6) or became encrypted is `422
   DOCUMENT_TEMPLATE_STALE` with the node's pointer.
4. The record and every field used, as the generator (C10, C11): a record that does not exist or
   that the generator cannot read is `404 NOT_FOUND`; a field used that is hidden from the
   generator, or a collection on a path that the generator cannot read, is `422
   DOCUMENT_FIELD_HIDDEN` with `meta.pointer`, the pointer of the first such node (never the
   field's name).
5. The idempotency key, after the record checks so a replay is never answered to a caller who lost
   access: a document of this generator with this key answers `200` with that document and the
   top-level `meta.replayed: true` when its template and record are the body's and it passes C24
   for the generator now, `404 NOT_FOUND` when it fails C24, and `409 IDEMPOTENCY_KEY_REUSED` when
   its template or record differ.
6. (The rates are checked and spent in step 8, once render admission has granted the slots, so a
   busy answer or an early refusal never spends them.)
7. The snapshot read (C13), in one read-only `TenantTx` whose statement timeout is the smaller of
   the deadline left and `api.request-timeout-seconds`: more than `documents.max-table-rows` rows
   read for one table (counted before the table's `where`), `query.include.max-resources`
   resources, more than `documents.max-records-used` records, or `documents.max-data-bytes` is `422
   DOCUMENT_DATA_TOO_LARGE` with `meta.limit` and `meta.reason` (`rows`, `resources`, `records`,
   `bytes`; when several trip on one read, the first in that order). A to-one hop whose linkage is set but whose target
   the generator cannot read (owner scope, a row predicate) is `422 DOCUMENT_RECORD_HIDDEN` with
   the node's pointer (C11). The transaction is closed before the render.
8. The render (C17–C21), with no transaction open. The request's size is checked first, before any
   asset's bytes are loaded: over `wasm.render.max-input-bytes` is `422 DOCUMENT_TOO_LARGE`
   (`meta.reason: input`). Then admission (C21): a process render slot with its memory and one of
   the tenant's render slots, within `documents.render.slot-wait-ms`, else `503
   DOCUMENT_RENDER_BUSY` with `Retry-After: 1`; the same answer when the sandbox refuses memory
   mid-call. A flow step spends one unit of the tenant's admission first, before the slot wait,
   as a record tool spends before its call (C29; refused: `Document.Busy`), and waits for slots no
   longer than a request (`Document.Busy` with a `retry_after`, so no job worker waits). Then
   **the rates**, last before the guest, in one short transaction (two lock calls, then one statement) whose lock wait
   is bounded by the deadline left: the user's lock (`pg_advisory_xact_lock` on
   `hashtextextended('kn-documents-rate:' || user_id::text, 0)`), then the tenant's
   (`hashtextextended('kn-documents-rate-tenant:' || tenant_id::text, 0)`), always in that order; then one `INSERT … SELECT`
   that deletes the user's and the tenant's `document_attempt` rows older than an hour and inserts
   this attempt's row (`tenant_id`, `user_id`, `via`: `api` or `flow`, `created_at`) only when every
   count is under its limit: the user's `api` rows under `documents.generate.max-per-user-per-hour`
   (requests only), the tenant's `api` rows under `documents.generate.max-per-tenant-per-hour`, and
   the tenant's `flow` rows under `documents.generate.max-flow-per-tenant-per-hour` (flow steps). A
   refusal writes nothing, releases its slots and answers `429 DOCUMENT_RATE_LIMITED` (a flow step:
   `Document.RateLimited`) with `Retry-After`, the seconds until the `(count − limit + 1)`-th oldest
   counted row leaves the hour (C35). The table is indexed by `(tenant_id, via, created_at)` and
   `(tenant_id, user_id, via, created_at)`. Then the guest, through `Sandbox::render`, which aborts
   the guest when its future is dropped. Fuel, memory, the deadline or the stack spent is `422
   DOCUMENT_RENDER_LIMIT` (`meta.reason`: `fuel`, `memory`, `deadline`, `stack`); a guest error is
   `422 DOCUMENT_RENDER_FAILED` with `meta.reason` from the WIT's closed error enum (`layout`,
   `font`, `image`, `trap`) and the node's pointer when it has one; more than `documents.max-pages`
   pages, more than `documents.max-pdf-bytes` bytes, or an output over
   `wasm.render.max-output-bytes` is `422 DOCUMENT_TOO_LARGE` (`meta.reason`: `pages`, `bytes`,
   `output`; `meta.limit`). No text from the guest reaches an answer, a log or a span (C18).
9. In one `TenantTx` whose `lock_timeout` and statement timeout are the deadline left, holding the
   tenant's document lock (`pg_advisory_xact_lock` on
   `hashtextextended('kn-documents:' || tenant_id::text, 0)`, as core-metadata keys its locks; in a
   flow the lock is held until the step's transaction ends): the tenant's stored bytes plus this
   document's PDF and pages fit `documents.max-tenant-bytes`, else `422 DOCUMENTS_STORAGE_FULL` with
   `meta.limit`; then the three rows are inserted with the fields used and the records used, the
   usage counter is raised by the PDF, the pages and 64 bytes per record used, and the audit event `document.generated` is written to the outbox
   (C36). The document records the template version step 3 read, which is the version that
   rendered it (C7).

### Preview

`POST /{slug}/api/document-previews`, `{data: {type: "document-previews", attributes: {template?,
definition?, record, pages?, dpi?}}}`: exactly one of `template` (a saved key) or `definition` (an
unsaved template item, the editor's working copy); `record` is a record of the template's
collection; `pages` is a list of 1-based page numbers (default `[1]`, at most
`documents.preview.max-pages`); `dpi` is 48–200 (default 96). Checks, in order:

1. The body (`400` at its pointer).
2. The caller: a user holding `CUSTOMIZE_APPLICATION` (`403 FORBIDDEN`).
3. The template: a saved key that does not exist is `422 DOCUMENT_TEMPLATE_UNAVAILABLE`, active or
   not; a `definition` goes through the save validator (C6): `400` with its codes, pointers under
   `/data/attributes/definition`.
4. Generate's steps 4 and 7 as the caller, with the same limits and answers.
5. The render, as Generate's step 8 but through the preview admission (C21): the process's
   `KN_PREVIEW_SLOTS`, apart from the generation slots; one preview at a time per user;
   `documents.preview.max-concurrent-per-tenant` per tenant. A newer preview by the same user aborts
   the older one's render, and a request whose client went away drops, and so aborts, its own
   (C21).

It stores nothing: the answer's `id` is a fresh UUIDv7, which JSON:API needs and nothing keeps. The answer's attributes: `pageCount`, `pages: [{number, width, height,
image}]`, `values: [{pointer, text}]` (each field inline's formatted text by its node's pointer, as
the renderer placed it; for the editor's field inspector) and `warnings`.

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
| C6 | **The validator runs at save** (a core-metadata hook, as `message_templates.rs` for mail; spec p2/07), on every source of C15. It checks: the schema; each path against the full collection metadata (`400 documentPathUnknown`; a to-many hop outside a table or a cell path that is not to-one, `400 documentPathNotAllowed`); each `field` inline's type (`JSON`, `ARRAY`, `GEOLOCATION`, `ENTITLEMENTS` are not mergeable: `400 documentFieldNotMergeable`); every `encrypted` field (spec p2/21), and every formula or rollup whose dependency closure reaches one, in any source (`400 documentFieldNotMergeable`, `meta.reason: protected`); each `format` against the field's type (`400 documentFormatInvalid`); each condition operator against the field's type (`400 documentConditionInvalid`); each `asset` key (`400 reference`), at most `documents.templates.max-assets` distinct assets whose decoded bytes total at most `documents.templates.max-asset-bytes`; each colour token; the template's size (`documents.templates.max-blocks` nodes, depth 16); the root collection's kind (C3's table); and `permission` (`400 reference`). A size limit is `400 documentTooComplex` with `meta.reason` (`blocks`, `depth`, `assets`, `assetBytes`, `inputBytes`: the template's own JSON, plus its asset bytes, plus the bytes of the fonts it uses, plus `documents.max-data-bytes` with the request's encoding overhead, exceed `wasm.render.max-input-bytes`; so a template that saves fails on input size only after a settings change lowers a limit, and then at step 8). Every error points at the offending member (→ Routes, Pointers). The field picker offers only fields the saving admin may see, but the save checks the full metadata, so two admins with different field visibility save the same template alike. A template's fields are references in the dependency graph (spec p2/08): deleting or renaming a field a template uses is refused or planned like any reference. A field that later goes missing, becomes unmergeable or becomes encrypted anyway makes generation answer `422 DOCUMENT_TEMPLATE_STALE` (Generate step 3). | yes | Today an unknown `${name}` stays in the output (`MFR:9-11`), and spec p2/07 C4 made mail templates strict for the same reason: a document with a silent gap is worse than none. An encrypted value is opened in exactly two places (spec p2/21 R7); a PDF would be a third, durable, plaintext copy. |
| C7 | **Versions.** A template's config history version at generation is stored on each document (`templateVersion`), with the renderer's version (C17), so an issued document names exactly what made it. Editing a template never changes an issued document: the PDF is stored (C22). | yes | Craig's ask: an issued invoice never changes when its template does. |
| C8 | **No cache to broadcast.** Each generation reads its template in its own transaction (step 3). Nothing derived from configuration is kept between requests: the compile from tree to Typst runs inside each render (C18). | no | Rule 3 holds trivially: there is no registry or cache of configuration to refresh. The vendored renderer and fonts are code, not configuration. |
| C9 | **`document-assets` is a config type** for the images templates show: `key` (natural key, as a template's), `label`, `mediaType` (`image/png` or `image/jpeg`), `content` (standard base64, decoded at most `documents.assets.max-bytes`), `fieldGrants: false`. The validator sniffs the bytes (PNG or JPEG signature, as spec p6/04 C10 sniffs), refuses anything else, SVG included (`400 documentAssetType`), and decodes the header to refuse an image over 4096 × 4096 pixels (`400 documentAssetTooLarge`; 64 MiB decoded as RGBA, a quarter of the default render memory). A list of the type answers every attribute but `content`; a single item's read answers it (a collection flag `listOmit: ["content"]`, new in core-metadata, applied to the item list and to the `_history` list, so a page of assets or of an asset's versions is never a page of images). Same read and write permissions as templates. **Branding:** an asset is the logo; the template's `theme` gives the colour tokens; the fonts are the vendored set (C20). The theme's own `logo` is a URL for the browser (spec p2/23) and is never fetched by the server. | yes | Craig's ask: logo, colours and fonts. One logo serves every template. Fetching a tenant URL at render time would be an egress path (spec p6/10) for an image; a config item is reviewed and exported with the templates that use it. Base64 in the item because sidecars carry UTF-8 text only (spec p2/20 R5). |

### Generation

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **The generator is a user, checked on every read.** A request's generator is its caller: an `INTERNAL` or `PORTAL` user, or a delegated caller acting for one, with `actorVia` (spec p5/01); a service principal or a connected app's machine token is refused (`403`). For a delegated caller every check of this slice (the permissions, the template's `permission`, the snapshot read, C11's field check, C24) is spec p5/01 C11's two-sided decision. A flow step's generator is the run's identity (spec p3 design call 6, p3/06 C2), checked as p3/06 C2 checks it. The snapshot is read through the record entry with a new `Origin::Documents` (as p6/09 C3's `Origin::Bulk`): read-only, every stage of a `GET` with `include` and sparse fieldsets (the new origin takes core-api's `Origin::Http` branches for the include read, `related_sorts` for a table's `sort` and `label_relationships`; not `Http`'s page limits, which step 7's limits replace) (object grants, owner scope (spec p2/25), row predicates (spec p2/14), field visibility (spec p2/24)), and **without field keys**, as `Tool` and `Bulk` read: no encrypted value is ever opened for a document (C6). No platform reader, no `VIEW_ALL_DATA` lift. | yes | R2, R4. Who sees what is core's rule (README design call 4); a document is a view of a record. |
| C11 | **A hidden value fails the generation; it never renders blank.** Before the read, the fields used (C15) are checked against the generator's field visibility; a hidden one, or a collection on a path the generator cannot read, is `422 DOCUMENT_FIELD_HIDDEN` (step 4). After the read, a to-one hop whose linkage is set but whose target is not in the snapshot (the record API keeps the linkage whatever the target's read scope, spec p2/03 → include step 6) is `422 DOCUMENT_RECORD_HIDDEN` (step 7): it tells the generator nothing the linkage does not show. Only **to-many rows** the generator cannot read (owner scope, row predicates) are left out silently, as the record page's related list leaves them out. Totals come from the record's own fields (C12), so the document still says what the record says. | yes | R2. The include read drops what the caller cannot read silently (spec p2/03); for a document, a blank amount or a missing address is a wrong document. |
| C12 | **Formatting is the renderer's, by locale, from typed values.** Core passes each value typed: text, decimal (as a string, never a float), integer, boolean, date, datetime (UTC), currency (amount and its `<field>_currency_code`, spec p2/05), picklist (its label, spec p2/15), rich text. **Rich text** is stored unchanged, HTML included (spec p2/05 R5, D10), so core parses it with an inert HTML parser (no scripts, no fetches, no entities beyond HTML's) into an allow-listed tree: paragraphs, line breaks, bold, italic, underline, strike, lists, headings 1–3, and links whose target is `https:` or `mailto:`; any other link keeps only its text, and any other element becomes its text. The parse is bounded by `documents.max-data-bytes`. The renderer formats with CLDR data (ICU4X, compiled data in the guest): `format` is `{style: decimal, minFractionDigits, maxFractionDigits, grouping}`, `{style: percent, …}`, `{style: currency, display: symbol \| code \| name, currency?}` (the currency defaults to the field's code), `{style: date \| datetime \| time, length: short \| medium \| long \| full}`, or `{style: boolean, true, false}`. **Defaults** when a `field` inline has no `format`: `INTEGER`, `LONG` and an integer formula or rollup, `decimal` with no fraction digits; `DOUBLE`, `PERCENT` and a decimal formula or rollup, `decimal` with the fewest fraction digits that show the value, at most 6 (a rollup's `numeric(28,10)` prints `6`, not `6.0000000000`); `CURRENCY`, `currency` with `symbol` and the currency's CLDR digits; `DATE`, `date` `medium`; `DATETIME`, `datetime` `medium`; `PICKLIST` and `MULTI_PICKLIST`, the labels (a list joined by the locale's list format); text types as stored. A `BOOLEAN` needs a `format` with both labels (`400 documentFormatInvalid` otherwise): CLDR has no yes and no. **Totals are fields:** a subtotal, tax or total is a `ROLLUP_SUMMARY` or `FORMULA` field of the record (specs p2/27, p2/16) placed in a table footer or anywhere else; a template does no arithmetic. | yes | Craig's ask: number, currency and date formatting by locale. Money math stays in one place, the record, with `rust_decimal`; a template that summed rows could disagree with the record's own total, and with C11's unreadable rows. |
| C13 | **One snapshot read, never stored.** Core derives the include paths and sparse fieldsets from the template (C5), reads the record with them in one read-only `TenantTx` (step 7), shapes the values (C12), and passes them to the renderer. The snapshot lives in memory for the request only: no table, log or event holds it, and the answer carries none of it. | no | The PDF is the record of what was issued (C22). A stored copy of the data would be a second, unprotected copy of every value the generator could read. |
| C14 | **Locale and time zone.** `tenant`: the tenant-scope values of `users.locale.default` and `users.timezone.default`; `generator`: the generator's own `locale` and `timezone`; `field`: a `STRING` or `PICKLIST` field of the root record holding a locale (`^[a-z]{2,3}(_[A-Z]{2})?$`) or an IANA zone; `fixed`: the template's `value`. **The host applies the zone**: core converts every datetime value and `now` to a local date-time with its UTC offset using jiff's bundled, pinned time-zone database (`jiff::tz::TimeZoneDatabase::bundled()`, the `jiff-tzdb` data, never `/usr/share/zoneinfo`), and the guest formats the local value with ICU4X, so the guest needs no zone rules. The "known zone" check below and its fallback use the same database, and the database's IANA release (for example `2025b`) is stored with the renderer's version (C17). A value that is empty or not a known locale or zone falls back to the tenant's, and the document's `warnings` say so (`localeFallback`, `timeZoneFallback`). A template's own text is in one language: a tenant with customers in several languages keeps one template per language and picks it (a flow chooses the key). | yes | Craig's ask; the platform's settings and user fields already hold both (spec p2/23). A per-language variant of one template is §4. |
| C15 | **Fields used are derived from the template**, never from the data, from every source: each `field` inline (body, header, footer and `fileName`), the root collection's display field when `fileName` is absent (the default name shows it), each `richText` path, each condition (`if`, a table's `where`), each table's `sort`, `source` and its cell paths, the `locale` and `timeZone` `field` sources, the child's reference field behind each inverse name (a hidden relationship shows no linkage, spec p2/24 R2), each to-one hop's reference field, and each currency's companion `<field>_currency_code`. They are stored as field ids, not names, so a rename keeps every grant, and they are checked at generation (C11) and at every read (C24). | no | One list serves both checks, and a reader's check needs no data. A name would match no grant after a rename, and p2/24 R1's default is visible. |
| C16 | **Idempotency and numbering.** `idempotencyKey` is unique per generator and tenant (a partial unique index); a repeat answers the stored document after the record checks and C24 (step 5), and a concurrent repeat that loses the insert answers the winner's. A flow step needs no key: its document commits with the step (C29). A document has **no number of its own**: an invoice number is the invoice record's `AUTO_NUMBER` field (spec p2/27: per tenant, gap-free, assigned at create), placed in the template like any field. | yes | One numbering mechanism. The record is the business object a number identifies; regenerating its PDF after a correction gives a new document with the same number. A number assigned only when an invoice is issued (not when it is drafted) is §4. |

### Rendering

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **The renderer is a first-party guest of `core-wasm`.** Source: kn-core `crates/documents-render/` (Rust, target `wasm32-unknown-unknown`, built as a component with the WIT world `kn:render/renderer` in kn-protocol `wit/kn-render/`), excluded from the root workspace with a lock file of its own, as `kn-js-engine` is (`Cargo.toml` → `exclude`), because wit-bindgen's exports need `unsafe` and the workspace forbids it. It holds Typst (crate versions pinned exactly, `=x.y.z`), the tree-to-Typst compiler, the ICU4X formatter and the PNG rasterizer. Typst is built without `typst-assets`' embedded fonts and without its plugin path (the `wasmi` feature), so neither is reachable even through a compiler bug; `documents-render/BUILD.md` names the features. The built component is **vendored** at `kn-core/crates/core-documents/engine/kn-render.wasm` with `kn-render.wasm.sha256`, exactly as `kn-js-engine` is (spec p4/11 → JavaScript): kn-core checks the digest at startup and refuses to start on a mismatch; CI's `Guards` job checks the vendored file equals the digest the source commits, and the `Wasm renderer` job rebuilds it from source twice and compares, so a swapped binary cannot pass review as a binary diff. The renderer's version (`documents-render`'s crate version, the digest and the IANA release of the time-zone data C14 used) is stored on each document. Before it reports ready, kn-core checks the component without compiling it (`core_wasm::render::check`): its shape against the pool's per-component maxima (`caps::MEMORIES_PER_COMPONENT`, `TABLES_PER_COMPONENT`, `TABLE_ELEMENTS`, `CORE_INSTANCES_PER_COMPONENT`) and no import; a renderer that fails keeps the process not ready. It then compiles it **once, in the background** on the compile pool (single flight, the task `document renderer warm-up`): a serial compile takes about 30 s (§10, B1), too long to hold every rollout or the compile pool. Until the compile ends, a render answers `503 DOCUMENT_RENDER_BUSY` with `Retry-After`; no request waits on the compile. **Later** (kn-dev spec p11/05): a fourth export, `render-report`, typesets a report's page document; WIT 1.3.0. | no | Reuses the one sandbox and its review (ROADMAP: "one sandbox with fuel metering, memory caps"). The same pinned bytes run in every replica and topology, so a document renders the same everywhere. |
| C18 | **It imports nothing, and core-wasm proves it.** The world exports one function, `render(request) -> result<output, error>`, and imports no interface: no WASI, no host function. This is a **new entry point** beside `Sandbox::run`: today core-wasm has one linker with 23 interfaces (`core-wasm/src/linker.rs`, `wasi:random` among them) and one world, `kn:extension/write`, whose `check()` requires the hook exports; the JS engine is instantiated without `check()`. `Sandbox::render` instantiates first-party render guests through a second, **empty** `Linker`, so `instantiate_pre` fails on any import, and kn-core asserts at startup that the component's type lists zero imports. The `Wasm renderer` CI job fails the build when `wasm-tools component wit` shows any import, and `BUILD.md` names how the crates that want a clock or randomness are built without them (getrandom's `custom` backend returning an error, no `std::time` use). The request carries everything: the template (validated JSON), the values (C12), the fonts the template uses (C20), its assets' bytes, the locale, the time zone's name, `now` (the generation time as a local date-time with its offset, C14, which is also the PDF's creation date), and the output wanted (`pdf` with `viewerPages` and `dpi`, or `preview` with page numbers and `dpi`). The output is the PDF bytes and/or PNG page images, the page count, the `values` (preview) and the warnings. An `error` is a closed enum (`layout`, `font`, `image`, `trap`) with an optional node pointer and no free text, so no Typst diagnostic, which can quote input values, leaves the guest. Inside, the Typst `World` serves `source` for the one generated main file only, `file` for `/assets/<key>` of the request only, `font` from the request's fonts only, and `today` from `now`; a package import (`@preview/…` or any other) is an error, never a download. **Later:** the world has four exports (`render-form` and `inspect`, spec p6/17; `render-report`, spec p11/05), and still imports nothing. | no | Craig's ask: a World with no file system, network or package downloads, with bundled fonts. With an empty linker this holds by construction and by a check, not by the build's good behaviour, and the output is a pure function of the request: the same request gives the same bytes. |
| C19 | **No value enters Typst source.** The compiler writes Typst source from the block tree's structure only. Every text the template authored and every value from the record reaches Typst as an entry of `sys.inputs` (a dictionary of strings, arrays and dictionaries the compiler builds), which the source places as text with `#sys.inputs.at("…")`-style access, never `eval`. A template or a record value such as `#panic()`, `#pagebreak()`, `$x$`, `*bold*` or `#import "@preview/…"` renders as those characters. Before the render, core replaces every C0 and C1 control character of a value other than tab and line feed with U+FFFD (R3). Links are a `link` inline with an `https:` or `mailto:` URL the validator checked, passed as an input too. | yes | Craig's ask: field values inserted as escaped content, never concatenated into markup. Escaping is one bug away from injection; values that are never source cannot be injected. |
| C20 | **Fonts are vendored and finite.** `kn-core/crates/core-documents/fonts/`: Noto Sans, Noto Serif (regular, bold, italic, bold italic) and Noto Sans Mono (regular, bold), the OFL-1.1 licence beside them, each file pinned by `sha256` in `fonts.json`; included in kn-core's binary (`include_bytes!`) and passed to the renderer per call (only the families the template uses). Text the fonts cannot draw renders as the font's missing glyph and is counted in `warnings` (`missingGlyphs`), never fails (R3). No tenant font upload and no CJK font in this slice (§4). | yes | Craig's ask: bundled fonts. Fonts as inputs keep the vendored guest small, and font updates apart from Typst upgrades. Noto covers Latin, Greek and Cyrillic. |
| C21 | **Renders have their own pool share, threads, admission, limits and caps.** A render is not a write hook: it never draws on `wasm.max-concurrent-per-tenant`, the write fuel bucket (`wasm.fuel-per-second-per-tenant`) or `wasm.max-memory-mib-per-tenant`. **Pool and threads:** core-wasm's one pooling allocator is sized for `KN_WASM_POOL_SLOTS + KN_RENDER_SLOTS + KN_PREVIEW_SLOTS` instances; the write `Shares` keep `KN_WASM_POOL_SLOTS`, so a render never takes a write hook's instance. Renders run on their own guest runtime with `KN_RENDER_SLOTS + KN_PREVIEW_SLOTS` threads, apart from the hooks' `KN_WASM_THREADS`, so a 10 s render never holds a hook's worker. **Admission:** a process runs at most `KN_RENDER_SLOTS` generations (bootstrap, rule 6: 2–8, default 2) and `KN_PREVIEW_SLOTS` previews (2–4, default 2) at once (a value of 1 refuses the start, so one tenant's half is always less than the whole); a render takes its whole `wasm.render.memory-mib` from a process render budget `KN_RENDER_MEMORY_MIB` (bootstrap, 512–16 384, default 2048, separate from `KN_WASM_MEMORY_MIB`; kn-core refuses to start when it is below one render at `caps::RENDER_MEMORY_MIB`) at admission, never mid-call. **Fairness:** one tenant holds at most `ceil(KN_RENDER_SLOTS / 2)` generation slots and `ceil(KN_PREVIEW_SLOTS / 2)` preview slots of a process, and `documents.render.max-concurrent-per-tenant` and `documents.preview.max-concurrent-per-tenant` (default 1) are clamped by that share, so no tenant, tier value or flow `map` can hold every slot. Past any of these a render waits `documents.render.slot-wait-ms` (0–5000; default 1000), then `503 DOCUMENT_RENDER_BUSY`. **Abort:** `Sandbox::render` aborts the guest task when its future drops (an abort-on-drop guard on the guest's join handle; the guest yields at every epoch tick, so the abort lands within 10 ms), and the slots and memory come back then: the deadline, a newer preview, a gone client and a flow step's timeout each drop the future. **Per-call limits** (platform and tier scope; each schema maximum equals its constant `caps::RENDER_*` in `core_wasm::caps`, a security path, and `Limits` for a render are a `RenderSettings` type clamped by those caps, apart from the write caps): `wasm.render.fuel` (1 000 000 000–200 000 000 000; default 80 000 000 000, twice C39's large invoice), `wasm.render.memory-mib` (16–512, a pool slot's memory; default 384), `wasm.render.deadline-ms` (100–20 000; default 10 000), `wasm.render.max-input-bytes` (1 048 576–33 554 432; default 16 777 216: values, fonts and assets), `wasm.render.max-output-bytes` (1 048 576–67 108 864; default 33 554 432). A rasterized page is at most 16 megapixels: the renderer lowers a page's dpi to fit (a 1000 mm page at 200 dpi would be 62 megapixels). The host holds at most the request and the output for one render, so one render slot's host memory is bounded by `max-input-bytes` plus twice `max-output-bytes` (the output and its base64 for a preview). The page and byte limits (`documents.max-pages`, `documents.max-pdf-bytes`) are checked on the output (step 8). The defaults are C39's (§10, B1). | yes | Craig's ask: compile timeouts and page, size and memory limits as settings (rules 1 and 8). Every member may generate (C34), so a render must never be able to starve the write hooks of the tenant or of other tenants, nor one tenant's renders every other tenant's: separate instances and threads keep writes whole, the per-tenant share keeps renders fair, and the abort makes every stop real. Fuel makes the limit deterministic, the deadline bounds wall clock, the hard caps mean a seed edit cannot raise them, and a pool slot (512 MiB, `caps::SLOT_MEMORY_BYTES`) is the most memory one instance can have. |

### Reading, storing and deleting

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C22 | **An issued document is immutable and stored by core.** At step 9 the PDF goes into `document_content` and the viewer pages into `document_page`, in the transaction that inserts the document, so a document exists exactly when its bytes do. No route or path updates them. Documents are core's rows reached only through C22's routes, not records of a collection and not kn-files attachments. | yes | Craig's ask: an issued invoice never changes. An attachment may be deleted by anyone who may edit its record (spec p6/04 Q1) and moves through `PENDING` and `DELETING`; a document is written once, whole, with its number and template version. Documents are small (tens to hundreds of kilobytes), so Postgres holds them with RLS, backups and the transaction for free. The tables are the seam: moving the bytes to the object store is one adapter when sizes call for it (§4). |
| C23 | **A byte budget per tenant.** `documents.max-tenant-bytes` (platform, tier and tenant scope, protected and **not** `at-most-inherited`, as p6/04 C4's `files.max-tenant-bytes`: a tenant-scope write needs the platform-admin grant, checked before any value check, and a platform admin may give one tenant more than its tier; default 5 368 709 120, 5 GiB) bounds the PDF and page bytes a tenant stores, plus 64 bytes per record used, counted in `document_usage` under step 9's lock and lowered by every delete. | yes | Rule 1; spec p6/04 C4's budget for files. |
| C24 | **Who may read a document: a reader of its record who could read everything it shows.** Every document route (and each row of the list, filtered in the query) checks, as the reader: (1) the record's read decision, exactly as a `GET` of the record would get it (C10's stages); (2) the reader's current field visibility for every field id in the document's fields used, and read access to each of their collections; (3) the reader's read scope on every record in the document's records used. A collection is **unrestricted** for the reader when the reader's `ReadScope` for it, as the access stage decides it (both sides for a delegated caller, spec p5/01 C11), has no row condition of any kind: no owner scope (spec p2/25), no row predicate (spec p2/14), no `readThrough` (spec p2/28), no sharing or policy residual and no `nullOwnerReadable` exception; a portal user under `PORTAL` owner scope is never unrestricted. For an unrestricted collection (3) adds nothing. For any other, every record used of that collection must exist and pass the reader's predicate, so a deleted row never widens who reads its values in a PDF: an anti-join, `NOT EXISTS (SELECT 1 FROM document_record dr WHERE dr.document = d.id AND dr.collection = $c AND NOT EXISTS (SELECT 1 FROM <c> r WHERE r.id = dr.record AND <predicate>))`. A collection named by `document_record` that no longer exists in the current metadata fails (3) closed for its documents, with no join (C28 lets such a document be deleted). **One predicate for every route:** the single-document routes and the list use the same clauses. The list resolves the distinct collections that `document_record` names for the record's documents against the current metadata (one indexed lookup), then runs one SQL statement holding (1), (2) and the per-collection clauses, so it filters before paging. `documents.max-records-used` bounds the rows each document adds. A document failing any of the three is `404`, and the list leaves it out. A field id that no longer exists fails (2) closed. A reader whose read on a collection is unrestricted still reads a document whose line in it was deleted, so an issued document is not lost to everyone; a scoped reader does not, and a deleted collection hides only its own documents instead of failing the list. | yes | R2 for the reader, not just the generator: a PDF holds the values and the related rows the generator saw, so a member who may read an invoice but not its internal-cost lines, or a portal user who may read their order but not another owner's customer, must not read them in a PDF an admin generated. The check needs no data, only metadata and the reader's decisions today, so taking a field or a row from a profile hides that profile's documents that showed it. Deleting a line must not make an issued invoice unreadable to everyone (C7, C22), nor readable to a reader who could never read the line (R2). |
| C25 | **Generation does not change the record.** It needs read access to the record, not update; a document is not a record write (no history row, no record event). Who may issue a template's documents is the template's `permission` (C34). | yes | Reading a record and printing it are the same right; an issuing permission per template is data (rule 1). |
| C26 | **The file is an attachment download.** `GET …/file` answers `200`, `Content-Type: application/pdf`, `Content-Length`, `Content-Disposition: attachment; filename="<ASCII fallback>"; filename*=UTF-8''<RFC 5987 encoding of name>` (spec p6/04 → Download's rules), `X-Content-Type-Options: nosniff` (no `ETag`: a `no-store` answer is never revalidated), and writes the `document.downloaded` audit event before the body. Any `Accept` that excludes `application/pdf` is `406`. There is no inline case. | yes | R5. A JSON:API error body remains for every failure; a file is not a JSON:API document, as spec p6/09 C12's CSV is not. |
| C27 | **Viewer pages.** At generation the renderer also rasterizes the first `documents.viewer.max-pages` pages (default 20) at `documents.viewer.dpi` (default 96, within C21's pixel bound) from the same layout, so a page image shows exactly what the PDF shows. `…/pages/{n}` serves page `n` as a `data:` PNG (the shell's CSP allows `data:` images, kn-edge `kn-edge-core/src/settings.rs`); a page past `viewerPages` is `404`. A page read writes the audit event `document.viewed`, once per reader and document per `documents.audit.view-window-seconds` (default 3600): the window is a `document_view` row (reader, document, last write) upserted in the read's `TenantTx`, so every replica shares it, deleted with its document, and removed when its user is anonymized (users are never deleted), so viewing a document is audited as a download is. | yes | Craig's ask: view the document in the app. A PDF opened in the app's origin is a document format with its own scripting; images are inert. Rasterizing a PDF later would need a PDF renderer; rasterizing the layout at generation needs none. |
| C28 | **Delete.** `DELETE /documents/{id}` needs `DELETE_DOCUMENTS` (C34), update access to the record, and C24's read (else `404`; `403 FORBIDDEN` when readable without the rest). A `DELETE_DOCUMENTS` holder who may update the record may also delete a document that fails C24 only because a field or a record it used no longer exists, so such a document never stays in the budget unreachable. In one `TenantTx` the three rows go, the usage falls and `document.deleted` is written (`reason: caller`). **A record's delete deletes its documents** in the record delete's transaction (a core effect stage of the delete pipeline, master-detail cascades included, reason `record-deleted`), and a collection's delete deletes its collection's documents (reason `collection-deleted`). Nothing else protects an issued document: there is no legal hold on records or documents (spec p3/04 → Not ported), so who may delete an invoice record may remove its PDFs. **Retention** is the type `core.documents.retention` (spec p3/04): it deletes documents older than `documents.retention.max-age-days` (platform, tier, tenant; 0–36 500, 0 keeps every document; default 0), dry-run while `documents.retention.dry-run` holds (default `true`), in p3/04 C4's bounded batches; seeded as an active daily `scheduled-jobs` row. The same job deletes, in the same bounded batches and never in dry-run, `document_attempt` rows older than an hour that no later generation pruned (Generate step 8). Both settings are guard settings (spec p2/31 R49), as p3/04 C10 makes the audit sweep's: a PAT or a delegated token cannot shorten or arm the sweep. | yes | A document's access is its record's (C24): one without its record would be readable by no one. A tenant that must keep invoices keeps the invoice records and their delete permission tight; a hold is §4. |

### Triggers

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C29 | **The flow tool `document.generate`** (a `flow-tools` row of core's package, `kind: core`, beside `record.create`; spec p3 design call 4). Config and input `{template, record, collection?}` (the collection defaults to the template's; a record trigger passes `record.$: "$.record.id"`); output `{id, name, pageCount, byteSize, template, templateVersion}` (no hash: run state is read by every `MANAGE_WORKFLOWS` holder, as spec p6/09 C22 dropped a file hash). It runs Generate's steps 2–9 as the run's identity (C10), as a step tool (spec p3/06 §10): `prepare` runs steps 2–8 outside the step's transaction under the task's deadline (the snapshot in its own read-only `TenantTx`, closed before the render), and `call` runs step 9 in a savepoint of the step's `TenantTx`, so the document commits with the step or not at all (spec p3/06 C7): a retried or resumed step never makes a second document, and needs no idempotency key. The tool lives in `kn-core/src/record_tools/documents.rs`, inside the record tools' module (a security path), and gets the run's identity through `record_tools::run_identity_for_documents`, a helper in `kn-core/src/record_tools.rs` whose one caller is the documents tool, so `core_authz::run_identity::only_the_record_tools_build_it` keeps its two paths (`bulk_jobs/batch.rs`, `record_tools.rs`) unchanged; the build PR names the helper and its caller in spec p3/06 C2, as the scan's comment asks. Like the read tools, it needs `flowAccess` `read` or `write` (spec p3/06 C12) on the root collection and on every collection a path of the template crosses: a literal `template` is a flow reference (`x-kn-ref` to `document-templates` by key, `onDelete: restrict`), so its collections are checked at the flow's save as an early error (`422 FLOW_PARAMETERS_INVALID`); and on every run, whatever the template's source, the root collection and every collection the template crosses are checked again (`Document.Forbidden`), because a template can gain a path, or a collection lose its flow access, after the flow's save. Errors: `Document.TemplateUnavailable`, `Document.Forbidden`, `Document.NotFound`, `Document.FieldHidden`, `Document.RecordHidden`, `Document.TemplateStale`, `Document.DataTooLarge`, `Document.TooLarge`, `Document.RenderFailed`, `Document.RenderLimit`, `Document.StorageFull`, `Document.RateLimited` (the tenant's hourly bound for flow steps), `Record.ActorUnavailable` (an inactive run-as user, as the record tools raise it; each catchable), and `Document.Busy` (retried by the row's default `retry`, below). `timeoutSeconds` 30, `maxTimeoutSeconds` 30: above the generation deadline's maximum (28 s, C35), so the documents deadline fires before the engine drops the step. Many documents (month-end invoices) are a flow whose `map` state calls the tool per record (spec p3/03, `flows.map.max-items`); a flow step is not counted by the per-user rate or the requests' tenant bound, but by its own tenant bound, `documents.generate.max-flow-per-tenant-per-hour`, so neither a member who edits records under a record-triggered flow nor a `MANAGE_WORKFLOWS` holder can spend the bound that members' **Generate PDF** clicks use; and it spends one unit of the tenant's admission per call before it waits for a slot, as the record tools do (spec p3/06 D5; refused: `Document.Busy`). A step that finds no slot within `documents.render.slot-wait-ms` raises `Document.Busy` with a `retry_after` instead of holding its job worker, and the engine's retry is the next job's due time: the row's default `retry` is `[{errorEquals: ["Document.Busy"], maxRetries: 10, intervalSeconds: 5, backoffRate: 1.5}]`, sized so a month-end map at `flows.map.max-concurrency` drains through the tenant's one slot, and a member's click takes a freed slot before the next retry. | yes | Craig's ask; ROADMAP's `GENERATE_DOCUMENT`, named as core tools are. One tool, the same checks as the route. |
| C30 | **The block `kn.documents`** (kn-shell's catalog, `bundle: app`, `registerComponent` with its descriptor; props `collection` and `record`, bound from the record page): it lists the record's documents (name, template, generated by and when, pages); shows **Generate PDF** when `GET /document-template-options` answers a template (one picks it directly, several open a picker); generates with an idempotency key made per click (a retried request after a lost answer returns the same document); opens a document in a viewer dialog of its page images with paging and a **Download** button (the shell's API client fetches `…/file` and saves it, as p6/09 C17's Download does: a plain link would send no token); and deletes with a confirm when the caller holds `DELETE_DOCUMENTS`. No page seeds it: an admin places it in the builder on a record page (`detail.page` view or a slot, spec p2/34), as kn-files' attachments block. | yes | Craig's ask: the "Generate PDF" record action, viewing and downloading. A view's `flow` adapter needs `MANAGE_WORKFLOWS` to read the flow (spec p3/12 C13), so a member's click would fail; a block that calls the documents routes needs only the member's own rights. |
| C31 | **API, MCP and CLI.** Templates and assets are config types, so MCP's config tools (list, get, plan, apply, export) and the CLI's `kelta config document-templates|document-assets …` serve them for free. The documents routes are in kn-protocol's OpenAPI (§7), so the CLI's `kelta api` and the generated TypeScript client reach them. An agent generates a document through `run_flow` of a flow that uses `document.generate` (spec p5/16 C12). A dedicated MCP tool is §4. | yes | What the generated tooling gives for free, as asked. MCP's record tools serve collections; documents are not records (C22). |

### The editor

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C32 | **The setup block `kn.document-template-editor`** (kn-shell's catalog and kn-core's `metadata/system/records/components.json`, byte for byte, `bundle: setup`, `authorPermission: CUSTOMIZE_APPLICATION`, as the flow designer's blocks, spec p3/13 C2), placed by core's package on the seeded edit view of `document-templates` (spec p2/41: the admin pages are views); the list and the plain attributes stay the generated admin editor's. Non-admin browsers never load its code (setup bundle). It edits one template item and saves it with the config type's `PATCH` (`If-Match` on its version). Panels: **page setup** (size, orientation, margins, font, size, colour), **header / body / footer** regions on a page-sized canvas with the margins drawn, a **block palette** (C4's blocks), a **rich-text** editor (the catalog's Lexical, already in `@kn/blocks`, with custom nodes for field, page number and condition; the tree is the stored format, never Lexical's JSON), a **field picker** (the root collection's fields, to-one paths through lookups, to-many relationships for a table's source; from collection metadata the admin reads, so a field hidden from them is not offered), a **table editor** (source, columns from the related collection's fields, sort, filter, footer rows from root fields), a **condition builder** (the list views' filter builder, spec p2/28, with `any` and `not` added), an **image picker** of `document-assets` with an upload that creates an asset (`kn.file-input`, spec p6/09 C18), and **history** (the config type's versions and revert). | yes | Craig's ask: page setup, header and footer, page numbers, rich text, merge fields from the collection and related collections, tables bound to related lists, images, conditional sections. Admin UI is metadata: the page is a view, the editor a block of the catalog. |
| C33 | **Live preview against a sample record.** The editor's preview pane picks a sample record of the template's collection (the record search of spec p2/32) and, 600 ms after the last edit, posts the working copy to `/document-previews` (→ Preview), one at a time: a newer preview stops the older one; it shows the page images, the save validator's errors at their blocks, the warnings, and each field's formatted text when the pointer hovers it. The canvas shows the layout's structure; the preview shows the exact pages, from the same renderer, fonts and limits as the PDF, so what the preview shows is what generation prints. | yes | Craig's ask: a live preview. Rendering in the browser would need a second Typst build, the fonts shipped to every editor and a second formatter, and could drift from the PDF. |

### Permissions, settings and events

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C34 | **Two permissions** in core's catalog (`setupGrade`, spec p4/01 C18; `delegationGrantable`, spec p5/01; `serviceGrantable`, spec p4/02): `GENERATE_DOCUMENTS` ("Generate PDF documents of records you can read"), category `Data & Reporting`, `setupGrade: false`, `delegationGrantable: true`, `serviceGrantable: false`, granted by core's package to every seeded `INTERNAL` profile; `DELETE_DOCUMENTS` ("Delete generated documents of records you can edit"), `setupGrade: false`, `delegationGrantable: false`, `serviceGrantable: false`, granted to `System Administrator` only. Neither widens access: C24 and the record's checks always apply. A template's `permission` the generator lacks makes the template unavailable (`422`, Generate step 3), as an unknown one. Templates and assets: read `VIEW_SETUP`, write `CUSTOMIZE_APPLICATION`; preview `CUSTOMIZE_APPLICATION`. | yes | Members generate from what they can read; deleting an issued document is an admin act an agent cannot take for a user; no service principal generates (C10). Reusing `CUSTOMIZE_APPLICATION` keeps document templates with mail templates. |
| C35 | **Settings** (`metadata/system/platform/setting-definitions.json`, namespace `documents` added to core's `settingNamespaces` in `metadata/system/package.json`; `P T t` is platform, tier and tenant, the tenant scope marked `at-most-inherited` so a tenant may only lower the inherited value): `documents.max-table-rows` (P T t; 1–5000; default 1000), `documents.max-pages` (P T t; 1–1000; default 100), `documents.max-pdf-bytes` (P T t; 1 048 576–52 428 800; default 10 485 760), `documents.max-data-bytes` (P T; 65 536–16 777 216; default 4 194 304), `documents.max-tenant-bytes` (C23; P T t, protected, not `at-most-inherited`: a tenant-scope write needs the platform-admin grant; 1–1 099 511 627 776; default 5 368 709 120), `documents.max-records-used` (P T; 1–20 000; default 5000; Generate step 7), `documents.generate.max-per-user-per-hour` (P T t; 1–10 000; default 120; requests only) , `documents.generate.max-per-tenant-per-hour` (P T t; 1–100 000; default 2000; requests) and `documents.generate.max-flow-per-tenant-per-hour` (P T t; 1–100 000; default 2000; flow steps), all counted at Generate step 8, `documents.generate.deadline-ms` (P; 5000–28 000; default 25 000; clamped to `service.shutdown.deadline-ms` less 2000 ms, never below 5000 ms, C38), `documents.max-request-bytes` (P; 65 536–8 388 608; default 4 194 304: the two POSTs' body cap, C38), `documents.viewer.max-pages` (P T t; 0–100; default 20), `documents.viewer.dpi` (P; 72–200; default 96), `documents.preview.max-pages` (P; 1–10; default 3), `documents.render.max-concurrent-per-tenant` and `documents.preview.max-concurrent-per-tenant` (P T; 1–16, clamped by the tenant's share of the process slots, C21; default 1), `documents.render.slot-wait-ms` (P; 0–5000; default 1000), `documents.assets.max-bytes` (P T; 1024–2 097 152; default 1 048 576), `documents.templates.max-blocks` (P T; 10–10 000; default 2000), `documents.templates.max-assets` (P T; 1–100; default 20), `documents.templates.max-asset-bytes` (P T; 1 048 576–33 554 432; default 8 388 608), `documents.audit.view-window-seconds` (P; 60–86 400; default 3600), `documents.retention.max-age-days` and `documents.retention.dry-run` (C28, guard settings); and C21's `wasm.render.*`. Each is read from the settings snapshot the request or step already holds; changes apply through `ConfigChanged` (rule 3). | yes | Rules 1 and 8. The per-user rate bounds what one member's script can fill the tenant's budget with. |
| C36 | **Audit events** in kn-protocol's catalog (`schemas/events/event-types.v1.yaml`, producers `["kn-core"]`, payload `audit-event.v1`), through core's outbox in the transaction of the change: `document.generated`, `document.downloaded`, `document.viewed` (C27) and `document.deleted`. Each has `target: {type: document, id, name: null}` (`document` added to `audit-event.v1`'s target enum) and `details` of ids and counts only: `{template, templateVersion, collection, record, pageCount, byteSize, via}` for `generated`, `{template, collection, record}` for `downloaded` and `viewed`, plus `reason` for `deleted`. Actor: the generator, reader or deleter (`system` for a cascade or retention). No event carries a value, the document's name or the file. | yes | A downloaded invoice is a disclosure worth an audit line, as kn-files audits its links (spec p6/04 → Events). The name is built from record values (`fileName`), so it never leaves the documents routes. |
| C37 | **`document.generated` is triggerable** (`triggerable: true` on its catalog entry, spec p3/09), with `readPermission: MANAGE_USERS`, as every triggerable audit entry has: a flow's author must hold it (spec p3/09 C2, C3), and the run gets the whole audit payload as `$.input`, `client.ip` and `client.userAgent` included (spec p3/09 D3). A flow author without `MANAGE_USERS` triggers on the record instead (a record trigger, then `document.generate` in the flow). A flow that needs more reads the document or the record as its run identity, through C24. | yes | The seam for mailing a document once notify can attach one (§4, Q3), and for updating a record's status after its PDF exists. The audit payload names the generator's address and agent, so it goes only to those who may read the audit log (spec p3/09 D3). |
| C38 | **Registry entries for every documents route** (kn-core `metadata/system/routes.json`, rule 7: edge routes come from the registry), each `auth: required` with `permission: API_ACCESS`, so no route admits a guest (the generic `core.api` row is `auth: guest`), each with no method list, as `core.api.admin` has none, so every method on a documents path resolves to an `auth: required` row and none falls to `core.api`: `core.documents.generate` (`/api/documents`, the exact path, which wins over the `**` row that also matches it), `core.documents` (`/api/documents/**`), `core.document-template-options` and `core.document-previews`; core answers `405` to a method a path does not serve. The two rows that carry the `POST`s get `timeouts.readMs` 30 000 and `maxBodyBytes` 8 388 608, `documents.max-request-bytes`' maximum (as `core.bulk-jobs.create` is set at its setting's maximum), while core enforces the setting's value, with matching `ROUTE_BODY_CAPS` entries in `kn-core/src/settings.rs` (`{path, setting: "documents.max-request-bytes", derive}`) in the same PR (a preview carries a working copy with no asset bytes). Core bounds a generation from the request's arrival by the smaller of `documents.generate.deadline-ms` (default 25 000, at most 28 000) and `service.shutdown.deadline-ms` less 2000 ms, under the route's 30 000 ms; every wait, the render's deadline, the reads' statement timeouts and step 9's lock and statement timeouts are clamped to the time left, and a sent `COMMIT` is never cancelled, so core never answers `504` for a document it stores (the edge can, when a commit outlasts the 2 s margin; → Generate), and at the default shutdown deadline a rolling deploy never cuts one. | no | Rule 7. The generic route's timeout (`edge.upstream.response-timeout-ms`, 120 000 ms) is longer than any generation needs; a total deadline below a route timeout keeps the client's view and the stored state the same. |
| C39 | **A spike sets the defaults before the build.** The implementer first builds the renderer and renders, in `core-wasm` under C21's defaults, an invoice of 1000 table rows over 100 pages with 20 viewer pages, and a one-page letter. It records the component's size, its compile time at startup, its initial memory, its table elements, tables, core instances and instance metadata bytes against the pool's per-instance maxima (C17), fuel per table row and per rasterized page, and wall time, in `kn-core/docs/documents.md`. The defaults of C21, C27 and C35 are then set from it in the same PR, each with the margin the record shows. | no | Spec p4/11 set its limits from spike c; a Typst, ICU4X and rasterizer component is likely several times the JS engine's 1.4 MB, so its numbers cannot be guessed. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Report PDF export (`GET /api/reports/{id}/export?format=pdf`) and `PdfTableWriter`'s fixed table | Reports went with kn-analytics (`analytics.reports` `drop`, Craig 2026-11-17). A PDF of a record's related list is a template's table (C4). | `REC:201-207`; 0 requests in 30 days |
| `${field}` merge fields, unknown names left in the text | Fields are typed tree nodes, checked at save (C4, C6). | `MFR:9-11`, `:35-37` |
| A raw Typst mode for advanced templates Later (Q2, decided 2026-11-24): a missing layout becomes a new block; raw Typst is revisited only if blocks keep falling short. The seam: a template `source` alternative compiled by the same guest under the same limits; C19's guarantee would then hold only for values, not for the author's code. | — |
| Mailing a document Later, its own slice (Q3, decided 2026-11-24), right after this one if a tenant asks for it. `kn-notify.send` v1–v3 take no attachments (closed schemas; spec p3/10 lists attachments as not supported). What is missing: a send version with `attachments: [{name, mediaType, content}]` and a size cap, mail building with attachments in kn-notify, and the email step resolving a document id to its bytes as the run's identity (C24's check) before the call. `document.generated` (C37) is the trigger. | `kn-protocol/schemas/ports/kn-notify.send.v3.schema.json` |
| Customer-facing quote acceptance and e-signature Later, each its own slice (Q3, decided 2026-11-24), when a tenant sells quotes online. Needs a public, signed, expiring link to a document and an acceptance record; nothing in this slice exposes a document outside the tenant. | — |
| Images from record fields or kn-files (product photos per line) | `files.media-fields` is `later`, and core has no read path to kn-files' bytes. Images are `document-assets` (C9). | spec p6/04 §4 |
| Tenant-uploaded fonts, CJK fonts | Font files are code here (C20). A tenant font is a `document-assets`-like config type of font files passed the same way; CJK is one more vendored family (about 16 MiB per weight). | — |
| A number assigned when a document is issued | `AUTO_NUMBER` is assigned at create (spec p2/27). Numbering on a status change belongs to record lifecycles (ROADMAP Phase 8). | — |
| Per-language variants of one template | One template per language (C14). The seam: `locale` in the natural key, as `message-templates` has. | — |
| DOCX, HTML or e-invoice (UBL, Factur-X) output; PDF/A | Only PDF is asked for. The output kind is a member of the render request (C18). | — |
| A dedicated MCP tool `generate_document` | `run_flow` serves agents now (C31). One kn-mcp tool over the route when an agent needs it. | — |
| Bulk generation as a job | A flow's `map` (C29) covers month-end runs up to `flows.map.max-items`. | — |
| Moving document bytes to the object store | Postgres holds documents of this size (C22); the tables are the seam. | — |
| A legal hold on issued documents or their records | Nothing holds records today (spec p3/04 → Not ported); a document follows its record (C28). The seam: a hold flag the record delete and C28's delete check. | spec p3/04 |
| Encrypted fields in documents | A PDF would be a durable plaintext copy of a value spec p2/21 opens in two places only (C6). | spec p2/21 R7 |

## 5. Open questions

Q1–Q3 are decided as recommended (Craig, 2026-11-24: "accept all three recommendations"). Every other call above is a design call.

- **Q1. When is it built: as Phase 6 slice 12, or in Phase 8?** No tenant due to move uses document
  generation today (the reference has none), so it holds no tenant's move either way.
  **Decided as recommended** (Craig, 2026-11-24): Phase 6 slice 12, built now, as 08 and 09 are. It
  originally waited in `notGated:` of `acceptance/gate/p6.yaml` until a tenant needed it at its move.
  **Amended 2026-12-30 (Craig):** include it in the `documents` group for the existing document and
  form capabilities, along with p6/17 and p6/18 part A (spec p6/11 C16).
- **Q2. A raw Typst mode for advanced templates?** It would let an admin write Typst directly for
  layouts the block tree cannot express, at the cost of an editor that is a code editor for those
  templates and of templates that are programs. **Decided as recommended** (Craig, 2026-11-24): not
  in this slice. A missing layout becomes a new block (rule 1: data before code); raw Typst is
  revisited only if blocks keep falling short (§4).
- **Q3. Mailing documents, and customer-facing quote acceptance or e-signature: now or later?**
  **Decided as recommended** (Craig, 2026-11-24): all three later, each its own slice (§4). Mailing
  (attachments in `kn-notify.send` and the email step) comes right after this slice if a tenant
  asks for it; its trigger, `document.generated`, is built here. Acceptance and e-signature wait
  until a tenant sells quotes online.

## 6. Test map

### Black-box (`acceptance/automation/tests/documents.spec.ts`, `forSlice('p6/12')`)

Shortened `D ›` for `P6.12 documents ›`.

| Rule | Test |
|---|---|
| C3, C7 | `D › templates › a template is a config item with versions` |
| C6 | `D › templates › an unknown path is refused at save at its pointer` |
| C5, C6 | `D › templates › a to-many path outside a table is refused` |
| C6 | `D › templates › an encrypted field cannot be merged` |
| C6 | `D › templates › an asset that does not exist is refused` |
| C9 | `D › templates › an asset must be PNG or JPEG by its bytes` |
| C34 | `D › templates › a member cannot write a template` |
| C30, C34 | `D › templates › template options list only templates the caller may use` |
| R1, R6, C10, C22 | `D › generate › generating from a record stores a PDF document` |
| R5, C26 | `D › generate › the file downloads as a PDF attachment with the document's name` |
| C22 | `D › generate › the record's documents list newest first and need both filters` |
| C16 | `D › generate › an idempotency key repeats the same document, and another use of it is 409` |
| R4, C10, C38 | `D › generate › a record the caller cannot read is 404, and anonymous is 401` |
| C3 | `D › generate › an inactive template or another collection's is 422` |
| C34 | `D › generate › a template whose permission the caller lacks is unavailable` |
| R2, C11 | `D › generate › a field hidden from the generator is 422 and nothing is stored` |
| R7, C35 | `D › generate › more table rows than the setting is 422 DOCUMENT_DATA_TOO_LARGE` |
| C21, C35 | `D › generate › more pages than the setting is 422 DOCUMENT_TOO_LARGE` |
| C23 | `D › generate › the tenant byte budget is 422 and a tenant admin cannot raise it` (the platform admin writes tenant A's value) |
| C35 | `D › generate › a user's generations per hour are limited` (a call under the limit is admitted, then one over it is `429`) |
| C19, R3 | `D › generate › values that look like markup render as text` (a `#pagebreak()` in a value leaves the page count unchanged) |
| C25 | `D › generate › generating writes no record history` |
| C33 | `D › preview › a preview renders an unsaved definition and stores nothing` |
| C12, C14 | `D › preview › values are formatted for the template's locale` |
| C14 | `D › preview › a datetime is shown in the template's time zone` |
| C12 | `D › preview › totals come from the record's rollup field` |
| R6, C5 | `D › preview › a related record's field is merged` |
| C34 | `D › preview › a member cannot preview` |
| C6, C33 | `D › preview › an unknown path in a definition is 400 at its pointer` |
| R2, C24 | `D › read › a reader who cannot see a field the document used gets 404 and an unlisted document` |
| C24 | `D › read › a reader who cannot read the related records gets 404` (a child row hidden by owner scope in a collection the reader may read) |
| — | `D › read › another tenant's document is 404` |
| C27 | `D › read › a viewer page is a PNG image, and a page past the kept ones is 404` |
| C22 | `D › read › a document cannot be changed` (`PATCH` is `403 DOCUMENT_IMMUTABLE`) |
| C28, C34 | `D › delete › delete needs DELETE_DOCUMENTS` (the member may edit the record) |
| C28 | `D › delete › deleting the record deletes its documents` |
| C29 | `D › flows › a flow step generates the document as the run's identity` |
| C29, C11 | `D › flows › a hidden field raises Document.FieldHidden in the run` |
| C29 | `D › flows › a template whose collection flows may not read is refused at save` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| R1 | `documents_render::tests::table_header_repeats_on_every_page` | kn-core (guest, native test target) |
| R3, C19 | `core_documents::shape::tests::control_characters_become_replacement_characters` | kn-core |
| C1, C38 | the route-table snapshot of kn-core; `kn_core::wiring::tests::documents_routes_are_required_with_their_timeout_and_cap` (the four `routes.json` rows, no method list, the three reserved names in the reserved-name snapshot, every method on every documents path resolving to an `auth: required` row, `HEAD` included, the `POST` rows' timeout and cap at the setting's maximum, and `ROUTE_BODY_CAPS` naming `documents.max-request-bytes`); `kn_core::documents::it::a_head_writes_no_audit_event` | kn-core |
| C2, C17 | `core_documents::engine::tests::{a_vendored_renderer_with_another_digest_refuses_to_start, the_vendored_renderer_passes_the_startup_check, a_render_before_the_compile_is_busy, the_vendored_renderer_compiles_and_renders}`, `core_wasm::render::tests::a_render_guest_over_the_pool_maxima_is_refused`; CI `Guards` and `Wasm renderer` (rebuild twice, compare) | kn-core, CI |
| C4 | `kn-protocol` schema vectors `schemas/documents/examples/{valid,invalid}/`; generated types compile in Rust and TypeScript | kn-protocol |
| C5, C6 | `core_documents::templates::tests::*` (each code and pointer; depth, size, asset count and bytes; a non-data root collection; the fields a template uses) | kn-core |
| C6 | `core_documents::templates::tests::{encrypted_fields_and_their_formulas_are_not_mergeable, input_bytes_over_the_render_input_are_too_complex}` (the template's own JSON counted); `kn_core::authz_it::document_config::{a_template_is_checked_at_save, deleting_a_used_field_is_refused}`; `kn_core::documents::it::a_field_made_encrypted_is_template_stale` | kn-core |
| C8 | `core_documents::tests::no_state_between_generations` (a template edit between two generations is seen by the second, on another replica's handle too) | kn-core |
| C9 | `core_documents::assets::tests::{png_and_jpeg_are_accepted, svg_is_refused, the_pixel_cap}`; `kn_core::authz_it::document_config::assets_are_sniffed_and_lists_leave_out_content` (the list, a sparse fieldset, the `_history` list, a used asset's delete) | kn-core |
| C10 | `kn_core::authz_it::documents::the_snapshot_is_the_get_decision` (owner scope, a row predicate, a hidden field, a delegated token whose install lacks the field grant, beside the record route's own answer); `::a_service_principal_is_refused`; `::encrypted_values_are_never_opened`; `::the_documents_origin_reads_includes_sorts_and_labels` | kn-core integration |
| C10, C29 | `kn_core::authz_it::documents::a_flow_generates_as_the_run_identity` (an inactive run-as user raises `Record.ActorUnavailable`); `core_authz::run_identity::only_the_record_tools_build_it` still passes | kn-core integration |
| C11 | `kn_core::authz_it::documents::a_hidden_to_one_target_is_record_hidden`, `::unreadable_to_many_rows_are_left_out` | kn-core integration |
| C12 | `documents_render::format::tests::*` (CLDR vectors: `en_US`, `nl_NL`, `de_DE`, `fr_FR`, `ja_JP` decimals, currencies with 0, 2 and 3 minor digits, dates, datetimes across a DST change, percent, booleans, each type's default format) | kn-core (guest, native test target) |
| C12 | `core_documents::shape::tests::rich_text_keeps_only_the_allow_list`, `::rich_text_links_keep_only_https_and_mailto` (`javascript:`, `file:`, `smb:`, `data:` keep their text only) | kn-core |
| C13 | `kn_core::documents::it::no_snapshot_is_stored_or_logged` (tables, outbox, logs, spans) | kn-core integration |
| C14 | `kn_core::documents::it::{generator_and_field_locale_sources, a_bad_locale_or_zone_falls_back_with_a_warning}`; `core_documents::shape::tests::{datetimes_become_local_with_their_offset_across_a_dst_change, the_bundled_database_is_used_never_the_host}` (the pinned `jiff-tzdb`, its IANA release stored) | kn-core |
| C15 | `core_documents::fields::tests::fields_used_cover_every_source` (each source of C15, the default name's display field included); `kn_core::authz_it::documents::a_renamed_field_stays_hidden` | kn-core |
| C16 | `kn_core::documents::it::a_concurrent_repeat_answers_the_winner`; `kn_core::authz_it::documents::a_replay_is_checked_as_a_read` | kn-core integration |
| C18 | `core_wasm::render::tests::{a_render_guest_with_any_import_fails_to_instantiate, the_renderer_lists_no_imports}`; `documents_render::world::tests::{no_file_outside_assets, a_package_import_is_an_error, today_is_the_request_now}`; `::same_request_same_bytes` (a DST vector included); `::errors_carry_no_text`; CI `Wasm renderer` fails on any import | kn-core, CI |
| C19 | `documents_render::compile::tests::no_input_text_reaches_source` (property test: arbitrary text and values; the generated source contains none of them) and `::markup_in_values_renders_as_text` | kn-core |
| C20 | `core_documents::fonts::tests::every_font_matches_its_digest`; `documents_render::tests::missing_glyphs_are_counted` | kn-core |
| C21 | `kn_core::extensions::tests::render_settings_match_their_caps`; `core_wasm::render::tests::{render_settings_are_clamped_by_their_caps, renders_never_draw_on_the_write_shares, renders_run_on_their_own_threads, admission_takes_the_whole_memory, one_tenant_cannot_hold_every_slot_and_previews_have_their_own, a_dropped_render_frees_its_slot_within_a_tick, every_limit_ends_a_render_with_its_failure}`; `core_wasm::tests::bootstrap_values_out_of_range_refuse_to_start` (one render or preview slot); `kn_core::documents::it::one_tenant_cannot_hold_every_render_slot` (generations and previews, through the routes); `kn_core::documents::it::{fuel, memory, deadline, stack}_is_render_limit`; `::every_render_outcome_has_its_code`; `::input_size_is_checked_before_assets_load`; `::a_tenant_over_its_slots_gets_busy`; `::a_large_page_is_rasterized_within_the_pixel_bound` | kn-core |
| C22, C23 | `kn_core::documents::it::bytes_and_row_commit_together` (a failure at step 9 leaves nothing); `::usage_rises_and_falls` | kn-core integration |
| C24 | `kn_core::authz_it::documents::{a_reader_needs_every_field_used, a_reader_needs_every_record_used, a_missing_field_fails_closed, missing_and_unreadable_answer_the_same, a_deleted_hidden_line_still_hides_the_document_from_a_scoped_reader, an_unrestricted_reader_still_reads_it, a_delegated_or_read_through_reader_is_not_unrestricted, a_deleted_used_collection_hides_only_its_documents}`; `::the_list_filters_before_paging` (each of the three checks, page after page; a document of 5000 records used; a deleted hidden line); `::one_predicate_for_every_route` | kn-core integration |
| C25 | `kn_core::documents::it::generation_writes_no_record_event` | kn-core integration |
| C27 | `kn_core::documents::it::page_reads_are_audited_once_per_window` (two replicas share the window) | kn-core integration |
| C28 | `kn_core::documents::it::{a_record_delete_deletes_its_documents, a_master_detail_cascade_deletes_its_documents, a_collection_delete_deletes_its_documents}` (rows gone, usage lowered, `document.deleted` with its reason); `::a_document_with_a_missing_field_or_record_can_be_deleted`; `::views_go_with_their_document_and_user`; `::delete_needs_update_of_the_record` (`DELETE_DOCUMENTS` held, no update: `403`); `core_documents::retention::tests::*` (dry run, batches); `core_settings::seed::tests::documents_retention_settings_are_guard_settings` | kn-core |
| C29 | `core_flows::tools::tests::document_generate_row_is_valid`; `kn_core::documents::it::a_retried_step_makes_one_document`; `::a_map_over_more_than_the_hourly_rate_runs`; `::a_map_at_default_concurrency_completes` (through `Document.Busy` retries); `::waiting_steps_hold_no_job_worker`; `::flow_generations_spend_admission`; `::a_refused_admission_does_not_spend_the_rate`; `::flow_steps_cannot_spend_the_request_bound`; `kn_core::flows_it::document_generate_checks_flow_access_at_run` (a literal template edited after the flow's save, and a collection lowered to `none` after it); `core_authz::run_identity::only_the_record_tools_build_it` unchanged | kn-core |
| C30 | kn-shell unit tests `documents.test.tsx`: `generate_shows_only_with_options`, `generate_sends_one_key_per_click`, `download_fetches_with_the_client`, `delete_shows_only_with_the_permission` | kn-shell |
| C31 | `acceptance/metadata-contract` `config-types.spec.ts › the types are the config-kind tenant system collections` lists both types | acceptance |
| C32, C33 | kn-shell unit tests `document-template-editor.test.tsx`: `round_trips_every_block`, `offers_only_readable_fields`, `previews_after_600_ms`, `a_newer_preview_replaces_the_older`, `shows_errors_at_their_blocks` | kn-shell |
| C33 | `kn_core::documents::it::a_newer_preview_stops_the_older` | kn-core integration |
| C34 | `kn_core::wiring::tests::documents_permissions_are_not_service_grantable`; `kn_core::authz_it::document_config::a_member_cannot_write_a_template` | kn-core |
| C35 | `kn_core::documents::it::tenant_values_are_at_most_inherited` (each `P T t` key of C35 but `documents.max-tenant-bytes`: `documents.max-table-rows`, `max-pages`, `max-pdf-bytes`, `generate.max-per-user-per-hour`, `generate.max-per-tenant-per-hour`, `generate.max-flow-per-tenant-per-hour`, `viewer.max-pages`); `core_settings::seed::tests::documents_settings_definitions` (every key's scopes, range, default and flags); `::a_user_over_the_hourly_rate_is_limited`; `::failed_renders_count_toward_the_rate`; `::a_busy_answer_does_not_spend_the_rate`; `::a_refused_request_does_not_spend_the_rate`; `::flow_rows_do_not_count_toward_the_user_rate`; `::concurrent_requests_cannot_pass_the_rate_together` (two users, the tenant bound); `::retry_after_counts_the_rows_over_the_limit`; `::attempt_rows_older_than_an_hour_are_removed`; `::max_tenant_bytes_is_protected_and_not_at_most_inherited` | kn-core integration |
| C36, C37 | `kn_core::documents::it::each_change_writes_its_audit_event_with_ids_and_counts_only`; `::generated_triggers_a_flow_with_no_value_in_its_input`; `kn_core::flows_it::a_document_generated_trigger_needs_manage_users` | kn-core integration |
| C38 | `kn_core::documents::it::a_generation_past_its_deadline_stores_nothing`; `::the_snapshot_read_keeps_the_smaller_timeout`; `::a_deadline_at_commit_never_answers_504_for_a_stored_document`; `::the_deadline_counts_from_arrival_and_the_shutdown_deadline` (a 3000 ms shutdown deadline keeps the 5000 ms floor and warns) | kn-core integration |
| C39 | the spike's record in `kn-core/docs/documents.md`, reviewed with the build PR | kn-core |
| N1 (round 2) | `kn_core::documents::it::a_gated_template_answers_as_an_unknown_one` | kn-core integration |
| rule 4 | `kn_core::documents::it::rows_are_tenant_scoped` (RLS: another tenant's `TenantTx` sees none) | kn-core integration |
| rule 5 | `kn_core::documents::it::no_value_or_file_in_any_log_or_span` | kn-core integration |

Every rule from §2 and every change from §3 has a test above.

## 7. Contracts touched

- kn-core `metadata/system/collections/document-templates.json`, `document-assets.json` (new, both
  `fieldGrants: false`; `document-assets` with `listOmit: ["content"]`, a new collection flag in
  core-metadata), and core's package records: `permissions` (C34), `profile-system-permissions`,
  `flow-tools` (C29), `job-types` and `scheduled-jobs` (C28's retention), `components` (C30, C32),
  the seeded edit view; `event-types` (C36, C37: four `document.*` entries, `document.generated`
  triggerable with `readPermission: MANAGE_USERS`) and the generated `kn-protocol/schemas/events/event-types.v1.yaml`;
  `package.json`'s `settingNamespaces` gains `documents`.
- kn-core `metadata/system/routes.json`: C38's four rows; `kn-core/src/settings.rs`: the two
  `ROUTE_BODY_CAPS` entries naming `documents.max-request-bytes`.
- kn-core `crates/core-wasm`: the render entry point `Sandbox::render` with its abort-on-drop
  guard, its empty linker, its guest runtime, the pool sized for the render and preview slots, the
  render admission and the per-tenant share, the `RenderSettings` limits and the `caps::RENDER_*`
  constants (C18, C21). The bootstrap values `KN_RENDER_SLOTS`, `KN_PREVIEW_SLOTS` and
  `KN_RENDER_MEMORY_MIB` are declared in `kn-core/src/config.rs` beside `KN_WASM_*`, in kn's
  all-in-one bootstrap declaration, and in `kn-core/docs/runbooks/wasm.md`.
- kn-core `crates/core-api/src/records.rs`: `Origin::Documents` and the `Http` branches it takes
  (C10).
- kn-core `src/record_tools.rs`: the run-identity helper the documents tool calls (C29).
- kn-core's migrations: the tables of → The document, with `document_record` keyed for C24's
  list query, `document_attempt` with its two indexes (Generate step 8), and `document_view` cascading
  from its document and cleared when its user is anonymized.
- The stack scripts that write platform settings through core's settings API: `acceptance/gate/fixtures.sh`
  (`put_setting documents.generate.max-per-user-per-hour 10000`, `put_setting
  documents.generate.max-per-tenant-per-hour 100000`, `put_setting
  documents.generate.max-flow-per-tenant-per-hour 100000`) and `scripts/stack-origin.sh` (the same
  three through `write_setting`), so a suite rerun within the hour, in the gate or locally, never
  meets the defaults; the rate case lowers tenant A's value for its own duration. No compose file
  writes a setting.
- Root `Cargo.toml`: `exclude` gains `kn-core/crates/documents-render` (C17); `.github/workflows/ci.yml`:
  the `Wasm renderer` job builds the renderer twice and fails on any import, and `Guards` checks its
  vendored digest (C17, C18).
- `kn-protocol/schemas/documents/document-template.v1.schema.json` (new, C4) with
  `examples/{valid,invalid}/`.
- `kn-protocol/schemas/config/types/document-templates.v1.schema.json` and
  `document-assets.v1.schema.json` (generated from the collections, spec p2/08; the template's
  `header`, `body` and `footer` reference C4's schema).
- `kn-protocol/schemas/flows/tools/document.generate.v1.schema.json`: the tool's input and output
  (C29), as the record tools' (spec p3/06 §7).
- `kn-protocol/wit/kn-render/` (new): the world `kn:render/renderer`, its request, output and
  closed error records (C18).
- `kn-protocol/openapi/core/documents.yaml` (new): the routes, the `documents`, `document-pages`,
  `document-template-options` and `document-previews` resources, every error code.
- `kn-protocol/errors.yaml`: `DOCUMENT_TEMPLATE_UNAVAILABLE`, `DOCUMENT_TEMPLATE_STALE`,
  `DOCUMENT_FIELD_HIDDEN`, `DOCUMENT_RECORD_HIDDEN`, `DOCUMENT_DATA_TOO_LARGE`,
  `DOCUMENT_TOO_LARGE`, `DOCUMENT_RENDER_FAILED`, `DOCUMENT_RENDER_LIMIT`, `DOCUMENT_RENDER_BUSY`
  (`503`), `DOCUMENT_GENERATION_TIMEOUT` (`504`), `DOCUMENT_RATE_LIMITED` (`429`),
  `DOCUMENT_IMMUTABLE` (`403`), `DOCUMENTS_STORAGE_FULL`, `IDEMPOTENCY_KEY_REUSED`; field codes
  `documentPathUnknown`, `documentPathNotAllowed`, `documentFieldNotMergeable`,
  `documentFormatInvalid`, `documentConditionInvalid`, `documentTooComplex`,
  `documentCollectionNotAllowed`, `documentAssetType`, `documentAssetTooLarge`.
- `kn-protocol/schemas/events/audit-event.v1.schema.json`: the target enum gains `document`.
- kn-core `metadata/system/platform/setting-definitions.json`: C35's `documents.*` (with
  `documents.max-request-bytes`, and `documents.max-tenant-bytes` at tenant scope, protected) and
  C21's `wasm.render.*`.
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

`kn-core/crates/core-wasm/` and `core-wasm/engine/` (C17, C18, C21), `kn-core/crates/core-authz/`
(C10, C24), `kn-core/crates/core-api/src/records.rs` (`Origin::Documents`, C10),
`kn-core/crates/kn-core/src/record_tools/` (the flow tool, C29),
`kn-core/crates/kn-core/src/record_tools.rs` (the identity helper, C29),
`kn-core/metadata/system/routes.json` (new to the list in the build PR: C38's rows are what keeps a
guest off the documents routes, so a method list or `auth: guest` there needs Craig's review),
`kn-core/metadata/system/records/permissions.json` and `profile-system-permissions.json` (C34) and
`kn-core/metadata/system/platform/setting-definitions.json` (C35) are already listed. The
`documents-render/` entry covers its `BUILD.md` and build script.

## 8. Docs to update

- `kn-core/CLAUDE.md` and a new `kn-core/docs/documents.md`: the crates, the tables, the renderer
  and its rebuild (`documents-render/BUILD.md`, as `kn-js-engine`'s), the fonts and their licence.
- `kn-core/docs/config-types.md`: the two config types.
- `.claude/docs/ci.md`: the `Wasm renderer` job (the renderer's two builds and its import check) and
  the `Guards` step (its vendored digest).
- `kn-core/.claude/docs/wasm.md` and `kn-core/docs/runbooks/wasm.md`: the render entry point, its
  pool share, threads, admission, per-tenant share, abort and caps beside the write hooks', and the
  three bootstrap values.
- `kn-shell/CLAUDE.md`: the two blocks.
- `acceptance/automation/README.md`: the case file, its inventory rows, and the rate values that
  `fixtures.sh` and `stack-origin.sh` seed for the cases.
- `.claude/docs/stacks.md`: the three rate values the two scripts seed.
- `inventory/features.yaml`: `documents.pdf-rendering` reworded and `change`; `documents.templates`,
  `documents.template-editor` and `documents.generation` added, `target.phase: 6` and `decisionSource: reviewed` (Q1),
  each `planned: slice p6/12`; `documents.mailing`, `documents.quote-acceptance` and
  `documents.e-signature` added as `later` (Q3).
- `ROADMAP.md`: the document templates row, the module table's `kn-documents` row, the PDFBox row
  and the library picks say documents are core, a block tree compiled to Typst in the wasm sandbox.
- `specs/p6/README.md`: slice 12's rows; this status line.

## 9. Review dispositions

The reviewer bot reviewed commit `958dde698` on kelta-io/kn-dev#827 (its comment there). Every
finding is accepted except N12; the answers are in the rows named.

| Finding | Disposition |
|---|---|
| B1 renderer needs core-wasm features that do not exist | Accepted. C18: a new entry point `Sandbox::render` with an empty linker, a zero-import assertion at startup and in CI, `BUILD.md` on clock and randomness; C21: `RenderSettings`, `caps::RENDER_*`, memory at most 512 MiB; §7. |
| B2 renders draw on the write hooks' shares | Accepted. C21: renders never use the write shares; process render slots and a render memory budget as bootstrap values, memory taken whole at admission, per-tenant render and preview slots, a mid-call refusal answers `503`; host memory per slot stated. |
| B3 the reader check ignores row access on related records | Accepted. C24 (3): records used are stored and checked per collection in the reader's read scope; Terms; §6 black-box and internal tests. |
| B4 encrypted fields | Accepted. C6 refuses encrypted fields and formulas or rollups over them; C10 reads without field keys; Generate step 3 answers `DOCUMENT_TEMPLATE_STALE`; §4; §6. |
| B5 `document.generated` leaks values and its delivery check does not exist | Accepted. C36: one catalog entry per name, `audit-event.v1` payload with ids and counts only, target `document`; C37: triggerable with `readPermission: GENERATE_DOCUMENTS`, no payload of its own. |
| B6 the routes name the wrong file | Accepted. C38: kn-core `routes.json` entries with `timeouts.readMs` and `auth: required`, `ROUTE_BODY_CAPS`, a total generation deadline under the route timeout; C30 sends a key per click; kn-edge dropped from the repos and README row 12. |
| B7 rich text is raw HTML | Accepted. C12: an inert parser into the allow-listed tree, links `https:` and `mailto:` only, bounded; §6. |
| S1 a replay skips the checks | Accepted. Generate step 5 runs after the record checks and applies C24 to a hit. |
| S2 fields used under-specified and stored by name | Accepted. C15 lists every source and stores field ids; C24 fails a missing field closed; C28 lets such a document be deleted. |
| S3 a hidden to-one target renders blank | Accepted. C11 and step 7: `422 DOCUMENT_RECORD_HIDDEN`; to-many rows only are left out silently. |
| S4 guests, service principals, connected apps | Accepted. Routes and C38: `auth: required`; C10: users only; C34: `serviceGrantable: false`. |
| S5 delegated callers two-sided | Accepted. C10 and step 2. |
| S6 nothing limits one user | Accepted. Step 6 and C35: `documents.generate.max-per-user-per-hour`; Preview and C21: preview slots apart from generation, one preview per user, a newer one stops the older, a gone client stops its own. |
| S7 render outcomes without an answer | Accepted. Step 8 maps every outcome with a closed `meta.reason`; C18: a closed WIT error with no text; C6: asset count and bytes bounded; input size checked before assets load. |
| S8 defaults without a measurement | Accepted. C39: a spike first; C17: compiled at startup. |
| S9 `PATCH` must be `403` | Accepted. Routes: `403 DOCUMENT_IMMUTABLE`; the case changed. |
| S10 the legal-hold claim is false; retention settings unguarded | Accepted. C28 drops the claim and makes both settings guard settings; §4 lists a hold. |
| S11 page images unaudited | Accepted. C27 and C36: `document.viewed`, once per reader and document per window. |
| S12 the flow tool and the run identity scan | Accepted. C29: the tool lives in `record_tools/documents.rs`; `Record.ActorUnavailable` in its errors. |
| S13 the case file's cleanup leaks | Accepted. The cases delete in dependency order (config items with `If-Match`, the rollup field, then child before parent) and assert each status. |
| S14 cases that pass broken or fail correct | Accepted. Delete case on a collection the member may edit; markup case asserts the page count; `/file` asked with `Accept: application/pdf`; options case grants reads first and the spec defines "may use"; C12 defines default formats; the flow case polls first; `documents.max-tenant-bytes` has a range; record-delete internal tests added. |
| S15 §6 does not cover every rule | Accepted. C19 handles control characters; the cases gain a lookup `customer.name`; §6 adds tests for R1, R3, R6, C2, C9, C14, C25, C29's flow access, C31 and C35. |
| N1 `fieldGrants: false` | Accepted (→ The template, C9). |
| N2 key pattern and module prefix | Accepted (→ The template). |
| N3 pointer forms | Accepted (→ Routes, Pointers). |
| N4 the lock key and its lifetime | Accepted (step 9). |
| N5 `meta.replayed` | Accepted: top-level `meta` (step 5). |
| N6 retrier form | Accepted (C29). |
| N7 `ETag` on `no-store` | Accepted: dropped (C26). |
| N8 asset pixel cap | Accepted: 4096 × 4096 (C9). |
| N9 pixels per rasterized page | Accepted: 16 megapixels (C21). |
| N10 asset lists carry content | Accepted: `listOmit` (C9, §7). |
| N11 theme mode | Accepted: the light map (→ The template). |
| N12 `documents.pdf-rendering` keeps `status: complete` | Not changed: `status` is today's Kelta's state from its `status.md` (inventory README), and today's report PDF export is complete; `planned: slice p6/12` records the plan. |
| N13 `settingNamespaces` | Accepted (C35, §7). |
| N14 workspace and `unsafe` | Accepted (C17, §7, Security paths). |
| N15 no embedded fonts, no plugin path | Accepted (C17). |
| N16 the list's answers and paging | Accepted (→ Routes). |
| N17 Preview's check order | Accepted (→ Preview). |
| N18 the stale check's metadata | Accepted (step 3). |
| N19 rows counted before `where` | Accepted (step 7). |
| N20 `sha256` in run state | Accepted: dropped from the tool's output (C29). |
| N21 slot wait against the share's clamp | Accepted: renders have their own admission, and `documents.render.slot-wait-ms` is at most 5000 (C21, C35). |
| N22 root collection kind | Accepted: data collections only (→ The template, C6). |

### Round 2

The reviewer bot reviewed commit `3b25afc0f` on kelta-io/kn-dev#835: 40 of round 1's 44 findings
held, and B3's case, S12's claim and one bullet of S14 were reopened (S4–S6 below). Every round-2
finding is accepted.

| Finding | Disposition |
|---|---|
| B1 `document.generated` sends address and agent to flow writers | Accepted. C37: `readPermission: MANAGE_USERS`, as every triggerable audit entry; a flow author without it triggers on the record. §6: `a_document_generated_trigger_needs_manage_users`. |
| B2 one tenant can hold every render slot | Accepted. C21: previews have their own process slots (`KN_PREVIEW_SLOTS`); one tenant holds at most half of each kind, and the per-tenant settings are clamped by that share; §6: `one_tenant_cannot_hold_every_render_slot`. |
| S1 renders share the pool and the threads | Accepted. C21: the pool is sized for writes plus renders, the write `Shares` keep `KN_WASM_POOL_SLOTS`, renders run on their own guest runtime. |
| S2 a dropped render keeps running | Accepted. C21: an abort-on-drop guard; slots and memory come back within a tick; Generate, Preview and C29 say each stop drops the future. |
| S3 a template edited after a flow's save | Accepted. C29: flow access is checked on every run; the save check stays as an early error. |
| S4 (B3's case) the related-records case passes without check (3) | Accepted. The case grants read on the child collection and hides one child row by owner scope. |
| S5 (S12) the run-identity scan | Accepted. C29: the tool gets its identity through a helper in `record_tools.rs`; the scan's paths stay unchanged. |
| S6 (S14) the byte budget has no tenant scope | Accepted. C23, C35: `P T t`, protected, as `files.max-tenant-bytes`; the case has the platform admin write tenant A's value and asserts each cleanup. |
| S7 a deleted line hides every earlier document | Accepted. C24: a record used that no longer exists does not block check (3). |
| S8 the rate breaks month-end flows; failed renders are free | Accepted. Step 6 counts generations that reach the render, stored or not, and applies to requests only; C29 says what bounds a flow. |
| S9 the default name's field is not in fields used | Accepted. C15 adds the root collection's display field when `fileName` is absent. |
| S10 the deadline outlives shutdown and the request deadline | Accepted. C35: 5000–28 000, default 25 000; step 7's statement timeout is the smaller; C38's route timeout is 30 000. |
| S11 `ROUTE_BODY_CAPS` needs a setting; one row cannot time only the POSTs | Accepted. C35: `documents.max-request-bytes`; C38: four rows, one per method set. |
| S12 the renderer has no time-zone database | Accepted. C14: the host converts with the pinned `jiff-tzdb`; C17 stores its version; C18 passes local values. |
| S13 the pool's per-instance maxima | Accepted. C17 instantiates at startup against them; C39 records them. |
| S14 a template that saves can fail every generation on input size | Accepted. C6: `documentTooComplex` with `meta.reason: inputBytes`. |
| S15 the list both filters before paging and batches per page | Accepted. C24: all three checks are predicates of one query. |
| N1 `403` tells gated templates from unknown ones | Accepted: step 3 answers `422 DOCUMENT_TEMPLATE_UNAVAILABLE` for a permission not held; C34; the case renamed. |
| N2 a retry after deactivation | Accepted: step 3 says so. |
| N3 no tie-breaker | Accepted: `createdAt`, then `id`, descending. |
| N4 where the view window lives | Accepted: a `document_view` row (C27). |
| N5 records used outside the budget | Accepted: 64 bytes per record used count (C23, step 9). |
| N6 §7's bootstrap declarations | Accepted: `config.rs`, kn's bootstrap, the runbook; `KN_RENDER_MEMORY_MIB` has a range (C21). |
| N7 which `Http` branches `Origin::Documents` takes | Accepted (C10). |
| N8 C28's `403` has no test | Accepted: `delete_needs_update_of_the_record`. |
| N9 the step timeouts | Accepted: `maxTimeoutSeconds` 30, above the 28 s deadline (C29). |
| N10 asset history lists | Accepted (C9). |
| N11 the rate case never shows an admitted call | Accepted: the member, under the default, gets `201`, then `429` at a limit of 1. |

### Round 3

The reviewer bot reviewed commit `13010066e` on kelta-io/kn-dev#836: 27 of round 2's 28 findings
held, and B2 was reopened at the defaults (S1 below). Every round-3 finding is accepted.

| Finding | Disposition |
|---|---|
| B1 a deleted line's values become readable to every reader | Accepted. C24: a missing record used passes check (3) only for a reader whose read on its collection is unrestricted; "or moved" dropped; C28's delete exception covers a missing record; §6's two tests. |
| S1 (round-2 B2) one tenant holds every preview slot at the defaults | Accepted. C21: `KN_RENDER_SLOTS` 2–8 and `KN_PREVIEW_SLOTS` 2–4 (default 2); a value of 1 refuses the start; the share applies always. |
| S2 a month-end map fails at the defaults | Accepted. C29, step 8: a flow step waits for its slot up to its remaining deadline, behind waiting requests. |
| S3 flow generations have no bound or admission | Accepted. C29: one unit of the tenant's admission per call; `documents.generate.max-per-tenant-per-hour` counts flow steps (C35). |
| S4 the rate's mechanism and counting point | Accepted. Step 8: a `document_attempt` row inserted and counted in one statement under the user's lock, after render admission; busy and early refusals spend nothing. |
| S5 the deadline misses steps 1–3 and can fire during commit | Accepted. The deadline starts at arrival, is clamped by the shutdown deadline, step 9 has lock and statement timeouts, and a sent `COMMIT` is never cancelled. |
| S6 unlisted methods fall to `core.api`; the cap is under its setting | Accepted. C38: no method lists; the exact `/api/documents` row; `maxBodyBytes` at the setting's maximum; `HEAD` writes no audit event. |
| S7 `max-tenant-bytes` and `at-most-inherited` | Accepted. C23, C35: protected and not `at-most-inherited`; the protected check runs first. |
| S8 reruns exhaust the admin's rate | Accepted. §7: the test stacks seed high platform rate values; the README notes it. |
| N1 stale step numbers | Accepted (C13, C22, C23, C31). |
| N2 the bundled database | Accepted (C14, C17). |
| N3 the template's own JSON | Accepted (C6). |
| N4 name the helper | Accepted (C29). |
| N5 `document_view` cleanup | Accepted (C27, §7). |
| N6 the budget case's stray value | Accepted: the case removes a value a broken build accepted. |
| N7 how the list query is built | Accepted: C24 describes both parts; `documents.max-records-used` (C35, step 7). |

### Round 4

The reviewer bot reviewed commit `03d211970` on kelta-io/kn-dev#836: 14 of round 3's 16 findings
held, and B1 and S8 were reopened (B1 and S1 below). Every round-4 finding is accepted.

| Finding | Disposition |
|---|---|
| B1 (round-3 B1) the list query lets a missing record pass | Accepted. C24: an anti-join for every restricted collection, so a missing record fails; one predicate for every route; §6. |
| B2 `document_attempt` is never pruned | Accepted. Step 8 deletes the user's and the tenant's rows older than an hour in the rate transaction; two indexes; §6. |
| S1 (round-3 S8) compose files cannot seed a setting | Accepted. §7: `fixtures.sh` `put_setting` and `stack-origin.sh` `write_setting`; §8 adds `stacks.md`; the README row names the scripts. |
| S2 "unrestricted" misses other row conditions | Accepted. C24: no row condition of any kind in the `ReadScope`, both sides for a delegated caller; portal users under `PORTAL` never. |
| S3 refused rows, flow rows, the tenant race, `Retry-After` | Accepted. Step 8: insert only under every limit; `via`; user lock then tenant lock; `Retry-After` from the `(count − limit + 1)`-th row. |
| S4 a flow step spends the rate before admission, holding the slot | Accepted. Step 8, C29: admission first, before the slot wait; the rates last before the guest; lock wait bounded. |
| S5 waiting steps hold job workers | Accepted. C29: no wait beyond `slot-wait-ms`; `Document.Busy` with `retry_after`; a default retry sized for a month-end map. |
| S6 one member spends the tenant bound | Accepted. C29, C35: flow steps have their own tenant bound, `documents.generate.max-flow-per-tenant-per-hour`. |
| S7 small shutdown deadlines | Accepted. A 5000 ms floor and a startup and `ConfigChanged` warning (Generate, C35). |
| S8 the edge's `504` | Accepted. Generate and C38: core never answers `504` for a stored document; the edge can; the client finds it by its key or in the list. |
| S9 reserved collection names | Accepted. Routes names the three, the migrate check and the operator's rename; §6's snapshot. |
| S10 a deleted used collection | Accepted. C24: fails (3) closed for its documents only. |
| N1 four rows, seven paths | Accepted (Routes). |
| N2 the at-most-inherited keys | Accepted (§6). |
| N3 users are never deleted | Accepted (C27, §7). |
| N4 `routes.json` as a security path | Accepted (§7 → Security paths). |
| N5 two statements | Accepted (step 8). |
| N6 which reason wins | Accepted (step 7). |
| N7 the budget case's cleanup | Accepted: the case restores an earlier value, and its poll waits for the code. |

## 10. Build notes

The implementer's record of what the build found and changed, by PR. Each note says which rule it
changes; the rule's text above is changed in the PR that implements the note.

### B1: the renderer (`kn-core/crates/documents-render/`, `core-documents`)

- **The spike (C39)** is recorded in `kn-core/docs/documents.md` → Spike. C39's invoice (1000 rows
  over 97 pages, 20 viewer pages at 96 dpi) spends 40.8 G of fuel and peaks at 201 MiB; one page
  image costs about 1.14 G. The component is 38.4 MB and fits the pool's per-instance maxima as
  they are.
- **Defaults set from it** (land with the render entry point, B2): `wasm.render.fuel` default
  80 G, cap 200 G; `wasm.render.memory-mib` default 384, cap 512; `KN_RENDER_MEMORY_MIB` default
  2048; `wasm.render.deadline-ms` and `documents.viewer.max-pages` unchanged.
- **C17, the compile.** A serial compile (kn-core compiles without parallelism) takes 28.7 s here.
  Compiling before ready would slow every rollout by half a minute and stall the one-thread compile
  pool. B2 changes C17: the renderer is checked (digest, imports, pool maxima) at startup, compiled
  lazily with single flight and warmed in the background once ready; a render before the compile
  ends answers `503 DOCUMENT_RENDER_BUSY` with `Retry-After`. The test
  `the_renderer_compiles_at_startup` becomes `a_render_before_the_compile_is_busy`.
- **C17, plugins.** `typst-library` 0.15.1 depends on `wasmi` unconditionally; there is no feature
  to turn off. It stays in the build, unreachable: the `World` serves only sniffed PNG and JPEG
  assets, so no `.wasm` file exists to load, and the compiler never writes `plugin`
  (`BUILD.md` → What the component imports). Removing it would need a Typst fork.
- **C17, the CI job** is `Wasm renderer` (affected job `renderer`): two builds compared, the
  committed digest, clippy, the guest's and the component's tests, and `cargo deny` with the
  renderer's own `deny.toml` (Typst's graph has advisories the root's policy refuses; each ignore
  carries its reason). `Guards` checks the vendored copy equals the committed digest.
- **C18.** The component's type exports appear as `(type (eq …))` imports in its encoding; they
  carry no capability. The build tool and kn-core count only instance and function imports.
- **render-values.v1.** A picklist value carries `codes` (the stored values) beside its labels, so
  a condition compares codes, never translated labels.
- **The WIT** says what kn-core resolves before a render: colour tokens to the theme's light
  `#rrggbb`, `style.color` to the theme's `fg` when absent (a default `text` is no token), and a
  default `fileName` (the template's label and the record's display value). A PDF's `values` are
  the formatted `fileName` texts; a preview's the placed field texts.
- **Rounding** (C14, the formatter): a value shown with fewer digits is rounded half away from zero.

### B2: the render entry point (`core-wasm` `render`, `core-documents`, kn-core wiring)

- **C17's compile moved** as B1's note said: `core_documents::engine::startup_check` is the
  startup task `document renderer check` (digest, shape, no import, about 1 s); `Renderers::warm`
  is the background task `document renderer warm-up`. A test service does not warm (a `Wiring`
  seam, `warm_renderer`), so kn-core's tests do not each spend a minute compiling. Nor does it run
  the shape check (`check_renderer`): validating the 38 MB component was half the CPU of every test
  that starts a service. `the_vendored_renderer_passes_the_startup_check` runs the check on the same
  bytes, and `kn`'s process tests run it as `serve` does. The digest is checked in both.
- **C18's check** is `core_wasm::render::check`: the pool's per-component maxima and no import,
  with no static code caps (a first-party guest; the renderer's 30 MB of code is over the module
  caps). `the_renderer_compiles_at_startup` and `a_renderer_over_the_pool_maxima_refuses_to_start`
  are the C2/C17 row's tests now.
- **C21's settings** are read by `core_documents::settings` (not core-modules' `wasm_settings`:
  they are no module's), defaults from C39. The core-wasm tests run a render probe guest
  (`crates/core-wasm/tests/render-guest`) instead of the 38 MB renderer; one core-documents test
  compiles and renders the vendored renderer in kn-core's engine.

### C1: the config types (`document-templates`, `document-assets`, settings, permissions, events)

- **The validator's modules** are `core_documents::templates` (C5, C6) and
  `core_documents::assets` (C9), not `validate`; the test map names them.
- **C6, fields in the dependency graph.** A template path crosses relationships, so a field it
  uses is no single `x-kn-ref` edge. The build adds a delete guard on `fields`
  (`document-template-field`): deleting a field a template's path, condition, sort or source
  names answers `409 IN_USE` naming the template. A config plan does not order such a delete
  after the template's change; its apply meets the same guard. Assets, the template's
  `collection`, `permission` and `theme` are `x-kn-ref` edges of the schema (restrict).
- **C3, the root collection** is one of the tenant's own collections (`kind: data`); a system
  collection, `users` included, is `400 documentCollectionNotAllowed`.
- **C6, lookups.** A path that ends at a `LOOKUP` or `MASTER_DETAIL` field is
  `documentPathNotAllowed` as a `field` inline, in rich text, a `sort` or a setting source (it
  has no text of its own; name a field of the target), and allowed in a condition (`empty`,
  `notEmpty`, `eq`).
- **C9, `listOmit`.** `CollectionSpec.listOmit` names fields a list leaves out: core-api's list
  (HTTP and tools) and both `_history` lists drop them after the read, sparse fieldsets
  included; a single read and a single version answer them.
- **C28, C35, retention.** A unit-suffixed setting cannot be nullable (C15's lint), so
  `documents.retention.max-age-days` is `0–36 500` with `0` keeping every document, default `0`.
  It is not `at-most-inherited`: a tenant's longer keep than its tier's is its own choice, and the
  key is a guard setting.
- **C34.** `GENERATE_DOCUMENTS` goes to every seeded `INTERNAL` staff profile but Minimum Access
  (System Administrator, Standard User, Read Only, Marketing User, Contract Manager, Solution
  Manager); Minimum Access holds no data permission by design.
- **C31, kn-mcp.** `CUSTOMIZE_APPLICATION` writes both types, so kn-mcp's delegated setup grant
  opens them (spec p5/15 C1's list, pinned by `kn_core::tests::config_types_opened_by_kn_mcps_grants`).
  The manifest's consent text names them, so kn-mcp moves to 1.3.0 and an install's upgrade lists
  the widened meaning.
- **Acceptance.** `acceptance/metadata-contract/support/builders.ts` gains a builder for each type
  (an inactive one-paragraph template on its own collection, a 1 by 1 PNG asset).

### C2: the documents routes (`kn-core` `documents`, `core-api` `Origin::Documents`, migration `0111`)

- **Routes in this PR.** `POST`/`GET /{slug}/api/documents`, `GET`/`DELETE`/`PATCH
  /{slug}/api/documents/{id}`, `…/{id}/file` and `…/{id}/pages/{n}`, served by two of C38's four
  `routes.json` rows (`core.documents.generate`, `core.documents`). The other two
  (`document-template-options`, `document-previews`) land with their routes in the next PR (C2b),
  with template options (C30), preview, the record and collection delete cascade (C28) and the
  retention job.
- **The read is the record API's.** Step 7's snapshot read is `core_api::records::documents_read`:
  `Op::Get` through the record entry's `within`, in a savepoint of the generation's read
  transaction, with the plan's `include` and sparse fieldsets, origin `Origin::Documents` (sealed
  values withheld, `API_ACCESS` required, no borrow, labels as an HTTP read), one stale-definition
  retry. So C10's "the snapshot is the `GET` decision" holds by construction.
- **Step 8, the rates.** Admission runs inside `Sandbox::render`, so the rates cannot be spent
  after it from outside. They are spent just before the render call and refunded (the attempt row
  deleted in its own transaction) when the render answers busy or refuses memory. A renderer that
  is not compiled yet answers `503 DOCUMENT_RENDER_BUSY` before anything is spent. The effect is
  the rule's: a busy answer or an early refusal never spends a rate.
- **C24's list** is filtered in Rust, not in one SQL statement: the list reads the record's
  documents newest first in keyset batches (`page[after]`, an opaque `createdAt`/`id` cursor) and
  keeps the readable ones until the page is full, so a page is never short and the `next` link
  resumes after the last document read. C24 (1) uses the record engine's `labels` over the used
  records in one statement per collection, then a plain existence read to tell a denied record
  from a deleted one (C24 (3)).
- **C28, the update a delete needs** is the object grant `Update` on the root collection
  (`RecordGate::access`), checked after C24 and `DELETE_DOCUMENTS`.
- **C14.** A locale or time zone that falls back adds the warning `localeFallback` to the
  document's `warnings`.
- **Tests.** The test service never compiles the renderer (B2), so kn-core's DB tests
  (`authz_it::documents`) cover every step up to the render and every read on documents inserted
  as step 9 leaves them; a full generation is the acceptance suite's (PR E). The `documents::it`
  rows of the test map that need a render move to `acceptance/automation/tests/documents.spec.ts`
  or land with the PR that can run them; each is named there.

### C2b: template options, preview, the cascade and retention (`kn-core` `documents/preview.rs`, `cascade.rs`, `retention.rs`)

- **Preview shares Generate's code.** `generate::build` is steps 7 and 8 up to the render call
  (the read, the shaping, the placement, the size check, the assets, the renderer's readiness), so
  a preview reads exactly what a generation of the same template would. It differs only in the
  output (`OutputKind::Preview`), the slot share (`documents.preview.max-concurrent-per-tenant`, default 1)
  and what follows the render: nothing is stored, no rate is spent, no audit is written.
- **"The older preview is aborted"** is `documents::Documents.previews`, one cancellation token per
  (tenant, user): a newer preview cancels the older one, which answers `503
  DOCUMENT_RENDER_BUSY`. One pod only; a user's previews on two pods both run, each in its own
  slot share.
- **A saved template previews whether active or not** (the editor previews its draft); its
  permission is still checked, since preview is `CUSTOMIZE_APPLICATION` but the template's
  `permission` gates its use.
- **The record cascade is one guard on every collection.** `core_metadata::HooksBuilder` gained
  `delete_guard_every`, chained before a collection's own guards in both delete paths of the
  pipeline (a master-detail cascade included). The guard skips system collections. The
  collection cascade is a guard on `collections`.
- **Retention is its own job type**, not the shared sweep: `0` days means keep forever, and every
  deleted document must lower usage and write `document.deleted`. It also prunes
  `document_attempt` rows older than an hour (the rates read one hour back), whatever the age
  setting.
- **The actor of a cascade or retention delete is `system`** (C36), with the request's
  correlation id for a cascade.
- **Tests.** DB tests `authz_it::documents` cover options, preview up to the render (`400`, `422`,
  the `503` of the uncompiled test renderer), the record, master-detail and collection cascades and a retention run; unit tests
  `documents::preview::tests` cover the body, its bounds, the cancellation and the options filter.
  A rendered preview is the acceptance suite's (PR E).

### C3: the flow tool (`kn-core` `record_tools/documents.rs`)

- **Generate is shared, not copied.** `generate.rs` splits into `template`, `check_reads`,
  `build` (steps 7–8 to the render), `render` (the rates, the render and the row, given a
  `Generation`: the generator, `Via`, the flow run) and `store_in` (step 9's rows in a caller's
  transaction). The route and the tool call the same functions; `Snapshot` takes the slug and the
  correlation id instead of the request head, so the tool reads with the run tree's root as its
  correlation id.
- **Flow access is checked against the metadata model** the template's plan was made from: the
  plan's root, every fieldset's collection and every collection a node reads. A collection whose
  `flowAccess` is `none` refuses the run whatever saved the flow, so a literal and a dynamic
  `template.$` are refused alike at run time; only a literal is also refused at save.
- **The save check declares no read of `document-templates`.** A declared read would make every
  flow author need read on templates; the check reads the template as config and its refusal
  names only the task's pointer and a collection's name.
- **The output's `id` has no `format`.** A seeded row's schema is validated by the served
  JSON Schema subset, which has no `uuid` format; kn-protocol's `document.generate.v1` says
  "a UUID" in prose.
- **`Document.Busy` is retried after 1 s at the earliest** (`retry_after`), and the row's retry
  waits 5 s × 1.5ⁿ; the tenant admission's exhausted budget is `Document.Busy` too, with the
  budget's retry time.
- **Tests.** The test service never compiles the renderer, so the DB tests stop at
  `Document.Busy`: past every check, nothing stored. A rendered flow document and the map runs
  (`a_map_over_more_than_the_hourly_rate_runs`, `a_map_at_default_concurrency_completes`) are
  the acceptance suite's (PR E).

### D1: the block `kn.documents` (`kn-shell` `src/views/documents.tsx`, `@kn/sdk` `download`)

- **A shell view block, not a module bundle.** C30 said `bundle: app` with `registerComponent`; the
  shell already has a table for first-party view blocks with no bundle (`SHELL_BLOCKS`, kn-dev spec
  p6/09 C18), which any view may place and which loads with the shell. `kn.documents` is an entry
  there, its contract in `compiled.json`. Its props `collection` and `record` are bindable, so a
  record page binds them with `{"$route": …}` as `kn.record-detail`'s are.
- **The client downloads.** `@kn/sdk`'s client was JSON:API only. `download(path, {accept})` is the
  one read whose `2xx` body is a file: one exact media type in `Accept` (no wildcard, no
  parameter, never JSON:API), the body kept only when the answer has that type (else
  `INVALID_RESPONSE`), the file name from `Content-Disposition` (`filename*` first, path separators
  and control characters dropped). Token, `401` refresh, read retries, timeout and error objects
  are a read's. A view preview's client refuses it (a download is audited), and kn-cli's SDK
  adapter has none. The block saves the `Blob` through a short-lived object URL, revoked at once.
- **Generate.** The options are read only with `GENERATE_DOCUMENTS`; Generate PDF shows only when
  they answer a template. Each click sends a fresh `crypto.randomUUID()` key; a success opens the
  new document in the viewer.
- **Viewer.** One page image at a time, `…/pages/{n}` for `1..viewerPages`, shown only as a
  `data:image/png;base64,` URI; a document with no viewer pages says to download it.
- **Authors** are read as `GET /api/users?filter[id][in]=…&fields[users]=email`; a caller who may
  not read users sees no author, never an error.

### D2: the template editor `kn.document-template-editor` (`kn-shell` `mfe/setup/src/blocks/documents/`)

- **Its own entry.** `blocks/documents/index.ts` is the block's entry in the setup bundle's
  `exposes.json`, so the editor's code loads in its own chunk on the edit route only. Its pure rules
  are `model.ts` (the stored tree edited by path, pointers, the changed members a save sends);
  `fields.tsx` is the field picker, `editors.tsx` the inline and condition editors, `Inspector.tsx`
  the page setup and each block's form, `Canvas.tsx` the page and the palette, `Preview.tsx` the
  live preview.
- **Inline runs, not Lexical.** C32 named the catalog's Lexical with custom nodes. The stored inline
  list (text with marks, field, page number, page count, generation time, line break) is already a
  run list, and every inline needs a form of its own (a field's path and format, a time's format), so
  the editor edits that list directly: one row per inline with its controls and a button per inline
  type. Nothing converts to or from Lexical's JSON, so a load and a save cannot drift; the canvas
  summarises each block's text and fields, and the preview shows the exact pages.
- **Its own condition builder.** The list views' filter builder (spec p2/28) writes the record API's
  filter, not C4's condition. The editor's builder writes C4's tree directly: a comparison (path,
  operator, value; `in` takes a comma list; numbers and booleans are typed as such), or `all`, `any`
  and `not` over conditions, nested.
- **The image upload creates an asset.** `kn.file-input` (spec p6/09 C18) is a record-form control.
  An asset is a config item with its bytes as base64 (C9), so the picker reads a PNG or JPEG in the
  browser and posts a `document-assets` item (key from the file name, `mediaType`, `content`); the
  server sniffs and caps it as every asset write.
- **The table editor** lists the root's to-many relationships (each related list's child field's
  `reference.relationshipName`) as sources; a cell's, a sort's and the row condition's paths come
  from that child collection's schema, header, empty text and footer cells from the root's.
- **Field visibility.** The picker reads `collection-definitions` and drops every field
  `fieldPermissions` marks `HIDDEN` and every write-only one, one hop through each reference.
- **Preview.** A sample record is picked from the record search (`/api/_search`), filtered to the
  template's collection. 600 ms after the last edit (the draft or the record) the working copy goes
  to `POST /api/document-previews` as `definition`; the next edit aborts the request in flight, and
  an answer that arrives after its abort is dropped. A `400`'s pointers (under
  `/data/attributes/definition`) mark their blocks as a save's do; the field values come back by
  pointer and show beside each field inline.
- **Settings and history.** Label, description, active, permission, theme, locale and time zone sit
  on a Settings tab; History is the config type's versions (`ConfigHistory`), a revert reloading
  the editor.

### D3: the New page, `kn.document-template-new` (spec p6/17 R36, the document half)

The seeded view `core.document-templates.new` was `kn.config-editor` in mode `new`: every member as
a raw input, the required `body` as an empty JSON box, so nobody could create a template without
writing the block tree. It is now `NewTemplate.tsx`, in the editor's chunk:

- **It asks for three things:** a name, a collection (active, not a system collection) and a key made
  from the name (lower case, accents dropped, hyphens) until the admin types one. A name with no Latin
  letter gives no key, so the admin types it.
- **Create** posts an inactive template whose body is one paragraph holding the name, then opens
  `core.document-templates.edit`. The server is the only validator; a refusal shows at its field.
- "Use a PDF form" (R36's other half) comes with form templates.

### E: the acceptance run (`acceptance/automation/tests/documents.spec.ts`)

The 39 cases ran on a local test stack (`KN_PHASE=6`, `KN_SLICES=p6/12`) built from the stack's
tip and passed twice in a row. The run found two defects, fixed in the PRs that brought them:

- **C2: a stored template rendered nothing.** The renderer's template refuses any member
  `document-template.v1` does not list, and a stored item also carries its id, its audit fields and
  `null` members, so every generate answered `422 DOCUMENT_RENDER_FAILED` `layout` while a preview
  of a working copy passed. `prepare::render_template` keeps only the schema's members that are not
  `null` (`prepare::tests::a_stored_item_renders_only_its_template_members`).
- **C2b: a preview answer had no `id`.** JSON:API 1.1 needs one on every resource object a server
  answers. The answer's `id` is a fresh UUIDv7, as a view validation's is; the contract says so.

One case was corrected to the contract: an image's `width` is `{mm}` or `{percent}`, not
`"20mm"`. The stacks seed high platform values of the three generation rates
(`acceptance/gate/fixtures.sh`, `scripts/stack-origin.sh`), so a rerun within the hour never meets
the defaults. A render right after kn starts answers `503 DOCUMENT_RENDER_BUSY` until the
renderer's background warm-up has compiled it (C21); a run waits for that first.
