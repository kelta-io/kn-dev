# Kelta Next — modular Rust rewrite (new project, parallel to kelta-io/kelta)

## Context

Craig wants the platform rebuilt as a small **core** plus **modules**, every backend service in
**Rust**, in a **new project** (new repos). Today's `kelta-io/kelta` stays as it is and keeps
running prod. When the new project passes the acceptance suite end to end, Craig decides which
one wins.

- **Core** = collections, storage engine, flows, approvals, permissions, security.
- **Modules** = everything else: gateway, identity (auth), AI, MCP, telehealth, billing,
  consumer alerting, support mailbox, analytics, notifications, … One repo per module. A module
  can add flow tools, collections and admin UI.
- **UI** = a thin shell that loads micro-frontends (MFEs) declared in module manifests.
- **Reference** = today's repo is the functional reference. A feature inventory and per-slice
  specs extracted from it are the working spec. Its e2e suite and harness are the starting
  roadmap, hardened first (see Specification approach and Acceptance oracle).

**Timing.** Phase 0 starts once the current plan (external modules, slice 9) reaches 9g: the
prod tenant runs the external Rust billing module and the JAR path is gone. Slice 9's protocol,
its `kelta-module` Rust SDK crate and the Rust billing module (9f) are the seeds of this project.

**Decisions (2026-10-31):**
- Identity is written in Rust, gated by the OpenID Foundation conformance suite and SAML
  interop tests. Never auto-merged.
- Repos are **private** under `kelta-io`; public later, once there is a winner.
- Cutover = **in-place migration** of the existing database: the new core keeps today's table
  shapes where it can; a migrator converts a clone of prod first.
- **Feature freeze on today's Kelta from the start of Phase 1** (bug fixes only). Every
  behavior-changing fix after that also updates its inventory row and adds a `kn-acceptance`
  test.
- This supersedes the 2026-10-30 "no big-bang Rust, auth stays Java" direction **for the new
  project only**; today's repo finishes slice 9 as planned.

Working name **Kelta Next**, repo prefix `kn-` (placeholder; rename before Phase 0 if wanted).

## Measured starting point

| Thing | Size |
|---|---|
| Worker | 91k Java lines (97k on main incl. slice 9 module host); 102 controllers; 95 system collections; 105 baseline tables + ~40 later |
| Runtime libs | 43k (query engine, storage, flows, JSON:API, NATS, 16 flow handlers) |
| Other services | gateway 13k, auth 13k, mcp 11k, ai 6k, billing module 2k |
| Verticals inside the worker | ~19.6k lines (21%): support mailbox 7.0k, telehealth 4.4k, consumer alerting 3.7k, SCIM 1.7k, campaigns 1.6k, analytics capture 0.5k |
| UI | `kelta-ui/app` 183k TS (121k non-test), 110 hardcoded routes; `kelta-web` packages 45k |
| Tests | 96 Playwright specs / 352 cases; harness 59 classes / 102 tests; ~197k Java test lines (do not port) |

**Reverse coupling to remove** — core code that knows about verticals today, and the generic
replacement each gets in protocol v2:

| Hardcoded in core today | Generic replacement |
|---|---|
| `TenantTierQuotas` keys (`telehealthEnabled`, `videoMinutesPerMonth`, `campaignEmailsPerDay`, AI tokens) | manifest `quotas[]`; governor page lists them; `POST /api/modules/self/quota/consume` |
| `SecurityAuditLogger` `VIDEO_*` enums | manifest `auditEvents[]`; `POST /api/modules/self/audit` |
| `TenantProvisioningHook` seeds PORTAL profile, mailbox + campaign permissions | `permissions.defines[]` + `profileTemplates[]` applied at install |
| `/api/telehealth/` Cerbos-advice exclusion; `GatewayStaticRoutes.SEGMENTS` (`chat`, `support`, `watches`, …) | module routes and legacy mounts, read from the registry |
| `NatsSubscriptionConfig` wires `AvailabilityEventListener`; streams `KELTA_CHAT`, `KELTA_VIDEO_SESSION`, `KELTA_AVAILABILITY`; Chat/Video payloads in `runtime-events`; gateway `ChatMessageBridge` | `ingest[]` (core-run JetStream queue-group bridge → module) and module realtime channels |
| `SearchController` → `AnalyticsCaptureService` | core platform event `search.performed`, modules subscribe |
| `DefaultEmailService` → campaign `TrackingTokenService` | tracking + unsubscribe owned by `kn-notify`; campaigns call `notify.send` |
| Vertical system collections registered for every tenant | module metadata packages, present only where installed |
| `StripeCredentialType` in runtime-core | module `credentialTypes[]` |

## Guiding rules

1. **Black-box compatible.** Same public surface as today: UI routes (`/{tenant}/…`), `/api/…`,
   `/scim/v2/**`, `/{slug}/mcp/{user,admin}`, OIDC endpoints, JSON:API shapes, error envelope and
   codes, inbound webhook URLs (Stripe, SES, LiveKit), NATS subjects external pollers use. The
   acceptance suite, CLI, MCP clients and external tenant frontends (the
   headless sites that call the API) then run against either stack. Internals are free to differ.
2. **The UI is restructured, not rewritten.** Today's React components become the standard
   catalog; today's pages become views or catalog components; today's URLs are the seeded
   default routes; `data-testid`s stay.
3. **One module contract for everything.** Gateway, identity, AI and billing ship the same
   manifest; they differ only in scope and trust tier.
4. **Contracts first.** Every cross-repo interface is OpenAPI / JSON Schema in `kn-protocol`
   before code; Rust and TS types are generated.
5. **Fix today's bug classes by construction** (each is a CLAUDE.md pitfall today):
   - Config registries mutate only inside a NATS-broadcast `ConfigChanged` handler, so a one-pod
     refresh cannot compile (Rule 1).
   - Tenant DB access needs a `TenantTx` (a transaction that ran
     `SET LOCAL app.current_tenant_id`); platform paths take a distinct `PlatformTx`. No sentinel
     tenant can exist (Rule 3).
   - Server-only fields are a `Secret<T>` with no `Serialize` impl.
   - No reflection, conditional beans or native-image hints: explicit wiring in `main()`, one
     typed **bootstrap** config struct (DB and NATS URLs, master keys) validated at startup
     (missing required value = refuse to start); every other knob is a runtime setting.
   - One explicit axum `Router` per service with a route-table snapshot test; edge routes come
     from the registry, never a hand-kept list.
   - Flow input has one shape at the boundary (no `$.input` double-wrap ambiguity).
   - Every remote call has an enforced timeout (flow `TimeoutSeconds` is parsed but never
     enforced today).
6. **Generic only** (Rule 0): no tenant-, customer- or brand-specific code in any repo.
7. **Standards + open source by default** (OIDC, OAuth 2.1, SAML, JSON:API, OpenTelemetry,
   SMTP, ES modules + import maps, Web Push). Proprietary providers only behind a provider port.
8. **Nothing hardcoded: code is mechanism, everything else is data.** Code implements engines,
   storage types and protocols. Anything a tenant or operator could want different is metadata
   (next section). Litmus test for every PR: *could two tenants want this different, or an
   operator want it changed without a deploy?* If yes, it is data with a seeded default.

## Data-driven platform

### The metadata contract

Every kind of configuration is a (system) collection, so it gets the whole contract **from the
framework, not per feature**:

| # | Every config type automatically has | Mechanism |
|---|---|---|
| 1 | a schema + server-side validator (structured errors with `source.pointer`) | its collection definition + optional validator hook |
| 2 | JSON:API CRUD, OpenAPI, `@kn/sdk` types | the generic query engine |
| 3 | an admin UI | generic system-collection editor (a view), or a custom editor component |
| 4 | MCP tools + CLI commands (`apply_<type>` keyed on its natural key, list/get/delete) | generated from the collection metadata |
| 5 | history, diff and one-click revert; "who changed what" | metadata versioning on every system collection |
| 6 | cluster-wide refresh | `ConfigChanged` NATS broadcast, generic per collection |
| 7 | package export/import + environment promotion | natural keys declared in metadata |
| 8 | provenance (`core` / `module:<id>` / `tenant`) so upgrades never overwrite a tenant edit | provenance rows |
| 9 | translatable labels and messages | i18n keys on every label field |
| 10 | permissions (who may read/change it) | Cedar policies, like any collection |
| 11 | impact analysis before rename/delete | the metadata dependency graph, extended to routes, views, components, flows, settings |

A `metadata-contract/` acceptance suite iterates **every** registered system collection and
checks 1–11, so a new config type cannot ship half-wired.

### Self-describing core

- Rust code declares only the **kernel metamodel**: `collections`, `fields`, `field-types`,
  `tenants`, `users`, `profiles`. Everything else today declared in the 15
  `<Area>SystemCollections` classes (95 collections) becomes **core's own metadata package**
  (`kn-core/metadata/system/*.json`, embedded in the binary, applied by the migrate job) — the
  same format modules ship. Core behavior binds to a system collection by name (hooks, engines).
- Core and modules are then symmetric: a module's collections, views, routes, flows, settings
  and catalogs are declared exactly like core's.

### Unified settings

One generic mechanism replaces config properties, tenant setting columns and hardcoded
constants:

- `setting-definitions` `{key, schema, default, allowedScopes, secret?, restartRequired:
  false, owner (core|module)}`, contributed by core and modules.
- `setting-values` `{scope, scopeId, key, value}`, resolved with precedence
  **platform → tier → tenant → profile → user** (allowed scopes per key), cached and
  NATS-invalidated.
- Every setting is editable in the UI (schema-rendered `JsonSchemaForm`), through API, MCP and
  CLI. Secrets are never settings; they are credentials in the vault.
- Only bootstrap values stay in environment variables: DB URL, NATS URL, the encryption master
  key, the module signing key.

### Catalogs (registries are data)

Each catalog has core entries, module entries (from manifests) and, where it makes sense,
tenant entries. UIs, validators, designers and generators read the catalog, never a code list.

| Catalog | Entries define | Tenant-defined entries |
|---|---|---|
| `field-types` | base storage type (closed, small: string, text, integer, decimal, boolean, date, datetime, json, uuid, vector, reference) + validation + formatter + renderer + masking default + search behavior | yes: e.g. Phone = string + pattern + formatter |
| `flow-tools` (step catalog) | key, input/output/config schema, editor, retry defaults, implementation (core, module action, **subflow**, **API operation**, script) | yes: subflows, API-spec operations, scripts become reusable tools without code |
| `trigger-types` | record, schedule, webhook, event topic, module trigger, form submit | — |
| `event-types` | every platform and module event with a payload schema | yes (custom `PUBLISH_EVENT` topics) |
| `permissions` | system permissions (today a hardcoded list seeded by `TenantProvisioningHook`) | — (modules add) |
| `profile-templates` | today's 7 built-in profiles as seed data | yes |
| `quotas` + `tiers` | quota keys (today `TenantTierQuotas`) and tier values | platform operator edits tiers |
| `job-types` | sweeps, retention, reindex, reminders, SLA escalation, digests — every `@Scheduled` loop today becomes a `scheduled-jobs` row of a job type, visible, pausable, configurable (dry-run is a setting) | schedules + parameters |
| `auth-methods` | password, magic link, OIDC, SAML, passkey, SMS OTP | which methods, order, MFA rules per profile |
| `providers` | email (SMTP/SES), SMS, push, storage, AI model, geo DB | which provider + credential per tenant |
| `credential-types` | typed credential schemas | — (modules add) |
| `notification-channels` | in-app, email, SMS, push, webhook | user channel preferences per event type |
| `message-templates` | every system email/SMS (invite, reset, magic link, alerts) with locale variants | override per tenant |
| `audit-event-types` | today's `SecurityAuditLogger` enums | — (modules add) |
| `components` | the UI catalog (descriptors) | composed views |
| `error-messages` | localized text per stable error code (codes stay a contract) | override wording |

### Hardcoded today → data in Kelta Next

| Hardcoded today (inventory) | Becomes |
|---|---|
| 95 system collections declared in Java | core metadata package |
| `FieldType` enum drives UI, validation, formatting | `field-types` catalog over a closed set of storage types |
| 13 hardcoded flow-step forms, 16 handlers wired in `FlowConfig` | `flow-tools` catalog; tenant subflow/API/script tools |
| System permission names + 7 profiles seeded in code | `permissions` + `profile-templates` |
| `TenantTierQuotas` keys and tier values | `quotas` + `tiers` |
| `@Scheduled` sweeps with `kelta.*.dry-run` properties | `job-types` + `scheduled-jobs` rows + settings |
| Rate-limit paths, budgets, exempt CIDRs, trusted proxies, CORS, session timeouts, password-reset limits in `application.yml` | settings (platform/tier/tenant scope) |
| kelta-auth Thymeleaf pages and mail wording | `auth-methods` + `message-templates` + themed identity templates (defaults reproduce today's markup and wording for the acceptance suite) |
| AI system prompts in `SystemPromptService`, model in env | `prompt-templates` + `providers` + settings |
| 69 hand-written MCP tool classes | tools generated from metadata (collections, exposed flows, module actions, system-collection `apply_*`); hand-written only for meta operations |
| Hardcoded routes, nav grammar, setup hub, widgets (UI section) | `ui-routes`, `ui-views`, `components`, slot assignments |
| UI strings in 6 JSON bundles shipped with code | base bundles seeded as data + tenant overlay; metadata labels translatable |
| Platform modules pinned in `distribution.yaml` | platform module registry in a platform-admin UI; `distribution.yaml` only seeds a fresh install |

## Product enhancements

**Foundational** ones are built into Phases 1–3 because retrofitting them later means touching
every config type. **Post-parity** ones wait for Phase 8, so they do not delay the cutover
decision; most become cheap once the foundation exists.

| Enhancement | What a tenant gets | When |
|---|---|---|
| Metadata contract + self-describing core | every config type has UI, API, MCP, CLI, history, packages, i18n for free | foundational (P1–P2) |
| Metadata history + revert + diff | undo any admin change; audit of who changed what; basis for promotion change sets | foundational (P2) |
| Unified settings with precedence | one place for every knob, per platform/tier/tenant/profile/user | foundational (P1) |
| Catalogs as data | field types, flow tools, permissions, quotas, job types, providers, templates editable or extendable without code | foundational (P2–P3) |
| Data classification on fields (`pii`, `sensitive`, `secret`) | drives masking defaults, anonymization, export redaction, retention, AI tool-result masking from one tag | foundational (P2) |
| Retention + erasure policies as data | per-collection retention, legal hold, GDPR erasure flows, all visible jobs | foundational (P3) |
| Event catalog with schemas | flow designer, outbound webhooks, module subscriptions and docs all list the same typed events | foundational (P3) |
| Generated MCP tools + CLI commands | every collection, exposed flow, module action and config type is agent-operable the day it exists | foundational (P2, `kn-mcp` P5) |
| Tenant-defined flow tools (subflow, API operation, script) | reusable automation building blocks without a module | P3 |
| Permission simulator + preview-as | "view this page / record / route as profile X" in the builder and the record page (Cedar WASM, instant) | P2 |
| Access-change analysis | the profile/sharing edit screen shows what the change grants or revokes before save (Cedar policy analysis) | P2 |
| Document templates | Typst templates as metadata, `GENERATE_DOCUMENT` flow tool, "Generate PDF" record action (invoices, letters, visit summaries) | P6 (`kn-documents`) |
| Excel import/export | `.xlsx` beside CSV in list export, bulk import and reports | P6 |
| Generated data dictionary + ER diagram + per-tenant API docs | living documentation of each tenant's app | P2 |
| Tenant templates | a new tenant (or sandbox) starts from a chosen template: modules, packages, profiles, theme | P2 |
| Declarative record lifecycles | per-collection state machine: states, allowed transitions, guards (formula), on-enter actions (flows), shown as a status path on the record | post-parity |
| Criteria-based sharing rules | share records matching a filter with a group/profile, maintained automatically | post-parity |
| Declarative custom API endpoints | `api-endpoints {method, path, input schema, target flow or query, permission}` under `/api/x/**`, included in the tenant OpenAPI | post-parity |
| Metadata change requests | four-eyes review of a change set before it applies (same mechanism as promotion) | post-parity |
| Tenant alert rules | "notify X when flow failures > N / quota at 80% / SLA breached", on the event + metric catalogs | post-parity |
| Multi-currency + units | currency table, rates, money field type, unit conversions | post-parity |
| Tenant test cases | saved flow test runs with sample input and expected output, run on every flow change | post-parity |
| Module marketplace | catalog of modules and packages with versions, install by click | post-parity ("Kelta Exchange", ⚪ today) |

## Target architecture

### Trust tiers and scopes

| Tier | Scope | Repos | May | Installed by |
|---|---|---|---|---|
| Core | platform | `kn-core` | everything; owns core tables | distribution |
| System module | platform, always on | `kn-edge`, `kn-identity` | internal API + NATS + private Postgres schema; sees every tenant | distribution |
| Platform module | platform deploy, per-tenant enable | `kn-notify`, `kn-files`, `kn-ai`, `kn-mcp`, `kn-observability`, `kn-webhooks` | module protocol + platform grants (serve a port to every tenant); optional private schema | distribution; tenant admin enables |
| Tenant module | per tenant | the rest | module protocol only; data through the public API as its service principal | tenant admin, by URL, with consent |

**Data rule:** tenant business data lives in **core collections** shipped as a metadata package,
so RLS, authz, FLS, masking, audit, realtime, search and the generic record UI apply for free.
A private schema is only for operational state that is not tenant business data (identity's
OAuth authorizations, AI token ledger). For the cutover, a module collection may **adopt** an
existing table (`tableName: chat_message`), so vertical data never moves.

### Core (`kn-core`) — Rust workspace, one binary + migrate job (≈95k of today's Java lines)

| Crate | Owns | Today's reference |
|---|---|---|
| `core-model` | the kernel metamodel only (`collections`, `fields`, `field-types`, `tenants`, `users`, `profiles`); loader for core's metadata package | `runtime-core/.../model/` |
| `core-metadata` | the metadata contract: generic validators, provenance, versioning + diff + revert for every system collection, natural keys, dependency graph, generated MCP/CLI descriptors | `MetadataDependencyService`, `PackageService` |
| `core-settings` | `setting-definitions` / `setting-values`, precedence resolution, cache + NATS invalidation | tenant setting columns, `application.yml` properties |
| `core-catalogs` | catalog registry (field types, flow tools, triggers, events, permissions, quotas + tiers, job types, auth methods, providers, credential types, channels, message templates, audit events, error messages) merged from core + modules + tenant | hardcoded enums and lists |
| `core-storage` | Postgres adapter, dynamic DDL + reconcile, snapshots + migration planner, RLS binding, storage-adapter dispatch | `PhysicalTableStorageAdapter`, `SchemaMigrationEngine` |
| `core-query` | JSON:API engine: filters, sorts, includes, sparse fields, pagination clamps, formula/rollup, owner scope, atomic ops, `_changes` | `DefaultQueryEngine`, `DynamicCollectionRouter` |
| `core-formula` | formula language, **also built to WASM** as `@kn/formula`, so UI and server never drift | `@kelta/formula` + server evaluator |
| `core-authz` | profiles, groups, **Cedar** policy compilation per tenant (profiles, sharing, owner scope, custom rules), in-process record + field checks, partial evaluation → SQL row predicates, policy-diff analysis, masking, encryption, server-only, record shares, delegated admin | `CerbosPolicyGenerator`, `CerbosFieldSecurityAdvice`, `RecordMaskingService` |
| `core-identity-data` | users (INTERNAL/PORTAL/SERVICE), PATs, connected-app registry, password-policy data (protocols run in `kn-identity`) | worker identity controllers |
| `core-flows` | engine (8 state types), JSONPath (RFC 9535), durable store, retry/catch, Wait/resume, triggers (record, webhook, cron, NATS), step catalog, core handlers (`CREATE/UPDATE/DELETE/QUERY_RECORDS`, `FIELD_UPDATE`, `DECISION`, `LOG_MESSAGE`, `TRIGGER_FLOW`, `HTTP_CALLOUT`, `OUTBOUND_MESSAGE`, `PUBLISH_EVENT`, `INVOKE_SCRIPT`, `SQL_QUERY`, `SUBMIT_FOR_APPROVAL`, `ANONYMIZE_USER`), scheduled jobs | `FlowEngine`, `runtime-module-*` |
| `core-approvals` | processes, steps, locking, inbox API | `ApprovalService` |
| `core-wasm` | the one sandbox (wasmtime, fuel + memory caps, WIT world `kn:extension`): tenant JS scripts via javy for flows, record scripts and scheduled scripts; module Wasm components (hooks, validators, field types) | `GraalVmScriptExecutor` |
| `core-outbox` | transactional outbox + relay to JetStream (`Nats-Msg-Id` de-dup, `LISTEN/NOTIFY` wake-up); `SKIP LOCKED` job queue shared by jobs, bulk work and flow steps | `NatsRecordEventPublisher`, `JdbcFlowStore`, bulk poller |
| `core-audit` | field history, record versions, security + setup audit, retention sweeps | `FieldHistoryHook`, `RecordVersionHook` |
| `core-tenancy` | tenants, custom-domain data, governor limits, packages export/import, metadata dependency graph, config health, credentials vault | `PackageService`, `MetadataDependencyService` |
| `core-search` | `tsvector` full-text index + `/api/_search` | `SearchIndexService` |
| `core-ui-meta` | the runtime UI model: `ui-routes`, views (`ui-views`, render contract v2 generalized), component catalog registry (descriptors from shell + modules), slot assignments, shell items, themes, layouts (+ tree endpoint), list views, saved views, menus (by route id), translations, quick actions, record types; view + route validators; `GET /api/ui/manifest` | layout tree, `PageRenderService`, `UiPageConfigValidator`, `list-views`, `ui-menus` |
| `core-modules` | **module host**: registry, plan/consent/install, service principals, signer + JWKS, invocation, event delivery, ingest bridge, breaker, UI-contribution aggregation (`GET /api/ui/manifest`) | slice-9 classes on main (`ExternalModuleRegistry`, `RemoteActionHandler`, `ModuleAssertionSigner`, …) |
| `core-events` | JetStream streams, `PlatformEvent<T>`, the `ConfigChanged` broadcast pattern | `runtime-events`, `runtime-messaging-nats` |
| `core-api` | axum routers, JSON:API error envelope, OpenAPI at `/api/docs` | worker controllers |
| `ui/` (TS) | core screens, built as catalog components + views: setup (collections, fields, layouts, list views, flows designer, approvals, users, profiles, groups, security settings, tenants, modules, packages, migrations), **Routes & Navigation**, **page/view builder** (today's `PageBuilderPage`, now editing any view), **component catalog** page, theme editor | `kelta-ui/app` pages |

### Modules

| Repo | Tier | Today's code (Java / UI) | Scope |
|---|---|---|---|
| `kn-edge` | system | gateway 13k | **Pingora**-based; tenant resolution (slug, custom domain), JWT + PAT (revocation via NATS KV watch), in-process Cedar route check, rate limits (GCRA + NATS KV sync), IP allowlist, geo, security headers + CSP, WebSocket realtime + presence, routing to core + module routes (SSE and WebSocket pass-through) |
| `kn-identity` | system | auth 13k + worker identity bits | OIDC/OAuth 2.1 provider (auth code + PKCE, refresh rotation, client_credentials, end-session), login/consent/MFA pages (TOTP, recovery, SMS OTP) rendered from themed `message-templates`-style identity templates, sign-in options from `auth-methods`, OIDC + SAML federation, magic links + headless portal auth, password policy/reset/history/lockout, sessions in NATS KV, passkeys (`webauthn-rs`), lifetimes and limits from settings, `/auth/direct-login` behind a test setting |
| `kn-notify` | platform | ~5.6k | SMTP default (SES, Twilio, FCM, APNs, Web Push behind ports), templates + merge fields, suppression, unsubscribe, tracking, in-app notifications + bell; tools `EMAIL_ALERT`, `SEND_NOTIFICATION`, `SEND_SMS`, `SEND_PUSH`; port `notify.send` |
| `kn-files` | platform | 2.2k | S3-compatible storage, presigned PUT/GET, attachments, notes files, media fields, image transforms, file serving, cleanup on record delete |
| `kn-ai` | platform | ai 6k + 0.6k / 2.6k | chat (SSE), proposals, governed agents, token ledger, embeddings (local `fastembed` default, hosted via `providers`) + semantic search (`VECTOR` stays a core storage type); port `embeddings.embed`; tools `AI_PROMPT`, `AI_AGENT` |
| `kn-mcp` | platform | mcp 11k | `rmcp` crate; admin + user toolsets at today's URLs; **tools generated from metadata**: per-collection CRUD/query, `apply_*` per config type, exposed flows, module actions; hand-written only for meta operations (export/diff/apply package); today's tool names kept as aliases |
| `kn-observability` | platform | 2.4k / monitoring pages | monitoring pages (52 e2e cases), request log, metrics API, per-tenant OTLP export |
| `kn-webhooks` | platform | 0.6k (Svix glue today) | native outbound webhooks: Standard Webhooks signatures, JetStream retries + dead letter (shared engine with module events), endpoint + delivery-log portal as views; replaces Svix |
| `kn-billing` | tenant | 2.3k (→ Rust in 9f) | plans, subscriptions, passes, entitlements port, Stripe webhook, quota hook |
| `kn-telehealth` | tenant | 4.4k / 2.8k | chat, scheduling, LiveKit video, archival + retention; catalog components chat-panel, appointment-scheduler, video-visit; console pages as views |
| `kn-alerting` | tenant | 3.7k | watch targets, watches, availability matcher (ingest), alert dispatch via `notify.send`, wins, SEO pages, portal signup |
| `kn-support` | tenant | 7.0k / 1.8k | mailboxes, inbound ingest (SES/HMAC), sanitizer, SLA sweep, replies, templates, auto-reply policy |
| `kn-campaigns` | tenant | 1.6k / 0.7k | mass email via `notify.send`, throttle, governor |
| `kn-analytics` | tenant | ~4.6k / 1.3k | reports (CSV, Excel, Typst PDF), dashboards + data API, end-user analytics viewer, analytics capture; Superset embed as an optional provider |
| `kn-documents` | tenant | new (PDF writer today) | `document-templates` (Typst as metadata), flow tool `GENERATE_DOCUMENT`, record action "Generate PDF" |
| `kn-scim` | tenant | 1.7k | SCIM 2.0 Users/Groups/Discovery |
| `kn-environments` | tenant | ~2.5k / 2.3k | sandboxes, cloning, four-eyes promotion |
| `kn-dataops` | tenant | ~2.9k / 0.8k | bulk jobs, CSV import, data export, duplicate detection + merge |
| `kn-external-data` | tenant | 2.0k | API specs, `CALL_API`, external REST/JDBC storage adapters, materialize from OpenAPI |

The page builder is no longer a module: views are how every module and tenant composes UI, so
the view runtime and builder are core. Out of scope: `kelta-marketing` (Astro site) stays where
it is.

### UI: shell + micro-frontends

**Today:** all 110 routes hardcoded in `App.tsx`; setup hub = hardcoded `CATEGORIES`; end-user nav
already metadata-driven (`ui-menus` → `navTabs.ts`) but with a closed path grammar. A module UI
bundle gets one global (`__keltaComponentRegistry`), cannot import `react`, cannot register a
route. Flow-step forms are a hardcoded chain in `TaskProperties.tsx`; page widgets,
`FieldControl`s, rail blocks and dashboard widgets are closed registries. Telehealth, mailbox,
AI chat and approval/chat counts are wired into the shell. No CSP; API URL is build-time only.

**Target: the whole UI is data, composed from one standard component catalog.** Nothing a
user sees — routes, nav, pages, record pages, slots, theme — is fixed in code or in a manifest.
Modules supply *defaults* and *components*; the tenant's metadata decides what renders where,
and an admin can change it at runtime with no deploy.

#### 1. Standard component catalog (`@kn/ui` + `@kn/blocks`, in `kn-sdk-web`)

Every module composes its UI from the same components. Each component ships a **descriptor**:
`{type, version, category, propsSchema (JSON Schema), slots, events, bindings, a11y notes,
testId rules}`. One descriptor drives the page-builder palette and inspector, server-side view
validation, MCP/CLI authoring, AI view generation and the live catalog page in setup.

| Layer | Components (seeded from today's code) |
|---|---|
| Primitives (`@kn/ui`) | Button, Input, Select, Combobox, Checkbox, Switch, DatePicker, Dialog, Drawer, Popover, Tabs, Card, Badge, Avatar, Tooltip, Toast, Menu, Table, Skeleton, EmptyState, Icon — from `components/ui` (shadcn/radix) + design tokens |
| Layout | Page, PageHeader, Section, Grid, Row, Column, Split, Stack, Tabs panel, Wizard/Stepper, Toolbar |
| Data blocks (`@kn/blocks`) | RecordList (table/kanban/calendar/gallery over `ListShell`/`ObjectDataTable`), RecordDetail (`RecordShell`), RecordForm, RelatedList, FieldValue, FieldControl, FilterBuilder, SearchBox, ActivityTimeline, Metric, Chart, DashboardGrid, Inbox list, FileUpload, JsonSchemaForm, Repeater |
| Communication | MessageList, MessageComposer, ConversationList, VideoRoom (lazy), NotificationList |
| Flow/automation | FlowRunButton, ApprovalActions, ActionButton (module action / flow / navigate) |

Rules: semver per component; a breaking change ships a new major beside the old one plus a
**view upgrader** (old views keep rendering); built-in `data-testid` derivation, so composed
views stay testable; i18n keys and tokens only, no hardcoded strings or colors (DESIGN.md
carries over).

#### 2. Three ways to build UI, all on the catalog

| Kind | What the module ships | Runs module JS? | Who may use it |
|---|---|---|---|
| **Declarative view** | JSON view (`UI_VIEW` metadata item): component tree + data sources + bindings + actions; the generalized page-builder render contract v2 | no | any module, incl. third-party; tenant admins (page builder) |
| **Custom component** | MFE export registered in the catalog with its own descriptor; then usable *inside* declarative views by `type` | yes | first-party (third-party once the iframe host exists) |
| **Custom screen** | MFE component bound to a route as an escape hatch | yes | first-party |

Most module UI should be declarative views: billing plans, mailbox admin and campaign lists are
lists, forms and detail pages over the module's own collections. Code is for what the catalog
cannot express (video visit, flow designer canvas), and once registered it becomes a component
every other view can reuse.

**View runtime** (in the shell): data sources = collection query, record by route param, module
route (`/api/modules/{id}/x/…`), service port, flow run; actions = navigate, run flow, call
module action, open dialog, submit form, toast; expressions and visibility rules use the
**formula engine (WASM)**, the same one the server uses; per-component error boundary and
Suspense; unknown `type` renders a visible placeholder, never a blank page.

#### 3. Runtime routing (routes are tenant metadata)

- New system collection **`ui-routes`** (per tenant): `{id, path pattern, area
  (setup|app|portal|public), target {kind: view|component|redirect|external, ref, params},
  chrome (shell layout), title, permission, profiles, enabled, order, source (module|tenant),
  overrides}`.
- **Modules contribute default routes** at install (provenance rows, like metadata provisioning);
  uninstall removes the ones the tenant did not edit. Core seeds today's 110 paths as defaults so
  the acceptance suite runs unchanged.
- **Admins change routes at runtime** on a "Routes & Navigation" setup page, and via MCP
  (`apply_route`) and CLI: rename a path, add an alias or redirect, point a route at a different
  view or component (swap a module's page for a tenant-built view), restrict by profile or
  audience (portal vs internal), disable, choose the app home.
- Server-side validation on save: path grammar, reserved prefixes (`/api`, `/auth`, `/ui`,
  `/ws`), collisions, target exists and is enabled, permission exists.
- Saved changes publish `kn.config.ui-route.changed.<tenant>` (NATS, Rule 1). Edge pushes it to
  connected shells over the realtime socket; the shell rebuilds the route tree in place
  (React Router data router with lazy route discovery, `patchRoutesOnNavigation`), with no
  reload. A route-manifest version stamp guards against a missed event.
- **Nav references routes by id**, not path strings: `ui-menu-items.routeId` replaces today's
  closed `navTabs.ts` path grammar, so renaming a path never breaks a menu. Setup hub entries and
  the command palette are generated from `ui-routes` (area `setup`) + `ui-setup-categories`.

#### 4. Runtime composition beyond routes

| Surface | Metadata (runtime-editable) | Module supplies |
|---|---|---|
| Record pages | layouts gain **slot assignments**: which view/component renders in `detail.tab`, `detail.rail`, `detail.actions`, `list.toolbar`, `form.section`, per collection / record type / profile, ordered | default assignments + components |
| Header items, overlays | `ui-shell-items` (badge source, placement, profiles) | components (inbox counts, AI chat FAB, visit banner) |
| Field rendering | `fieldTypeConfig.renderer` picks a catalog field control | field presentations |
| Dashboards | dashboard components reference catalog `type`s | dashboard widgets |
| Flow designer | step catalog `configEditor` = a view or component; default JSON-Schema form | action config schemas/editors |
| Theme | `ui-themes` per tenant: tokens, logo, density, dark mode | — |
| Settings | module settings JSON Schema → `JsonSchemaForm`, or a module view | settings schema |

#### 5. Shell, loading, trust

- **`kn-shell`** (React 19 + Vite) holds no feature pages. It owns tenant resolution, OIDC +
  PKCE login with per-tenant tokens and cross-tab refresh (port of `AuthContext`), React Query,
  the runtime router, view runtime, catalog registry, i18n with tenant overlay, theme, realtime,
  offline engine, PWA/service worker, telemetry, runtime config from `/config.json`.
- At boot (and on every config event) it loads **`GET /api/ui/manifest`**: the tenant's routes,
  menus, shell items, slot assignments, theme, the enabled catalog (descriptors + where each
  component's code lives), filtered by the user's permissions. Components load lazily on first
  render.
- **Loading = ES modules + an import map** of shared singletons (`react`, `react-dom`,
  `react/jsx-runtime`, `react-router-dom`, `@tanstack/react-query`, `react-hook-form`, `zod`,
  `@kn/ui`, `@kn/blocks`, `@kn/sdk`, `@kn/shell-api`, `@kn/formula`). Module UI = a Vite library
  build (`@kn/mfe-vite`) that externalizes them and emits `ui-manifest.json` (exposed
  components + descriptors) + hashed chunks. Chosen over Module Federation: a web standard, no
  bundler runtime.
- **Pinning:** at install/upgrade core fetches the build, checks each file's SHA-256 against
  `ui-manifest.json`, stores it in object storage, and serves it from the Kelta origin at
  `/ui/modules/{moduleId}/{version}/…` with import-map `integrity`. Never proxied live. Strict
  CSP (`script-src 'self'`).
- **Trust:** declarative views run no module code, so any module may ship them. Custom
  components are first-party only until a sandboxed-iframe host with a postMessage bridge
  exists (later phase).
- **Shared versions:** manifest peer ranges (`ui.shared.react: "^19.2"`,
  `ui.shared["@kn/blocks"]: "^1"`); install refuses what the running shell cannot satisfy.
- Core dogfoods it: setup pages and the record core are catalog components + views.

`@kn/shell-api` (for custom components): `useApi()` (tenant-scoped `@kn/sdk`), `useAuth()`,
`usePermissions()`, `useI18n()` (module namespace), `useTheme()`, `useRealtime()`,
`useNavigate()` / `useRoute(id)` (navigate by route id, so tenant renames never break links),
`useModuleSettings()`, `toast`, `registerComponent(descriptor, impl)`, typed props per slot.

### Module protocol v2 (the expanded interface)

Base: slice 9 v1 (`docs/module-protocol/openapi.yaml`) — manifest, ES256 assertions with
`body_sha256` + `htm`/`htu`, JWKS from core, per-call service-principal token, actions, hooks,
events (at-least-once + dead letter), services, routes, webhooks, schedules, lifecycle, health,
host allow-list separate from the SSRF guard, breaker → `DEGRADED`, UI pin by hash. v2 adds:

| Need | v2 addition |
|---|---|
| Scopes + tiers | `scope: platform\|tenant`, `tier: system\|platform\|tenant`; platform modules come from the platform module registry |
| Execution mode per capability | `runtime: native\|wasm\|http` on each hook, validator, action, field type; a `wasm` entry points at a pinned component (`sha256`) implementing the `kn:extension` WIT world; sync hooks should be `wasm` |
| Flow tools with a real palette | `actions[]` + `displayName`, `category`, `icon`, `description`, `inputSchema`, `outputSchema`, `configSchema` (validated at save), `ui.configEditor`, `idempotent`, `retry`; `GET /api/flows/step-catalog` |
| Long-running tools | async actions: `202` + task token, `POST /api/modules/self/tasks/{token}`, flow state `WAITING_FOR_CALLBACK` (slice 9h) |
| Module flow triggers | `triggers[] {topic, payloadSchema}`; `POST /api/modules/self/events` → `kn.trigger.<tenant>.<module>.<topic>` |
| Module-to-module services | `provides[]` / `requires[] {port, optional}`; core brokers `POST /api/services/{port}/{op}`; install blocks on an unmet required port |
| External event ingest | `ingest[] {subject}`: core consumes the JetStream subject (queue group) and POSTs to the module; legacy subjects (`kelta.availability.event.*`) mapped for compat |
| Platform events | modules subscribe to core events beyond records (`search.performed`, `user.login`, `tenant.provisioned`) |
| Storage adapters | `storageAdapters[]`: the module serves CRUD for collections bound to its adapter (external REST/JDBC) |
| Admin UI + MFEs | `ui.exposes[]` (custom components + descriptors), `ui.shared` peer ranges, build pinned by hash (replaces v1's single `bundlePath`); routes, views, slot assignments and shell items are **defaults in the metadata package**, never fixed manifest data |
| Collections + their UI | metadata allowlist widened to `UI_VIEW`, `UI_ROUTE`, `SLOT_ASSIGNMENT`, `SHELL_ITEM`, `PAGE_LAYOUT`, `LIST_VIEW`, `DASHBOARD`, `REPORT`, `QUICK_ACTION`, `RECORD_TYPE` (natural keys), `FLOW` with explicit consent; tenant edits survive upgrade (upgrade diffs against provenance, never overwrites an edited row); `ownedCollections[]`; table adoption for cutover |
| Permissions + seeds | `permissions.defines[]` (new system permissions), `profileTemplates[]` |
| Catalog entries | one `catalogs` block: `fieldTypes[]`, `quotas[]`, `jobTypes[]`, `eventTypes[]`, `auditEvents[]`, `credentialTypes[]`, `messageTemplates[]`, `promptTemplates[]`, `providers[]`, `components[]` — the module joins the same catalogs core uses (storage types stay closed) |
| Settings | `settingDefinitions[]` with schema, default and allowed scopes; values sent on every invocation (replaces v1's single per-install `settings` object) |
| MCP exposure | `actions[].mcp: true` → `kn-mcp` exposes it under the caller's permissions |
| Streaming routes | SSE responses and WebSocket upgrades through edge |
| Realtime from modules | `channels[] {name, authorize}` + `POST /api/modules/self/realtime` |
| Legacy mounts | `routes[].mount: "/api/chat"` for system + first-party platform modules only, collision-checked, so today's URLs keep working |

System modules also get an **internal contract** (`kn-protocol/internal/`): principal
resolution (PAT lookup, user + profile + groups claims), tenant + custom-domain resolution,
route/module registry feed, compiled Cedar policy sets, rate-limit + IP-allowlist config, credential
verification, JIT provisioning, session revocation. They may use NATS; tenant modules never do.

## Repos (private, `kelta-io`)

| Repo | Contents |
|---|---|
| `kn-protocol` | protocol v2 OpenAPI + manifest JSON Schema, internal contract, public API snapshot (captured `/api/docs`, endpoint index, error catalog), event schemas; generated `kn-protocol-types` crate + `@kn/protocol`; `kn-conformance` CLI that checks a running module |
| `kn-sdk-rust` | `kn-module` (grown from 9f's `kelta-module`: assertion-verifying axum extractors, typed requests, manifest builder, platform client, `MockPlatform`); shared crates `kn-telemetry`, `kn-config`, `kn-jsonapi`, `kn-db` (`TenantTx`/`PlatformTx`), `kn-nats` |
| `kn-sdk-web` | `@kn/ui` (primitives + tokens), `@kn/blocks` (data blocks), `@kn/view-runtime` (view renderer, data sources, actions, upgraders), `@kn/shell-api`, `@kn/sdk` (port of `@kelta/sdk`), `@kn/formula` (WASM), `@kn/mfe-vite`; component descriptors + generated catalog docs (Ladle) + visual tests per component |
| `kn-core` | core workspace, core MFEs, migrations, `kn-migrate-from-kelta` |
| modules | one repo each (table above) |
| `kn-shell` | app shell |
| `kn-cli` | `kelta` CLI port (TS + Bun, as today) |
| `kn-acceptance` | the acceptance oracle, runnable against either stack; parity report |
| `kn-dev` | Compose dev stack (Postgres+pgvector, NATS, Garage, Mailpit, Keycloak, stripe-mock, LiveKit dev) plus the all-in-one binary, `just` recipes, clone script, **`distribution.yaml`** (pinned versions = one releasable platform), org reusable CI workflows, Renovate config, shared agent docs, `ROADMAP.md` (this plan), `inventory/features.yaml`, slice specs |

Module repo layout: `crates/`, `ui/` (optional), `manifest/` (manifest + metadata package),
`migrations/` (private schema, optional), `tests/`, `Dockerfile`, `CLAUDE.md`, `.claude/docs/`
(playbooks, architecture, status, concerns, testing), `/verify` skill, `SECURITY.md`.

Cross-repo discipline: protocol change → `kn-protocol` release → SDK release → consumers bump via
Renovate. The full-stack run always uses the pinned `distribution.yaml`.
Security repos (`kn-identity`, `kn-edge`, `kn-core` authz/modules paths, `kn-files` presign):
CODEOWNERS + required human review; never auto-merge (auto-merge has appeared on security PRs
unasked before — check after every PR create).

Licenses: `kn-protocol`, `kn-sdk-rust` and `kn-sdk-web` are **MIT**, the same as today's module
protocol and SDKs (decided 2026-10-31, kelta-io/kelta#2131), so a third-party module in any
language can use them. The license for core and the other repos is still open: today's platform
is AGPL-3.0-only.

CI runners: every `kn-*` workflow job uses `runs-on: kn-runner`. That is the homelab's self-hosted
pool, registered for the whole `kelta-io` org (homelab-argo `github-runner/deployment-kelta-io-org.yaml`).
Jobs never run on GitHub-hosted runners, because their minutes are billed for private repos. The pool
mounts the host Docker socket, so compose stacks run there. It has no Rust toolchain yet, so Rust jobs
install one. A heavy suite, such as the nightly parity run, may need its own larger pool; add one in
homelab-argo rather than falling back to hosted runners. `main` on every `kn-*` repo is protected by a
ruleset: changes land through a PR, and force-pushes and deletion are blocked.

## Architecture review: stack and runtime

### Principles

1. **Every stateful service must earn its place.** Each one is a deploy, a backup, an upgrade,
   a sealed secret and an outage mode (the memory log has Redis, Garage, Svix SSRF and
   Cerbos-latency incidents).
2. **Computation is a library, not a network hop.** Authorization, webhook signing, templating,
   PDF rendering and embeddings run in-process in Rust. Network services are for state and for
   media (Postgres, NATS, object storage, LiveKit).
3. **One implementation everywhere.** Rust logic that the browser or the database also needs is
   compiled once and shipped to all three: server (native), browser (WASM), Postgres (pgrx)
   where it pays.
4. **OSS licenses compatible with AGPL; standards at every boundary.**

### Infrastructure: keep, replace, drop

| Today | Recommendation | Why |
|---|---|---|
| PostgreSQL (CNPG) + pgvector + `tsvector` | **keep** | RLS, transactions and the data model are the platform. Search stays in Postgres so RLS and FLS cover it. Spike k evaluated **ParadeDB `pg_search`** (BM25 on pgrx): better relevance, but the Community edition refuses queries on hot standbys and an index build crashed a standby (HA is Enterprise-only), so `core-search` ships `tsvector` behind a search-backend trait with tuned semantics (OR ranked by score, `ts_rank` normalization 1, per-collection text-search config). `pg_search` returns only with a WAL-safe replica story ([spike k](spikes/k-pg-search/RESULT.md)) |
| NATS JetStream | **keep, use more of it** | already the event backbone; official Rust client; its **KV** (per-key TTL, watch) takes over Redis's session and revocation jobs |
| Redis | **drop** | sessions → NATS KV; PAT revocation → NATS KV *watch* (pushed to every edge instantly, no polling); caches → in-process `moka` with NATS invalidation (the pattern core already uses); rate limits → in-process GCRA (`governor`) with replica-aware budgets plus a 1 s usage sync through NATS KV; quota counters (AI tokens, video minutes) → Postgres, batched. Fallback if the Phase 0 spike fails: **Valkey** (BSD), not Redis (license changed twice since 2024) |
| Cerbos PDP (Go, gRPC, 320 MiB, ~27 ms checks, fail-closed breaker, 50-resource batches) | **replace with embedded Cedar** (`cedar-policy`, Rust, Apache-2.0) | in-process evaluation in microseconds, no sidecar, no breaker, no batch limit. Typed policies validated against a schema generated from metadata. **Partial evaluation** turns a list query's policy into a SQL predicate, so row filtering happens in the database instead of after the fetch. **Policy analysis** shows, on the profile-change screen, whether an edit widens access. Compiles to WASM, which powers the permission simulator in the browser |
| Svix (self-hosted, own Postgres + Redis, SSRF allow-list pain) | **replace with a native delivery engine** in `kn-webhooks` | same engine as module event delivery (JetStream redelivery, backoff, dead letter), signed per the **Standard Webhooks** spec; consumer portal is a set of views |
| Superset (Python) | **optional integration module only** | native reports and dashboards cover the product; Superset stays for tenants that want BI. Post-parity: an **Apache DataFusion** semantic layer whose table scans go through `core-query`, so tenant SQL can never bypass authz |
| MinIO in dev / Garage in homelab | **Garage everywhere** (Rust, S3 API) | one object store in dev, CI and prod; the code uses the `object_store` crate, so S3, GCS and Azure stay possible |
| LiveKit (Go SFU) | **keep** | no Rust SFU is close; official Rust server SDK |
| GraalVM polyglot JS | **replace with wasmtime + javy** (QuickJS compiled to Wasm) | one sandbox with fuel metering (deterministic timeouts), memory caps and capability-scoped host functions. Shopify Functions runs tenant code this way. The same runtime runs module Wasm components (below) |
| Spring Cloud Gateway | **Pingora-based `kn-edge`** (Cloudflare's Rust proxy framework) | production-grade pooling, HTTP/1.1 + 2, TLS, WebSocket and SSE proxying, graceful reload; edge logic is Pingora filters and does not hand-roll a proxy on hyper. Traefik stays the cluster ingress and sends the PROXY protocol, so the edge sees real client IPs |
| Spring Authorization Server | own Rust OP (decided) | borrow designs from **Rauthy** and **Kanidm** (both Rust, OIDC providers, licenses AGPL-compatible); `webauthn-rs` (from Kanidm) for passkeys |
| PDFBox | **Typst** (Rust typesetting library) | report PDFs today; also a data-driven product feature: `document-templates` (Typst source stored as metadata) + flow tool `GENERATE_DOCUMENT` (invoices, letters, visit summaries) |
| JavaMail + jsoup | **Stalwart mail crates** (`mail-builder`, `mail-send` with DKIM signing, `mail-parser`, `mail-auth` for SPF/DKIM/DMARC checks on inbound) + `ammonia` | DKIM signing fixes the From-domain and `Sender` deliverability work-arounds; the support mailbox can verify inbound mail itself. Optional: the **Stalwart** server (Rust) as the open-source MX for inbound, with SES as a provider |
| Hosted embedding API | **local default** (`fastembed` on ONNX Runtime, or `candle`) in `kn-ai`, hosted models behind the `providers` catalog | semantic search works with no third-party dependency (open-source default) |
| CNPG PgBouncer pooler | keep; evaluate **PgDog** (Rust pooler with sharding) post-parity | the path to the planned cell-based tenant routing |
| Grafana, Loki, Tempo, Mimir, Alloy | keep | traces, logs and metrics all over OTLP from `tracing` |

**Footprint.** Stateful services today: Postgres, Redis, NATS, Cerbos, Svix (+ its own Postgres
and Redis), Superset (+ its stack), object storage, LiveKit. Kelta Next: **Postgres, NATS, Garage,
and LiveKit (telehealth only)**; Superset optional.

### Application architecture

- **Modular monolith that deploys as services.** Every service and first-party module is a crate
  exposing `{manifest, axum Router, background tasks}`. Topology is configuration:
  - **all-in-one**: one binary with core, edge, identity and first-party modules, for dev, CI
    and small self-hosted installs (Postgres + NATS + one process, starts in about a second);
  - **split**: one pod per service for production.
  First-party modules call the platform through the `PlatformClient` trait, which has an HTTP
  and an in-process implementation. Both go through the same authz path, so behavior does not
  change with topology. `kn-acceptance` runs on both. Third-party modules are always remote.
  Repo-per-module stays; `kn-dev` builds the all-in-one binary from pinned crates.
- **Three execution modes for module code, one manifest** (`runtime: native | wasm | http`):

  | Mode | For | Latency | Isolation |
  |---|---|---|---|
  | native | first-party crates in the platform | in-process | trusted code |
  | **wasm** | synchronous hot paths from any module: before-save hooks, validators, field-type validation and formatting, computed values, tenant scripts | microseconds to ms | wasmtime component, fuel + memory caps, host functions via a WIT world `kn:extension` (read records through authz, log, allow-listed fetch) |
  | http | anything async or heavy, any language | network | separate process (slice 9 protocol) |

  Wasm hooks remove slice 9's worst risk: a remote before-save hook holding a pooled DB
  connection for up to 5 s inside a transaction.
- **Transactional outbox for every event.** Record and config changes write an outbox row in the
  same transaction; a relay publishes to JetStream with `Nats-Msg-Id` for de-duplication,
  woken by `LISTEN/NOTIFY`. Today a crash between commit and publish loses the event (flows,
  search index, webhooks); with the outbox it cannot.
- **Durable work on Postgres.** Outbox, jobs, bulk work and flow steps share one `SKIP LOCKED`
  queue family, transactional with the business write. No separate workflow server (Temporal,
  Restate) — Restate's license is not OSS, and both add a stateful service.
- **Shared Rust in the browser (WASM):** formula engine, metadata validators (views, routes,
  flows, settings JSON Schemas), Cedar permission simulator. The builders validate on every
  keystroke with the server's own code.
- **Optional pgrx extension** (post-parity): the formula engine in Postgres, so formula fields
  can be filtered, sorted and indexed in SQL.
- **Authorization model:** one Cedar policy set per tenant, compiled from profiles, groups,
  sharing, owner scope and custom rules; evaluated in-process in core and edge; recompiled on
  the NATS config event. Today's CEL custom rules are translated to Cedar conditions; a rule the
  translator cannot express is evaluated after Cedar by `cel-interpreter` and flagged on the
  config-health page.
- **Code conventions:** hexagonal crates (domain traits, Postgres/NATS adapters), native async
  fn in traits, `tokio` `JoinSet` + `CancellationToken` for graceful shutdown, `thiserror`
  mapped to the JSON:API envelope, `[workspace.lints]` with `unsafe_code = "forbid"`, edition
  2024, pinned `rust-toolchain.toml`, `jiff` for time zones and recurrence, `rust_decimal` for
  money, UUIDv7 for new ids.

### Library picks

Updated 2026-10-31 from the Phase 0 spike results ([`specs/p0/README.md`](specs/p0/README.md)).

| Concern | Pick |
|---|---|
| HTTP | axum 0.8 + tower-http on tokio; Pingora 0.9 for the edge proxy path. Pin tokio below 1.54 until Pingora stops building zero-capacity `BufStream`s (it panics on the first connection, spike i §5.1), and carry the WebSocket upgrade-loop patch until upstream fixes it (§5.2). Fallback: axum + hyper reverse proxy, 1–2 weeks (spike i §6) |
| SQL | sqlx 0.9 (offline-checked; `SqlSafeStr` keeps every dynamic SQL string greppable) for static SQL; sea-query for dynamic collection SQL; `SET LOCAL` tenant binding and `statement_timeout` in the pipelined `BEGIN` of each transaction; PgBouncer transaction mode works with the statement cache on (spike a §5) |
| Migrations | sqlx migrations per repo, tracked apart from Flyway history |
| Messaging, KV, cache | async-nats (JetStream + KV) on a pinned NATS server **≥ 2.11** (per-key TTL; 2.10 ignores the TTL header silently), `moka`, `governor` (spike h) |
| Authz | `cedar-policy` 4.14 (features `tpe`, `partial-eval`; + `cedar-wasm` in the browser), `cedar-policy-symcc` + cvc5 for access-change analysis, `cel-interpreter` fallback (spike b) |
| Crypto | `aws-lc-rs` for RS256 signing (constant time, key parsed once; byte-identical to today's Nimbus tokens, spike e §3); `jsonwebtoken` (`aws_lc_rs` backend) for verification; `p256`, `aes-gcm` (ciphertext-compatible with today), `bcrypt` (existing `{bcrypt}` hashes) + `argon2` (spike g). The `rsa` crate is banned in `cargo-deny` (RUSTSEC-2023-0071, no fixed release) |
| Identity | own serde types for the OP (`openidconnect` and `oauth2` are client libraries, and `openidconnect` 4 pulls in `rsa` unconditionally; spike e §3.4), `totp-rs`, `webauthn-rs`; SAML SP = `samael` 0.0.22 pinned exactly behind a `kn-saml` wrapper, with 4 fixes upstreamed or forked (spike f §4.1). xmlsec rules out a static musl image for identity: choose `distroless/cc` + the xmlsec `.so` set, Alpine (built, 12.3 MB), or a pure-Rust XML-DSig crate after it passes the same harness (spike f §5). Federation RP library still open |
| Flows, scripts, Wasm | `serde_json_path` (RFC 9535), `croner`, `wasmtime` (component model) + javy 9.1 (QuickJS: no `Intl`, always UTC; divergences listed in spike c §5); `rquickjs` is the viable fallback (spike c §8) |
| Templates, documents | `minijinja` (sandboxed; today's merge-field syntax as a compat layer), `typst` |
| Email | `mail-builder`, `mail-send`, `mail-parser`, `mail-auth`, `ammonia` |
| Files, images, data | `object_store`, `image` + `fast_image_resize`, `csv`, `calamine` + `rust_xlsxwriter` (Excel import/export) |
| Schemas | `jsonschema` (validation, also WASM), `schemars` (schemas from Rust types) |
| Integrations | `livekit-api`, `async-stripe`, `rmcp`, `pgvector`, `maxminddb`, `web-push`, `a2`, `altcha-lib-rs`; Anthropic over `reqwest` + SSE; `fastembed` |
| OpenAPI | `utoipa` (served docs), `progenitor`/`typify` (clients), `openapiv3` (spec import) |
| Observability | `tracing` + `opentelemetry-otlp` (traces, logs, metrics); today's metric names kept |
| Tests | `cargo-nextest`, `sqlx::test`, `testcontainers`, `wiremock`, `insta`, `proptest` |
| Build + CI | `cargo-chef` layers, `sccache` on Garage, `mold`, musl static binaries on distroless (not identity while it links xmlsec), `cargo-deny` (bans `rsa`; allow-list for the two RustCrypto generations, spike g §5), `cargo-machete`, `cargo-llvm-cov` ratchet, `cargo-cyclonedx` SBOM, cosign; a Renovate rule holding tokio for Pingora, plus a smoke test that proxies one request, since a compile-only CI misses the panic |

### Frontend tooling

| Today | Recommendation |
|---|---|
| Vite 7 (Rollup) | Vite on **Rolldown** (Rust bundler, Vite's own successor) |
| ESLint + Prettier | **Biome** (Rust; lint + format in one tool; React hooks and a11y rules) |
| `tsc` typecheck | **tsgo** (native TypeScript compiler) once stable; `tsc` until then |
| Tailwind v4 | keep (Oxide engine is Rust), Lightning CSS |
| Vitest, Playwright | keep |
| Capacitor | keep for now; evaluate **Tauri 2** (Rust core; desktop + mobile) for the native shell post-parity |

## Specification approach

A spec helps, but not as one document written up front. The spec has three layers. Two are
built once in Phase 0. The third is written per slice, just before the slice is built.

**Why not one complete spec up front:**
- Today's code is about 180k Java and 121k TS lines. A prose spec that faithful runs to
  thousands of pages. No agent can hold it, and it drifts from the code at the first bug fix.
- Phase 6 modules are built several phases after Phase 0. By then protocol v2 has moved, so an
  early spec is stale before anyone uses it.
- Prose cannot be run. Tests can.

**Why not port straight from the Java either** (what this plan implied so far):
- An agent that reads Java writes Java in Rust syntax. Spring structure, accidental behavior
  and known bugs come along (the `$.input` double-wrap, the unenforced flow timeout).
- Intent is buried. The code does not say which behavior is a rule and which is an accident.
- Nothing proves completeness. A feature with no e2e test can be left out silently, and about
  16 areas have no e2e coverage today.
- Some features should not be ported: UI-only stubs, dead code, features no tenant uses.

| Layer | What | When | Made by |
|---|---|---|---|
| 1. Feature inventory | `kn-dev/inventory/features.yaml`: one row per feature, the index of everything Kelta does | Phase 0, complete | generated, then grouped and decided by hand |
| 2. Contracts | public API snapshot, error catalog, event + manifest schemas (`kn-protocol`) | Phase 0 | generated from today's running stack |
| 3. Slice specs | `kn-dev/specs/<phase>/<slice>.md`: the rules for the features one slice builds | just before each slice | an extractor agent, from the reference code; reviewed by Craig |

### 1. Feature inventory

Row fields: `id`, `name`, `area`, `decision` (`port` \| `change` \| `drop` \| `later`), target
repo + phase, today's code paths, endpoints, system collections, UI routes, flow tools, MCP
tools, error codes, NATS subjects, jobs, settings, status (from `status.md`), prod usage, docs and
existing specs, acceptance tests.

- **Generated from lists that already exist:** endpoint index (405), error catalog (56), system
  collections (95), `App.tsx` routes (110), flow handlers, MCP tools (69), NATS subjects,
  `@Scheduled` jobs, `application.yml` properties, Flyway tables, `status.md` rows (87), e2e
  specs. A generator cross-references them. An item that no feature row owns (an endpoint, a
  route, a table) fails the check.
- **Existing specs are input, not rework:** 72 archived spec files across 12 areas
  (`.claude/docs/specs/_archive/`), 6 active specs, 16 `docs/authoring/` docs, `concerns.md`.
- **Prod usage decides `drop` and `later`:** 30-day request counts per endpoint (Loki/Mimir)
  and row counts per collection across tenants. Aggregate counts only, no tenant identifiers.
- **Gate:** every row has a decision. Every `port` or `change` row maps to at least one
  acceptance test, or states why it cannot be tested black-box.
- The inventory defines done: the parity report counts green inventory rows, not only tests.

### 3. Slice specs

Template:
1. **Scope:** inventory row ids.
2. **Behavior to keep:** numbered rules (R1, R2, …): invariants, validation, limits, edge cases,
   error codes, ordering.
3. **Deliberate changes:** where this plan differs (settings instead of properties, catalogs,
   Cedar, outbox, …).
4. **Not ported:** dead code, stubs, reference bugs. A reference bug that is fixed instead of
   kept is a behavior change and is listed in the parity report.
5. **Open questions** for Craig.
6. **Test map:** each rule → an acceptance test (black-box) or a unit test in the new repo
   (internal rule).

Per slice:
1. An **extractor agent** reads the inventory rows, the reference code, docs and existing specs.
   It writes the slice spec and the new acceptance tests.
2. The new tests pass on today's Kelta (the oracle rule).
3. **Craig reviews the spec, not the Rust code.** A wrong rule is cheapest to catch here.
   Security slices also get the reviewer bot on the spec.
4. An **implementer agent**, in a different session, builds from the spec, contracts and tests.
   It reads the Java only to answer a question the spec leaves open, and then fixes the spec in
   the same PR.
5. Spec, tests and code land together, and the slice's inventory rows turn green.

Bugs found in today's Kelta during extraction are fixed there as normal bug fixes (allowed
during the freeze; generic, with no identifiers, since that repo is public).

## Acceptance oracle (`kn-acceptance`)

**Today's suite is a roadmap, not a definition of done.**
- Playwright: black-box (no DB, NATS, Redis or log reads). Coupling: ~540 distinct
  `data-testid`s, kelta-auth form ids + wording, test-only `POST /auth/direct-login`,
  sessionStorage `kelta_auth_tokens`, Mailpit API.
- Shallow: ~223 of 352 cases only render or navigate; 28 pass on an empty tenant; Cerbos is
  **allow-all** in e2e, so no deny path is tested.
- **Zero e2e coverage:** FLS/masking, MFA, SAML, rate limits, RLS/encryption, files (no object
  store in the stack), AI, MCP, billing, sandboxes, SCIM, data export, i18n, presence, HTTP
  callout/SMTP send, formula/auto-number.
- Harness: 18 pure-HTTP classes port as-is; 25 plant/assert SQL (valid for core tables, since
  shapes are kept); 6 call the worker directly; 9 are SQL-only (not behavior).
- Other portable oracles: 114 router goldens (`runtime-core/src/test/resources/router-golden/`),
  endpoint index (`docs/authoring/endpoints.md`, 405 public endpoints), error catalog
  (`errors.md`, 56 codes), live-stack CI scripts (`templates-install-check.sh`,
  `templates-roundtrip-check.sh`, `quickstart-check.sh`, `mcp-smoke.sh`, `mcp-replay.sh`).

**Rule: a test enters `kn-acceptance` only after it passes on today's Kelta**, started from
published images by `kn-acceptance`'s own compose file (no change to the kelta repo). The new
stack must then pass the same file.

| Suite | Source | Work |
|---|---|---|
| `ui/` | the 96 specs, copied | env-only changes; strengthen shallow cases (assert effects, seed data) |
| `api/` | new `request` specs | port harness HTTP scenarios; replay router goldens; one status+shape test per endpoint-index row; error codes |
| `authz/` | new | **real generated policies** (Cerbos on today's stack, Cedar on the new one; same expected decisions): profile denies, FLS hidden/read-only/masked, owner scope, portal vs internal, delegated admin, included-resource authz |
| `identity/` | new | MFA, SAML vs Keycloak, OIDC brokering, connected-app grants, policy + lockout, refresh rotation, sign-out revocation |
| `platform/` | new | rate limits, IP allowlist, tenant isolation, files (Garage), lost-event check (kill the core mid-write; the flow and search index still see the change), SCIM, data export, i18n, presence, HTTP callout (WireMock), SMTP (Mailpit), end-to-end flow runs, formula, auto-number |
| `modules/` | new | billing (stripe-mock), telehealth (LiveKit dev), alerting, support, AI (stub Anthropic server), MCP (MCP client), campaigns, environments |
| `metadata-contract/` | new (new-stack only) | for **every** registered system collection: CRUD + validation errors, admin UI renders, generated MCP tool + CLI command work, history/diff/revert, package round trip, NATS refresh on a second pod, label translation, provenance kept across module upgrade; settings precedence; each catalog extended by a stub module |
| `ui-runtime/` | new (new-stack only, no old equivalent) | admin renames a route → old links redirect, nav still works; route retargeted to a tenant view; profile-restricted route; change appears in an open session without reload; module default view renders, is edited by the tenant, and the edit survives module upgrade; slot reassignment on a record page; theme change; invalid view/route refused with `source.pointer` |
| `scripts/` | CI scripts | unchanged, either stack |
| `migration/` | new | on a migrated prod clone: per-collection counts + checksums, sample reads, logins, PATs |

**Parity report:** nightly run against both stacks; publishes per-suite pass counts and green
inventory rows per phase. "Totally working" = every suite green and every `port`/`change`
inventory row green on the new stack, on one pinned `distribution.yaml`, twice in a row.

## Phases (each gate = named suites green on the new stack)

Phases 1–3 build the core mostly in sequence. Phase 4 can start after Phase 2. Phases 5–6 run in
parallel, one session per repo. Every phase is split into slices. Each slice
starts with a slice spec (see Specification approach) and ends in one PR, as today. **Each gate is an exit ramp:** stopping costs only the new project,
and the freeze on today's Kelta lifts.

**Phase 0 — Foundations + oracle (today's Kelta still ships features)**
1. Review the 9f Gate-0 numbers (build times, agent iterations, CI failures); last cheap stop.
2. `kn-dev`, org CI templates, agent docs (CLAUDE.md pitfalls translated to Rust), Harbor
   project `kn` + pull robot, homelab-argo `kelta-next/` app (namespace, CNPG database, DNS-01
   certs, sealed secrets — diff live vs git before sealing).
3. `kn-protocol` v2 + public API snapshot.
4. Feature inventory (see Specification approach): generator, grouping, a decision on every row.
5. `kn-acceptance`: all suites above, green on today's Kelta. Every `port`/`change` inventory row
   maps to a test or states why it cannot. Features merged during Phase 0 add their inventory
   row and test here.
6. Time-boxed spikes, each yes/no before Phase 1 (a "no" switches to the named fallback):

   | # | Spike | Pass criterion | Fallback |
   |---|---|---|---|
   | a | dynamic SQL + `TenantTx` RLS | RLS suite green, no sentinel path | — (blocking) |
   | b | **Cedar** replaces Cerbos | a decision table built from the `CerbosGeneratedPolicyIT` goldens + prod profiles gives identical allow/deny; every prod CEL custom rule translates or runs in the `cel-interpreter` post-check; partial evaluation yields a SQL predicate for owner scope + sharing | keep Cerbos as a sidecar behind the same `core-authz` trait |
   | c | wasmtime + javy | every script in a prod-clone `script` table gives the same output as GraalVM; p99 cold start < 5 ms with pre-initialized instances | `rquickjs` in-process with interrupt + memory limits |
   | d | formula WASM | passes the `@kelta/formula` vectors and the server evaluator's tests | — (blocking) |
   | e | OIDC provider skeleton | OIDF basic + config profiles pass | (decided: Rust stays; extend timebox) |
   | f | `samael` SP | SP- and IdP-initiated SSO + SLO against Keycloak | SAML lands last behind its interop suite |
   | g | compatibility | decrypt today's AES-GCM ciphertexts; verify `{bcrypt}` hashes | — (blocking) |
   | h | drop Redis | NATS KV sessions + revocation watch; GCRA + KV sync keeps a tenant within ±10 % of its budget across 3 edge replicas | Valkey |
   | i | Pingora edge | WebSocket + SSE pass-through, PROXY protocol, graceful reload under load | axum + hyper reverse proxy |
   | j | outbox | 1k writes/s with relay lag p99 < 100 ms; no lost event under `kill -9` | — (blocking) |
   | k | `pg_search` | relevance beats `tsvector` on a prod-clone query sample, RLS holds, CNPG custom image builds | `tsvector` |
   | l | ids | cost of converting `varchar(36)` ids to native `uuid` on a prod clone | keep `varchar(36)` |
- Gate: inventory decided; oracle green on today's stack; spikes answered; freeze begins.

**Phase 1 — Walking skeleton**: core (kernel metamodel + loader for core's metadata package,
metadata contract items 1, 2, 5, 6, 8, settings service, tenants, users, profiles read,
collections/fields with basic types, DDL, JSON:API CRUD, RLS, baseline migrations copied from
today's schema), identity (password login, auth code + PKCE, refresh rotation, direct-login flag, same
form markup), edge (Pingora; slug, JWT, routing, Cedar route check), transactional outbox,
**all-in-one and split topologies from day one**, shell with the **runtime router
fed by seeded `ui-routes`** (read-only yet) + catalog v0 (primitives, RecordList/Detail/Form) +
core screens for setup hub, collections and records.
- Gate: auth login/logout/unauthorized/real-sign-in/workspaces, collections-crud,
  collection-wizard, collection-fields, record-crud, record-list (~35 cases) + router goldens
  for CRUD.

**Phase 2 — Core breadth**: all field types, formula/rollup/auto-number, picklists, record types,
validation rules, unique constraints, includes, layouts + tree, list views + saved views,
menus, translations, quick actions, search, field history, record versions, packages,
dependency graph, config health, migration planner, governor limits, PATs, profiles/groups +
Cedar policy compiler + permission simulator (Cedar WASM), FLS, masking, encryption, server-only, owner scope, shares, delegated admin,
IP allowlist + rate limits + realtime + presence + custom domains (edge), `_changes`, atomic ops,
`/api/docs`; `kn-notify` minimal (SMTP, templates, in-app) for invites. **Runtime UI:** catalog
v1 with descriptors, view runtime, view builder (today's page builder generalized), Routes &
Navigation page, route edits with live update, menus by route id, slot assignments, shell
items, themes. **Data-driven:** full metadata contract (generated admin editors, MCP/CLI
descriptors, package round trip, translatable labels, impact analysis), catalogs for field
types, permissions, profile templates, quotas + tiers, providers, message templates, audit
events, error messages; data classification; permission simulator; data dictionary; tenant
templates; every edge/identity knob moved to settings.
- Gate: remaining collections + schema journeys, records (incl. record-parity ×2), list views,
  layouts, users/profiles/RBAC, security settings, PATs, search, realtime, navigation/home/menu
  builder, page builder + page-builder-v2 + custom page, setup, tenants, packages/migrations,
  profile dialog, visual baselines (~155 cases); `authz/`; `ui-runtime/`; `metadata-contract/`
  for every core config type; all router goldens; `api/` core rows.

**Phase 3 — Automation**: flow engine + core handlers, scripts, scheduled jobs, inbound
webhooks, NATS triggers, Wait/resume, approvals + inbox + locking, record scripts.
**Data-driven:** `flow-tools` catalog drives the designer (incl. tenant subflow, API-operation
and script tools), `trigger-types`, `event-types` with schemas, `job-types` (every sweep and
retention loop is a visible `scheduled-jobs` row), retention + erasure policies.
- Gate: flows, retention, step logging, webhook flows, scheduled jobs, scripts, approvals, inbox,
  email templates, notification bell (~40 cases); `platform/` flow runs; harness flow-wait.

**Phase 4 — Module host v2 + SDKs**: everything in protocol v2 incl. the **wasm runtime mode**
(WIT world `kn:extension`, Rust + JS guest SDKs), edge module routing incl.
streaming, custom-component loading (import map, pinning, `registerComponent`), module default
routes/views/slots provisioned with provenance, `@kn/mfe-vite`, `kn-module`, `kn-conformance`,
Modules page with consent; `kn-billing` (9f's Rust module on v2, UI as declarative views).
- Gate: modules + plugins specs, `modules/` billing, `ui-runtime/` module rows, conformance suite
  against billing and a stub.

**Phase 5 — Platform modules**: identity complete (MFA, federation, SAML, magic link + portal,
connected apps, policies, revocation); `kn-files`, `kn-ai`, `kn-mcp`, `kn-observability`,
`kn-webhooks`, `kn-notify` complete; `kn-cli` against the new stack.
- Gate: `identity/` + OIDF conformance (code flow, PKCE, refresh, client_credentials) + SAML
  interop; forgot-password, portal-login, connected-apps, oidc-providers, monitoring (52), CLI
  smoke + agent-authoring; MCP scripts + suite; `modules/` AI; `platform/` files.

**Phase 6 — Tenant modules (parallel)**: telehealth, alerting, support, campaigns, analytics,
SCIM, environments, data-ops, external data. Default to declarative views; a custom component
only where the catalog cannot express it (and it then joins the catalog).
- Gate: chat-console, scheduling, provider-availability, campaigns, analytics/dashboards/reports,
  bulk jobs + dedup, their `modules/` and `api/` suites.

**Phase 7 — Parity, migration rehearsal, decision**
- `kn-migrate-from-kelta`: requires a tagged source version (checks `flyway_schema_history`);
  keeps core tables in place, moves identity's OAuth tables to its private schema (sessions and
  refresh tokens are dropped — everyone signs in once; PATs survive), registers module
  collections that **adopt** vertical tables.
- Rehearsal: restore prod backup to a **new** CNPG cluster → migrate → full `kn-acceptance` +
  `migration/` suite → external tenant frontends against a staging
  hostname.
- Compare: p50/p99 per endpoint (replayed traffic), RSS, image size, start time, error rate.
- Decision doc for Craig: parity report, perf, open defects, ops readiness (runbooks, alerts,
  Grafana dashboards, backups), external security review of identity + edge (OWASP ASVS L2).
- Cutover if chosen: write freeze → final backup → restore to new cluster → migrate → switch
  ingress in homelab-argo → smoke. Rollback = switch ingress back to the untouched old stack and
  DB (writes made after cutover are lost, so keep the window short).

**Phase 8 — Post-parity enhancements** (only if Kelta Next wins, or in parallel with Phase 7 if
Craig wants): record lifecycles, criteria sharing, custom API endpoints, metadata change
requests, tenant alert rules, multi-currency, tenant test cases, marketplace. Each ships with
its `metadata-contract/` row and UI, and tests that join `kn-acceptance`.

## Risks

| Risk | Mitigation |
|---|---|
| ~180k Java lines to re-derive; freeze cost grows with time | phase gates as exit ramps; Phase 6 parallel; freeze starts only at Phase 1 |
| Hand-built OIDC provider is a security liability | OIDF conformance + ASVS review gate; no auto-merge; spike (e) before committing |
| `samael` SAML maturity | spike (f); fallback: SAML lands last, behind its interop suite |
| GraalVM → Wasm script behavior | spike (c) runs every prod script; mismatches listed before Phase 3 |
| Cedar decisions differ from today's Cerbos ones | spike (b) decision table; `authz/` suite runs the same expected decisions on both stacks; untranslatable CEL rules surface on config health |
| Dropping Redis makes rate limits approximate | ±10 % budget accepted by spike (h); `platform/` 429 tests; Valkey fallback |
| Wasm component model / JS-to-Wasm toolchain maturity | spike (c); javy is in production at Shopify; `rquickjs` fallback; HTTP mode always available |
| Pingora is a framework, not a finished proxy | spike (i); edge logic stays small (filters), axum + hyper fallback |
| Encryption / password-hash compatibility | spike (g); migrated-clone logins in `migration/` |
| Polyrepo overhead for agents | contracts first, pinned distribution, `kn-dev` clones all |
| Thin oracle passes a broken stack | Phase 0 hardening; tests must pass on today's stack first |
| Agents port Java structure, accidental behavior and bugs into Rust | extractor and implementer are separate agents; the implementer works from the slice spec, contracts and tests, not from the Java |
| A feature is left out silently | inventory generated from today's code; an item no row owns fails the check; parity counts inventory rows |
| Catalog or view schema churn breaks every module's UI | semver per component, majors side by side, view upgraders, server-side view validation on save and on module install |
| "Everything configurable" turns into a maze of knobs | opinionated seeded defaults; settings grouped by catalog with search; config-health rules flag risky values; protected settings need `MANAGE_PLATFORM` |
| Settings / catalog resolution on every request costs latency | resolved snapshot per tenant in memory, NATS-invalidated (same pattern as the collection registry); p99 budget checked in Phase 7 |
| Generated MCP tools differ from today's hand-written ones | today's tool names kept as aliases; `mcp-replay.sh` (50 calls) must pass unchanged |
| Runtime routing misconfigured by an admin locks users out | validator on save; setup area routes cannot be disabled or retargeted; route history with one-click revert |
| External consumers break (frontends, pollers, Stripe/SES/LiveKit webhooks) | legacy mounts, same URLs, staging-hostname rehearsal |
| Cutover data loss | migrate on a restored copy; old DB untouched; rehearsals |

## Verification

- Per slice: Craig reviews the spec before implementation starts; every rule in its test map has
  a passing test.
- Per PR: repo CI gates (Library picks table) + that repo's tests.
- Per phase: the gate's suites green on the pinned distribution, twice in a row; parity report
  published.
- Identity: OIDF conformance suite + SAML interop + `identity/` suite.
- Modules: `kn-conformance` against each module; `modules/` suite on the full stack.
- Cutover readiness: Phase 7 rehearsal on a restored prod copy passes everything, plus the
  external frontends.

## On approval

1. Update memory: new-project direction, the four decisions, the "nothing hardcoded" rule
   (metadata contract, settings, catalogs, runtime UI), the stack choices, the spec approach
   (inventory + contracts + just-in-time slice specs, extractor ≠ implementer), and that slice 9
   still finishes in today's repo first.
2. Nothing else until slice 9g lands. Then Phase 0 step 2 creates `kelta-io/kn-dev` (private) and
   commits this plan as `ROADMAP.md` — confirm with Craig before creating any repo.
