# Phase 6 — Tenant modules

Scope and gate: `ROADMAP.md` → Phases → Phase 6. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). The
inventory has 9 `target.phase: 6` rows (telehealth 5, alerting 3, environments 1). Each maps to
exactly one slice below, and none is moved out. Each row's `planned: slice p6/<n>` note names its
slice. ROADMAP's other Phase 6 modules have no Phase 6 rows: their rows are `later` drafts
(→ Where the other modules live). This plan maps those rows to slices too, and each of those
slices waits for Q1.

**Status (2026-11-19):** ⚪ Draft, for Craig's review. No slice has a spec. Legend of the Spec
column: ⚪ not specced, 🟡 spec reviewed, 🔵 building, ✅ built (the merged PRs).

**Scope.** Today's tenant-module jobs, each with the simplest design that does the job:

- **Telehealth.** Patients chat with staff, alone or through a queue. Staff claim, assign and close
  conversations. Providers publish their weekly availability, and staff book appointments for
  patients in the free slots. Patients get reminders and join a video visit.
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
- **SCIM** waits for a tenant that uses it (Q2).

`kn-analytics` is not planned (Craig, 2026-11-17).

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
- portal users and magic links, connected apps with `client_credentials`, kn-notify's
  suppression and one-click unsubscribe (Phase 5);
- the config tree, plan/apply, bundles and the git connector (specs p2/20, p2/31, p2/36, p2/37,
  p3/15).

**What production uses** (inventory `usage`, prod aggregates):

| Module | Usage |
|---|---|
| Telehealth | 1 tenant. Chat: 12,311 requests in 30 days. Scheduling: 9 appointments, 15 availability rules, 27 video sessions, 0 requests in 30 days. Archival: 0 |
| Alerting | 1 tenant, 3,054 rows (targets, watches, alerts); member watch API 23 requests in 30 days |
| Environments | 3 tenants, 19 sandboxes, 13 requests in 30 days; 0 promotions, 0 snapshot requests |
| Support | 2 tenants, 8 mailboxes, 46 inbound events, 134 console requests in 30 days |
| Campaigns | 2 tenants, 125 rows, 6 requests in 30 days; tracking 0 requests |
| Data operations | bulk jobs: 1 tenant, 6 jobs, 8 requests in 30 days; CSV import, export, dedup: 0 |
| External data | API specs: 1 tenant, 348 rows; call API: 12 active flow steps in 2 tenants; materialize and storage adapters: 0 |
| SCIM | 0 requests, 0 client tokens |
| Generic pieces the modules need | record shares: 1 tenant, 9 rows; attachments: 2 tenants, 22 files |

**Gate** (ROADMAP: "each module's slice tests, its inbound webhook cases included"): a module is
done when its gate entries pass on **both** topologies (→ The gate, Q3). A module is built only
when a tenant that is due to move uses it (Q1).

## Where the other modules live

ROADMAP's Phase 6 names eight modules. The inventory holds them as follows:

| Module | Its rows | Today | This plan |
|---|---|---|---|
| telehealth | `telehealth.*` (6) | 5 `port`/`change` Phase 6, reviewed; `telehealth.archival` `later` | 02–04; archival waits (0 rows) |
| alerting | `alerting.*` (7) | 3 `port`/`change` Phase 6, reviewed; 4 `later` | 05, 06; the 4 `later` rows wait |
| environments | `environments.*` (3) | `environments.sandboxes` Phase 6, reviewed; 2 `later` | 07; promotions and diff are done by git (→ Cut or merged) |
| support | `support.*` (5) | all `later`, draft | 09–11 (Q1); attachments need 08 |
| campaigns | `campaigns.*` (3) | all `later`, draft | 12 (Q1); tracking waits |
| data-ops | `dataops.*` (5) | all `later`, draft | 13 for bulk jobs (Q1); the rest waits (0 use) |
| external data | `external-data.*` (4), `mcp.admin-api-spec-tools` | all `later`, draft | 14 for specs and the call (Q1); the rest waits (0 use) |
| SCIM | `scim.*` (3) | all `later`, draft | no slice (Q2) |

No module's rows are missing from the inventory. A `later` row named in a slice below becomes
`port`, `target.phase: 6`, `decisionSource: reviewed` in that slice spec's PR, once Q1 says a
moving tenant uses it. Until then it stays `later`, and its `planned: slice p6/<n>` note records
the mapping only.

## Slices

| # | Slice | Repo | Kind | Inventory rows | Depends on | Security paths | Spec |
|---|---|---|---|---|---|---|---|
| 01 | Record shares and parent-controlled access (security). A user or group grant on one record (`record-shares`, a system collection), compiled into the Cedar row predicate (spec p2/14), so every read path, realtime's per-event check (spec p2/02 C3) and search honour it. A master-detail child can be marked readable and writable under its parent's access. A module grants shares as its service principal through the public API. Telehealth uses both: a booked appointment and a conversation are shared with their patient, and messages and participants follow their conversation. | kn-core, kn-protocol, kn-shell, kn-dev | core | `core.authz.record-shares` (`later` → 02's need, Q1) | — | kn-core `core-authz` | ⚪ |
| 02 | kn-telehealth: repo and chat. A new out-of-tree repo on `kn-module`, a tenant module. Conversations, messages, participants and queues are package collections. Starting, claiming, assigning, closing and read receipts are module routes, permission-checked, that write through the public API. Patients are portal users. A new message is an ordinary record event, so realtime delivers it to participants only (01). The `kn-telehealth.chat-panel` component comes in the module's UI bundle. The staff console and the patient chat are seeded views. | kn-telehealth, kn-dev | module repo | `telehealth.chat` | 01 | kn-telehealth's own list: member routes | ⚪ |
| 03 | kn-telehealth scheduling. Weekly availability rules in the provider's time zone, with date exceptions. Slots are computed from the rules minus booked appointments (`jiff`, DST-safe). Booking shares the appointment with the patient (01), and the confirmation mail carries an `.ics` file through `notify.send`. Reminders are a module job type with a seeded `scheduled-jobs` row, and the offset is a module setting. Components: `kn-telehealth.appointment-scheduler` and the availability editor. | kn-telehealth, kn-dev | module repo | `telehealth.scheduling`, `telehealth.provider-availability`, `telehealth.reminders` | 02 | kn-telehealth's own list: member routes | ⚪ |
| 04 | kn-telehealth video visits (security). A LiveKit access token is issued only inside the join window, under the module's `videoMinutesPerMonth` quota. The LiveKit API key is a manifest credential read, and LiveKit's host is a declared egress host. LiveKit's webhook is a public module route: the module verifies its signed JWT against the raw body's digest and drops duplicate event ids. Session lifecycle changes are module `event-types` rows that flows can start on, and recording consent is a module audit event. The `kn-telehealth.video-visit` component wraps `livekit-client`. The visit link opens the portal's visit page, which signs the patient in with the Phase 5 magic link (design call 10). | kn-telehealth, kn-dev | module repo | `telehealth.video` | 03 | kn-telehealth's own list: the LiveKit webhook verifier and credential | ⚪ |
| 05 | kn-alerting: repo, watch model and member watches. A new out-of-tree repo on `kn-module`. Targets, watches, alerts and deliveries are package collections. Watches are owner-scoped (spec p2/25), so members use the generic records API on their own watches: another member's watch answers `404`, and staff with the broader grants see or act for every member. The member pages are seeded portal views. | kn-alerting, kn-dev | module repo | `alerting.watch-model`, `alerting.member-watches` | — | none in kn-dev | ⚪ |
| 06 | kn-alerting ingest, matching and dispatch. Pollers post observations to a module route with a declared permission, as a connected app's `client_credentials` token (spec p5/08). There is no NATS subject (design call 3). A closed→open transition starts an episode. Matching writes one alert per watch, slot and episode before any send, and the fan-out runs as module job batches with a bounded size. Each delivery goes through `notify.send`, gated by the member's entitlements from kn-billing's `entitlements` port when billing is installed. A summary is a module `event-types` row that tenant flows start on. Email first; push and SMS are Q4. | kn-alerting, kn-dev | module repo | `alerting.availability-matcher` | 05 | kn-alerting's own list: the ingest route | ⚪ |
| 07 | Sandboxes (security). A tenant admin creates a sandbox: a child tenant (`parentTenantId`, spec p1/06) whose configuration is the parent's exported tree, applied through plan/apply. It holds no records, users or secrets. The requesting admin is invited to the sandbox (spec p2/17), with no one-time password. Refresh is a plan of the parent's current tree onto the sandbox, shown before it applies. Archive decommissions the sandbox and keeps its slug. Promotion is the git workflow (design call 11). The CLI's `sandbox` commands (moved here by spec p5 → Rows moved out) are API calls. | kn-core, kn-protocol, kn-shell, kn-cli, kn-dev | core | `environments.sandboxes` | — | new: kn-core's sandbox provisioning (it creates a tenant and an admin) | ⚪ |
| 08 | kn-files: attachments (security). A platform module in a new directory `kn-files/` of kn-dev, on `kn-module`, with an S3-compatible store behind a port (MinIO in the test stacks). Presigned upload and download for a record's attachments, a size limit and type allow-list per tenant setting, and cleanup on record delete through event delivery. Support's inbound attachments use it, and so do the 2 tenants with record attachments. | kn-files, kn-core, kn-protocol, kn-shell, kn-dev | platform module | `files.attachments` (`later`, Q1) | — | new: `kn-files/` whole (the presign and serving paths) | ⚪ |
| 09 | kn-support: repo, mailboxes and inbound mail (security). A new out-of-tree repo. Mailboxes, member access and inbound events are package collections. Inbound mail arrives on a public module route per mailbox: SES through SNS, checked by the SNS verifier moved into kn-sdk-rust (design call 5), or a generic HMAC sender with two secret slots in the vault. Dedupe by message id, MIME parsing, an allow-list HTML sanitizer, and thread resolution by the reply token, then by headers. Attachments go to kn-files (08). | kn-support, kn-sdk-rust, kn-notify, kn-dev | module repo | `support.mailbox-admin`, `support.inbound-ingest` (`later`, Q1) | 08 | kn-sdk-rust: the moved SNS verifier; kn-notify: its use of it | ⚪ |
| 10 | kn-support console and replies. Thread lists are list views of the module's collections. Claim, assign and status are module routes. A reply goes through `notify.send` with a reply-to token bound to the thread, after the suppression check and loop guards. The `kn-support.mail-body` component renders sanitized mail HTML in a sandboxed frame. | kn-support, kn-dev | module repo | `support.console` (`later`, Q1) | 09 | kn-support's own list: the reply token | ⚪ |
| 11 | kn-support SLA and auto-reply. A thread's due times are fixed at creation. The SLA sweep is a module job type that sends warnings and breaches to escalation contacts through `notify.send`. Reply templates are package collections, and a template matcher feeds a veto-only auto-reply policy. Shadow mode is a module setting, on by default, and the decision report is a view. | kn-support, kn-dev | module repo | `support.sla-escalation`, `support.auto-reply` (`later`, Q1) | 10 | none in kn-dev | ⚪ |
| 12 | kn-campaigns. A new out-of-tree repo. A campaign names a collection, its email field, a filter and a `message-templates` row. The recipients are resolved through the public API as the install's principal. A send is a module job that claims batches and mails each one through `notify.send` as non-transactional mail, so kn-notify's suppression list, one-click unsubscribe and bounce feedback apply (spec p5/13). It runs under a per-second throttle setting and the `campaignEmailsPerDay` quota. Stats come from the recipients' delivery states. Test send, schedule and cancel are included. The suppression admin page is a view of kn-notify's `email-suppressions`. | kn-campaigns, kn-dev | module repo | `campaigns.campaigns`, `campaigns.suppressions` (`later`, Q1) | — | none in kn-dev | ⚪ |
| 13 | Bulk record jobs (security). A core job type `records.bulk`: insert, update, upsert or delete from an uploaded CSV or JSON file. Each row goes through the write pipeline as the caller, so permissions, field security, validation and hooks apply to every row, unlike today's `MANAGE_DATA` bypass. Per-row results are a log collection, downloadable as CSV, and a job can be aborted. The jobs page is a seeded view. | kn-core, kn-protocol, kn-shell, kn-dev | core | `dataops.bulk-jobs` (`later`, Q1) | — | kn-core's write pipeline (`core-metadata/src/pipeline.rs`), record tools | ⚪ |
| 14 | API specs and the `api-operation` tool (security). `api-specs` becomes a tenant config type: an OpenAPI document imported inline or by URL through `kn-egress`, with its revision and operation index. Each operation becomes a `flow-tools` row of implementation `api-operation` (spec p3 design call 4), with input and output schemas from the spec. Core runs it through `kn-egress` to the spec's servers, which an admin approves into the tenant's egress allow-list, with a vault credential (`api-key`, `basic-auth`, `bearer-token` credential types). The step id is the idempotency key, and the timeout is enforced. The spec library page is a view. | kn-core, kn-protocol, kn-sdk-rust, kn-shell, kn-dev | core | `external-data.api-specs`, `external-data.call-api` (`later`, Q1) | — | kn-core vault and flow tools; kn-sdk-rust `kn-egress` | ⚪ |
| 15 | Module gates: `acceptance/gate/p6.yaml` and the runner wiring. Each built module's black-box suite, its inbound webhook cases and `kn-conformance` against it. The modules and their stand-ins join the gate stacks through Phase 6 overlays: a LiveKit dev server, MinIO, and signed SNS and HMAC test senders. | kn-dev | — | — | each module it gates | the test senders' keys and CAs, if any (rule 10, kn-dev's own) | ⚪ |

**Security slices:** 01, 04, 07, 08, 09, 13 and 14. Each spec gets the reviewer bot before
Craig's review. Each code PR names the security paths it touches and waits for Craig's GitHub
review (CLAUDE.md rule 10). An out-of-tree module repo keeps its own security paths and
CODEOWNERS, as kn-billing does (spec p4/12 C30), so a module slice adds its webhook verifiers,
credential handling and member routes to its own repo's list. Slice 08 adds `kn-files/` to
kn-dev's list, and slice 07 adds the sandbox provisioning path.

### Each module: module repo, core, or data

| Module | Kind | Why |
|---|---|---|
| kn-telehealth | **Out-of-tree tenant module repo** (Rust on `kn-module`, plus a UI bundle) | Guiding rule 9: no telehealth in core. Slots, the join window, LiveKit tokens and the LiveKit webhook are code. Everything else is its package: collections, views, permissions, quotas, job types, event types and templates. |
| kn-alerting | **Out-of-tree tenant module repo** | Episode detection, matching, dedupe and bounded fan-out are code. Watches and the member pages are data (05). |
| kn-environments | **Core, no module** (07) | A sandbox is a tenant. A tenant module acts inside one tenant as its service principal, so it cannot create one. The jobs are plan/apply on the parent's tree, which core owns. Promotion and diff are already the git workflow. |
| kn-support | **Out-of-tree tenant module repo** | MIME parsing, sanitizing, webhook verification, threading and the SLA and auto-reply sweeps are code. |
| kn-campaigns | **Out-of-tree tenant module repo** | A throttled, resumable send to more recipients than a flow's map allows (`flows.map.max-items`, default 1000) is code. Recipients, templates, suppression and unsubscribe are data and kn-notify's. |
| kn-dataops | **Core, no module** (13) | A bulk write must run as the caller through the write pipeline. A module would run as its own principal and hold every grant, which is today's bypass. |
| kn-external-data | **Core, no module** (14) | `api-operation` is a `flow-tools` implementation kind (spec p3 design call 4). A module's egress hosts are fixed in its manifest, but an API's host is tenant data that must go through the tenant's allow-list and vault. |
| kn-scim | **Not built** (Q2). When built: a distribution module in kn-dev on `kn-module`, a protocol adapter over core's users and groups API | It needs nothing beyond the public API, as kn-mcp does. |
| kn-files | **v2 platform module** in kn-dev (08) | spec p5 → Not in Phase 5: the `ModuleBlobs` port, a platform module with credential reads and event subscriptions. |

A module repo builds on released SDK tags (CLAUDE.md → Releases). A slice that needs an SDK change
ships it in kn-dev first, then `sdk-release.yml` releases it, then the module bumps its pin.
`distribution.yaml` pins each module's image, as it pins kn-billing.

## Order and waves

The modules are independent lanes. Each module repo has one writer at a time, so its slices run
in their number order. The core slices (01, 07, 13, 14) touch different crates and may run side
by side. Specs may all be written now. Builds start when Q1 says a moving tenant uses the module.

| Wave | Slices | Can start when |
|---|---|---|
| 1 | 01, 05, 07 | Q1 answered; these serve rows Craig already decided `port` |
| 2 | 02 (01), 06 (05) | as soon as its slices in brackets are built |
| 3 | 03 (02) | as above |
| 4 | 04 (03) | as above |
| any | 08 → 09 → 10 → 11; 12; 13; 14 | Q1 says a moving tenant uses that module |
| per module | 15 | the module's last slice is built |

The longest lane is telehealth: 01 → 02 → 03 → 04. Start it first if its tenant moves first.
Within a wave, the order follows Q1's tenant order. Tenants that share users or integrations move
together (ROADMAP → Phase 7), so their modules are built together.

## Definition of done (every slice)

Phase 5's (→ [`../p5/README.md`](../p5/README.md#definition-of-done-every-slice)) applies. Phase 6
adds:

- **A module passes `kn-conformance`** in its own CI (`module-conformance.yml`) and in its gate
  (15).
- **Every inbound webhook has its negative cases**: a bad signature, a wrong or missing key, a
  replayed event id, an oversized body and another tenant's route. Each is a black-box case.
- **No tenant module reaches core except through the protocol** (spec p4 → Definition of done):
  no NATS, no database, no internal token. Its data goes through the public API as its service
  principal, and every access rule is core's (design call 4).
- **A custom component joins the catalog** through `registerComponent` with its descriptor, is
  placeable in the builder, and is used by a seeded view. No module page bypasses the view runtime.
- **Black-box cases** go in a new suite `acceptance/tenant-modules/`, one folder per module, tagged
  `forSlice('p6/NN')`. Core slices (01, 07, 13, 14) put theirs in the existing suites, each with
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
   upgrade. The Rust covers only what data cannot: verifying webhooks, slots and join windows,
   LiveKit tokens, matching and fan-out, MIME and sanitizing, throttled sending.
3. **Tenant modules get no NATS.** Spec p1/05's module streams (`KELTA_CHAT`,
   `KELTA_VIDEO_SESSION`, `KELTA_AVAILABILITY`) are not built:
   - chat updates are ordinary record events, which realtime delivers after a read check per
     subscriber (spec p2/02 C3), so a module channel (`channels[]`) is not needed;
   - lifecycle and match summaries are module `event-types` rows (spec p4/05);
   - pollers post to a module route instead of a subject (Guiding rule 1: their port to Kelta
     Next's API happens in Phase 7), so `ingest[]` is not needed.

   The two manifest items stay unbuilt until a module needs them (spec p4 → Not in Phase 4).
4. **Who sees what is core's rule, never a module's filter.** Member watches use owner scope, and
   patients and chat participants use record shares and parent-controlled children (01). Module
   routes that act for a user check the route's declared permission. Their writes are the
   principal's, and the user's own reads go through the public API. A module never filters
   tenant data on a user's behalf.
5. **Inbound webhooks are public module routes, verified by the module** (spec p4/06), with
   dedupe on the provider's event id. There is one SNS verifier: kn-notify's (spec p5/13) moves
   into a kn-sdk-rust crate in slice 09, and kn-notify and kn-support both use it. LiveKit's
   JWT check and the HMAC sender check stay in their modules.
6. **All mail goes through `notify.send`.** Campaign mail is non-transactional, so suppression,
   `List-Unsubscribe` and bounce feedback are kn-notify's (spec p5/13), and campaigns keep no
   suppression list or unsubscribe link of their own. Support replies are transactional and carry
   kn-support's reply token, which is bound to the thread and is not a sign-in token.
7. **Every sweep is a module job type with a seeded `scheduled-jobs` row** (spec p4/04): reminders,
   SLA, auto-reply, campaign sends and alert fan-out. Each claims its work by a stamp in the same
   write, so a repeat sends nothing twice. Dry-run and shadow mode are module settings.
8. **Limits are quotas and settings** (spec p2/06): `videoMinutesPerMonth`,
   `campaignEmailsPerDay`, the send throttle and the reminder offset. Today's
   `telehealthEnabled` toggle goes, because installing the module is the switch.
9. **A custom component only where the catalog cannot express it**, and it then joins the catalog
   (ROADMAP → Phase 6): the chat panel, the appointment scheduler and availability editor, the
   video visit and the sandboxed mail body. Every other module page is a seeded view.
10. **No module signs anyone in.** Today's visit link mints a portal sign-in token. In Kelta Next,
    the link opens the portal's visit page, and a patient without a session signs in with the
    Phase 5 magic link (spec p5/10). All sign-in stays in kn-identity.
11. **Environments use the config tree.** A sandbox's configuration is the parent's exported tree
    (spec p2/20), applied by plan/apply (spec p2/31), and a refresh is a plan. Promotion is a pull
    request with CI's plan and apply (specs p2/37, p3/15). Four-eyes approval is the pull
    request's review, and diff is the plan. Records, users and secrets never cross.
12. **Test stand-ins are real software, pinned by digest**, in Phase 6 overlays marked
    `x-kn-phase: 6`: LiveKit's dev server and MinIO. Signed SNS and HMAC test senders use test
    keys, as in spec p5/13. Mailpit is reused. No case reaches the internet.

## Cut or merged

| Item | Done by | Why the job is still done |
|---|---|---|
| `environments.promotions` (four-eyes, execute, rollback, remote push) | the git workflow (specs p2/37, p3/15) | A promotion is a pull request. Its review is the four eyes, CI's apply executes it, and a revert is the rollback. 0 promotions in prod. Moves to `drop` on approval. |
| `environments.snapshots-diff` | export and plan (specs p2/20, p2/31) | A snapshot is an export or a git commit, and a diff is a plan. 0 requests. Moves to `drop` on approval. |
| `campaigns.suppressions` | kn-notify's `email-suppressions` (spec p5/13), as a view in 12 | One suppression list for all non-transactional mail. |
| The unsubscribe part of `campaigns.tracking` | kn-notify's one-click unsubscribe (spec p5/13) | Open and click tracking stay `later` (0 requests). |
| `dataops.csv-import` | 13: a bulk insert job from a CSV file | The same job through one mechanism. It stays `later` until 13 is built. |
| `core.flows.http-callout` | 14: a raw call is an operation of a one-operation inline spec | One outbound tool, one egress and credential path. It stays `later` until 14 is built. |
| `telehealthEnabled` quota key | installing kn-telehealth (design call 8) | — |
| Module NATS streams and `channels[]`, `ingest[]` (specs p1/05, p4 → Not in Phase 4) | record realtime, module `event-types`, module routes (design call 3) | — |

## Not in Phase 6

Each item is one slice when its first tenant needs it. The seam that keeps it cheap is named.

| Item | Usage | Seam kept |
|---|---|---|
| SCIM (`scim.users`, `scim.groups`, `scim.discovery`) | 0 requests, 0 clients (Q2) | a distribution module over core's users and groups API, authenticated as a connected app (spec p5/08) |
| `telehealth.archival` (transcripts, legal hold, retention purge) | 0 rows | kn-files (08) for the archive files; retention job types (spec p3/04) |
| `alerting.wins`, `alerting.seo-pages`, `alerting.alert-latency`, `alerting.synthetic-events` | 6 and 188 rows in 1 tenant; 0 requests | package collections and a module job type in kn-alerting |
| Push and SMS for alerts and escalations | `notify.push` `later`: 1 tenant, 2 devices; no SMS provider (Q4) | `notify.send`'s channel field (spec p4/07) |
| `dataops.data-export`, `dataops.dedup-merge`, `dataops.mass-edit` | 0 requests | 13's job type (export and mass edit are job kinds), list-view actions |
| `external-data.materialize`, `external-data.storage-adapters`, `mcp.admin-api-spec-tools` | 0 requests; no collection uses an adapter | 14's operation index; spec p1/07's storage-adapter dispatch |
| OAuth 2.0 credential types for API calls | today's CALL_API never mints an OAuth token (spec p3/05 §4) | a `credential-types` entry and a refresh job type |
| Files beyond attachments (`files.notes`, `files.media-fields`, `files.image-transforms`, `files.file-serving`) | 0 requests | 08's store and presign port |

## Carried from earlier phases

| Deferred | Slice |
|---|---|
| `channels[]` for kn-telehealth, `ingest[]` for kn-alerting, `storageAdapters[]` for kn-external-data (spec p4 → Not in Phase 4) | not built (design call 3; storage adapters → Not in Phase 6) |
| `KELTA_AVAILABILITY`, `KELTA_VIDEO_SESSION`, `KELTA_CHAT` and their subjects "moved to … (Phase 6)" (spec p1/05) | not built: 02, 04, 06 use record events, module `event-types` and module routes (design call 3) |
| Module quota keys `videoMinutesPerMonth`, `telehealthEnabled`, `campaignEmailsPerDay` (spec p2/06) | 04; dropped (design call 8); 12 |
| Chat components ship with kn-telehealth (spec p1/11) | 02 |
| Sandboxes, `parentTenantId`, `MANAGE_SANDBOXES` (spec p1/06) | 07 |
| CLI `sandbox *` and `promote *` (spec p5 → Rows moved out) | 07; promotion is git (→ Cut or merged) |
| The `api-operation` tool kind; call API (spec p3 design call 4, → Not in Phase 3) | 14 |
| `api_key`, `basic_auth`, `bearer_token` credential types; the mailbox HMAC (spec p3/05 §4) | 14; 09 |
| The `DATA_EXPORT` job kind (spec p3 design call 2) | not in Phase 6 (0 exports) |
| Campaign unsubscribe and suppression reuse kn-notify's list and token (spec p5/13) | 12 |
| kn-files (spec p5 → Not in Phase 5, Q1 there) | 08, for its first consumer |

## The gate

Slice 15 reuses the phase-generalized runner (specs p2/39 to p5/23). Only what Phase 6 adds is
new:

- **The gate list** `acceptance/gate/p6.yaml`, with `env: { KN_PHASE: "6" }`. It holds one group
  of entries per built module: its `acceptance/tenant-modules/<module>/` cases, its inbound webhook
  cases, the module's core-slice cases (01, 07, 08, 13, 14 where it uses them) and a
  `kn-conformance` probe against it. It does not repeat the Phase 1–5 entries (Q3).
- **Later-phase cases by rule** (Craig, 2026-11-02): a case tagged `forSlice('p7/…')` or later is
  out of the Phase 6 gate.
- **The stacks**: Phase 6 overlays (`compose.p6.yaml`, `compose.p6.test.yaml`,
  `compose.split.p6.yaml`, `compose.split.p6.test.yaml`, and their gate overlays, each
  `x-kn-phase: 6`). They add the built modules as registered versions, and the stand-ins of
  design call 12, each by digest in `distribution.yaml`.
- **Exit, per module**: its group passes twice in a row on both topologies, on one
  `distribution.yaml` hash whose Phase 5 gate passed. Then:
  - commit `reports/p6-<module>-gate.json`;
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
  - Build telehealth (01–04), alerting (05, 06) and sandboxes (07) first, in your tenants' move
    order, since you already decided their rows `port`. If the telehealth tenant moves first, its
    lane (01 → 02 → 03 → 04) starts first.
  - For each of support (08–11), campaigns (12), bulk jobs (13) and API calls (14), tell us
    whether a tenant due to move uses it. Each one with a yes becomes `port` in Phase 6. Each one
    with a no stays `later` and is built when its tenant is due.
  - Attachments (08) come with support, or earlier if a moving tenant has record attachments.
  - Record shares (01) come with telehealth, which needs them.
- **Q2. SCIM: wait?** 0 requests, 0 client tokens, and no self-service way to create a client.
  *Recommendation:* no slice in Phase 6. Its rows stay `later`, and it is one slice, a
  distribution module over the users and groups API, when a tenant's IdP needs provisioning.
  ROADMAP's Phase 6 line then lists it as waiting.
- **Q3. The Phase 6 gate: per module, without re-running Phases 1–5?** The Phase 5 gate must pass
  before any tenant moves (ROADMAP → Phase 7), and CI's affected set re-runs every touched suite on
  each change. *Recommendation:* each module's gate group runs alone, twice in a row on both
  topologies, on a distribution whose Phase 5 gate passed. A module's gate runs follow the budget you
  set for Phase 5 on 2026-11-19: up to 3 diagnostic runs, then the pair; ask before more. The
  alternative is one `phase-6` run of every Phase 1–6 suite once all kept modules are built, which
  would hold the first module's tenant back until the last module is built.
- **Q4. Alerts: email only at first?** Today a member picks push, email, SMS or webhook, and SMS is
  sent only on a paid entitlement. Kelta Next's kn-notify sends email. Push is `later` (1 tenant,
  2 devices), and there is no SMS provider. *Recommendation:* slice 06 sends email. Push joins as a
  kn-notify slice (`notify.push`) if the alerting tenant's members use it at the move, and SMS
  joins as a kn-notify provider if their plans sell it. The extractor of 06 counts the deliveries
  per channel in prod and puts the numbers in front of you with the spec.

## Decisions

None yet: this plan waits for Craig's review.
