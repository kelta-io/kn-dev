# P6.17 — Form documents: fill, sign and keep a PDF form through the API (security)

> **Status:** ✅ Built and formally gate-tested (2027-01-02; [Documents gate evidence](../../reports/p6-documents-gate.json)). The 2026-12-28 build included R1–R39, with the contracts, the tables (migration `0442`), the routes, `form.start` and the setup screens. R36's document half was kelta-io/kn-dev#1244. What the build settled or corrected is in the rules below and in §9. The implementation record (2026-12-28) noted that the security reviewer bot had not reviewed this spec. Spike S1 passed on 2026-12-28 (§4). Craig decided §5's questions on 2026-12-28.
> **Amended by [p8/45](../p8/45-one-authoring-system.md) (2027-01-02):** a field's `format` is `value-format.v1`; a review made with another definition or renderer cannot be signed (R20a there); R38 (the editor's undo, draft and conflict answer). A form can also be designed as a layout ([p6/18](18-form-layouts.md) part B).
> **Amended by [p10/09](../p10/09-wire-ids.md) (2026-12-29):** the `document` linkage and links of a signed form are the document's wire id (`gdo_…`), and no form route or `form.start` takes a bare UUID.
> **Security slice:** it opens encrypted fields into a PDF, accepts signatures, parses uploaded PDFs, writes records as a
> named user and decides who downloads a signed form. Craig reviews the spec and its PRs (CLAUDE.md rule 10); the reviewer
> bot reviews the spec.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-sdk-rust/` (`kn-audit` catalog),
> `kn-shell/`, `kn-mcp/` (generated grants), `acceptance/`, `inventory/` · **Extractor session:** the session that adds this
> file · **Implementer session:** a different session.
> **Reference:** none. Today's Kelta has no document forms.
> **Source checked:** kn-dev `main` at `a2d39b913`, 2026-12-28. Read only; nothing was built.
> **Builds on:** p6/12 (documents), p2/21 and p10/18 (field protection, data keys), p5/08 and p10/15 (customer apps),
> p3/02 C7 and D13 (`runAs`), p10/08 (erasure and holds). **Amends:** p6/12 C6, C18, C22, C24, C28; p2/21 R7; p5/08 (one
> attribute); p10/08 R11, R31, R39, R45; p10/18 R5, R24, R26, R30. Each gets a status-line note in the build PR.

Terms of p6/12 (template, renderer, document, fields used) are used as defined there. "C24" alone means p6/12 C24.

## 1. Scope

Inventory rows: new `documents.forms`; `documents.e-signature` moves from `later` to this slice (§8).

**The job.** An organization must collect a form somebody else designed: a tax withholding certificate, a bank mandate, a
government declaration. The form's wording and layout are fixed, a new edition comes out each year, part of it is already
known, the rest is the person's to answer, and it counts only once that person signs it. Afterwards the signed PDF is kept,
can be downloaded, and its answers are used as data.

**Who does what.** Kelta Next is the engine. The people who fill the form use the tenant's **own app** on the public API
(p10/15). The shell gets no fill or sign screen. The shell's setup area is where an admin maps the PDF.

1. An admin uploads the official PDF. Core reads its form fields. The admin maps each to a record field or leaves it to the
   signer, places the signature and activates the template.
2. A flow or a user starts a form for a record. It names one signer.
3. The app reads the fields, prefilled values and rules, draws its own form, and saves answers as the signer goes.
4. The app asks for a **review**: core checks everything, freezes the content and answers the exact PDF to be signed with a
   one-time challenge.
5. The signer signs in the app. Core checks the challenge and the caller, stamps the signature, and in **one transaction**
   stores the locked PDF and writes the answers to the tenant's own collections.
6. Anyone allowed downloads the PDF through p6/12's route.

**Worked example.** The US Form W-4 (2027, 8 pages, 231 KB): 19 form fields on page 1 and no signature field; its text says
the signature is needed and what is declared. Name, address and social security number come from the person's record and
stay editable; the employer block comes from the employment and is locked; filing status and amounts are never prefilled.
Signing also creates a record in the tenant's tax-election collection. US rules for an electronic W-4 (26 CFR
31.3402(f)(5)-1(c)) shaped R14, R19, R20 and R30: the information received must be the information sent, the signer must be
reasonably certain to be the named employee, access that leads to a form is documented, the declaration sits directly before
the signature, the signature is the last entry, and a hard copy can be produced. This spec does not claim compliance: a
tenant's counsel decides that. Nothing about this form is in code (rule 0, rule 1).

### Terms

| Term | Meaning |
|---|---|
| form template | A `form-templates` config item: a source PDF, its fields, rules, signature and writes (R1). |
| source | The uploaded PDF of a form template. |
| revision | One form template version as first used, frozen for the forms made from it (R7). |
| form document | One form for one record and one signer, from start to signature (R8). |
| signer | The one user who may answer and sign a form document (R9). |
| answer | A value the signer entered. It covers the prefilled value and never changes the record. |
| protected field | A form field with `sensitive: true`, or whose `prefill` reaches an `encrypted` field, directly or through a formula or rollup whose dependencies reach one (p6/12 C6's closure). |
| evidence | What core keeps of a signature: the content, the challenge's hash, the review's id, the signature and its time (R24). |
| review | A frozen, checked copy of the content, its PDF and one challenge (R16). |
| content | The canonical JSON a signature covers (R17). |

## 2. Behavior

### A. The form template

| # | Rule |
|---|---|
| R1 | **`form-templates` is a config type** (core system collection, `kind: config`, natural key `key`, `idPrefix` `fte`), with the attributes of → Contract A. It has what every config type has: history, revert, plan/apply, export, packages, MCP config tools and CLI. Read `VIEW_SETUP`, write `CUSTOMIZE_APPLICATION`. `source` is in `listOmit`. `runAs`, `writes`, `signer`, `permission` and `readPermission` are access attributes (`x-kn-access`), and a save by a delegated caller is always inactive (`DelegatedDraft`), as for flows. It is a type of its own beside `document-templates`, whose layout is a block tree with a required `body`. |
| R2 | **The source** is standard base64 of a PDF, at most `documents.forms.max-source-bytes` decoded and `documents.forms.max-pages` pages. A save parses it **in the sandboxed renderer only** (R27). The save also draws the blank form of R25, because a file can be readable and still fail to draw. Not a PDF, damaged, without pages, needing a password to open, with optional content (layers), or not drawable: `400 formSourceUnreadable`. A file locked only against editing opens without a password and is accepted. Too large: `400 formSourceTooLarge`, `meta.reason` `bytes` or `pages`. |
| R3 | **Fields.** Names are unique in the template (`400 formFieldDuplicate`). Every `place` lies on an existing page and inside it (`400 formPlaceInvalid`). A `choice` has 2–50 options with unique values. A `mode: locked` field needs a `prefill` (`400 formLockedWithoutPrefill`). At most `documents.forms.max-fields` fields. |
| R4 | **`prefill`** is a to-one path of the template's collection, checked as p6/12 C5 and C6 check a path, except that it **may** reach an `encrypted` field. It may not reach a `secret` or server-only field (`400 documentFieldNotMergeable`, `meta.reason: secret`). The path's type must fit the form field's (`400 formPrefillType`): `text` takes any scalar: a non-text one is served and signed in its plain form, and the PDF draws it through the field's `format`; `number`, `money`, `date` and `checkbox` take their own kind; `choice` takes a value equal to an option's `value`, any other value prefills nothing. |
| R5 | **Protected fields are guarded.** A template with a `sensitive` field whose `prefill` does not reach an encrypted field needs a `readPermission`, else `400 formSensitiveUnguarded`: without either, any reader of the record could download the value. A `prefill` through a formula or rollup over an encrypted field counts as reaching it. |
| R6 | **Rules** are refusals: `{name, when, field, message}` with p6/12's condition grammar over **form field names** in place of paths. When `when` is true at review, the form is refused (R15). An unknown field name is `400 formRuleFieldUnknown`. Core judges the rules, not the guest; a checkbox nobody answered compares as `false`, and a `required` checkbox must be ticked. Example: exemption claimed **and** any amount entered. |
| R7 | **Revisions.** Starting a form pins the template's current version. The first start of a version writes a `form_template_revision` (definition, source, the blank PDF of R25), and later starts of it reuse the row. Editing a template never changes a form already started. **Deactivating or deleting it stops its open forms:** a review and a signature are `422 FORM_TEMPLATE_UNAVAILABLE` until it is active again, so a form with a wrong statement can be withdrawn. Signed forms are untouched. A revision is deleted with its last form document. |

### B. A form document

| # | Rule |
|---|---|
| R8 | **Start:** `POST /api/form-documents` with `template`, `collection`, `record`. The caller is a user who holds `START_FORM_DOCUMENTS` and the template's `permission` when set, and can read the record. The template must be active, of that collection, and inside `availableFrom`–`availableUntil`; an unavailable one is `422 FORM_TEMPLATE_UNAVAILABLE`, one answer for every cause (as p6/12 step 3). The answer is `201`, `status: draft`. The flow tool `form.start` does the same as the run's identity (R29). |
| R9 | **The signer** is the user the template's `signer` path reaches from the record: a to-one path ending in a reference to `users` (`400 formSignerPath` at save). Core resolves it with a labelled system read, so a starter who may not read the path still starts the form. It is stored at start. No user, or one who is not `ACTIVE`: `422 FORM_SIGNER_UNAVAILABLE`, one answer for every cause. If the path later reaches another user, a review and a signature are `409 FORM_SIGNER_CHANGED`, and the form is deleted and started again. Whoever may write the fields on this path chooses who signs, so the editor names those fields and says to restrict them. |
| R10 | **One open form** per template key, record and signer. A second start is `409 FORM_DOCUMENT_OPEN`, with `meta.formDocument` set to the open one's id. A client that lost the answer to a start finds its form this way, so a start takes no idempotency key. A signed form does not block a new one: a change of mind is a new form, and the older one stays. |
| R11 | **Prefill is live until review.** A draft stores answers only. Each read resolves the prefilled values from the record **as the signer**, so a corrected address shows at once and nothing is copied. A path the signer may not read is left out of `values` and named in `meta.unavailableFields`; a review refuses it (R15). A start checks the `locked` fields the same way: one the signer cannot read is `422 FORM_SIGNER_CANNOT_READ`, naming the form field to the starter, because that form could never be signed. |
| R12 | **Answering:** `PATCH /api/form-documents/{id}` with `answers`, by the signer only, with `If-Match`. A name not sent is unchanged. `null` removes the answer, so the prefill shows again. An empty string is an answer: the box stays blank. An unknown or `locked` field is `400 formAnswerNotAllowed`. A value of the wrong type or over its limits is `400 formAnswerInvalid`. Required fields and rules are not judged here, so a half-filled form saves. An impersonation is `403`; a delegate of the signer may answer (Q3). |
| R13 | **Protected values are never read back.** For a protected field `values` has `{present, hint}` in place of the value. `hint` is the last `hintLength` characters (0–4, default 0), and only when the value has at least 4 more than that. |
| R14 | **The signature is last.** A `PATCH` while `in-review` ends the review: its challenge is dead and the form is `draft` again. A signed form refuses it, `409 FORM_DOCUMENT_SIGNED`. |

### C. Review and signature

| # | Rule |
|---|---|
| R15 | **Review:** `POST /api/form-reviews`, by the signer with a credential of R18. Core resolves the prefill as the signer, lays the answers over it, and judges everything: required fields, types and limits, choices, rules, unreadable prefill (R11), the template (R7), the availability window, the signer (R9). Every problem with the content is answered together, `422 FORM_INCOMPLETE`, one error per problem with `meta.field` (the form field's name), `meta.reason`, and for a rule `meta.rule`, with its `message` as the `detail`. |
| R16 | **What a review holds.** The frozen content (R17), the rendered unsigned PDF, and one **challenge**: 32 random bytes, answered once in the `201` and stored as a hash. It expires after `documents.forms.review-ttl-seconds`. A new review of the form ends the older one. `GET /api/form-reviews/{id}/file` answers the PDF, protected values in full, to the signer with a credential of R18 while the review is live. |
| R17 | **Content** is RFC 8785 canonical JSON of the form document's id, template key and version, source SHA-256, every field's final value, the statement, the signer's id, the locale and time zone, and a random 32-byte **salt**. `contentDigest` is its SHA-256. The salt keeps the digest safe to log: without it, a short number could be guessed from the digest by someone who knows the other answers. |
| R18 | **Who may review and sign.** The signer, in person: assertion `amr` `oidc`, or `amr` `app` of an active connected app with `signsDocuments: true` (a new access attribute, default `false`, only on a `firstParty` app; it joins `APP_SWITCHES`, so turning it on needs what p5/08 C3a asks). A PAT, a delegated caller, an impersonation, a service principal and any other app are `403 SIGNATURE_NOT_ALLOWED`. The routes refuse them; `x-kn-agent: never` only keeps the tools out of the catalog. |
| R19 | **Signing:** `POST /api/form-reviews/{id}/signature` with the challenge, the `contentDigest`, `statementAccepted: true`, the signer's typed `name`, a `method` (`typed` or `drawn`) and, for `drawn`, a PNG of at most `documents.forms.max-signature-bytes`. A wrong or expired challenge, an ended review or another digest is `409 FORM_REVIEW_ENDED`, one answer for all; a repeat of the request that signed is R24. `statementAccepted` other than `true` is `400`. The app must show the review's `statement` directly before the signature; core records that text as shown, and cannot check the screen. |
| R20 | **The signed PDF is made by core**, from the frozen content, never taken from the client. The signature goes in its place and the date of signing in `datePlace`, in the document's time zone. Core adds nothing else to the page: no stamp, no certificate. The PDF has no form fields, scripts, actions, attachments or links: the renderer reads each finished form PDF back and refuses one that has, since a hostile source can hide them in a page's resources. |
| R21 | **One transaction, checked again.** Rendering happens first, with no transaction open. Then one transaction locks the form document's row and checks again: the status, that this review is the live one, the challenge and its expiry, the template is active, and the signer path still reaches the signer. A template with no `writes` signs as the signer, so their read of the record is checked again here too. One with `writes` signs as R22's `runAs` user, so the signer's read is checked only just before the rendering: **an accepted limit of this version** is that access taken away while the PDF is drawn (seconds) does not stop that signature. It stores the document and the evidence, marks the form `signed`, deletes the review, writes the records of R22 and enqueues the events. Answering, reviewing and deleting lock the same row, so of two racing requests one wins and the other gets its ordinary `409` (`FORM_REVIEW_ENDED` for an answer or a review that raced a review). Any failure stores nothing, and the review stays usable until it expires. |
| R22 | **Writes.** Each of the template's `writes` (at most 10) creates one record in a `data` collection through the record entry, inside R21's transaction, **as the template's `runAs` user bound at the root record's org node**, with validation, field security, defaults, record events and triggers as for any create. `set` maps a target field to a form answer, a path of the root record (its value as frozen at review, read as the signer), a constant, `signedAt` or the form document's id. The transaction has one binding, the `runAs` user's, so the signer's own read of the record is checked just before the rendering and not again (R21's accepted limit). Any refusal, a `runAs` user who is inactive or has no assignment that reaches the node included, fails the signature with one answer, `422 FORM_WRITE_REFUSED`. The signer learns no more. The cause (the write's index and the refusal's code) goes to the audit event `form-document.write-refused`. |
| R23 | **Checked when the template is saved:** each `set` names a writable field whose type takes its source; the collection's `flowAccess` is `write` (p3/06 C12); `runAs` is an active user (`400 reference` for no such user, `400 runAsInactive` otherwise; not checked when an unchanged `runAs` is on a template being saved inactive, so a template whose user has left can be switched off) whose every grant the saving admin holds (p3/02's `RunAsCovered`, which `form-templates` joins); a protected form field may be written **only** to an `encrypted` field (`400 formWriteUnprotected`); and a record path in `set` may not reach an encrypted field, by the same closure. `writes` without `runAs` is `400 formRunAsRequired`. |
| R24 | **A lost answer is safe.** The evidence keeps the review's id and the challenge's hash. Before R19's checks, a signature request whose review id, challenge and signer match stored evidence gets `200` with the stored result and `meta.replayed: true`. It signs nothing twice and writes no record twice. |

### D. Reading, downloading, keeping

| # | Rule |
|---|---|
| R25 | **The blank form.** `GET /api/form-documents/{id}/blank` answers every page of the source with no values, instructions and worksheets included, to whoever may read the form document. Core renders it, so it carries no script of the uploaded file. |
| R26 | **The signed PDF is a p6/12 document** with `kind: form`: the same list, `GET /documents/{id}/file`, audit, byte budget and delete. It keeps no page images (`viewerPages: 0`). |
| R27 | **PDFs are parsed only in the sandbox.** The renderer guest gains two exports: `inspect(pdf) -> pages, fields`, and `render-form`, which draws placed items over the source's pages and names the fields whose text does not fit. An inspection's page images are a `render-form` with no items. The guest still imports nothing (p6/12 C18). kn-core never parses a PDF outside it, and the shell shows page images from core, never the uploaded file. |
| R28 | **Who reads what.** (a) *A form document's status*, template, signer and times: the signer, or a user who may read the record and holds the template's `permission` (`START_FORM_DOCUMENTS` when it has none). Anyone else: `404`. (b) *A signed PDF*: the signer, while they may read the record; or a reader who passes C24, every prefill path counting as a field used, encrypted ones included, **and** holds the `readPermission` of the revision it was signed under **and** of the current template, each when set. So a person who may not see the number on the record cannot read it in the PDF, and loosening a template never opens forms already signed. (c) *`values`*: before signing, the signer only; after it, whoever (b) admits, with `signature`. Protected values are R13's hints for everyone, always. |
| R29 | **The flow tool `form.start`** (`flow-tools`, `kind: core`): input `{template, record, collection?}`, output `{id, status, signer, created}`. An open form is returned with `created: false`, not an error, so a retried step is safe. The run needs flow access to every collection the template reads, not only its own. No tool answers, reviews or signs. |
| R30 | **Audit.** `form-document.started`, `.opened` (a signer's read, once per `documents.audit.view-window-seconds`), `.answered` (field names only), `.reviewed`, `.signed`, `.write-refused`, `.deleted`. `signed` carries the template and version, the record, the method, the app, `contentDigest` and the document's id. No event carries a value, the challenge, the typed name or a file. `form-document.signed` is triggerable, as `document.generated` is (p6/12 C37). A signed form emits `form-document.signed` only, never `document.generated` too. |
| R31 | **Encrypted at rest.** Answers, content, evidence, review PDFs and the signed PDF are sealed under a tenant data key of the new purpose `documents` (p10/18), bound to tenant, table, row and part. The PDF's SHA-256 is inside the sealed evidence, not in a plain column. Plaintext lives only in `Secret` buffers for the request. A key that is revoked or unreachable is `503 DOCUMENT_KEY_UNAVAILABLE`. p10/18 is amended for it: `documents` joins the fixed purposes, and key status, re-wrap and the *in use* check that guards a key's destruction count these tables, so a key that still seals a form cannot be destroyed unnoticed. |
| R32 | **Two more places open an encrypted field** (amends p2/21 R7): the hint of R13 and the content of R17, both under the signer's own read decision. Generated documents still refuse encrypted fields (p6/12 C6). |
| R33 | **Kept documents.** A template's `keepDays` (0–36500, default 0) sets `keepUntil` on the signed document. `keepUntil` is the start of the day after the last kept day, in the document's time zone, so a form is kept through its whole last day. Until then its delete, its record's and its collection's delete, and retention are refused or skipped: `409 DOCUMENT_KEPT` with `meta.keepUntil`. A delete erasure skips the record as `held`, and an org-node purge has a blocker of kind `keptDocument` (p10/08 R31, R45). An anonymizing erasure clears the record, deletes its unsigned forms and reviews, leaves signed PDFs, and reports each with its `keepUntil` (p10/08 R39). A signed form of a record under a legal hold is not deleted either: `409 RECORD_ON_HOLD`; today's document delete does not look at holds. Raising a template's `keepDays` later does not change documents already signed. An operator's tenant removal is exempt. |
| R34 | **Deleting an unsigned form:** `DELETE /api/form-documents/{id}` by whoever may read its status under R28(a), except the signer without that permission (`403`). A signed one is `409 FORM_DOCUMENT_SIGNED`; its document is deleted through `DELETE /documents/{id}`, and the form document goes with it. Deleting the record deletes its unsigned forms. The retention job deletes unsigned forms untouched for `documents.forms.draft-max-age-days`. |
| R35 | **Limits.** A review and a signature each spend one unit of p6/12's hourly rates and one generation slot, and run under its deadline and codes (`DOCUMENT_RENDER_BUSY`, `DOCUMENT_RATE_LIMITED`, `DOCUMENT_GENERATION_TIMEOUT`, `DOCUMENTS_STORAGE_FULL`). |

### E. Setup screens (kn-shell)

| # | Rule |
|---|---|
| R36 | **One New page for both kinds.** `/document-templates/new` asks what to make: **Design a document** or **Use a PDF form**. It then asks for a name, the collection (a picker) and, for a form, the PDF. The key is made from the name and can be edited. **Create** saves an inactive template and opens its editor. A new document template starts with one paragraph holding its name. Today this page is the generated config form: 16 raw members, `body` among them, which an admin can only fill by writing the block tree as JSON; p6/12's editor opens only for a template that already exists. |
| R37 | **`kn.form-template-editor`**: the page image with a box per field, a field list with unmapped ones first, and the chosen field's form (label, type, prefill picker, editable or locked, required, limits, sensitive). It adds, moves and resizes boxes by pointer and by keyboard, places the signature and the date, and has tabs for rules, writes, settings and history. Field names and boxes come from R27's inspection. Radio boxes that share one PDF field become one `choice`. Checkboxes whose names differ only in their last index and whose on values all differ are offered as one `choice`, which the admin confirms: many official forms draw "choose one" this way. A PDF often has no usable label, so the admin writes it. The unmapped fields listed are those of the page shown, with a switch to all pages. Pickers of record fields list those the platform keeps (created by, updated at) last, in a group of their own. A field made `money` starts with two decimals at the end of its box; a stored field is left as it is. The signature of a new form and the date of signing are first placed clear of the PDF's boxes when their page has room. A refused save names each unfinished write: its record, its field and what is still to be chosen. While the template sets no time zone, Settings shows which one the signing date gets. |
| R38 | **Preview** renders the PDF for a sample record with prefilled values, and sample text in the signer's boxes. A protected value is drawn as `•` characters, whatever the admin may read. |
| R39 | **A new edition.** Uploading another PDF keeps each mapped field whose PDF field name still exists, on its new box, and lists the rest as added or gone. Every changed box is marked for the admin to check, and nothing is saved until they save. The usual path for a yearly form is a **copy** under a new key with its own availability window, so both editions can be open at the turn of the year. |

## 3. Contract

The implementer writes it as `kn-protocol/openapi/core/form-documents.yaml` and
`schemas/documents/form-template.v1.schema.json` before any code (rule 9). JSON:API 1.1, `Cache-Control: no-store`, camel-case
members, as `documents.yaml`. `x-kn-caller: member`, `x-kn-tree: reach`; the two setup routes `admin`, `root-only`.

### A. `form-templates`

| Attribute | Type | Rule |
|---|---|---|
| `key`, `label`, `description` | string | As `document-templates`. |
| `collection` | reference | Required; a `data` collection. |
| `active` | boolean | Default `false`. |
| `source` | string | Required; R2. |
| `signer` | path | Required; R9. |
| `permission`, `readPermission` | reference or null | R8, R28. |
| `availableFrom`, `availableUntil` | date or null | Inclusive, in the template's time zone; judged at start and at review. |
| `keepDays` | integer | R33. |
| `fileName`, `locale`, `timeZone` | as p6/12 | `fileName` may not name a protected value. |
| `fields` | array | → below. |
| `rules` | array | R6; at most 50. |
| `signature` | object | Required: `statement` (1–2000 characters, shown and recorded word for word), `place`, `datePlace` or null. |
| `runAs`, `writes` | email, array | R22, R23. |

A field: `name` (`^[a-z][a-zA-Z0-9]{0,62}$`), `label`, `help`, `type` (`text`, `number`, `money`, `date`, `checkbox`,
`choice`), `pdfField` (the PDF's own name, for R39), `place` (a `choice` has one per option), `prefill`, `mode` (`editable`,
`locked`), `required`, `sensitive`, `hintLength`, `maxLength`, `pattern`, `min`, `max`, `decimals`, `format`, `align`, `lines`.
A `place` is `{page, x, y, width, height, border}`: 1-based page, PDF points from the page's top left as it is displayed. `border` is
`none` (default), `box` or `comb` (one cell per character of `maxLength`): some forms draw a box with the PDF field, not the page, and it would be lost. `pattern` is an RFC 9485 regular
expression, which matches the whole value, so the app and core agree on it and it takes no anchors. Text shrinks
to 6 pt to fit; text that still does not fit is a review problem, never cut.

```json
{
  "key": "withholding-2027", "label": "Withholding certificate 2027", "collection": "employment",
  "signer": "person.user", "availableFrom": "2026-12-17", "availableUntil": "2027-12-31", "keepDays": 1461,
  "readPermission": "READ_TAX_FORMS", "runAs": "automation@example.com",
  "fields": [
    {"name": "ssn", "label": "Social security number", "type": "text", "prefill": "person.taxNumber", "mode": "editable",
     "required": true, "hintLength": 4, "pattern": "[0-9]{3}-[0-9]{2}-[0-9]{4}",
     "place": {"page": 1, "x": 476, "y": 94, "width": 100, "height": 14}},
    {"name": "filingStatus", "label": "Filing status", "type": "choice", "mode": "editable", "required": true, "options": [
      {"value": "single", "label": "Single or married filing separately", "place": {"page": 1, "x": 115, "y": 158, "width": 8, "height": 8}},
      {"value": "joint", "label": "Married filing jointly", "place": {"page": 1, "x": 115, "y": 170, "width": 8, "height": 8}}]},
    {"name": "extra", "label": "Extra withholding", "type": "money", "mode": "editable", "min": "0",
     "place": {"page": 1, "x": 511, "y": 606, "width": 65, "height": 11}},
    {"name": "exempt", "label": "Exempt", "type": "checkbox", "mode": "editable",
     "place": {"page": 1, "x": 564, "y": 654, "width": 8, "height": 8}}],
  "rules": [{"name": "exempt-alone", "field": "exempt", "message": "An exemption cannot be combined with other amounts.",
    "when": {"all": [{"path": "exempt", "op": "eq", "value": true}, {"path": "extra", "op": "isNotNull"}]}}],
  "signature": {"statement": "Under penalties of perjury, I declare that …",
    "place": {"page": 1, "x": 125, "y": 680, "width": 333, "height": 23},
    "datePlace": {"page": 1, "x": 472, "y": 688, "width": 104, "height": 15}},
  "writes": [{"collection": "tax_election", "set": {
    "employment": {"path": "id"}, "filing_status": {"answer": "filingStatus"}, "extra_amount": {"answer": "extra"},
    "exempt": {"answer": "exempt"}, "signed_at": {"signedAt": true}, "form_document": {"formDocument": true}}}]
}
```

(`source` and the other fields are left out here.)

### B. Routes

| Method | Path | Caller | Answer |
|---|---|---|---|
| POST | `/api/form-documents` | R8 | `201 form-documents` |
| GET | `/api/form-documents` | R28 | A page, newest first. Needs `filter[signer]=me`, or both `filter[collection]` and `filter[record]` (`400` otherwise); optional `filter[status]`, `filter[template]` |
| GET | `/api/form-documents/{id}` | R28 | `200`, `ETag`; `include=form` adds the definition |
| PATCH | `/api/form-documents/{id}` | the signer | `200`; `412` on a stale `If-Match`, `428` without one |
| DELETE | `/api/form-documents/{id}` | R34 | `204` |
| GET | `/api/form-documents/{id}/blank` | R25 | `application/pdf` |
| POST | `/api/form-reviews` | R18 | `201 form-reviews`, the only answer with the `challenge` |
| GET | `/api/form-reviews/{id}` | the signer | `200`, no challenge |
| GET | `/api/form-reviews/{id}/file` | R18 | `application/pdf`, unsigned |
| POST | `/api/form-reviews/{id}/signature` | R18 | `201 form-signatures` with the relationships `formDocument` and `document`, both in `included`; `200` on a replay |
| GET | `/api/documents/{id}/file` | R28(b) | p6/12's route: the signed PDF |
| POST | `/api/form-template-inspections` | `CUSTOMIZE_APPLICATION` | `201`, not stored: every page's size, the PDF's fields, and images of the pages asked for (`pages`, at most 10; default the first) |
| POST | `/api/form-template-previews` | `CUSTOMIZE_APPLICATION`, read of the record | `201`, not stored: page images (R38) |

Routes that render (reviews, the signature, previews) and the inspection get `timeouts.readMs` 30 000, as `core.documents.generate`.
Template saves, inspections and previews get a `maxBodyBytes` that holds a 2 MiB source in base64, with matching `ROUTE_BODY_CAPS`.

A download is an authenticated request, not a link: the app fetches the file with its token and saves it. No URL grants access
by itself. A signed link that works without a token is §4.

**`form-documents`**: attributes `status` (`draft`, `in-review`, `signed`), `template`, `templateVersion`, `label`, `collection`,
`record`, `values`, `createdAt`, `updatedAt`, `signedAt`, `signature` (signed only: `method`, `name`, `statement`,
`contentDigest`); relationships `signer`, `form`, `document`. `values` and `signature` are left out for a caller R28(c) does
not give them to.

```json
{"data": {"type": "form-documents", "id": "fdo_…", "attributes": {
  "status": "draft", "template": "withholding-2027", "templateVersion": 3,
  "values": {
    "ssn": {"source": "record", "present": true, "hint": "6789"},
    "filingStatus": {"source": "answer", "value": "single"},
    "extra": {"source": "none"}}}}}
```

`source` is `record` (prefilled), `answer` or `none`. **`form`** (`form-definitions`, in `included`) is what an app needs to draw the form:
`label`, `description`, `fields` (without `prefill` and `pdfField`), `rules`, `signature`, `pages` (sizes). It never names a
record path, `runAs`, `writes` or a permission.

```json
{"data": {"type": "form-reviews", "id": "frv_…", "attributes": {
  "contentDigest": "9f2c…", "statement": "Under penalties of perjury, I declare that …",
  "challenge": "q7J…", "expiresAt": "2027-01-11T17:15:00Z", "pageCount": 8},
  "relationships": {"formDocument": {"data": {"type": "form-documents", "id": "fdo_…"}}}}}
```

```json
{"data": {"type": "form-signatures", "attributes": {
  "challenge": "q7J…", "contentDigest": "9f2c…", "statementAccepted": true,
  "name": "Sample A. Employee", "method": "typed"}}}
```

**Agents** (`x-kn-agent`): start, list and read are tools, an answer is a write tool for the signer's delegate, and review,
signature and delete are `never`.

### C. Permission and settings

`START_FORM_DOCUMENTS`: "Start forms for records you can read", `setupGrade: false`, `delegationGrantable: true`,
`serviceGrantable: false`; granted to the seeded `INTERNAL` profiles, as `GENERATE_DOCUMENTS`.

| Setting | Default | Range |
|---|---|---|
| `documents.forms.max-source-bytes` | 1 048 576 | 65 536 – 2 097 152 |
| `documents.forms.max-pages` | 50 | 1 – 100 |
| `documents.forms.max-fields` | 300 | 1 – 1000 |
| `documents.forms.review-ttl-seconds` | 900 | 60 – 3600 |
| `documents.forms.max-signature-bytes` | 262 144 | 16 384 – 1 048 576 |
| `documents.forms.draft-max-age-days` | 0 (keep) | 0 – 3650; a guard setting, as p6/12's retention |

Platform, tier and tenant scope, the tenant's `at-most-inherited`, except `draft-max-age-days`.

A source counts against config apply's request limit (`config.apply.max-request-bytes`, 32 MiB): about 22 sources of the default
maximum in one whole-tree apply, or about 140 the size of the worked example's.

## 4. Design calls, and what is not built

| # | Call | Why |
|---|---|---|
| C1 | **In core, in p6/12's crate and routes.** | It reads as its caller, writes through the record entry and issues p6/12 documents. p6/12 C1's reasons hold. |
| C2 | **Text is placed on the official page; the PDF's own form is not filled.** The renderer draws each source page as a Typst image and places the values over it. | Typst 0.15.1 embeds PDF pages, and the vendored guest already links its reader (`hayro` in `documents-render/Cargo.lock`), so no engine is added. Values stay inputs, never source (p6/12 C19). Scripts, XFA data and usage-rights signatures of the uploaded file cannot survive, because only page content is drawn and the result is checked (R20). Exported untagged, and as PDF 2.0 when the source is. |
| C3 | **A review step before the signature.** | The signer must see exactly what they sign, and the server must know they were offered it. A signature sent with the answers would prove neither. |
| C4 | **Core renders; the app never uploads a signed PDF.** | An uploaded file could differ from the answers. |
| C5 | **`writes` runs as a named user, in the signing transaction.** | As the signer, the signer would need create access to the target collection and could write it without signing anything. As a flow after the event, a signed form could exist with no record. `runAs` with `RunAsCovered` is the rule flows already have. |
| C6 | **Create only.** | One record per signed form keeps the history and the link to its evidence. A tenant that keeps one current row updates it with a record trigger. |
| C7 | **The app offers profile corrections itself.** An answer never changes the record it was prefilled from. | A corrected legal name often needs its own check. The app can `PATCH` the record as the user. |
| C8 | **Form PDFs are encrypted, p6/12's are not.** | Only these may hold an encrypted field's value. Moving all documents to sealed storage is its own change. |

**Spike S1: go** (2026-12-28; numbers and the rules it sets in [`kn-core/docs/documents.md`](../../kn-core/docs/documents.md) → Spike S1).
The 8-page worked example, filled, takes 0.30 G of fuel, 16 MiB and 29 ms, against limits of 80 G, 384 MiB and 10 s. Its pages match
the source at 200 dpi, all text stays selectable, and no annotation or script is carried over. `inspect` read ten real forms, and
the guest still imports nothing. The fallback, a content-stream overlay, was not needed. Page images are the cost (2.3 G each at
96 dpi), so an inspection returns at most 10. The spike changed R2, R20, R27, R37, `place`, the inspection route and C2.

| Not built | Why, and the seam |
|---|---|
| A fillable PDF to complete offline | Answers must reach core to be checked, reviewed and signed by a known user (Craig, 2026-12-28: the tenant's app fills forms). |
| Several signers, countersigning, signing order | One signer covers the job. `signature` becomes a list, and a form gets a state per signer. |
| Signing a generated document (a contract) | The review and signature rows name a content, not a form. A later slice lets a p6/12 document be that content. |
| An outside e-signature provider | Same seam: a verified provider event in place of the challenge. |
| A cryptographic (PAdES) signature inside the PDF | The evidence is core's. A tenant seal needs a certificate and its lifecycle. |
| A download link that works without a token | p6/12 §4 keeps the same thing for quote acceptance. |
| Mailing the form | `documents.mailing` is its own row. |
| Uploaded evidence, virus scan, text recognition | kn-files' area, not this slice. |
| A fill or sign screen in the shell | Craig, 2026-12-28. The contract is enough for one. |
| Accessible (tagged) output PDF | The app's own form is the accessible path. S1: no tagging of the source survives. |

## 5. Questions, decided (Craig, 2026-12-28)

Each was decided as recommended.

- **Q1. Must the person sign in again just before signing?** Without it, an unlocked laptop is enough to sign. Core cannot see
  when a session began: the edge's assertion carries no sign-in time. **Decided: not in this slice.** The one-time
  challenge, the named signer and the app allow-list come first; a `maxSignInAge` on the template follows as a kn-identity
  and kn-edge change.
- **Q2. May the kept period block deleting a person's record (R33)?** It protects forms the law says to keep, and it makes a
  full delete wait. **Decided: yes**, with default `0`, so it holds only where an admin sets it.
- **Q3. May an agent acting for the signer fill in answers (never sign)?** **Decided: yes.** Each answer is audited with
  the agent named, and the person still reviews and signs the whole form.
- **Q4. When is it built?** **Decided:** as Phase 6 slice 17, with R36's New page as a first PR of its own, since it needs
  none of the rest.

## 6. Test map

An independent reader reviewed the draft on 2026-12-28; its findings are in the rules above. Black-box cases go in `acceptance/automation/tests/form-documents.spec.ts`, `forSlice('p6/17')`, shortened `F ›`. Fixtures are
small PDFs made for the tests; no official form is committed.

| Rule | Test |
|---|---|
| R1–R3 | `F › templates › is a config item with versions`; `› refuses a file that is not a PDF, an encrypted one and one over the limits`; `core_documents::forms::tests::{places, options, locked_needs_prefill}` |
| R4, R5, R6 | `F › templates › a secret field is refused and an encrypted one allowed`; `› a sensitive field needs a guard`; `core_documents::forms::tests::{prefill_types, rule_fields}` |
| R7 | `F › fill › an edited template leaves a started form as it was`; `› a deactivated template stops review and signature`; `kn_core::authz_it::form_documents::revision_goes_with_its_last_form` |
| R8, R10 | `F › start › one open form per person and record`; `› every unavailable template has one answer` |
| R9 | `F › start › the signer comes from the record`; `› an inactive or missing signer has one answer`; `› a changed signer stops the review and the signature` |
| R11, R12 | `F › fill › a corrected record shows until answered`; `› null brings the prefill back, an empty string does not`; `› only the signer answers, and only at the current version`; `kn_core::authz_it::form_documents::who_may_sign` (an impersonation); `F › start › a locked field the signer cannot read is refused` |
| R13 | `F › fill › a protected value is only a hint` |
| R14 | `F › sign › an answer after review ends the review` |
| R15, R16 | `F › review › every problem is answered together`; `› the PDF shows what will be signed`; `› a review expires`; `› a second review ends the first` |
| R17 | `core_documents::forms::tests::{canonical_content, digest_is_salted}` |
| R18 | `F › sign › a PAT neither reviews nor signs`; `kn_core::authz_it::form_documents::who_may_sign` (an impersonation, a service principal, an unlisted app); `kn_core::form_documents::tests::only_a_person_in_a_session_or_a_listed_app_signs` (every credential, a delegate included); `core_authz::hooks::tests::each_app_switch_widens_only_when_turned_on`; `kn_core::app_registry` `signs_only_in_an_active_signing_app` |
| R19, R24 | `F › sign › a used, wrong or foreign challenge has one answer`; `› a repeated signature is replayed once` |
| R20 | `F › sign › the signed PDF has no form fields, scripts or links`; `documents_render::tests::{form_page_carries_no_active_content, script_in_page_resources_is_refused}` |
| R21, R22 | `F › writes › the record and the PDF are stored together`; `› a refused record leaves the form unsigned and names no cause`; `kn_core::authz_it::form_documents::{sign_is_atomic, sign_races_sign_answer_review_and_delete, write_runs_at_the_records_node}` |
| R23 | `kn_core::authz_it::form_documents::{run_as_is_covered, a_key_is_taken_once}`; `F › writes › the writing user is required and must exist`; `› a protected answer needs an encrypted field`; `› an encrypted record path, or a formula over one, is refused` |
| R25, R26 | `F › read › the blank form has every page`; `› the signed form is in the record's documents` |
| R27 | `core_wasm::render::check` (no import); `documents_render::tests::inspect_damaged_and_hostile_files`; `kn_core::scans::no_crate_links_a_pdf_reader` |
| R28 | `F › read › a person who cannot read the number cannot download the form`; `› staff see the status, not the answers`; `› removing the read permission does not open signed forms`; `kn_core::authz_it::form_documents::{read_matrix, a_sibling_node_finds_no_form}` |
| R29 | `F › start › a flow starts a form once` |
| R30 | `F › audit › events carry no value`; `› an open is recorded once per window`; `kn_core::authz_it::form_documents::who_may_sign` (a signature is audited with its app, and with a null app for a person's own session) |
| R31, R32 | `kn_core::records_it::form_documents::tables_and_outbox_hold_no_plaintext`; `core_protection` seal tests for the purpose `documents`; `kn_core::protection` tests: `documents_key_covers_every_form_column` (status, re-wrap and in-use count the form tables; a revoked key is `503`) |
| R33 | `F › keep › a kept form blocks its delete, its record's, its collection's and an erasure`; `› an anonymized record loses its unsigned forms`; `› a legal hold blocks the delete`; `kn_core::authz_it::form_documents::{retention_skips_kept, purge_is_blocked}` |
| R34, R35 | `F › delete › an unsigned form can be deleted by staff, not by the signer; a signed one cannot`; `kn_core::authz_it::form_documents::{draft_retention, rates_are_spent}` |
| R36 | kn-shell unit (`document-template-new.test.tsx`); `acceptance/automation/tests/document-template-new.spec.ts › setup › a new document template opens in its editor` (`forSlice('p6/12')`, since it needs no form); `acceptance/automation/tests/form-template-setup.spec.ts › setup › a new PDF form opens in its editor` |
| R37–R39 | kn-shell unit (`form-template-editor.test.tsx`: keyboard placement, radio groups, a new edition, the page's unmapped fields, system fields last, a money field's start, the date's place, an unfinished write, the signing date's time zone; `model.test.ts`: the same rules without a screen, and a new form's signature place); `form-template-setup.spec.ts › setup › a preview hides protected values` |

## 7. Contracts touched

- **kn-protocol:** `openapi/core/form-documents.yaml` and `schemas/documents/form-template.v1.schema.json` (new);
  `openapi/core/documents.yaml` (`kind`, `keepUntil`, the `formDocument` relationship); the connected-app schemas
  (`signsDocuments`); `schemas/flows/tools/form.start.v1.schema.json`; `wit/kn-render/` 1.1.0 (`inspect`, a PDF asset, placed
  text); `errors.yaml`; the audit target `form-document`; seven event types; generated types.
- **Error codes:** `FORM_TEMPLATE_UNAVAILABLE`, `FORM_SIGNER_UNAVAILABLE`, `FORM_SIGNER_CHANGED`, `FORM_SIGNER_CANNOT_READ`, `FORM_DOCUMENT_OPEN`,
  `FORM_DOCUMENT_SIGNED`, `FORM_INCOMPLETE`, `FORM_REVIEW_ENDED`, `FORM_WRITE_REFUSED`, `SIGNATURE_NOT_ALLOWED`, `SIGNS_DOCUMENTS_NEEDS_FIRST_PARTY`, `PRECONDITION_REQUIRED`, `PRECONDITION_FAILED`,
  `DOCUMENT_KEPT`, `DOCUMENT_KEY_UNAVAILABLE`, and §2's `form…` field codes.
- **kn-core:** the collection `form-templates`; tables `form_template_revision`, `form_document`, `form_review` and
  `form_evidence`, each with `tenant_id`, forced RLS and `tenant_isolation`; `document` gains `kind`, `keep_until` and a
  `generated_via` of `form`, and its `sha256` may be null for a form; `document_content` gains a sealed form; `routes.json`
  rows, all `auth: required`; the permission, settings, seeded views and the retention job.
- **Reserved names:** `form-documents`, `form-reviews`, `form-template-inspections` and `form-template-previews` join
  `reserved_segments`.
- **kn-shell:** `kn.form-template-editor`, `kn.document-template-new`.

**Security paths.** `core-documents/`, `documents-render/`, `kn-core/src/documents.rs`, `documents/`, `core-wasm/`,
`core-authz/` and the permission and setting files are listed already. The build PR adds
`/kn-core/crates/kn-core/src/form_documents.rs` and `/kn-core/crates/kn-core/src/form_documents/` (who answers, reviews, signs and
reads; the challenge; the writes as `runAs`; the run identity's caller scan gains this one caller), and `kn-shell/mfe/setup/src/blocks/form-templates/` if it ever draws an uploaded
file itself.

## 8. Docs to update

With the build: `kn-core/docs/documents.md`, `schema.md`, `errors.md`, `config-types.md`; `kn-core/CLAUDE.md`; `kn-shell/CLAUDE.md`;
`kn-protocol/docs/app-profile.md` (a "Fill and sign a form" section with R19's screen order); `ROADMAP.md`'s document templates
row; the status lines of p6/12, p2/21, p5/08 and p10/08; the inventory rows of §1; this status line.

## 9. What the build settled

- **Credentials no black-box fixture can mint** (a delegate, an impersonation, a connected app, a limited administrator, a revoked
  key) are covered by kn-core's database tests, as §6 names them.
- **`writes` targets.** A `set` that names no writable field, or one whose type cannot take its source, is `400 formWriteTarget`.
- **A write path the signer cannot read** fails the review with `422 FORM_WRITE_REFUSED` and is audited as a refused write, so nobody signs a
  form whose record could never be written.
- **The signature as drawn.** A typed signature is the name set as text; a drawn one is the PNG, placed inside the box.
- **Concurrency.** A form document's `ETag` is its revision number. `PATCH` without `If-Match` is `428 PRECONDITION_REQUIRED`; a stale one is
  `412 PRECONDITION_FAILED`.
- **Tried once with a real official form.** The US Form W-4 for 2027 (8 pages, 98 fields) went from upload in the shell to a typed and a
  drawn signature on a local stack: 17 fields of page 1 mapped in the editor, three checkboxes as one choice, one rule, one written record.
  The form is not in the repository, so no test repeats this run; the tests' fixtures are small made-up PDFs. No other official form
  was filled or signed.
- **The record itself as a write's source.** `{"path": "id"}` links the created record to the form's own; the Records tab offers it as "The
  record itself", and offers no encrypted path, which R23 refuses.
- **A template's key is taken once** per tenant: a second one is `400 unique` at `/data/attributes/key`.
