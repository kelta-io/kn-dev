# Kelta Next — modular Rust rewrite (new project, parallel to kelta-io/kelta)

## Context

Craig wants the platform rebuilt as a small **core** plus **modules**, every backend service in
**Rust**, in a **new project** (new repos). Today's `kelta-io/kelta` stays as it is and keeps
running prod. Tenants move to the new project one at a time, each once its own migration gate
passes. After each move Craig decides whether to continue.

- **Core** = collections, storage engine, flows, approvals, permissions, security.
- **Modules** = everything else: gateway, identity (auth), AI, MCP, telehealth, billing,
  consumer alerting, support mailbox, analytics, notifications, … One repo per module. A module
  can add flow tools, collections and admin UI.
- **UI** = a thin shell that loads micro-frontends (MFEs) declared in module manifests.
- **Reference** = today's repo is the functional reference. It is not a target to match. A
  feature inventory decided by prod usage, plus per-slice specs, is the working spec. Kelta
  Next is not compatible with today's Kelta at any API (Guiding rule 1, revised 2026-11-02).

**Timing.** Phase 0 starts once the current plan (external modules, slice 9) reaches 9g: the
prod tenant runs the external Rust billing module and the JAR path is gone. Slice 9's protocol,
its `kelta-module` Rust SDK crate and the Rust billing module (9f) are the seeds of this project.

**Decision (Craig, 2026-11-17): `kn-ai` and `kn-analytics` are not planned.** "There is no need
to complete kn-ai or kn-analytics either. not sure i want those features any longer." Neither
module is built in any phase; their inventory rows are `drop`. `VECTOR` stays a core storage
type. Rows stay in the module tables below for history.

**Decision (Craig, 2026-12-30): reports are built after all, in core.** It reverses the decision
above for reports only. They are a core feature, not a module, on the record engine's own access
rules; AI that helps with a report uses the LLM step (spec p10/12). `kn-ai` and `kn-analytics`
stay not planned. Plan: [`specs/p11/README.md`](specs/p11/README.md) (Phase 11).

**Decisions (2026-10-31):**
- Identity is written in Rust, gated by the OpenID Foundation conformance suite and SAML
  interop tests. Never auto-merged.
- Repos are **private** under `kelta-io`; public later, once there is a winner. *Superseded
  2026-12-08: kn-dev is public, full history, Apache-2.0 (Repos → Licenses).*
- This supersedes the 2026-10-30 "no big-bang Rust, auth stays Java" direction **for the new
  project only**; today's repo finishes slice 9 as planned.

**Revised 2026-10-31: diverge on purpose.** Kelta Next improves many areas and slims the core,
so the two systems will not match for a long time, if ever. These replace the earlier
in-place-migration and feature-freeze decisions:
- **Compatible only at the external contract** (Guiding rule 1). Everything else may change, and
  each slice spec records how. *Superseded 2026-11-02: no compatibility at all (Guiding rule 1).*
- **Cutover = per-tenant migration.** A tenant moves when every feature it uses exists in Kelta
  Next. The move exports the tenant's metadata and data from today's Kelta, converts them,
  imports them, and ports that tenant's own apps where an API changed on purpose. Today's Kelta
  keeps serving every tenant that has not moved.
- **No platform-wide feature freeze.** Today's Kelta takes bug fixes, plus only the features a
  tenant that has not moved needs. A tenant's features freeze when its migration starts. Fixes
  to today's Kelta add no Kelta Next test.
- **The inventory is decided by prod usage.** A feature with no real use is `later`: it is built
  as a module or a slice when a tenant needs it.
- **A new database (2026-11-01).** Kelta Next never reads, writes or adopts today's database. Its
  schema is its own design, under the conventions in spec p1/02, and breaking changes to it are
  free; each table arrives with the slice that first uses it. Tenant data reaches it only
  through the per-tenant converter (Phase 7).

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

**Same jobs, best design** (Craig, 2026-11-01). Kelta Next does every job today's Kelta does for
its users: the jobs with real use, as the inventory records them. How it does each job is
designed fresh, with best practice and judgement: the simplest sound design that does the job
well. Today's code shows what users need done, not how to build it. Wherever possible the design
is data, configuration and dynamic metadata, not code (Guiding rule 8). The rules below follow
from this.

1. **Standards, not Java compatibility** (Craig, 2026-11-02: "drop java compat completely",
   "make sure we are still following JSON:API 100%"; spec ops/acceptance-in-kn-dev). Every HTTP
   API under `/api/**` and `/{slug}/api/**`, and kn-identity's JSON:API routes on the issuer base
   (`claim-links`, `auth/password/change`), follows JSON:API 1.1 exactly: media type
   `application/vnd.api+json`, document structure, resource objects, relationships, `include`,
   sparse fieldsets, sorting, pagination links, error objects. A shape another standard mandates
   follows that standard instead: OIDC/OAuth 2.0 endpoints, JWKS, health probes, the realtime
   socket (AsyncAPI); static UI files (the shell's HTML, scripts, styles and
   `config.json`) are files, not an API. Kelta Next's contract is kn-protocol's OpenAPI/AsyncAPI/JSON Schema
   (Guiding rule 4); no path, shape, status code or name is kept because today's Kelta has it.
   Each tenant's client apps, pollers and webhook senders are ported to Kelta Next's API during
   that tenant's Phase 7 move. Data migration stays (`kn-migrate-from-kelta`: metadata, records,
   users, password hashes, PATs): it imports data; it is not API compatibility. (Until
   2026-11-02 this rule kept a small external contract: record CRUD and its query grammar, OIDC,
   PATs, tenant resolution, `/api/me`, realtime, module routes, inbound webhook URLs and the
   availability poller subject.)
2. **The UI reuses what works; it does not match today.** Today's React components seed the
   catalog where they fit. Routes, markup and `data-testid`s are not a contract. UI tests are
   written against Kelta Next's own shell.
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
     typed **bootstrap** config struct validated at startup (only values needed before the
     settings service is reachable, values that cannot change while running, and secrets needed
     to reach the vault; spec p1/04 Q14)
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
9. **No telehealth in core.** Core, the system modules and the platform modules carry no
   telehealth or LiveKit code. That means no configuration, NATS streams or subjects, event
   payloads, quota keys, audit types, provider categories, catalog components, dev-stack
   services or library dependencies for chat, scheduling, provider availability, video visits or
   LiveKit. All of it lives in `kn-telehealth` (tenant tier), installed only where a tenant uses
   it, and declared through protocol v2 (`quotas[]`, `auditEvents[]`, `channels[]`,
   `triggers[]`, `webhooks[]`, catalog `components[]`). The LiveKit webhook URL is `kn-telehealth`'s
   own route. Portal users and magic-link sign-in are generic identity features and
   stay in core and `kn-identity`.
10. **Tenant config is code: one file format, plan/apply, git-backed** (Craig, 2026-11-02).
    Every tenant's configuration exports to one canonical file tree: one file per config item,
    named by natural keys, in the format of core's own metadata package, so bundles, module
    packages and a tenant's tree are one format. One plan/apply engine applies a tree to an
    environment through the same validators and pipeline as the UI; the plan shows creates,
    updates, deletes and destructive DDL before anything changes. The tree lives in git: a change
    made in a development environment is saved as a pull request, CI plans and applies it to the
    other environments, and environment drift is a non-empty plan. Secrets never enter the tree,
    only references to vault credentials. Where a general mechanism like this one does a job, a
    special feature for it is not built (spec p2 → Cut or merged).
    - **What is in the tree** (Craig, 2026-11-02; spec p2 → Decisions, Q2): every
      tenant-provenance row of every config type, tenant and profile setting values, and vault
      credentials by name. Never secrets, users, records (seed records only in a bundle,
      explicitly), history, logs, per-user items, or core, module and bundle rows the tenant did
      not edit. Environment-specific settings sit in a per-environment overlay.
    - **"Managed by git"** (Craig, 2026-11-02; spec p2 → Decisions, Q3): a tenant setting with
      `off` (default), `warn` and `block`. `block` makes the config UI read-only and refuses
      config writes that do not come through apply; `warn` keeps editing with a banner and shows
      the drift. `block` for production-like environments, `warn` for development.

## Data-driven platform

### The metadata contract

Every kind of configuration is a (system) collection, so it gets the whole contract **from the
framework, not per feature**:

| # | Every config type automatically has | Mechanism |
|---|---|---|
| 1 | a schema + server-side validator (structured errors with `source.pointer`) | its collection definition + optional validator hook |
| 2 | JSON:API CRUD, OpenAPI, `@kn/sdk` types | the generic query engine |
| 3 | an admin UI | generic config editor rendered from the type's JSON Schema, or a custom editor component |
| 4 | MCP tools + CLI commands (apply a config item by its natural key, list/get/delete) | one JSON Schema per config type, generated from the collection metadata; `kn config apply` of a config file instead of a command per type |
| 5 | history, diff and one-click revert; "who changed what" | metadata versioning on every system collection |
| 6 | cluster-wide refresh | `ConfigChanged` NATS broadcast, generic per collection |
| 7 | package export/import + environment promotion | the config tree: one file format by natural key, plan/apply, bundles, git (Guiding rule 10) |
| 8 | provenance (`core` / `module:<id>` / `tenant`) so upgrades never overwrite a tenant edit | provenance rows |
| 9 | translatable labels and messages | i18n keys on every label field |
| 10 | permissions (who may read/change it) | Cedar policies, like any collection |
| 11 | impact analysis before rename/delete | the metadata dependency graph, extended to routes, views, components, flows, settings |

A `metadata-contract/` acceptance suite iterates **every** registered system collection and
checks 1–11, the export → apply → export round trip included, so a new config type cannot ship
half-wired.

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
- `setting-values` `{scope, profileId?, userId?, key, value}` for tenant, profile and user
  values, and a platform table for platform and tier values, resolved with precedence
  **platform → tier → tenant → profile → user** (allowed scopes per key), cached and
  NATS-invalidated. Phase 1 stores platform, tier and tenant values; profile and user values
  come with the first setting that needs them (spec p1/04 Q26, Q29).
- Every setting is editable in the UI (schema-rendered `JsonSchemaForm`), through API, MCP and
  CLI. Secrets are never settings; they are credentials in the vault.
- Only bootstrap values stay in environment variables: values a process needs before the
  settings service is reachable, values that cannot change while it runs, and secrets needed to
  reach the vault. Required: DB URL, NATS URL, the encryption master key. Optional: the module
  signing key, DB password, pool size, listen port, OTLP endpoint and service name, and the log
  filter. The list and its checks live in `kn-sdk-rust` `kn-config` (spec p1/01). Each
  process adds its own in the same struct style (spec p1/04 Appendix A): the internal-call
  secret, its address of core, kn-identity's issuer and signing keys, kn-edge's upstream pool
  size and geo database path.

### Catalogs (registries are data)

Each catalog has core entries, module entries (from manifests) and, where it makes sense,
tenant entries. UIs, validators, designers and generators read the catalog, never a code list.

| Catalog | Entries define | Tenant-defined entries |
|---|---|---|
| `field-types` | base storage type (closed, small: string (`many` for arrays), text, integer, float, decimal, boolean, date, datetime, json, uuid, vector, bytes, reference) + companion columns (e.g. a currency code) + validation + formatter + renderer + masking default + search behavior; a computed type (formula, rollup) has no storage type | yes: e.g. Phone = string + pattern + formatter |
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

Phase 2 builds fewer catalogs than this list: a quota key is a setting definition, the audit
types are entries of `event-types`, profile templates are bundles, error wording stays in the
i18n bundles until translations, and `providers` waits for its second provider (spec p2 → Cut or
merged).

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
| kelta-auth Thymeleaf pages and mail wording | `auth-methods` + `message-templates` + themed identity templates (defaults start from today's wording) |
| AI system prompts in `SystemPromptService`, model in env | `prompt-templates` + `providers` + settings |
| 69 hand-written MCP tool classes | tools generated from metadata (collections, exposed flows, module actions, system-collection `apply_*`); hand-written only for meta operations |
| Hardcoded routes, nav grammar, setup hub, widgets (UI section) | `ui-routes`, `ui-views`, `components`, slot assignments |
| UI strings in 6 JSON bundles shipped with code | base bundles seeded as data + tenant overlay; metadata labels translatable |
| Platform modules pinned in `distribution.yaml` | platform module registry in a platform-admin UI; `distribution.yaml` only seeds a fresh install |

## Product enhancements

**Foundational** ones are built into Phases 1–3 because retrofitting them later means touching
every config type. **Phase 8** ones wait, so they do not delay the first tenant migrations;
most become cheap once the foundation exists.

| Enhancement | What a tenant gets | When |
|---|---|---|
| Metadata contract + self-describing core | every config type has UI, API, MCP, CLI, history, packages, i18n for free | foundational (P1–P2) |
| Metadata history + revert + diff | undo any admin change; audit of who changed what; basis for promotion change sets | foundational (P1: versions and the history, diff and revert API; P2: admin UI) |
| Tenant config as code (git-backed tenants) | a tenant's configuration as files: changes reviewed as pull requests, planned and applied per environment by CI, drift shown as a plan; samples and templates as bundles | foundational (P2: format, plan/apply, bundles, CI workflow; P3: the git connector) |
| Unified settings with precedence | one place for every knob, per platform/tier/tenant/profile/user | foundational (P1) |
| Catalogs as data | field types, flow tools, permissions, quotas, job types, providers, templates editable or extendable without code | foundational (P2–P3) |
| Data classification on fields (`pii`, `sensitive`, `secret`) | drives masking defaults, anonymization, export redaction, retention, AI tool-result masking from one tag | foundational (P2) |
| Retention + erasure policies as data | per-collection retention, legal hold, GDPR erasure flows, all visible jobs | foundational (P3) |
| Event catalog with schemas | flow designer, outbound webhooks, module subscriptions and docs all list the same typed events | foundational (P3) |
| Generated MCP tools + CLI commands | every collection, exposed flow, module action and config type is agent-operable the day it exists; the agent parity guard (spec p8/04) makes every API operation and system collection state its agent path, and p8/05–06 generate the tools from it | foundational (P2, `kn-mcp` P5, guard P8) |
| Tenant-defined flow tools (subflow, API operation, script) | reusable automation building blocks without a module | P3 |
| Permission simulator + preview-as | "view this page / record / route as profile X" in the builder and the record page (Cedar WASM, instant) | Phase 8 (spec p2 → Decisions, Q5) |
| Access-change analysis | the profile/sharing edit screen shows what the change grants or revokes before save | P2, as the plan of the profile change; no SMT solver (spec p2 → Cut or merged) |
| Document templates | templates as config (a block tree compiled to Typst), a WYSIWYG editor with a live preview, the `document.generate` flow tool, a "Generate PDF" record block (invoices, quotes, letters) | P6 slice 12, core (spec p6/12; Q1 decided 2026-11-24; built 2026-11-24, gated when a tenant needs it at its move). Mailing and quote acceptance are later slices (its Q3). Official PDF forms, filled and signed through the API in the tenant's own app, are P6 slice 17 (spec p6/17, built 2026-12-28) |
| Excel import/export | `.xlsx` beside CSV in list export, bulk import and reports | P6 |
| Generated data dictionary + ER diagram + per-tenant API docs | living documentation of each tenant's app | P2: the data dictionary over the dependency graph; API docs with `core.query.openapi` (`later`) |
| Tenant templates | a new tenant (or sandbox) starts from a chosen template: modules, packages, profiles, theme | P2: a template is a bundle |
| Declarative record lifecycles | per-collection state machine: states, allowed transitions, guards (formula), on-enter actions (flows), shown as a status path on the record | Phase 8 |
| Criteria-based sharing rules | share records matching a filter with a group/profile, maintained automatically | Phase 8 |
| Declarative custom API endpoints | `api-endpoints {method, path, input schema, target flow or query, permission}` under `/api/x/**`, included in the tenant OpenAPI | Phase 8 |
| Metadata change requests | four-eyes review of a change set before it applies (same mechanism as promotion) | Phase 8 |
| Tenant alert rules | "notify X when flow failures > N / quota at 80% / SLA breached", on the event + metric catalogs | Phase 8 |
| Multi-currency + units | currency table, rates, money field type, unit conversions | Phase 8 |
| Tenant test cases | saved flow test runs with sample input and expected output, run on every flow change | Phase 8 |
| Tenant database | a tenant's records in a database it names at tenant creation, reached with a vault credential; fixed for life; no database defined keeps the default schema system (spec p8/01) | Phase 8 |
| Module marketplace | catalog of modules and packages with versions, install by click | Phase 8 ("Kelta Exchange", ⚪ today) |

## Target architecture

### Trust tiers and scopes

| Tier | Scope | Repos | May | Installed by |
|---|---|---|---|---|
| Core | platform | `kn-core` | everything; owns core tables | distribution |
| System module | platform, always on | `kn-edge`, `kn-identity` | internal API + NATS + private Postgres schema; sees every tenant | distribution |
| Platform module | platform deploy, per-tenant enable | `kn-notify`, `kn-files`, ~~`kn-ai`~~ (not planned, 2026-11-17), `kn-mcp`, `kn-observability`, `kn-webhooks` | module protocol + platform grants (serve a port to every tenant); optional private schema | distribution; tenant admin enables |
| Tenant module | per tenant | the rest | module protocol only; data through the public API as its service principal | tenant admin, by URL, with consent |

**Data rule:** tenant business data lives in **core collections** shipped as a metadata package,
so RLS, authz, FLS, masking, audit, realtime, search and the generic record UI apply for free.
A private schema is only for operational state that is not tenant business data (identity's
OAuth authorizations, AI token ledger). Vertical data reaches a module collection
the same way as all tenant data: through the per-tenant converter (Phase 7), never by adopting
one of today's tables.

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
| `core-outbox` | transactional outbox + relay to JetStream (`Nats-Msg-Id` de-dup, woken in process after commit, with a poll fallback); `SKIP LOCKED` job queue shared by jobs, bulk work and flow steps | `NatsRecordEventPublisher`, `JdbcFlowStore`, bulk poller |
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
| `kn-edge` | system | gateway 13k | **Pingora**-based; tenant resolution (slug, custom domain), JWT + PAT (revocation via NATS KV watch), in-process Cedar route check, rate limits (GCRA on Core's durable ledger, spec p2/18; was GCRA + NATS KV sync), IP allowlist, geo, security headers + CSP, WebSocket realtime + presence, routing to core + module routes (SSE and WebSocket pass-through) |
| `kn-identity` | system | auth 13k + worker identity bits | OIDC/OAuth 2.1 provider (auth code + PKCE, refresh rotation, client_credentials, end-session), login/consent/MFA pages (TOTP, recovery, SMS OTP) rendered from themed `message-templates`-style identity templates, sign-in options from `auth-methods`, OIDC + SAML federation, magic links + headless portal auth, password policy/reset/history/lockout, sessions in NATS KV, passkeys (`webauthn-rs`), lifetimes and limits from settings, `/auth/direct-login` behind a test setting |
| `kn-notify` | platform | ~5.6k | SMTP default (SES, Twilio, FCM, APNs, Web Push behind ports), templates + merge fields, suppression, unsubscribe, tracking, in-app notifications + bell; tools `EMAIL_ALERT`, `SEND_NOTIFICATION`, `SEND_SMS`, `SEND_PUSH`; port `notify.send` |
| `kn-files` | platform | 2.2k | S3-compatible storage, presigned PUT/GET, attachments, notes files, media fields, image transforms, file serving, cleanup on record delete |
| `kn-ai` (**not planned**, Craig 2026-11-17) | platform | ai 6k + 0.6k / 2.6k | chat (SSE), proposals, governed agents, token ledger, embeddings (local `fastembed` default, hosted via `providers`) + semantic search (`VECTOR` stays a core storage type); port `embeddings.embed`; tools `AI_PROMPT`, `AI_AGENT` |
| `kn-mcp` | platform | mcp 11k | `rmcp` crate; admin + user toolsets at today's URLs; **tools generated from metadata**: per-collection CRUD/query, `apply_*` per config type, exposed flows, module actions; hand-written only for meta operations (export/diff/apply package); today's tool names kept as aliases |
| `kn-observability` | platform | 2.4k / monitoring pages | monitoring pages (52 e2e cases), request log, metrics API, per-tenant OTLP export |
| `kn-webhooks` | platform | 0.6k (Svix glue today) | native outbound webhooks: Standard Webhooks signatures, JetStream retries + dead letter (shared engine with module events), endpoint + delivery-log portal as views; replaces Svix |
| `kn-billing` | tenant | 2.3k (→ Rust in 9f) | plans, subscriptions, passes, entitlements port, Stripe webhook, quota hook |
| `kn-telehealth` (**not planned**, Craig 2026-11-19) | tenant | 4.4k / 2.8k | chat, scheduling, LiveKit video, archival + retention; catalog components chat-panel, appointment-scheduler, video-visit; console pages as views. Owns everything telehealth: the LiveKit client and webhook, the chat realtime channel, the `video-minutes` quota, the `VIDEO_*` audit types and its tables. Core has none of it (Guiding rule 9) |
| `kn-alerting` | tenant | 3.7k | watch targets, watches, availability matcher (ingest), alert dispatch via `notify.send`, wins, SEO pages, portal signup |
| `kn-support` | tenant | 7.0k / 1.8k | mailboxes, inbound ingest (SES/HMAC), sanitizer, SLA sweep, replies, templates, auto-reply policy |
| `kn-campaigns` | tenant | 1.6k / 0.7k | mass email via `notify.send`, throttle, governor |
| `kn-analytics` (**not planned**, Craig 2026-11-17; reports are core's, Phase 11) | tenant | ~4.6k / 1.3k | reports (CSV, Excel, Typst PDF), dashboards + data API, end-user analytics viewer, analytics capture; Superset embed as an optional provider |
| `kn-documents` (**core, no module**: spec p6/12) | core | new (PDF writer today) | config types `document-templates` (a block tree compiled to Typst) and `document-assets`, flow tool `document.generate`, record block `kn.documents` ("Generate PDF"), PDFs stored by core |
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
| Communication | NotificationList. Chat and video components (MessageList, MessageComposer, ConversationList, VideoRoom) ship in `kn-telehealth` and register in the catalog only where it is installed |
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

A module's UI is declarative views only (spec p4/16; Craig, 2026-11-27): billing plans, mailbox
admin, attachments, the request log and campaign lists are views of catalog components over the
module's own collections and routes. A module ships no UI code, so the same metadata renders on
the web and in native apps; a gap a module hits becomes a generic catalog component.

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
  uninstall removes the ones the tenant did not edit. Core seeds its own default paths. Today's
  110 paths are a starting point, not a contract.
- **Admins change routes at runtime** on a "Routes & Navigation" setup page, and via MCP
  (`apply_route`) and CLI: rename a path, add an alias or redirect, point a route at a different
  view or component (swap a module's page for a tenant-built view), restrict by profile or
  audience (portal vs internal), disable, choose the app home.
- Server-side validation on save: path grammar, reserved prefixes (`/api`, `/auth`, `/ui`,
  `/ws`), collisions, target exists and is enabled, permission exists.
- Saved changes publish `kn.config.ui-routes.changed.<tenantId>` (NATS, Rule 1). Edge pushes it
  to connected shells over the realtime socket; the shell rebuilds the route tree in place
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
- **First-party bundles first (Phase 2, spec p2/09a; Craig, 2026-11-02).** The setup UI is the
  `setup` bundle, not shell code: the shell's entry holds no setup page, chrome or action, and a
  user whose manifest holds no setup route never requests a setup file. The import map is static
  per shell build, inline in `index.html`, and maps each shared specifier to a facade exporting
  exactly what the bundles import; the edge adds its hash to `script-src` from the shell's
  `Kn-Script-Hashes` response header (`{scriptHashes}`). The bundle, `@kn/shell-api` and
  `@kn/mfe-vite` start in kn-shell's pnpm workspace. Module UI bundles (Phase 4, spec p4/08)
  used the same loader until spec p4/16 retired them: only first-party bundles load.
- **Pinning:** at install/upgrade core fetches the build, checks each file's SHA-256 against
  `ui-manifest.json`, stores it in object storage, and serves it from the Kelta origin at
  `/ui/modules/{moduleId}/{version}/…`; the shell preloads each file with `integrity` from the
  manifest (`modulepreload`; the import map is static, so it cannot list module files). Never
  proxied live. Strict CSP (`script-src 'self'` plus the import map's hash).
- **Trust:** declarative views run no module code, so any module may ship them. Custom
  components are first-party only until a sandboxed-iframe host with a postMessage bridge
  exists (later phase).
- **Shared versions:** manifest peer ranges (`ui.shared.react: "^19.2"`,
  `ui.shared["@kn/blocks"]: "^1"`); install refuses what the running shell cannot satisfy.
- Core dogfoods it: setup screens and the record core are catalog components + views. The setup
  blocks are the first bundle (spec p2/09a), and every admin screen, route, menu, chrome region
  and string is a row the view builder edits (spec p2/41).

`@kn/shell-api` (for custom components): `useApi()` (tenant-scoped `@kn/sdk`), `useAuth()`,
`usePermissions()`, `useI18n()` (module namespace), `useTheme()`, `useRealtime()`,
`useNavigate()` / `useRoute(id)` (navigate by route id, so tenant renames never break links),
`useModuleSettings()`, `toast`, typed props per slot. It is the first-party shell API: spec p4/16
removed `registerComponent`, so no module registers code.

### Module protocol v2 (the expanded interface)

Base: slice 9 v1 (`docs/module-protocol/openapi.yaml`) — manifest, ES256 assertions with
`body_sha256` + `htm`/`htu`, JWKS from core, per-call service-principal token, actions, hooks,
events (at-least-once + dead letter), services, routes, webhooks, schedules, lifecycle, health,
host allow-list separate from the SSRF guard, breaker → `DEGRADED`, UI pin by hash. v2 adds:

| Need | v2 addition |
|---|---|
| Scopes + tiers | `tier: system\|platform\|tenant` (its scope follows: `tenant` is tenant-scoped, the others platform-scoped; spec p4/01 C4); a version lives in the platform module registry or in one tenant's own versions |
| Execution mode per capability | `runtime: native\|wasm\|http` on each hook, validator, action, field type; a `wasm` entry points at a pinned component (`sha256`) implementing the `kn:extension` WIT world; sync hooks should be `wasm` |
| Flow tools with a real palette | `actions[]` + `displayName`, `category`, `icon`, `description`, `inputSchema`, `outputSchema`, `configSchema` (validated at save), `ui.configEditor`, `idempotent`, `retry`; `GET /api/flows/step-catalog` |
| Long-running tools | async actions: `202` + task token, `POST /api/modules/self/tasks/{token}`, flow state `WAITING_FOR_CALLBACK` (slice 9h) |
| Module flow triggers | `triggers[] {topic, payloadSchema}`; `POST /api/modules/self/events` → `kn.trigger.<tenant>.<module>.<topic>` |
| Module-to-module services | `provides[]` / `requires[] {port, optional}`; core brokers `POST /api/services/{port}/{op}`; install blocks on an unmet required port |
| External event ingest | `ingest[] {subject}`: core consumes the JetStream subject (queue group) and POSTs to the module; legacy subjects (`kelta.availability.event.*`) mapped for compat |
| Platform events | modules subscribe to core events beyond records (`search.performed`, `user.login`, `tenant.provisioned`) |
| Storage adapters | `storageAdapters[]`: the module serves CRUD for collections bound to its adapter (external REST/JDBC) |
| Admin UI + MFEs | `ui.exposes[]` (custom components + descriptors), `ui.shared` peer ranges, build pinned by hash (replaces v1's single `bundlePath`); routes, views, slot assignments and shell items are **defaults in the metadata package**, never fixed manifest data |
| Collections + their UI | metadata allowlist widened to `UI_VIEW`, `UI_ROUTE`, `SLOT_ASSIGNMENT`, `SHELL_ITEM`, `PAGE_LAYOUT`, `LIST_VIEW`, `DASHBOARD`, `REPORT`, `QUICK_ACTION`, `RECORD_TYPE` (natural keys), `FLOW` with explicit consent; tenant edits survive upgrade (upgrade diffs against provenance, never overwrites an edited row); `ownedCollections[]` |
| Permissions + seeds | `permissions.defines[]` (new system permissions), `profileTemplates[]` |
| Catalog entries | one `catalogs` block: `fieldTypes[]`, `quotas[]`, `jobTypes[]`, `eventTypes[]`, `auditEvents[]`, `credentialTypes[]`, `messageTemplates[]`, `promptTemplates[]`, `providers[]`, `components[]` — the module joins the same catalogs core uses (storage types stay closed) |
| Settings | `settingDefinitions[]` with schema, default and allowed scopes; values sent on every invocation (replaces v1's single per-install `settings` object) |
| Direct calls | `actions[].direct: true` (with an own `permission`) → any client calls it through `POST /api/module-action-calls`, and `kn-mcp` exposes it as a tool under the caller's permissions (spec p5/16 D1) |
| Streaming routes | SSE responses and WebSocket upgrades through edge |
| Realtime from modules | `channels[] {name, authorize}` + `POST /api/modules/self/realtime` |
| Legacy mounts | `routes[].mount: "<path>"` only for a path in the external contract (Guiding rule 1), for example an inbound webhook URL; collision-checked and granted per module by the platform admin. With no compatibility since 2026-11-02 there is no such path: revisit before Phase 4 |

System modules also get an **internal contract** (`kn-protocol/internal/`): principal
resolution (PAT lookup, user + profile + groups claims), tenant + custom-domain resolution,
route/module registry feed, compiled Cedar policy sets, rate-limit + IP-allowlist config, credential
verification, JIT provisioning, session revocation. They may use NATS; tenant modules never do.

## Repos (`kelta-io`)

The platform is one repository, **`kn-dev`** (spec ops/monorepo, 2026-11-16). The former platform
repos are its top-level directories, imported with their history; their old repos are archived,
and their tags live on as `<dir>/vX` in kn-dev.

| Directory of `kn-dev` | Contents |
|---|---|
| `kn-protocol/` | protocol v2 OpenAPI + manifest JSON Schema, internal contract, public API snapshot (captured `/api/docs`, endpoint index, error catalog), event schemas, WIT, module packages; `@kn/protocol`. Every other directory reads it in place |
| `kn-sdk-rust/` | `kn-module` (grown from 9f's `kelta-module`: assertion-verifying axum extractors, typed requests, manifest builder, platform client, `MockPlatform`); shared crates `kn-telemetry`, `kn-config`, `kn-jsonapi`, `kn-db` (`TenantTx`/`PlatformTx`), `kn-outbox` (transactional outbox + relay), `kn-nats` (streams, `PlatformEvent<T>`, consumers, the `ConfigChanged` registry types); `kn-conformance`, the kit that checks a running module |
| `kn-sdk-web/` | `@kn/ui` (primitives + tokens), `@kn/blocks` (data blocks), `@kn/view-runtime` (view renderer, data sources, actions, upgraders), `@kn/shell-api` and `@kn/mfe-vite`, `@kn/sdk` (port of `@kelta/sdk`), `@kn/formula` (WASM); component descriptors + generated catalog docs (Ladle) + visual tests per component |
| `kn-core/` | core workspace, migrations, `kn-migrate-from-kelta` |
| `kn-identity/`, `kn-edge/`, `kn-notify/` | the identity service, the edge, the notification module |
| `kn-shell/` | app shell, and in the pnpm workspace the `setup` bundle (the setup UI) (spec p2/09a) |
| `kn-cli/` | `kelta` CLI port (TS + Bun, as today) |
| `kn/`, `acceptance/`, `compose*.yaml`, `specs/`, `inventory/` | the all-in-one binary, the black-box suites and the gate, the stacks, the slice specs, `inventory/features.yaml`; plus **`distribution.yaml`** (one kn-dev commit plus its image digests = one releasable platform), the org reusable CI workflows, the shared agent docs and `ROADMAP.md` (this plan) |

Outside kn-dev:

| Repo | Contents |
|---|---|
| `kn-sdk-rust`, `kn-sdk-web` | read-only **release mirrors** of kn-dev's SDK directories, written by kn-dev's `sdk-release.yml` (tags `vX`). External modules build on them; contributions go to kn-dev |
| modules (`kn-billing`, …) | one repo each (table above), on released mirror tags, with CI calling kn-dev's org templates: the proof that a third party can build a module |
| `pingora` | the Pingora fork, rebased on upstream releases, tagged `0.9.0-kn.N` |
| `kn-acceptance` | archived (2026-11-02); its Kelta Next suites and gate tooling moved to kn-dev `acceptance/` (spec ops/acceptance-in-kn-dev) |

Module repo layout: `crates/`, `ui/` (optional), `manifest/` (manifest + metadata package),
`migrations/` (private schema, optional), `tests/`, `Dockerfile`, `CLAUDE.md`, `.claude/docs/`
(playbooks, architecture, status, concerns, testing), `/verify` skill, `SECURITY.md`.

Change discipline: a protocol change, its generated types and every consumer in kn-dev land in one
PR. An SDK release is needed only for out-of-tree modules, which bump to the new mirror tag. The
full-stack run always uses the pinned `distribution.yaml`.
Security paths (`.github/security-paths.yaml`: `kn-identity/`, `kn-edge/`, `kn-notify/`, kn-core's
authz and module paths, …): CODEOWNERS generated from that list, and kn-dev's
ruleset blocks the merge until a code owner approves.

Licenses (Craig, 2026-12-08): every part of kn-dev, the SDK mirrors included, is **Apache-2.0**,
copyright RZWare LLC (root `LICENSE` and `NOTICE`), and kn-dev is public with its full history.
This replaces the 2026-10-31 decision (MIT for `kn-protocol`, `kn-sdk-rust` and `kn-sdk-web`,
core's license open): Apache-2.0 is as permissive for a third-party module and adds a patent
grant. A fork PR's CI runs on the self-hosted runners only after a maintainer approves it.

CI runners: every kn-dev and module workflow job, like every `kelta-io/kelta` job, runs on one of three shared
homelab ARC sizes registered for the `kelta-io` org, `kelta-small`, `kelta-medium` and `kelta-large`
(homelab-argo `arc/README.md` → kelta-io sizes), and names its size in `runs-on`.
Jobs never run on GitHub-hosted runners, because their minutes are billed for private repos. The pods
mount the host Docker socket, so compose stacks run there. A job that outgrows its size moves up a
size; a new size is a homelab-argo change, never a fallback to hosted runners. `main` on kn-dev and every module repo is protected by a
ruleset: changes land through a PR, and force-pushes and deletion are blocked. kn-dev's also
requires the one check `Quality Gate` and a code owner's review on a security path.

## Architecture review: stack and runtime

### Principles

1. **Every stateful service must earn its place.** Each one is a deploy, a backup, an upgrade,
   a sealed secret and an outage mode (the memory log has Redis, Garage, Svix SSRF and
   Cerbos-latency incidents).
2. **Computation is a library, not a network hop.** Authorization, webhook signing, templating,
   PDF rendering and embeddings run in-process in Rust. Network services are for state and for
   media (Postgres, NATS, object storage; LiveKit only where `kn-telehealth` runs).
3. **One implementation everywhere.** Rust logic that the browser or the database also needs is
   compiled once and shipped to all three: server (native), browser (WASM), Postgres (pgrx)
   where it pays.
4. **OSS licenses compatible with AGPL; standards at every boundary.**

### Infrastructure: keep, replace, drop

| Today | Recommendation | Why |
|---|---|---|
| PostgreSQL (CNPG) + pgvector + `tsvector` | **keep** | RLS, transactions and the data model are the platform. Search stays in Postgres so RLS and FLS cover it. Spike k evaluated **ParadeDB `pg_search`** (BM25 on pgrx): better relevance, but the Community edition refuses queries on hot standbys and an index build crashed a standby (HA is Enterprise-only), so `core-search` ships `tsvector` behind a search-backend trait with tuned semantics (OR ranked by score, `ts_rank` normalization 1, per-collection text-search config). `pg_search` returns only with a WAL-safe replica story ([spike k](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/spikes/k-pg-search/RESULT.md)) |
| NATS JetStream | **keep, use more of it** | already the event backbone; official Rust client; its **KV** (per-key TTL, watch) takes over Redis's session and revocation jobs |
| Redis | **drop** | sessions → NATS KV; PAT revocation → NATS KV *watch* (pushed to every edge instantly, no polling); caches → in-process `moka` with NATS invalidation (the pattern core already uses); rate limits → in-process GCRA (`governor`) with replica-aware budgets plus a 1 s usage sync through NATS KV; quota counters (AI tokens, video minutes) → Postgres, batched. Fallback if the Phase 0 spike fails: **Valkey** (BSD), not Redis (license changed twice since 2024) |
| Cerbos PDP (Go, gRPC, 320 MiB, ~27 ms checks, fail-closed breaker, 50-resource batches) | **replace with embedded Cedar** (`cedar-policy`, Rust, Apache-2.0) | in-process evaluation in microseconds, no sidecar, no breaker, no batch limit. Typed policies validated against a schema generated from metadata. **Partial evaluation** turns a list query's policy into a SQL predicate, so row filtering happens in the database instead of after the fetch. **Policy analysis** shows, on the profile-change screen, whether an edit widens access. Compiles to WASM, which powers the permission simulator in the browser (Phase 8) |
| Svix (self-hosted, own Postgres + Redis, SSRF allow-list pain) | **replace with a native delivery engine** in `kn-webhooks` | same engine as module event delivery (JetStream redelivery, backoff, dead letter), signed per the **Standard Webhooks** spec; consumer portal is a set of views |
| Superset (Python) | **optional integration module only** | native reports and dashboards cover the product; Superset stays for tenants that want BI. Phase 8: an **Apache DataFusion** semantic layer whose table scans go through `core-query`, so tenant SQL can never bypass authz |
| MinIO in dev / Garage in homelab | **Garage everywhere** (Rust, S3 API) | one object store in dev, CI and prod; the code uses the `object_store` crate, so S3, GCS and Azure stay possible |
| LiveKit (Go SFU) | **keep, as `kn-telehealth`'s dependency only** | no Rust SFU is close; official Rust server SDK. Core and platform never talk to LiveKit (Guiding rule 9) |
| GraalVM polyglot JS | **replace with wasmtime + javy** (QuickJS compiled to Wasm) | one sandbox with fuel metering (deterministic timeouts), memory caps and capability-scoped host functions. Shopify Functions runs tenant code this way. The same runtime runs module Wasm components (below) |
| Spring Cloud Gateway | **Pingora-based `kn-edge`** (Cloudflare's Rust proxy framework) | production-grade pooling, HTTP/1.1 + 2, TLS, WebSocket and SSE proxying, graceful reload; edge logic is Pingora filters and does not hand-roll a proxy on hyper. Traefik stays the cluster ingress and sends the PROXY protocol, so the edge sees real client IPs |
| Spring Authorization Server | own Rust OP (decided) | borrow designs from **Rauthy** and **Kanidm** (both Rust, OIDC providers, licenses AGPL-compatible); `webauthn-rs` (from Kanidm) for passkeys |
| PDFBox | **Typst** (Rust typesetting library), compiled to a WebAssembly guest that core's wasm sandbox runs | report PDFs today; in Kelta Next a data-driven product feature: `document-templates` (a block tree compiled to Typst, record values passed as inputs, never as source; spec p6/12) + flow tool `document.generate` (invoices, quotes, letters) |
| JavaMail + jsoup | **Stalwart mail crates** (`mail-builder`, `mail-send` with DKIM signing, `mail-parser`, `mail-auth` for SPF/DKIM/DMARC checks on inbound) + `ammonia` | DKIM signing fixes the From-domain and `Sender` deliverability work-arounds; the support mailbox can verify inbound mail itself. Optional: the **Stalwart** server (Rust) as the open-source MX for inbound, with SES as a provider |
| Hosted embedding API | **local default** (`fastembed` on ONNX Runtime, or `candle`) in `kn-ai`, hosted models behind the `providers` catalog | semantic search works with no third-party dependency (open-source default) |
| CNPG PgBouncer pooler | keep; evaluate **PgDog** (Rust pooler with sharding) in Phase 8 | the path to the planned cell-based tenant routing |
| Grafana, Loki, Tempo, Mimir, Alloy | keep | traces, logs and metrics all over OTLP from `tracing` |

**Footprint.** Stateful services today: Postgres, Redis, NATS, Cerbos, Svix (+ its own Postgres
and Redis), Superset (+ its stack), object storage, LiveKit. Kelta Next core: **Postgres, NATS, Garage**.
LiveKit runs only where `kn-telehealth` is installed; Superset is optional.

### Application architecture

- **Modular monolith that deploys as services.** Every service and first-party module is a crate
  exposing `{manifest, axum Router, background tasks}`. Topology is configuration:
  - **all-in-one**: one binary with core, edge, identity and first-party modules, for dev, CI
    and small self-hosted installs (Postgres + NATS + one process, starts in about a second);
  - **split**: one pod per service for production.
  First-party modules call the platform through the `PlatformClient` trait, which has an HTTP
  and an in-process implementation. Both go through the same authz path, so behavior does not
  change with topology. The acceptance suites (kn-dev `acceptance/`) run on both. Third-party modules are always remote.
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
  woken in process after commit, with a poll fallback. Today a crash between commit and publish
  loses the event (flows, search index, webhooks); with the outbox it cannot.
- **Durable work on Postgres.** Outbox, jobs, bulk work and flow steps share one `SKIP LOCKED`
  queue family, transactional with the business write. No separate workflow server (Temporal,
  Restate) — Restate's license is not OSS, and both add a stateful service.
- **Shared Rust in the browser (WASM):** formula engine, metadata validators (views, routes,
  flows, settings JSON Schemas), and from Phase 8 the Cedar permission simulator. The builders
  validate on every keystroke with the server's own code.
- **Optional pgrx extension** (Phase 8): the formula engine in Postgres, so formula fields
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
| Templates, documents | `minijinja` (sandboxed; today's merge-field syntax as a compat layer), `typst` and `icu4x` (CLDR formatting) in the documents renderer guest (spec p6/12) |
| Email | `mail-builder`, `mail-send`, `mail-parser`, `mail-auth`, `ammonia` |
| Files, images, data | `object_store`, `image` + `fast_image_resize`, `csv`, `calamine` + `rust_xlsxwriter` (Excel import/export) |
| Schemas | `jsonschema` (validation, also WASM), `schemars` (schemas from Rust types) |
| Integrations | `async-stripe`, `rmcp`, `pgvector`, `maxminddb`, `web-push`, `altcha-lib-rs`; APNs over `reqwest` HTTP/2 (spec p8/02); Anthropic over `reqwest` + SSE; `fastembed`; `livekit-api` in `kn-telehealth` only |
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
| Capacitor | **none**: fully native renderers over the shared Rust UI core `kn-ui-core` (uniffi), no WebView shell. Apple: one multiplatform **SwiftUI** app for iPhone, iPad and Mac (native macOS, not Catalyst; spec p8/02), Swift Charts, APNs through kn-notify (HTTP/2 over `reqwest`); Android: **Jetpack Compose**; Windows and Linux: **Compose Multiplatform** (the `desktop` renderer) |
| Recharts (dashboard charts) | **none on the web**: inline SVG from `@kn/blocks`' pure chart model and layout (spec p2/43 C8); native renderers use **Swift Charts** (apple) and **Vico** for Compose (android) |
| maplibre-gl / Mapbox (maps) | **none on the web**: positioned raster tiles and SVG markers from the core's `models/map.rs`, tiles from the `ui.map.tile-url` setting (no default provider; spec p2/45 §5 Q4); native renderers use **MapLibre Native** |
| Image loading (android) | **Coil** (spec p2/45 D) |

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
- **Prod usage decides what the core keeps.** The inputs are 30-day request counts per endpoint
  (Loki/Mimir) and row counts per collection across tenants, as aggregate counts only, with no
  tenant identifiers.
  - A row with no real use is `later`: it is built as a module or a slice when a tenant needs it.
  - A low-use or no-signal row stays only as part of a used feature, for example the admin
    screen of a used capability.
  - Security-baseline rows (MFA, password change, invites and resets, consent, SAML) are
    Craig's call.
- **Gate:** every row has a decision. Every `port` or `change` row names the slice spec that
  will build it, or states why it cannot be tested black-box.
- The inventory tracks progress. A kept row turns green when its slice lands with its tests
  green on Kelta Next. A tenant can move once every row it uses is green.

### 3. Slice specs

Template:
1. **Scope:** inventory row ids.
2. **Behavior to keep:** numbered rules (R1, R2, …): invariants, validation, limits, edge cases,
   error codes, ordering.
3. **Deliberate changes:** where this plan differs (settings instead of properties, catalogs,
   Cedar, outbox, …).
4. **Not ported:** dead code, stubs, reference bugs. A reference bug that is fixed instead of
   kept is a deliberate change: list it under item 3.
5. **Open questions** for Craig.
6. **Test map:** each rule → an acceptance test (black-box) or a unit test in the new repo
   (internal rule).

Per slice:
1. An **extractor agent** reads the inventory rows, the reference code, the docs, existing specs,
   and kn-acceptance's reference suites in that repo's history, which show how today's Kelta
   behaves. It decides per rule how Kelta Next does the job, and writes the slice spec and the
   slice's tests.
2. Every slice test runs on Kelta Next only. No test runs on today's Kelta.
3. **Craig reviews the spec, not the Rust code.** A wrong rule is cheapest to catch here.
   Security slices also get the reviewer bot on the spec.
4. An **implementer agent**, in a different session, builds from the spec, contracts and tests.
   It reads the Java only to answer a question the spec leaves open, and then fixes the spec in
   the same PR.
5. Spec, tests and code land together, and the slice's inventory rows turn green.

Bugs found in today's Kelta during extraction are fixed there as normal bug fixes (generic, with
no identifiers, since that repo is public).

## Acceptance (kn-dev `acceptance/`)

**Kelta Next differs from today's Kelta on purpose, so passing today's suite cannot define
done.** Measured on 2026-10-31 (inventory, kn-dev#3; acceptance, kn-acceptance#3):
- Of 274 port/change inventory rows, about 53 show real prod use (3 or more tenants, or 200+
  requests in 30 days). 53 show none, 111 have no signal, and 57 are low.
- Record CRUD takes about 990k requests in 30 days. The next largest are tenant resolution,
  `/me`, JIT provisioning, module routes, PAT auth, chat, realtime, dashboards and MCP.
- The parity-style `api/` suite pins 330 whole-response shapes and 123 router goldens. The `ui/`
  suite makes 267 `getByTestId` lookups into today's markup. Both would fail on a deliberate
  change as readily as on a bug.
- Every external API client found is a tenant's own app or script: record CRUD on its own
  collections, module routes, and metadata writes from setup scripts. Those can be ported when
  their tenant moves.

Every test runs on Kelta Next only (Guiding rule 1, revised 2026-11-02). Two kinds of test:

| Kind | Runs on | Gates | What |
|---|---|---|---|
| Kelta Next suites | Kelta Next only | the slice and the phase | written per slice from its spec, in kn-dev `acceptance/<suite>/` (`api/`, `platform/`, `metadata-contract/`, `ui-runtime/`, …), with the gate tooling in `acceptance/gate/` |
| `migration/` (planned) | one tenant: export from today's Kelta → convert → import into Kelta Next | that tenant's move | per-collection counts + checksums, sample reads, logins, PATs, and the tenant's own app e2e, ported to Kelta Next's API, against Kelta Next on a staging hostname |

There is no `@contract` kind and no reference kind any more (spec ops/acceptance-in-kn-dev).
kn-acceptance's reference suites, which described today's Kelta, stay readable in that repo's
history; the repo is archived. Extractors still read them to learn what users need done.

**Progress report** (nightly): the Kelta Next suites, kept inventory rows green per phase, and
tenants moved. "Done" for a tenant means its `migration/`
gate is green and it runs on Kelta Next. "Done" for the project means every tenant Craig chose
to move has moved and today's Kelta is retired.

## Phases (each gate = that phase's Kelta Next suites green)

Phases 1–3 build the core mostly in sequence. Phase 4 can start after Phase 2. Phases 5–6 run in
parallel, one session per repo. Every phase is split into slices. Each slice
starts with a slice spec (see Specification approach) and ends in one PR, as today. Rows the
usage re-decision moves to `later` leave the phase lists below. **Each gate is an exit ramp:**
stopping costs only the new project, plus moving back any tenant that has already moved.
Tenant migrations (Phase 7) start as soon as a tenant's used features exist; they do not wait
for Phase 6.

**Phase 0 — Foundations + contract (today's Kelta still ships features)**
1. Review the 9f Gate-0 numbers (build times, agent iterations, CI failures); last cheap stop.
2. `kn-dev`, org CI templates, agent docs (CLAUDE.md pitfalls translated to Rust), Harbor
   project `kn` + pull robot, homelab-argo `kelta-next/` app (namespace, CNPG database, DNS-01
   certs, sealed secrets — diff live vs git before sealing).
3. `kn-protocol` v2 + public API snapshot.
4. Feature inventory (see Specification approach): generator, grouping, and a decision on every
   row, decided by prod usage.
5. *Retired 2026-11-02 (no compatibility, Guiding rule 1); kept as history.* `kn-acceptance`:
   the `@contract` suite green on today's Kelta, twice in a row. Every `contract: true`
   inventory row maps to a `@contract` test. The suites already written stay as reference.
   Features merged during Phase 0 add their inventory row.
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
   | h | drop Redis | NATS KV sessions + revocation watch; GCRA + KV sync was to keep a tenant within ±10 % of its budget across 3 edge replicas; spec p2/18 replaced it with Core's durable ledger | Valkey |
   | i | Pingora edge | WebSocket + SSE pass-through, PROXY protocol, graceful reload under load | axum + hyper reverse proxy |
   | j | outbox | 1k writes/s with relay lag p99 < 100 ms; no lost event under `kill -9` | — (blocking) |
   | k | `pg_search` | relevance beats `tsvector` on a prod-clone query sample, RLS holds, CNPG custom image builds | `tsvector` |
   | l | ids | cost of converting `varchar(36)` ids to native `uuid` on a prod clone | keep `varchar(36)` |
   A spike whose feature the usage re-decision moves to `later` leaves Phase 0 and runs with
   that feature's slice.
- Gate: inventory decided by usage; `@contract` green on today's stack (retired 2026-11-02);
  spikes answered.

**Phase 1 — Walking skeleton**: core (kernel metamodel + loader for core's metadata package,
metadata contract items 1, 2, 5, 6, 8, settings service, tenants, users, profiles read,
collections/fields with basic types, DDL, JSON:API CRUD, RLS, baseline migrations that keep
today's table shapes where they still fit, so the converter stays simple), identity (password
login, auth code + PKCE, refresh rotation, direct-login flag), edge (Pingora; slug, JWT, routing, Cedar route check), transactional outbox,
**all-in-one and split topologies from day one**, shell with the **runtime router
fed by seeded `ui-routes`** (read-only yet) + catalog v0 (primitives, RecordList/Detail/Form) +
core screens for setup hub, collections and records.
- Gate: the `@contract` rows for record CRUD, tenant resolution, `/me` and OIDC + PKCE +
  refresh; the Phase 1 slice tests (sign-in, collections, fields, records, RLS, outbox). PAT
  auth and its `@contract` rows moved to Phase 2 (spec p1/10 Q1, decided 2026-11-01). (History:
  the gate passed with these rows; from 2026-11-02 the contract cases of Phase 1 jobs are Kelta
  Next cases in the Phase 1 suites, spec ops/acceptance-in-kn-dev §4.)
- **Status: passed 2026-11-02.** Both topologies green twice in a row (all-in-one 655 of 655,
  split 656 of 656 gate cases per run; `gate.yml` run 41391314036); all 42 Phase 1 rows green.
  Report: [`reports/p1-parity.md`](reports/p1-parity.md); tag `phase-1`.
- Slices: [`specs/p1/README.md`](specs/p1/README.md).

**Phase 2 — Core breadth**: the rest of the field types (picklists, formula with one Rust engine
built to WASM, rollup, auto-number), validation rules, composite unique constraints, `include`
and aggregates, PATs, profiles and the permissions catalog, the per-tenant Cedar policy compiler
with SQL row predicates, field-level security, encryption, server-only fields, data
classification, owner scope, caller types and guest access, rate limits and realtime at the
edge, `kn-notify` minimal (SMTP, message templates) for invites and admin resets, the security
audit log, record versions and the activity timeline, search, quotas and tiers as settings,
every edge/identity knob moved to settings. **Runtime UI:** catalog v1 with descriptors, view
runtime, view builder (today's page builder generalized), record pages as views with slot
assignments, Routes & Navigation with live route updates, menus by route id, list views (a saved
view is a list view with an owner), themes, generated admin editors, and the setup UI as a
micro-frontend (first-party bundle loading: the import map, the loader, `@kn/shell-api`,
`@kn/mfe-vite`; spec p2/09a, Craig 2026-11-02). **Tenant config as code**
(Guiding rule 10): one JSON Schema per config type, one file format, export, one plan/apply
engine (API and `kn config`), bundles (packages, samples, templates), and the git workflow in CI
(plan on a pull request, apply on merge, drift as a non-empty plan). The first Phase 2 list also
named groups, shares, masking, delegated admin, record types, translations, quick actions, field
history, config health, the migration planner, IP allowlist, presence, custom domains, `_changes`,
atomic ops, `/api/docs`, in-app notifications, packages and tenant templates as features of their
own: the slice plan maps each one to its `later` row or to the general mechanism that does its
job.
- **Status: gate passed 2026-11-11.** `acceptance/gate/p2.yaml` passed twice in a row on both
  topologies from fresh volumes, on the source candidate `implemented-platform-cohort-p2-b13`
  (kn-dev `gate.yml` run [42879191033](https://github.com/kelta-io/kn-dev/actions/runs/42879191033);
  spec p2/39 → 9. The gate result). Report: [`reports/p2-parity.md`](reports/p2-parity.md), 94 of
  94 rows green on both topologies. The coordinated Phase 2 release follows (spec p2/39 R19).
  See the [delivery status](specs/p2/README.md#delivery-status-2026-11-02) for the history.
- Slices: [`specs/p2/README.md`](specs/p2/README.md): slices 01–39 in five waves (slice 38, the
  permission simulator, moved to Phase 8: Q5), with its "Cut or merged" and "Not in Phase 2"
  tables and Craig's decisions (2026-11-02).
- Gate: every Phase 1 suite again; the Phase 2 Kelta Next suites, with `include`, PATs and
  realtime as Kelta Next cases (spec ops/acceptance-in-kn-dev §4); the Phase 2 slice tests; authz rules from the slice
  specs as Kelta Next tests (`acceptance/authz/`: profile denies, FLS, owner scope, portal vs internal,
  guest); `kn/config/`; `ui-runtime/`; `metadata-contract/` for every config type, the round
  trip included. Masking is not in the gate: its row stays `later` (spec p2 → Decisions, Q1).

**Phase 3 — Automation**: flow engine + core handlers, scheduled jobs, inbound webhooks, NATS
triggers, Wait/resume, approvals + inbox + locking. **Data-driven:** `flow-tools` catalog drives
the designer (tenant subflow tools now; API-operation and script tools join with their engines),
`trigger-types`, `event-types` with schemas, `job-types` (every sweep and retention loop is a
visible `scheduled-jobs` row), retention of the platform's own logs. **Tenant
config as code:** the per-tenant git connector with the credentials vault: a repo, branch and path
setting, "save to git" opening a pull request, scheduled drift detection shown in the UI; GitHub
first, plain git over HTTPS later (spec p2 → Decisions, Q4).
- Gate: the Phase 3 slice tests: flow runs end to end, Wait/resume, scheduled jobs, inbound
  webhooks, approvals + inbox, email send. After this gate, a tenant that uses only core
  features can start its migration.
- Slices: [`specs/p3/README.md`](specs/p3/README.md) (draft, 2026-11-08): slices 01–16, their
  order and design calls. Craig's decisions (2026-11-08, its Decisions section): inbound webhooks
  are in; scripts and record scripts come right after Phase 4 on its wasm runtime; no raw SQL in
  flows (`record.query`); record retention, legal hold and erasure wait for a tenant that needs
  them; the git connector starts with a fine-grained PAT; OAuth credentials join with their first
  consumer.
- **Status: closed 2026-11-12 by Craig's decision, without a passing gate run.** Craig: "just pass phase 3 gate as complete. we will catch anything in phase 4".
  Every slice is built and every Phase 3 case ran in the gate on both topologies. The best runs:
  all-in-one run 1 passed 1927 of 1927 twice (runs 43074360992 and
  [43122099218](https://github.com/kelta-io/kn-dev/actions/runs/43122099218)), and split run 1
  passed 1928 of 1928 once (run 43023081834). No run passed twice in a row on both topologies, so
  Phase 3 has no standalone parity report. The [cumulative Phase 5 gate](reports/p5-gate.json)
  passed on 2026-12-30 and provides the first passing paired proof of Phase 3
  ([parity](reports/p5-parity.md); spec [p3/16](specs/p3/16-gate.md) §9).

**Phase 4 — Module host v2 + SDKs**: everything in protocol v2 incl. the **wasm runtime mode**
(WIT world `kn:extension`, Rust + JS guest SDKs), edge module routing incl.
streaming, module UI on Phase 2's bundle loader (pinning in object storage, `registerComponent`;
retired by spec p4/16: a module's UI is views),
module default routes/views/slots provisioned with provenance, `@kn/shell-api` and `@kn/mfe-vite`
published from kn-sdk-web for modules, `kn-module`, `kn-conformance`,
Modules page with consent; `kn-billing` (9f's Rust module on v2, UI as declarative views).
- Gate: `kn-conformance` against billing and a stub; billing's slice tests (stripe-mock);
  `ui-runtime/` module rows; the module-route cases of the Phase 4 suites.
- Slices: [`specs/p4/README.md`](specs/p4/README.md) (draft, 2026-11-11): slices 01–15, their
  order and design calls, and the v2 items no module uses yet ("Not in Phase 4"). Craig's
  decisions (2026-11-11): tenants install modules by URL with consent, and a URL-installed
  module's UI runs isolated; Phase 4 is auto-approved like Phase 3; the tenant-built module is
  rebuilt by its owner on `kn-module`.
- **Status: closed 2026-11-15 by Craig’s decision.** The [Phase 5 gate](reports/p5-gate.json)
  passed on 2026-12-30 and provides the first passing paired proof of Phase 4.

**Phase 5 — Platform modules**: identity complete (sign-in methods, MFA, federation and JIT,
password recovery and policy, magic link + portal, connected apps and consent, revocation);
delegated tokens for modules; `kn-mcp`, `kn-observability`, `kn-notify` complete; `kn-cli`
against the new stack. `kn-files`, `kn-webhooks` and SAML are `later` (Craig,
2026-11-14); `kn-ai` is not planned (Craig, 2026-11-17).
- Gate: OIDF conformance (code flow, PKCE, refresh, RP-initiated logout, config) run against the
  gate stack, plus `client_credentials` cases; the Phase 5 identity suites; each module's slice
  tests and `kn-conformance`; `kn-cli` and `kn-mcp` smoke against Kelta Next.
- Slices: [`specs/p5/README.md`](specs/p5/README.md) (draft, 2026-11-14): slices 01–23, their
  order and design calls. Craig approved it on 2026-11-14 with Q1–Q6 as recommended (its
  Decisions section): kn-files, kn-webhooks and SAML are `later` (kn-ai: not planned, 2026-11-17); the identity baseline is
  built, without SMS OTP; no formal OIDF certification; security PRs follow rule 10 as written;
  kn-cli ships for Linux and macOS without code signing.
- **Status: ✅ complete (2026-12-30).** The [formal gate](https://github.com/kelta-io/kn-dev/actions/runs/52630593919)
  passed two fresh runs per topology (all-in-one: 3,207/3,207 each; split: 3,309/3,309 each).
  [Gate evidence](reports/p5-gate.json) and [parity](reports/p5-parity.md) record 169 green
  inventory rows on both topologies, including Phases 3 and 4. The certified release uses
  platform commit `7636097f4b41756c448a4d54a7d764f032c35838` and tests commit `507a2290b13a84b143469cc8d0b2f11b7dcebd90`.
  Later releases require their matching Phase 5 platform hash for subsequent formal gates.

**Phase 6 — Tenant modules (parallel)**: ~~telehealth~~ (`kn-telehealth` is not planned, 2026-11-19), alerting, support, campaigns, ~~analytics~~ (`kn-analytics` is not
planned, 2026-11-17), SCIM (waits for a tenant that uses it, 2026-11-19), environments, data-ops, external data, documents (asked for 2026-11-23). Default to declarative views; a custom component
only where the catalog cannot express it (and it then joins the catalog).
- Gate: each module's slice tests, its inbound webhook cases included. A module is built when a tenant that is due to move uses it.
- Slices: [`specs/p6/README.md`](specs/p6/README.md) (draft, 2026-11-19): slices 01–11, their
  order and design calls. Sandboxes, bulk jobs, API operations and documents are core features, not modules;
  alerting, support and campaigns are out-of-tree module repos. The existing document templates, PDF forms,
  and layout blocks join the Phase 6 gate by Craig’s 2026-12-30 decision. The separate planned
  enhancement for generating a signed form’s source PDF from a designed layout (p6/18 part B) is built with slice p8/45 and is not a case of that gate.
  Q1–Q4 wait for Craig:
  which tenants move first and which modules they use, SCIM, the per-module gate, alert channels.
- **Status: ✅ complete on its approved gate scope (2027-01-02).** All eleven groups passed paired
  runs on both topologies; [parity](reports/p6-parity.md) records 47 green inventory rows on each.
  The [matching Phase 5 platform evidence](reports/p5-gate-9c8f796f2d9b.json) passed on platform
  `a6a9c9dd5a0c2e101adb733e34270f34c724a66e`. Craig approved tracking the separate Alerting push
  sender integration and its acceptance suite as required [Phase 7 / SpotOpened work](specs/p7/04-push-and-media-at-the-move.md).

**Phase 7 — Tenant migration, one tenant at a time** (it starts once a tenant's used features
exist, from the end of Phase 3 at the earliest)
- **Before the first tenant with real users moves:** an external security review of identity and
  edge (OWASP ASVS L2), and ops readiness: runbooks, alerts, Grafana dashboards, backups.
- **Before the first tenant moves:** a passing Phase 5 gate (both topology pairs, `reports/p5-gate.json`;
  Craig, 2026-11-19, spec p5/23 Q3). This passed on 2026-12-30 for the pinned release recorded
  in [Phase 5 parity](reports/p5-parity.md). Match the actual migration release to accepted Phase 5 evidence.
- `kn-migrate-from-kelta` works per tenant. It requires a tagged source version (it checks
  `flyway_schema_history`). It exports the tenant's metadata (packages) and data, converts them
  to Kelta Next's shapes, and imports them. Module collections import vertical data.
  Users, password hashes and PATs carry over. Sessions and refresh tokens do not, so the
  tenant's users sign in once.
- **Order:** smallest real tenant first. Sandbox and sample tenants are recreated, not migrated.
  Tenants that share users or integrations move together.
- **Routing:** while both stacks run, the cluster ingress sends each tenant slug to one stack. A
  move switches that tenant's rule in homelab-argo.
- **Per tenant:**
  1. Rehearse on a restored prod copy.
  2. Port the tenant's client apps, pollers and webhook senders to Kelta Next's API (no API
     is compatible with today's Kelta, Guiding rule 1).
  3. Run the `migration/` gate: counts + checksums, logins, PATs, and the tenant's own app e2e
     against Kelta Next on a staging hostname.
  4. Freeze writes for that tenant, take the final export, import it, switch its route, smoke.

  Rollback routes the tenant back to today's Kelta, whose data was left untouched. Writes made
  after the switch are lost unless they are replayed, so keep the window short.
- **Compare per tenant:** p50/p99 per endpoint, error rate, RSS.
- **After each tenant, Craig decides:** continue, pause, or stop (stopping moves the tenants that
  already moved back). Today's Kelta is retired after the last tenant Craig chose to move.

**Phase 8 — Enhancements** (in parallel with Phase 7 if Craig wants): record lifecycles,
criteria sharing, custom API endpoints, metadata change requests, tenant alert rules, tenant
database (spec p8/01), the agent parity guard and the MCP tools built from it (specs p8/04–p8/07),
multi-currency, tenant test cases, marketplace, the permission simulator and preview-as (Cedar
WASM in the browser; spec p2 → Decisions, Q5). Each ships with its `metadata-contract/` row and
UI, and with its slice tests.

**Phase 9 — Org tree: multi-tenancy inside a tenant** (Craig, 2026-12-11; in parallel with
Phases 7 and 8; no migrating tenant depends on it). Some customers will run their whole business
on one Kelta tenant and sell a multi-tenant product to their own customers. Today the tenant is
the only isolation boundary, so there is no way to partition such a customer's data by *their*
customer, hand their customers' admins their own users, or prove isolation to them.

- **Craig's model.**
  - The Kelta tenant stays the security boundary and the one authN boundary: one issuer, one user
    per email.
  - Inside it is an arbitrary **org tree** of typed nodes (reseller → customer → department …).
  - A user holds one or many **assignments**, each a node plus the profile the user holds there.
  - An assignment reaches its node and every node below it. A session has one active assignment
    and can switch to another.
- **Isolation is enforced by Postgres.**
  - `TenantTx` gains a required node scope.
  - Every tree-scoped table gets a second RLS policy: the row's node must be in the active node's
    subtree (an indexed closure table).
  - `read_scope` adds the same condition to `ReadScope.rows`.
  - There is no all-nodes bypass: tenant-wide reach is a root assignment.
- **It fails closed across the API.** Every operation carries `x-kn-tree`, and the lint refuses an
  untagged one.
- **The rest of Phase 9:**
  - delegated node admins, bounded by an assignable-profiles ceiling;
  - settings, branding, sign-in methods and quotas that inherit down the tree;
  - customer-brought SSO, with home-realm discovery and custom domains per node;
  - node lifecycle: provision from a template, suspend, offboard with export and purge;
  - kn-billing plans sold to nodes;
  - a provider console.
- **Gate.** `acceptance/org-tree/` checks every surface for leaks between sibling subtrees and
  for delegated-admin escalation, on both topologies, twice in a row. Each release produces
  `reports/org-tree-isolation.md`, evidence the provider can show its own customers.
- **Slices:** [`specs/p9/README.md`](specs/p9/README.md) (draft, 2026-12-11), slices 00–14, their
  order, design calls and decisions (Q1–Q3 decided 2026-12-11). Slice 00 is a blocking spike on the cost of
  closure-table RLS.

**Phase 11 — Reporting** (Craig, 2026-12-30): reports in core. A definition is checked and run as
the person who reads it, over the record engine's own scopes; saved reports, sharing, a builder,
documents and deliveries follow.
- Slices: [`specs/p11/README.md`](specs/p11/README.md); each slice's status is in its spec.
- Gate: [`acceptance/gate/p11.yaml`](acceptance/gate/p11.yaml).

## Risks

| Risk | Mitigation |
|---|---|
| ~180k Java lines to re-derive | the usage-driven inventory shrinks what is ported; phase gates as exit ramps; Phase 6 parallel and built on demand; no platform-wide freeze |
| Hand-built OIDC provider is a security liability | OIDF conformance + ASVS review gate; no auto-merge; spike (e) before committing |
| `samael` SAML maturity | spike (f); fallback: SAML lands last, behind its interop suite |
| GraalVM → Wasm script behavior | spike (c) runs every prod script; mismatches listed before Phase 3 |
| A migrated tenant's users gain or lose access (Cedar decides differently from today's Cerbos) | spike (b) decision table from prod profiles; the `authz/` reference table shows today's decisions; `migration/` checks a tenant's profiles before it moves; untranslatable CEL rules surface on config health |
| Dropping Redis makes rate limits approximate | Core's durable ledger is exact per request (spec p2/18); Kelta Next 429 tests |
| Wasm component model / JS-to-Wasm toolchain maturity | spike (c); javy is in production at Shopify; `rquickjs` fallback; HTTP mode always available |
| Pingora is a framework, not a finished proxy | spike (i); edge logic stays small (filters), axum + hyper fallback |
| Encryption / password-hash compatibility | spike (g); migrated-clone logins in `migration/` |
| Polyrepo overhead for agents | contracts first, pinned distribution, `kn-dev` clones all |
| Phase gates miss what a tenant's app needs | every slice brings its own tests; a tenant moves only after its own app e2e passes against Kelta Next |
| Agents port Java structure, accidental behavior and bugs into Rust | extractor and implementer are separate agents; the implementer works from the slice spec, contracts and tests, not from the Java |
| A used feature is left out silently | inventory generated from today's code (an item no row owns fails the check) and decided by prod usage; a tenant cannot move until every row it uses is green and its app e2e passes |
| Catalog or view schema churn breaks every module's UI | semver per component, majors side by side, view upgraders, server-side view validation on save and on module install |
| "Everything configurable" turns into a maze of knobs | opinionated seeded defaults; settings grouped by catalog with search; config-health rules flag risky values; protected settings need `MANAGE_PLATFORM` |
| Settings / catalog resolution on every request costs latency | resolved snapshot per tenant in memory, NATS-invalidated (same pattern as the collection registry); p99 budget checked in Phase 7 |
| MCP tool and CLI command names change under agents and scripts | the agent guide and manifest are regenerated from metadata; a tenant's scripts are ported when the tenant moves |
| Runtime routing misconfigured by an admin locks users out | validator on save; setup area routes cannot be disabled or retargeted; route history with one-click revert |
| External consumers break (frontends, pollers, Stripe/SES webhooks) | each tenant's client apps, pollers and webhook senders are ported and pass their e2e against Kelta Next on a staging hostname before the tenant moves |
| Migration data loss | per-tenant rehearsal on a restored copy; today's DB untouched; counts + checksums gate; rollback routes the tenant back |
| Two stacks run side by side for a long time (ops cost, two sets of alerts) | small tenants first; each move is small; Craig's continue/pause/stop decision after each tenant |
| A user or integration spans tenants on both stacks | tenants that share users or integrations move together |

## Verification

- Per slice: Craig reviews the spec before implementation starts; every rule in its test map has
  a passing test.
- Per PR: repo CI gates (Library picks table) + that repo's tests.
- Per phase: the phase's Kelta Next suites green on the pinned distribution, twice in a row;
  progress report published.
- Identity: OIDF conformance suite + SAML interop + the Kelta Next identity suites.
- Modules: `kn-conformance` against each module; each module's slice tests on the full stack.
- Per tenant move: its `migration/` rehearsal on a restored prod copy passes, and its own app's
  e2e passes against Kelta Next.

## On approval

1. Update memory: new-project direction, the four decisions, the "nothing hardcoded" rule
   (metadata contract, settings, catalogs, runtime UI), the stack choices, the spec approach
   (inventory + contracts + just-in-time slice specs, extractor ≠ implementer), and that slice 9
   still finishes in today's repo first.
2. Nothing else until slice 9g lands. Then Phase 0 step 2 creates `kelta-io/kn-dev` (private) and
   commits this plan as `ROADMAP.md` — confirm with Craig before creating any repo.
