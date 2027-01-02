# Phase 6 — Tenant modules

Scope and gate: `ROADMAP.md` → Phases → Phase 6. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). The
inventory had 9 `target.phase: 6` rows (telehealth 5, alerting 3, environments 1). The 4 alerting
and environments rows each map to exactly one slice below. The 5 telehealth rows are moved out:
kn-telehealth is not planned (Craig, 2026-11-19; → Rows moved out). Each remaining row's
`planned: slice p6/<n>` note names its slice. ROADMAP's other Phase 6 modules have no Phase 6
rows: their rows are `later` drafts (→ Where the other modules live). This plan maps those rows
to slices too, and each of those slices waits for Q1.

**Status (2026-11-23):** ⚪ Slice list approved by Craig (2026-11-19). Q2–Q4 are decided as
recommended, and Q1 is decided (→ Decisions). Phase 6 builds 01–07 and 10. On 2026-11-23 Craig
un-parked 08 and 09 ("do 8 and 9"): both are built although no tenant due to move uses them yet,
and each has a gate group of its own since 2026-12-08 (`campaigns`, `bulk-jobs`; spec 11 C9).
Specs 01–07 and 09–11 are written; 08 is written, and Craig decided its §5 as recommended (2026-11-23). Slice 12 (documents) was added on 2026-11-23 at Craig's request; its spec is built; its Q1–Q3 are decided as recommended (Craig, 2026-11-24: "accept all three recommendations"): it is built in Phase 6. On 2026-12-30 Craig approved gating the existing document and form capabilities, including p6/17 and p6/18 part A, and deferred the separate planned PDF-source enhancement (p6/18 part B). Legend of the Spec
column: ⚪ not specced, 🟡 spec reviewed, 🔵 building, ✅ built (the merged PRs).

**Formal gate status (2027-01-02):** ✅ All eleven groups passed two consecutive fresh runs per topology; [parity](../../reports/p6-parity.md) records 47 of 47 inventory rows green on both. The platform Browser Push cases are covered; Craig placed the Alerting push-sender integration (R17–R19 and its acceptance suite) in [Phase 7](../p7/04-push-and-media-at-the-move.md) at closure. Part B of the form layout work belongs to p8/45 and its separate gate evidence.

**Scope.** Today's tenant-module jobs, each with the simplest design that does the job:

- **Alerting.** Members watch targets. External pollers report availability, and a member hears
  within seconds when a watched target opens.
- **Environments.** A tenant admin creates a sandbox of the tenant's configuration, refreshes it
  from the parent and archives it.
- **Support** (waits for Q1). Mail sent to a mailbox becomes a thread. Agents claim, assign and
  answer threads. Late threads escalate, and templates answer common mail.
- **Campaigns** (waits for Q1). An admin mails the records a filter selects, now or on a
  schedule, under a daily cap, and reads the results.
- **Data operations** (waits for Q1). An admin inserts, updates, upserts or deletes many records
  from a file, as a job with per-row results.
- **External data** (waits for Q1). An admin imports an OpenAPI spec, and flows call its
  operations with a vault credential.
- **Documents** (spec 12; built in Phase 6, its Q1). An admin designs an invoice, quote or letter template in a
  WYSIWYG editor with a live preview; a user or a flow generates the PDF of a record, kept with it.
- **SCIM** waits for a tenant that uses it (Q2).

Not planned: `kn-telehealth` (Craig, 2026-11-19: "lets skip telehealth") and `kn-analytics`
(Craig, 2026-11-17).

Phase 6 builds on what exists:

- the v2 module host (specs p4/01–p4/14): install with consent, service principals, actions,
  module job types, event delivery, module routes and public webhooks, module UI and
  `registerComponent`;
- `kn-module` and `kn-conformance` (spec p4/10), and kn-billing as the worked example of an
  out-of-tree tenant module (specs p4/12, p4/13);
- the flow engine, job queue, `flow-tools`, `job-types` and `event-types` catalogs, and the
  credentials vault with `kn-egress` (Phase 3);
- owner scope, record realtime with a read check on every event, quotas, views and the builder
  (Phase 2);
- connected apps with `client_credentials`, and kn-notify's suppression and one-click
  unsubscribe (Phase 5);
- the config tree, plan/apply, bundles and the git connector (specs p2/20, p2/31, p2/36, p2/37,
  p3/15).

**What production uses** (inventory `usage`, prod aggregates):

| Module | Usage |
|---|---|
| Alerting | 1 tenant, 3,054 rows (targets, watches, alerts); member watch API 23 requests in 30 days |
| Environments | 3 tenants, 19 sandboxes, 13 requests in 30 days; 0 promotions, 0 snapshot requests |
| Support | 2 tenants, 8 mailboxes, 46 inbound events, 134 console requests in 30 days |
| Campaigns | 2 tenants, 125 rows, 6 requests in 30 days; tracking 0 requests |
| Data operations | bulk jobs: 1 tenant, 6 jobs, 8 requests in 30 days; CSV import, export, dedup: 0 |
| External data | API specs: 1 tenant, 348 rows; call API: 12 active flow steps in 2 tenants; materialize and storage adapters: 0 |
| SCIM | 0 requests, 0 client tokens |
| Attachments (support needs them) | 2 tenants, 22 files |

**Gate** (ROADMAP: "each module's slice tests, its inbound webhook cases included"): a module is
done when its gate entries pass on **both** topologies (→ The gate, Q3). A module is built only
when a tenant that is due to move uses it (Q1).

## Where the other modules live

ROADMAP's Phase 6 names eight modules, telehealth and analytics now struck. The inventory holds
them as follows:

| Module | Its rows | Today | This plan |
|---|---|---|---|
| telehealth | `telehealth.*` (6) | 5 were Phase 6, reviewed; `telehealth.archival` `later` | not planned: all 6 `drop` (→ Rows moved out) |
| alerting | `alerting.*` (7) | 3 `port`/`change` Phase 6, reviewed; 4 `later` | 01, 02; the 4 `later` rows wait |
| environments | `environments.*` (3) | `environments.sandboxes` Phase 6, reviewed; 2 `later` | 03; promotions and diff are done by git (→ Cut or merged) |
| support | `support.*` (5) | all `later`, draft | 05–07 (Q1); attachments need 04 |
| campaigns | `campaigns.*` (3) | all `later`, draft | 08 (Q1); tracking waits |
| data-ops | `dataops.*` (5) | all `later`, draft | 09 for bulk jobs (Q1); the rest waits (0 use) |
| external data | `external-data.*` (4), `mcp.admin-api-spec-tools` | all `later`, draft | 10 for specs and the call (Q1); the rest waits (0 use) |
| SCIM | `scim.*` (3) | all `later`, draft | no slice (Q2) |

No module's rows are missing from the inventory. A `later` row named in a slice below becomes
`port`, `target.phase: 6`, `decisionSource: reviewed` in that slice spec's PR, once Q1 says a
moving tenant uses it. Until then it stays `later`, and its `planned: slice p6/<n>` note records
the mapping only.

## Slices

| # | Slice | Repo | Kind | Inventory rows | Depends on | Security paths | Spec |
|---|---|---|---|---|---|---|---|
| 01 | kn-alerting: repo, watch model and member watches. A new out-of-tree repo on `kn-module`, a tenant module. Targets, watches, alerts and deliveries are package collections. Watches are owner-scoped (spec p2/25), so members use the generic records API on their own watches: another member's watch answers `404`, and staff with the broader grants see or act for every member. The member pages are seeded portal views. | kn-alerting, kn-core, kn-dev | module repo | `alerting.watch-model`, `alerting.member-watches` | — | kn-core `crates/core-modules/`: packaged validation rules stay on the package's own collections | 🔵 [spec](01-alerting-watches.md) |
| 02 | kn-alerting ingest, matching and dispatch. Pollers post observations to a module route with a declared permission, as a connected app's `client_credentials` token (spec p5/08). There is no NATS subject (design call 3). A closed→open transition starts an episode. Matching writes one alert per watch, slot and episode before any send, and the fan-out runs as module job batches with a bounded size. Each delivery goes through `notify.send`, gated by the member's entitlements from kn-billing's `entitlements` port when billing is installed. A summary is a module `event-types` row that tenant flows start on. Email first; push and SMS are Q4. | kn-alerting, kn-edge, kn-core, kn-sdk-rust, kn-dev | module repo | `alerting.availability-matcher` | 01 | kn-alerting's own list: the ingest route and the dispatcher; kn-dev: kn-edge's pipeline and kn-core's `module_routes` (a connected app's machine token may call a module route, spec 02 C6), kn-sdk-rust `kn-module` (`If-Match`, spec 02 C21) | ✅ [spec](02-alerting-dispatch.md) |
| 03 | Sandboxes (security). A tenant admin creates a sandbox: a child tenant (`parentTenantId`, spec p1/06) whose configuration is the parent's exported tree, applied through plan/apply. It holds no records, users or secrets. The requesting admin is invited to the sandbox (spec p2/17), with no one-time password. Refresh is a plan of the parent's current tree onto the sandbox, shown before it applies. Archive decommissions the sandbox and keeps its slug. Promotion is the git workflow (design call 10). The CLI's `sandbox` commands (moved here by spec p5 → Rows moved out) are API calls. | kn-core, kn-protocol, kn-sdk-rust, kn-edge, kn-identity, kn-shell, kn-cli, kn-dev | core | `environments.sandboxes` | — | new: kn-core's sandbox provisioning and routes (it creates a tenant and an admin, and acts in it as the owner), kn-sdk-rust `kn-service` `tenancy.rs` (shared routability); kn-edge and kn-identity listed whole | 🟡 [spec](03-sandboxes.md) |
| 04 | kn-files: attachments (security). A platform module in a new directory `kn-files/` of kn-dev, on `kn-module`, with an S3-compatible store behind a port (MinIO in the test stacks). Presigned upload and download for a record's attachments, a size limit and type allow-list per tenant setting, and cleanup on record delete through event delivery. Support's inbound attachments use it, and so do the 2 tenants with record attachments. | kn-files, kn-core, kn-protocol, kn-shell, kn-dev | platform module | `files.attachments` (`later`, Q1) | — | new: `kn-files/` whole (the presign and serving paths) | 🟡 built, [spec](04-files-attachments.md) |
| 05 | kn-support: repo, mailboxes and inbound mail (security). A new out-of-tree repo. Mailboxes, member access and inbound events are package collections. Inbound mail arrives on a public module route per mailbox: SES through SNS, checked by the SNS verifier moved into kn-sdk-rust (design call 5), or a generic HMAC sender with two secret slots in the vault. Dedupe by message id, MIME parsing, an allow-list HTML sanitizer, and thread resolution by the reply token, then by headers. Attachments go to kn-files (04). | kn-support, kn-sdk-rust, kn-notify, kn-dev | module repo | `support.mailbox-admin`, `support.inbound-ingest` (`later`, Q1) | 04 | kn-sdk-rust: the moved SNS verifier; kn-notify: its use of it | 🟡 built, [spec](05-support-inbound.md) |
| 06 | kn-support console and replies. Thread lists are list views of the module's collections. Claim, assign, status and reply are direct module actions on the thread (spec p5/16), which the view runtime's new `module` adapter puts on seeded pages. A reply goes through `notify.send` v2 with a reply-to token bound to the thread, after the suppression check and loop guards. The `kn-support.mail-body` component renders sanitized mail HTML in a sandboxed frame. | kn-support, kn-dev | module repo | `support.console` (`port`, Q1) | 05 | kn-notify (send v2); kn-support's own list: the reply token, the reply sender, the mail body | 🟡 built, [spec](06-support-console.md) |
| 07 | kn-support SLA and auto-reply. A thread's due times are fixed at creation. The SLA sweep is a module job type that sends warnings and breaches to escalation contacts through `notify.send`. Reply templates are package collections, and a template matcher feeds a veto-only auto-reply policy. Shadow mode is a module setting, on by default, and the decision report is a view. | kn-support, kn-dev | module repo | `support.sla-escalation`, `support.auto-reply` (`port`, Q1) | 06 | kn-notify (`tenant.appUrl`); kn-support's own list: the auto-reply sender | 🟡 built, [spec](07-support-sla-auto-reply.md) |
| 08 | kn-campaigns (security). A new out-of-tree repo. A campaign names a collection, its email field, a filter and a `message-templates` row. A send is a record of its own, so a campaign is sent again and edited freely. The recipients are resolved through the public API as the install's principal, which holds `VIEW_ALL_DATA` (spec Q2). A send is a module job that claims batches and mails each one through `notify.send` as non-transactional mail, so kn-notify's suppression list, one-click unsubscribe and bounce feedback apply (spec p5/13). It runs under a per-second throttle setting and the `emails-per-day` quota (`campaignEmailsPerDay`), a platform quota per tier through new module quotas in core (spec Q1). Stats come from the recipients' delivery states, read back through a `statuses` operation of `kn-notify.send` v3 that answers only the module's own mail (spec Q3), and from kn-notify's suppressions. Test send, schedule and cancel (a running send too) are included. The suppression admin page is a view of kn-notify's `email-suppressions`. | kn-campaigns, kn-core, kn-notify, kn-protocol, kn-sdk-rust, kn-dev | module repo | `campaigns.campaigns`, `campaigns.suppressions` (`port`, Craig 2026-11-23) | — | kn-core `crates/core-modules/` (module quotas: manifest `quotas[]`, derived definitions, the consume route); kn-sdk-rust `kn-module` (its quota client); kn-notify (`statuses`); kn-campaigns' own list: the send path, the resolver, the test send | ✅ built (#812, #816, #817, #821), [spec](08-campaigns.md) |
| 09 | Bulk record jobs (security). A core job type `records.bulk`: insert, update, upsert or delete from an uploaded CSV or JSON file. Each row goes through the write pipeline as the caller, so permissions, field security, validation and hooks apply to every row, unlike today's `MANAGE_DATA` bypass. Per-row results are a log collection, downloadable as CSV, and a job can be aborted. The jobs page is a seeded view. | kn-core, kn-protocol, kn-shell, kn-dev | core | `dataops.bulk-jobs` (`port`, Craig 2026-11-23); `dataops.csv-import` merged | — | kn-core's write pipeline (`core-metadata/src/pipeline.rs`), the run identity (core-authz); new: kn-core `bulk_jobs.rs`, `bulk_jobs/` | ✅ built (#819), [spec](09-bulk-jobs.md) |
| 10 | API calls and the `api-operation` tool (security). A tenant config type `apis` holds a base URL, an optional vault credential (`api-key`, `basic-auth`, `bearer-token`, bound to the base URL) and hand-written operations; each operation becomes a derived `flow-tools` row `api.<api>.<operation>` of kind `api-operation` (spec p3 design call 4). Core sends it through `kn-egress` to hosts an admin approves in `egress-hosts` (`MANAGE_EGRESS`), https and public addresses only. The call id is the idempotency key, the timeout is enforced, and secrets are redacted from results. The APIs page is a view. OpenAPI import (`api-specs`) stays later (spec Q1). | kn-core, kn-protocol, kn-sdk-rust, kn-dev | core | `external-data.call-api` (`port`, Q1); `external-data.api-specs` stays `later` | — | kn-core vault and flow tools; kn-sdk-rust `kn-egress` | ✅ [spec](10-api-operations.md) |
| 11 | Module gates: `acceptance/gate/p6.yaml` and the runner wiring. Each built module's black-box suite, its inbound webhook cases and `kn-conformance` against it. The modules and their stand-ins join the gate stacks through Phase 6 overlays: MinIO, and signed SNS and HMAC test senders. | kn-dev | — | — | each module it gates | the test senders' keys and CAs, if any (rule 10, kn-dev's own) | ✅ gated, [spec](11-module-gates.md) |
| 12 | Documents (security). Business documents (invoices, quotes, letters) as PDFs from a record and its related records. Templates are a core config type `document-templates`: page setup, header and footer, and a block tree (text, merge fields, a table per related list, images from the config type `document-assets`, conditions) with its JSON Schema in kn-protocol, checked at save. Generation reads the record as its caller or a flow run's identity, so record access and field security apply to every field the template uses; a hidden field fails it. A first-party Typst guest renders in core's wasm sandbox, importing nothing, with every value passed as an input, never as source, and formats numbers, money and dates by locale. Issued documents are immutable and stored by core with viewer page images; reading one needs the record, every field it used and every related record it used. The flow tool `document.generate`, the record block `kn.documents` and the setup block `kn.document-template-editor` with a live preview. No raw Typst mode: a missing layout becomes a new block (its Q2). Mailing, quote acceptance and e-signature are later, each its own slice (its Q3). | kn-core, kn-protocol, kn-shell, kn-dev | core | `documents.pdf-rendering`, `documents.templates`, `documents.template-editor`, `documents.generation` (draft) | — | kn-core `core-wasm` (the render entry point, its admission and caps), `core-authz` (the reader check), `record_tools/` (the flow tool), `routes.json` entries; new: kn-core `core-documents/`, `documents-render/`, `kn-core/src/documents.rs`, `documents/` | ✅ built (#838, #839), [spec](12-documents.md) |
| 14 | Browser push (security). A tenant's own web app signs members' browsers up for push, and kn-notify sends to them through three fixed push services. Alerting is the first sender. | kn-dev, kn-alerting | platform + module repo | `notify.push`, `alerting.availability-matcher` | 02, p10/13 | kn-notify, core's vault | ✅ enrollment and delivery gated; Alerting sender and its gate cases are required in Phase 7, [spec](14-browser-push-alerting.md) |
| 15 | Published summaries and public media (security). Visitors and members send photos in, an administrator approves them, and everyone can see them, without the sender's details or the photo's location data. | kn-dev | platform | `files.public-media` (new) | 04 | kn-files, kn-edge, core's internal routes | ✅ native intake, publication and moderation gated; converter import in Phase 7, [spec](15-privacy-projections-public-media.md) |
| 17 | Form documents (security). A PDF form somebody else designed (a government form, a mandate) is mapped once as the config type `form-templates`, then started for a record, prefilled, answered and signed through the public API by the tenant's own app. Core renders and stores the signed PDF, and writes the answers to the tenant's collections in the same transaction. Includes a New page for document templates that opens an editor. | kn-core, kn-protocol, kn-shell, kn-dev | core | `documents.forms` (new), `documents.e-signature` | 12 | kn-core `core-documents/`, `documents-render/`, `core-wasm`; new: kn-core `form_documents.rs`, `form_documents/` | ✅ built and gated, [spec](17-form-documents.md) |
| 18 | Form layouts (security). A form template takes a layout designed from scratch in place of an uploaded PDF: core draws it once into a blank PDF, reads where each answer box landed, and from there it is slice 17 unchanged. Document templates gain the blocks a ruled form needs: a static grid with merged cells and borders, text sizes, a checkbox, a dot leader and a font with Arial's widths. | kn-core, kn-protocol, kn-shell, kn-dev | core | `documents.layout-blocks` (new), `documents.form-layouts` (new) | 12, 17 | kn-core `core-documents/`, `documents-render/`, `core-wasm`, `form_documents/` | 🟡 Part A (layout blocks) built and gated; part B is built with slice [p8/45](../p8/45-one-authoring-system.md), [spec](18-form-layouts.md) |

**Security slices:** 03, 04, 05, 08, 09, 10, 12, 14, 15, 17 and 18. Each spec gets the reviewer bot before Craig's
review. Each code PR names the security paths it touches and waits for Craig's GitHub review
(CLAUDE.md rule 10). An out-of-tree module repo keeps its own security paths and CODEOWNERS, as
kn-billing does (spec p4/12 C30), so a module slice adds its webhook verifiers, credential
handling and member routes to its own repo's list. Slice 04 adds `kn-files/` to kn-dev's list,
slice 03 adds the sandbox provisioning path, and slice 12 adds kn-core's documents crates and
routes.

### Each module: module repo, core, or data

| Module | Kind | Why |
|---|---|---|
| kn-alerting | **Out-of-tree tenant module repo** (Rust on `kn-module`) | Episode detection, matching, dedupe and bounded fan-out are code. Watches and the member pages are data (01). |
| kn-environments | **Core, no module** (03) | A sandbox is a tenant. A tenant module acts inside one tenant as its service principal, so it cannot create one. The jobs are plan/apply on the parent's tree, which core owns. Promotion and diff are already the git workflow. |
| kn-support | **Out-of-tree tenant module repo** | MIME parsing, sanitizing, webhook verification, threading and the SLA and auto-reply sweeps are code. |
| kn-campaigns | **Out-of-tree tenant module repo** | A throttled, resumable send to more recipients than a flow's map allows (`flows.map.max-items`, default 1000) is code. Recipients, templates, suppression and unsubscribe are data and kn-notify's. |
| kn-dataops | **Core, no module** (09) | A bulk write must run as the caller through the write pipeline. A module would run as its own principal and hold every grant, which is today's bypass. |
| kn-external-data | **Core, no module** (10) | `api-operation` is a `flow-tools` implementation kind (spec p3 design call 4). A module's egress hosts are fixed in its manifest, but an API's host is tenant data that must go through the tenant's allow-list and vault. |
| kn-scim | **Not built** (Q2). When built: a distribution module in kn-dev on `kn-module`, a protocol adapter over core's users and groups API | It needs nothing beyond the public API, as kn-mcp does. |
| kn-documents | **Core, no module** (12) | Generation must read as its caller and as a flow run's identity, with field security on every field; a module acts as its own principal, and a delegated token reaches only route calls (spec p5/01 D5). Templates are configuration, and only core defines config types. The renderer runs in core's wasm sandbox. |
| kn-files | **v2 platform module** in kn-dev (04) | spec p5 → Not in Phase 5: the `ModuleBlobs` port, a platform module with credential reads and event subscriptions. |
| kn-telehealth | **Not planned** (Craig, 2026-11-19) | → Rows moved out. |

A module repo builds on released SDK tags (CLAUDE.md → Releases). A slice that needs an SDK change
ships it in kn-dev first, then `sdk-release.yml` releases it, then the module bumps its pin.
`distribution.yaml` pins each module's image, as it pins kn-billing.

## Order and waves

The modules are independent lanes. Each module repo has one writer at a time, so its slices run
in their number order. The core slices (03, 09, 10, 12) touch different crates and may run side by
side. Specs may all be written now. Builds start when Q1 says a moving tenant uses the module.

| Wave | Slices | Can start when |
|---|---|---|
| 1 | 01, 03 | Q1 answered; these serve rows Craig already decided `port` |
| 2 | 02 (01) | as soon as 01 is built |
| any | 04 → 05 → 06 → 07; 08; 09; 10; 12 | Q1 says a moving tenant uses that module |
| per module | 11 | the module's last slice is built |

The longest lane is support: 04 → 05 → 06 → 07. Start it first if its tenants move first.
Within a wave, the order follows Q1's tenant order. Tenants that share users or integrations move
together (ROADMAP → Phase 7), so their modules are built together.

## Definition of done (every slice)

Phase 5's (→ [`../p5/README.md`](../p5/README.md#definition-of-done-every-slice)) applies. Phase 6
adds:

- **A module passes `kn-conformance`** in its own CI (`module-conformance.yml`) and in its gate
  (11).
- **Every inbound webhook has its negative cases**: a bad signature, a wrong or missing key, a
  replayed event id, an oversized body and another tenant's route. Each is a black-box case.
- **No tenant module reaches core except through the protocol** (spec p4 → Definition of done):
  no NATS, no database, no internal token. Its data goes through the public API as its service
  principal, and every access rule is core's (design call 4).
- **A custom component joins the catalog** through `registerComponent` with its descriptor, is
  placeable in the builder, and is used by a seeded view. No module page bypasses the view runtime.
- **Black-box cases** go in a new suite `acceptance/tenant-modules/`, one folder per module, tagged
  `forSlice('p6/NN')`. Core slices (03, 04, 09, 10) put theirs in the existing suites, each with
  `forSlice('p6/NN')`, so the Phase 1–5 gate lists ignore them. A module's own unit and
  integration tests run in its repo's CI.

## Design calls made by this plan

The slice specs inherit these. An extractor who finds one wrong changes it in its spec, with the
reason.

1. **A job core already does gets no module.** Sandboxes, bulk jobs and API operations are core
   features on the engines Phases 2–3 built (→ Each module). A module is a repo only where code
   must run that data cannot express. Data operations and external data then need no module repo,
   and environments needs none.
2. **A module is mostly its package** (spec p4 design call 1). Collections, fields, permissions,
   views, slot assignments, `job-types`, `scheduled-jobs`, `event-types`, `message-templates`,
   quotas and settings are package data, applied with provenance, so a tenant's edits survive an
   upgrade. The Rust covers only what data cannot: verifying webhooks, matching and fan-out, MIME
   and sanitizing, throttled sending.
3. **Tenant modules get no NATS.** Spec p1/05's module stream `KELTA_AVAILABILITY` is not built.
   Pollers post to a module route instead of a subject (Guiding rule 1: their port to Kelta
   Next's API happens in Phase 7), so `ingest[]` is not needed. Match summaries are module
   `event-types` rows (spec p4/05). The manifest item stays unbuilt until a module needs it (spec
   p4 → Not in Phase 4).
4. **Who sees what is core's rule, never a module's filter.** Member watches use owner scope.
   Module routes that act for a user check the route's declared permission. Their writes are the
   principal's, and the user's own reads go through the public API. A module never filters
   tenant data on a user's behalf.
5. **Inbound webhooks are public module routes, verified by the module** (spec p4/06), with
   dedupe on the provider's event id. There is one SNS verifier: kn-notify's (spec p5/13) moves
   into a kn-sdk-rust crate in slice 05, and kn-notify and kn-support both use it. The HMAC sender
   check stays in kn-support.
6. **All mail goes through `notify.send`.** Campaign mail is non-transactional, so suppression,
   `List-Unsubscribe` and bounce feedback are kn-notify's (spec p5/13), and campaigns keep no
   suppression list or unsubscribe link of their own. Support replies are transactional and carry
   kn-support's reply token, which is bound to the thread and is not a sign-in token.
7. **Every sweep is a module job type with a seeded `scheduled-jobs` row** (spec p4/04): SLA,
   auto-reply, campaign sends and alert fan-out. Each claims its work by a stamp in the same
   write, so a repeat sends nothing twice. Dry-run and shadow mode are module settings.
8. **Limits are quotas and settings** (spec p2/06): `campaignEmailsPerDay` and the send throttle.
9. **A custom component only where the catalog cannot express it**, and it then joins the catalog
   (ROADMAP → Phase 6): the sandboxed mail body. Every other module page is a seeded view.
10. **Environments use the config tree.** A sandbox's configuration is the parent's exported tree
    (spec p2/20), applied by plan/apply (spec p2/31), and a refresh is a plan. Promotion is a pull
    request with CI's plan and apply (specs p2/37, p3/15). Four-eyes approval is the pull
    request's review, and diff is the plan. Records, users and secrets never cross.
11. **Test stand-ins are real software, pinned by digest**, in Phase 6 overlays marked
    `x-kn-phase: 6`: MinIO. Signed SNS and HMAC test senders use test keys, as in spec p5/13.
    Mailpit is reused. No case reaches the internet.

## Rows moved out

| Row | Moved to | Why |
|---|---|---|
| `telehealth.chat`, `telehealth.scheduling`, `telehealth.provider-availability`, `telehealth.reminders`, `telehealth.video` | `drop` (not planned) | Craig, 2026-11-19: "lets skip telehealth". kn-telehealth is not planned, as kn-analytics was dropped (2026-11-17). |
| `telehealth.archival` | `drop` (not planned) | The same decision; it was `later` (0 rows). |

With kn-telehealth gone, nothing in Phase 6 needs record shares or a module realtime channel:
`core.authz.record-shares` stays `later` (1 tenant, 9 rows), and `channels[]` stays unbuilt.

## Cut or merged

| Item | Done by | Why the job is still done |
|---|---|---|
| `environments.promotions` (four-eyes, execute, rollback, remote push) | the git workflow (specs p2/37, p3/15) | A promotion is a pull request. Its review is the four eyes, CI's apply executes it, and a revert is the rollback. 0 promotions in prod. Moves to `drop` on approval. |
| `environments.snapshots-diff` | export and plan (specs p2/20, p2/31) | A snapshot is an export or a git commit, and a diff is a plan. 0 requests. Moves to `drop` on approval. |
| `campaigns.suppressions` | kn-notify's `email-suppressions` (spec p5/13), as a view in 08 | One suppression list for all non-transactional mail. |
| The unsubscribe part of `campaigns.tracking` | kn-notify's one-click unsubscribe (spec p5/13) | Open and click tracking stay `later` (0 requests). |
| `dataops.csv-import` | 09: a bulk insert job from a CSV file | The same job through one mechanism. It stays `later` until 09 is built. |
| `core.flows.http-callout` | 10: a raw call is an operation of a one-operation inline spec | One outbound tool, one egress and credential path. It stays `later` until 10 is built. |
| The module NATS stream `KELTA_AVAILABILITY` and `ingest[]` (specs p1/05, p4 → Not in Phase 4) | module routes and module `event-types` (design call 3) | — |

## Not in Phase 6

Each item is one slice when its first tenant needs it. The seam that keeps it cheap is named.

| Item | Usage | Seam kept |
|---|---|---|
| SCIM (`scim.users`, `scim.groups`, `scim.discovery`) | 0 requests, 0 clients (Q2) | a distribution module over core's users and groups API, authenticated as a connected app (spec p5/08) |
| `alerting.wins`, `alerting.seo-pages`, `alerting.alert-latency`, `alerting.synthetic-events` | 6 and 188 rows in 1 tenant; 0 requests | package collections and a module job type in kn-alerting |
| Push and SMS for alerts and escalations | `notify.push` `later`: 1 tenant, 2 devices; no SMS provider (Q4) | `notify.send`'s channel field (spec p4/07) |
| `dataops.data-export`, `dataops.dedup-merge`, `dataops.mass-edit` | 0 requests | 09's job type (export and mass edit are job kinds), list-view actions |
| `external-data.materialize`, `external-data.storage-adapters`, `mcp.admin-api-spec-tools` | 0 requests; no collection uses an adapter | 10's operation index; spec p1/07's storage-adapter dispatch |
| OAuth 2.0 credential types for API calls | today's CALL_API never mints an OAuth token (spec p3/05 §4) | a `credential-types` entry and a refresh job type |
| Files beyond attachments (`files.notes`, `files.media-fields`, `files.image-transforms`, `files.file-serving`) | 0 requests | 04's store and presign port |
| Record shares (`core.authz.record-shares`) | 1 tenant, 9 rows | spec p2/14's Cedar row predicates |
| Mailing a document (`documents.mailing`) | new; right after slice 12 if a tenant asks for it (spec p6/12 Q3) | attachments in a new `kn-notify.send` version and the email step; `document.generated` is the trigger |
| Quote acceptance and e-signature (`documents.quote-acceptance`, `documents.e-signature`) | new; when a tenant sells quotes online (spec p6/12 Q3) | a public, signed, expiring document link and an acceptance record |
| A raw Typst template mode | not planned while blocks suffice (spec p6/12 Q2) | a template `source` alternative compiled by the same guest |

## Carried from earlier phases

| Deferred | Slice |
|---|---|
| `ingest[]` for kn-alerting, `storageAdapters[]` for kn-external-data (spec p4 → Not in Phase 4) | not built (design call 3; storage adapters → Not in Phase 6) |
| `channels[]` for kn-telehealth (spec p4 → Not in Phase 4); `KELTA_VIDEO_SESSION`, `KELTA_CHAT` (spec p1/05); chat components (spec p1/11); `videoMinutesPerMonth`, `telehealthEnabled` (spec p2/06) | not built: kn-telehealth is not planned (→ Rows moved out) |
| `KELTA_AVAILABILITY` and its subjects "moved to kn-alerting (Phase 6)" (spec p1/05) | not built: 02 uses a module route and module `event-types` (design call 3) |
| Module quota key `campaignEmailsPerDay` (spec p2/06) | 08 |
| Sandboxes, `parentTenantId`, `MANAGE_SANDBOXES` (spec p1/06) | 03 |
| CLI `sandbox *` and `promote *` (spec p5 → Rows moved out) | 03; promotion is git (→ Cut or merged) |
| The `api-operation` tool kind; call API (spec p3 design call 4, → Not in Phase 3) | 10 |
| `api_key`, `basic_auth`, `bearer_token` credential types; the mailbox HMAC (spec p3/05 §4) | 10; 05 |
| The `DATA_EXPORT` job kind (spec p3 design call 2) | not in Phase 6 (0 exports) |
| Campaign unsubscribe and suppression reuse kn-notify's list and token (spec p5/13) | 08 |
| kn-files (spec p5 → Not in Phase 5, Q1 there) | 04, for its first consumer |

## The gate

Slice 11 reuses the phase-generalized runner (specs p2/39 to p5/23). Only what Phase 6 adds is
new. Spec [11](11-module-gates.md) holds the detail: one gate group per job a moving tenant
needs (`alerting`, `sandboxes`, `files`, `support`, `api-calls`), so the core slices 03, 04 and 10
get groups of their own rather than joining a module's (its D2). 08 and 09 joined as the groups
`campaigns` and `bulk-jobs` once built (spec 11 C9, 2026-12-08). The `documents` group joins on
2026-12-30 with the existing p6/12, p6/17 and p6/18 part A cases (spec 11 C16). The browser-push
and billing-external-return groups cover p6/14 and p6/16.

- **The gate list** `acceptance/gate/p6.yaml`, with `env: { KN_PHASE: "6" }`. It holds one group
  of entries per built module: its `acceptance/tenant-modules/<module>/` cases, its inbound webhook
  cases, the module's core-slice cases (03, 04, 09, 10 where it uses them) and a `kn-conformance`
  probe against it. It does not repeat the Phase 1–5 entries (Q3).
- **Later-phase cases by rule** (Craig, 2026-11-02): a case tagged `forSlice('p7/…')` or later is
  out of the Phase 6 gate.
- **The stacks**: Phase 6 overlays (`compose/overlays/p6.yaml`, `compose/overlays/p6.test.yaml`,
  `compose/overlays/split.p6.yaml`, `compose/overlays/split.p6.test.yaml`, and their gate overlays, each
  `x-kn-phase: 6`). They add the built modules as registered versions, and the stand-ins of
  design call 11, each by digest in `distribution.yaml`.
- **Exit, per group**: its group passes twice in a row on both topologies, on a platform whose
  Phase 5 gate passed: `reports/p5-gate.json` with the same `platform.commit` and the same digest
  for every image the Phase 5 stack runs (Craig, 2026-11-23, spec 11 Q1). Runs are counted per
  dispatch: up to 3 diagnostics, then the pair; a group that fails in the pair gets one re-pair of
  itself alone (spec 11 Q2). Then:
  - commit `reports/p6-<group>-gate.json`;
  - turn its rows green in the inventory;
  - note it in ROADMAP's Phase 6 status.

  Then that module's tenants can move (ROADMAP → Phase 7). Phase 6 closes when every module that
  Q1 kept is gated; there is no `phase-6` run of its own.

## Questions for Craig

Product calls only, each with a recommendation. Everything else above is a design call made by
this plan.

- **Q1. Which tenants move first, and which of these modules does each use?** A module is built
  only when a tenant due to move uses it. Prod usage per module is in the table above.
  *Recommendation:*
  - Build alerting (01, 02) and sandboxes (03) first, in your tenants' move order, since you
    already decided their rows `port`.
  - For each of support (04–07), campaigns (08), bulk jobs (09) and API calls (10), tell us
    whether a tenant due to move uses it. Each one with a yes becomes `port` in Phase 6. Each one
    with a no stays `later` and is built when its tenant is due.
  - Attachments (04) come with support, or earlier if a moving tenant has record attachments.
- **Q2. SCIM: wait?** 0 requests, 0 client tokens, and no self-service way to create a client.
  *Recommendation:* no slice in Phase 6. Its rows stay `later`, and it is one slice, a
  distribution module over the users and groups API, when a tenant's IdP needs provisioning.
  ROADMAP's Phase 6 line then lists it as waiting.
- **Q3. The Phase 6 gate: per module, without re-running Phases 1–5?** The Phase 5 gate must pass
  before any tenant moves (ROADMAP → Phase 7), and CI's affected set re-runs every touched suite on
  each change. *Recommendation:* each module's gate group runs alone, twice in a row on both
  topologies, on a distribution whose Phase 5 gate passed. A module's gate runs follow the budget
  you set for Phase 5 on 2026-11-19: up to 3 diagnostic runs, then the pair; ask before more. The
  alternative is one `phase-6` run of every Phase 1–6 suite once all kept modules are built, which
  would hold the first module's tenant back until the last module is built.
- **Q4. Alerts: email only at first?** Today a member picks push, email, SMS or webhook, and SMS is
  sent only on a paid entitlement. Kelta Next's kn-notify sends email. Push is `later` (1 tenant,
  2 devices), and there is no SMS provider. *Recommendation:* slice 02 sends email. Push joins as a
  kn-notify slice (`notify.push`) if the alerting tenant's members use it at the move, and SMS
  joins as a kn-notify provider if their plans sell it. The extractor of 02 counts the deliveries
  per channel in prod and puts the numbers in front of you with the spec.

## Decisions

- **kn-telehealth is not planned** (Craig, 2026-11-19: "lets skip telehealth"). Its six rows are
  `drop` (→ Rows moved out).

- **Q2, Q3 and Q4 are decided as recommended** (Craig, 2026-11-19: "Yes, as recommended"):
  - Q2: SCIM gets no Phase 6 slice. Its rows stay `later`.
  - Q3: each module's gate group runs alone, twice in a row on both topologies, on a
    distribution whose Phase 5 gate passed. The Phase 5 budget applies: up to 3 diagnostic
    runs, then the pair; ask before more.
  - Q4: slice 02 sends email only. Push and SMS join later, as kn-notify slices.

- **Q1 is decided** (Craig, 2026-11-19): three tenants move to Kelta Next and no others. Their
  use in today's prod decides each module. The counts below are for those three tenants
  together, as of 2026-11-19:
  - **Alerting (01, 02): built.** 1 tenant: 1 watch, 194 targets, 347 alerts.
  - **Sandboxes (03): built.** 1 tenant with an active sandbox.
  - **Support (04–07): built, attachments (04) with it.** 2 tenants: 3 mailboxes, and 21
    inbound mails in the last 30 days.
  - **API call (10): built.** 1 tenant: 7 active flows with an API-call step, and 77 runs in
    30 days. It has no API spec rows, so slice 10's spec import ranks below its call step, and
    the call step is built first.
  - **Campaigns (08): stays `later`.** 1 draft campaign, never sent.
  - **Bulk jobs (09): stays `later`.** None.

  The rows of 01–07 and 10 become `port`, `target.phase: 6`, each in its slice spec's PR. The
  rows of 08 and 09 stay `later`.
