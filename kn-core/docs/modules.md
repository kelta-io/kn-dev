# Modules: signed calls, principal tokens, service principals and installs

The module host's core is the crate `core-modules` (kn-dev specs p4/01, p4/02, p4/03; **security
path**). This page covers what spec p4/02 builds: the signing rings, the module JWKS, the signed
call, the principal token and the service principal; and what spec p4/03 builds: the install, the
consent, the upgrade, the uninstall and the lifecycle notices. The rings' operations (rotation,
emergency rotation, `kn protection`) are in [`runbooks/module-signing.md`](runbooks/module-signing.md);
a failed install, a stuck notice and an uninstall that keeps rows are in
[`runbooks/modules.md`](runbooks/modules.md).

## The signing rings

Two rings of P-256 keys, `module-call` and `principal-grant`, each with `next`, `current` and
`previous`, in the platform table `module_signing_key`. Each private key is a platform vault
envelope (`kn-core/module-signing-key`, bound to `{purpose, kid}`). `core_modules::signing::Rings`
holds both in memory: it is loaded by the startup task `module signing keys`, and after that it
changes only in its `ConfigChanged` handler for `module-signing-keys`. Only `current`'s private key
stays in memory.

`GET /api/modules/.well-known/jwks.json` publishes the `module-call` ring (RFC 7517, a strong
`ETag`, `Cache-Control: public, max-age=<modules.jwks.max-age-seconds>`). Its route names the
edge's response-header profile `cacheable` (the `api` headers without `Cache-Control` and
`Pragma`), so the edge keeps that caching instead of the `api` profile's `no-store`. The
`principal-grant` ring is published only to kn-identity, at `GET /internal/modules/principal-grant-jwks`.

## A signed call (`core_modules::call`)

`CallClient::send(install, request, limits)` is the one way core calls a module.

1. `target` checks the URL (C9). The install's base URL must be stored normalized. The path
   starts with `/` and has no `.` or `..` segment and no encoded `/` or `\`. The URL parser must
   serialize the URL as `htu` (base URL, path, `?query`), byte for byte. Anything else is
   `MODULE_CALL_INVALID`, before anything is signed.
2. A call whose `CallKind` may use the API (everything except a health check and the `disabled`
   and `uninstalled` notices) takes the install's principal token first (below).
3. `bind` makes the claims (`kn_jose::call::CallClaims`). `iss` is
   `{platform.public-base-url}/api/modules`, `aud` is the base URL and `sub` is the install. They
   also hold `htm`, `htu`, `body_sha256`, and `hct`, `idk` and `ath` exactly when their headers are
   sent. `exp` is `iat` + `modules.assertion.lifetime-seconds`, and `jti` is new each time. The
   claims are signed with the `module-call` ring's `current` key. A retry is a new `send`.
4. The request goes through `kn-egress` with the platform's `net.egress.*` policy. It follows no
   redirect, and it never reaches a loopback or link-local address, even one that
   `net.egress.allowed-hosts` lists: `NeverLocal` refuses a name that resolves to one, and `target`
   refuses an address literal.

The call carries only `Authorization: Bearer <assertion>`, `Kn-Access-Token`, `Content-Type`,
`Idempotency-Key` and `traceparent`. Both credentials are sensitive header values and are never
logged.

| Code | Means |
|---|---|
| `MODULE_SIGNING_UNAVAILABLE` | `platform.public-base-url` is blank, or the rings are not loaded |
| `MODULE_TOKEN_UNAVAILABLE` | no principal token (transient) |
| `MODULE_CALL_INVALID` | the call cannot be signed as it would be sent |
| `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, `UNEXPECTED_ANSWER` | kn-egress's outcome |

## Principal tokens (`core_modules::token`)

`TokenClient` is each replica's cache of principal tokens, one per install. On a miss, or when a
token has less than half its lifetime left, it sends one request per install to kn-identity's
`POST /internal/oauth2/token`: RFC 7523 §2.1 with `KN_INTERNAL_TOKEN`, and a grant request
(`kn_jose::grant`, `typ` `kn-principal-grant+jwt`, `aud` `{issuer base}/{slug}`) signed by the
`principal-grant` ring. The request has its own deadline (`modules.principal-token.timeout-ms`),
follows no redirect and reads at most 8 KiB.

An entry is dropped on `kn.inval.principal.<userId>` and on a lost connection (the background task
`module token invalidations` on `KN_INVAL`). It is also dropped on a `reloaded` delivery, on the
install's change (`drop_install`, slice p4/03's handler) and on a `401` from kn-identity. Until the
task is subscribed, no token is cached. Metrics: `kn_module_principal_tokens_total{outcome}`
(`cached`, `minted`, `failed`) and `kn_module_calls_signed_total{purpose}`.

## Service principals (kn-dev spec p4/02 C14–C18, C24, C25)

Each module install acts through its own service principal: a `users` row with `userType`
`SERVICE`, holding its own service profile. `core_modules::principals::Principals` is the only
writer of both. Slice 03 (install, upgrade, disable, uninstall) calls it in the install's
`TenantTx` and commits the returned pending receipts.

| Function | Does | Audit (`category` `module`) |
|---|---|---|
| `create(install, displayName, grants)` | adds the profile `module-<install id>` (`servicePrincipal: true`), its grants plus `API_ACCESS`, and the `SERVICE` user (`ACTIVE`, `firstName` the cleaned display name, or the module id) | `module-principal.created` |
| `set_grants(principal, grants)` | makes the profile's grants exactly `grants` plus `API_ACCESS` (upgrade) | `module-principal.grants-changed` (added, removed), only when something changed |
| `suspend(principal)` | `INACTIVE` (disable); its tokens end through `kn.inval.principal.<userId>` | `module-principal.suspended` |
| `resume(principal)` | `ACTIVE` again (enable); no old token revives | `module-principal.resumed` |
| `retire(principal)` | `INACTIVE` for good, `retiredAt` set (uninstall); the row and profile are kept | `module-principal.retired` |

Each step is a no-op when there is nothing to do. A retired principal never resumes and its grants
never change (`PrincipalError::Retired`). A principal is never deleted.

- **Writer.** Every write goes through the pipeline as `Actor::Platform(PlatformWriter::MODULE_HOST)`,
  so validation, history, the outbox and the bundle recompile run as for any write. The audit
  entries' actor is `system`, correlated by the install's request.
- **Grants.** `Grants { system, objects, fields }`. Each name must resolve in the tenant's catalog,
  collections and fields, and a `platformOnly` permission is refused. Whether a module may ask for
  a grant (`serviceGrantable`, no write action on a system collection) and whether the consenting
  admin holds it is slice 03's consent check, not this mechanism.
- **The `SERVICE` row** (`core-identity-data` `users`): no email, no username, no credential;
  `ACTIVE` or `INACTIVE` only. Only `MODULE_HOST` writes one. Every other writer, a platform admin
  or another platform writer included, gets `403 MANAGED_BY_MODULE`. The API's `userType` input
  enum stays `INTERNAL`/`PORTAL`. The sign-in lookup never matches a `SERVICE` row. The UI shows
  the actor as the `ui-messages` entry `module.actor` (`Module: {name}`), never the bare name.
- **The service profile** (`core-authz` `profiles::ServiceProfiles`): it and its system, object and
  field grants answer `403 MANAGED_BY_MODULE` to every writer but `MODULE_HOST`. A grant is still
  deleted with its collection or field. Service profiles and their grants are not in the config
  tree: an export leaves them out, and a plan that names one or adds a grant to one is
  `422 ITEM_NOT_WRITABLE`.
- **Not a seat.** `quota.max-users` counts `INTERNAL` users only.
- **What a principal cannot do.** It cannot mint a PAT (`amr != oidc` on both mint routes; core
  refuses a `SERVICE` owner), hold the platform-admin grant (the grant's validator and the
  `platform_admin_not_service` trigger), or open the realtime socket (core accepts a socket's
  credential claims only with `amr` `oidc`; the edge answers `403`).

## Installs (kn-dev spec p4/03)

A tenant installs a stored module version (spec p4/01) by planning it and consenting to the plan's
digest. The routes are core-modules' `installs::api` (one router entry each, `kn_core::routes`):

| Route | Does |
|---|---|
| `POST /api/tenant-module-plans` | the plan (`200`, never stored, `id` = digest, `Cache-Control: private, no-store`); `VIEW_SETUP` |
| `POST /api/tenant-module-applies` | the apply of one digest (`201` + `Location`, the consent record); `MANAGE_MODULES` and `CUSTOMIZE_APPLICATION`, a signed-in session (`403 MODULE_CONSENT_NEEDS_SESSION`; the edge route is `session-only` too) |
| `GET /api/tenant-module-applies[/{id}]` | the consent records, through the generic record read |
| `GET /api/tenant-modules[/{id}]` | the installs, through the generic record read |
| `PATCH /api/tenant-modules/{id}` | `enabled` only; enable needs a session, disable admits a PAT (the kill switch) |

`tenant-modules` (table `tenant_module`) and `tenant-module-applies` (`tenant_module_apply`) are
read-only system collections of core's package (`readPermission: [VIEW_SETUP]`), so every answer
goes through the generic read and its field security. Both names are reserved route segments.

**The plan** (`installs::api::assemble`) runs inside spec p2/31's engine
(`core_authz::package_apply::PlanSession`, the snapshot program, no write): the version's package
tree is compared, merged, with the rows of package key `module:<id>`
(`core_config::plan::compute` with a module `Installed`). What a package may write is data: a
collection definition's `moduleWrite` (`user` for `collections` and `fields`, `host` for
`permissions`); any other `records/<type>.json` is `PACKAGE_TYPE_NOT_ALLOWED`. Module permissions
are named `<MODULE_ID>__…` and have no data actions or copies. Grants are checked
(`installs::grants`: unknown names, the grantable rule, the consenting admin's own access as the
bound) and capabilities go through `contributors()` (`MODULE_CAPABILITY_UNSUPPORTED` for every list
whose slice is not built; spec p4/11's wasm lists are blockers until it is). The digest
(`plan::digest`, kn-protocol `module-plan-vectors.json`) leaves out the caller-bound blockers,
the warnings and the record counts.

**The apply** (`installs::api::apply_in`) is one `ApplySession` transaction: spec p2/31's locks,
the install row `FOR UPDATE`, the recompute (its own refusals win over `PLAN_STALE`), the blockers,
the destructive check, then the writes: the package steps (user types as the admin, host types as
`PlatformWriter::MODULE_HOST`, every history row `APPLY` with the apply's id), the principal
(`Principals::create` after the package rows, before the install row; `set_grants` on upgrade;
`set_grants([])` + `retire` on uninstall), the install row, the contributors' hooks, the notice row,
the `tenant-module-applies` row, the audit entry and `kn.config.tenant-modules.changed.<tenantId>`.
A unique violation on `(tenant_id, module_id)` maps to `409 MODULE_ALREADY_INSTALLED`.
`quota.module-installs` bounds the installs (`409 QUOTA_EXCEEDED`).

**Status** is the generated column `tenant_module.status` (`status::EXPRESSION`): `disabled`,
`failed` (`last_error` set), `active` (no base URL, or a version acknowledged) or `pending`.

**Lifecycle notices** (`installs::notices`). Each change of an install with a base URL increments
`notice_sequence` and inserts a `tenant_module_notice` row in its transaction. The job
`modules.lifecycle-notice {noticeId}` is enqueued only when no notice of the install is ahead, so
one job per install runs at a time, and every settle enqueues the next. The handler reads the row,
commits, calls `POST {baseUrl}/lifecycle` through the call client with no lock held
(`Idempotency-Key` = the notice id; the principal token only for `installed`, `upgraded`,
`enabled`), then settles in a new transaction under the install row's lock: `2xx` acknowledges
(a compare-and-set of `acknowledged_version` that never touches `enabled`); `408`, `425`, `429`,
`5xx`, a timeout or no connection is retried (`modules.notices.max-attempts`, backoff
`modules.notices.backoff-seconds` doubling); anything else refuses. A refused or undelivered
`installed` or `upgraded` fails the install: `last_error` (`MODULE_NOTICE_REFUSED` with
`meta.status`, or `MODULE_NOTICE_UNDELIVERED`), the principal suspended, the contributors' disable
hook, `tenant-module.failed`. Any other failed notice is audited as `tenant-module.notice-failed`.
A notice of a disabled install is held until it is enabled; an uninstall supersedes the earlier
notices.

**Held grants follow the catalog** (`core_authz::service_grants`): every compile withholds from a
`servicePrincipal` profile what the grantable rule no longer admits, with no write, and counts it.

Metrics: `kn_module_applies_total{operation,outcome}`,
`kn_module_lifecycle_notices_total{event,outcome}`, `kn_module_grants_withheld_total`; no tenant
label. Audit (category `module`): `tenant-module.installed`, `.upgraded`, `.enabled`, `.disabled`,
`.uninstalled`, `.failed`, `.notice-failed`, `.apply-refused` (best effort).

## Invocation (kn-dev spec p4/04)

What an installed module does when the platform calls it. This section covers what is built:
module settings, call admission, the breaker and the health check. The action and job calls,
module tasks and the credential read land in the slice's second PR; until then `actions` and
`jobs` stay `MODULE_CAPABILITY_UNSUPPORTED`, and `contributors::actions` and
`contributors::jobs` hold their plan checks, tested and not yet in the contributor list.

**Settings** (`module_settings`, C19–C21). A package ships its definitions in
`module-settings.json` (kn-protocol `module-settings.v1`): at most 100 `{key, displayName,
description?, schema, default}` entries, each `schema` in the settings subset and each `default`
valid against it. It is no metadata document: `package::check` keeps it out of the package loader
and checks it at the fetch (`422 INVALID_PACKAGE`), and the plan checks it again with
`modules.settings.max-bytes` (`MODULE_SETTINGS_INVALID`). Definitions are install-scoped: a
tenant-tier package holds no platform content, so they never become `setting-definitions` rows.

- An apply writes the target's defaults to `tenant_module.setting_defaults` and keeps the values
  the target still defines in `tenant_module.settings`.
- `PATCH /api/tenant-modules/{id}` takes `settings` beside `enabled`. It replaces the whole object,
  needs `MANAGE_MODULES`, admits a personal access token, and is checked against the definitions
  of the version the locked row runs: an unknown key is `400 unknownKey`, a value outside its
  schema the constraint's code, both at `/data/attributes/settings/<key>`. It audits
  `tenant-module.settings-changed` with the changed keys, never a value. With `enabled` in the
  request, the values are checked before either is written.
- The resolved object is `setting_defaults || settings` (`module_settings::resolve`), read with
  the install in each call's own transaction, never cached. The read shows it as the computed
  attribute `resolvedSettings`.
- The plan's `settings` section lists each definition with its default and the install's value,
  and each key the target drops. A value the target's schema refuses is the blocker
  `MODULE_SETTING_VALUE_INVALID`. The section is outside the plan digest.

**Admission** (`admission`, C27). `admission::load` reads what one call needs in the call's own
short transaction: the install, its breaker row, its version with the manifest, its resolved
settings. `admission::admit` then refuses, in order: an install that is not `active`
(`Refusal::NotActive`), an open breaker (`Degraded`), a version whose base URL is not the install
row's, which only an apply writes (`NotConsented`, logged as an error). Lifecycle notices and
health probes skip it. Slices p4/05 and p4/06 call the same two functions.

**The breaker** (`health`, C28–C30). `tenant_module_health` holds one row per install that has
failures or is open; no row means closed.

| Outcome of an admitted call | Effect |
|---|---|
| a connection or TLS failure, the deadline, a `5xx` | counted: `consecutive_failures + 1` in one `INSERT … ON CONFLICT` |
| a `2xx` or `3xx` | resets a closed breaker's failures; writes nothing when the call read no row |
| a `4xx`, a blocked destination, a call never sent | nothing |

At `modules.breaker.failure-threshold` the breaker opens: `retry_at` is now plus
`modules.breaker.open-seconds`, the audit event `tenant-module.degraded` is written, and one queue
job of kind `modules.health-probe` is enqueued in the same transaction. The probe is
`GET {baseUrl}/health`, signed, without `Kn-Access-Token`, within `modules.health.timeout-ms`.
Healthy is `200` with `{"status": "ok"}`; any other status or `status` value is a failed probe. A
healthy probe deletes the row and audits `tenant-module.recovered`. A failed one doubles the wait
up to `modules.breaker.max-open-seconds` and enqueues the next. Each open breaker has one live
probe id: a job carrying another id does nothing. Disable and an upgrade's apply delete the row;
an uninstall cascades it. The probe is a queue kind, not a `job-types` row: a job type would be
schedulable by a tenant and would write a job run per probe.

`Monitor::record(scope, subject, had_failures, count)` is the one writer after a call;
`health::count` classifies the call's outcome.

**The read** (`health_api::InstallAttributes`, the record extension of `tenant-modules`): `health`
is `{state: ok | degraded, consecutiveFailures, lastFailure, since, retryAt}`. `degraded` is an
open breaker and never a `status`: an admin's disable is never touched by the breaker.

**A check on demand** (C32): `POST /api/tenant-module-health-checks` with relationship
`tenantModule` (`VIEW_SETUP`; a personal access token may). It sends one probe whatever the
breaker's state and answers `201` with `healthy`, `status`, `code`, `durationMs` and `health`. Its
outcome counts as a probe's, except that a failed check of an open breaker leaves the probe's
schedule alone. Unknown install: `404`. Not `active`, or no base URL: `409 MODULE_NOT_ACTIVE`.
Past `modules.health.checks-per-minute` per install: `429 RATE_LIMIT_EXCEEDED` (the count is in
`tenant_module_budget`, shared by every replica).

Metrics: `kn_module_calls_total{kind,outcome}`, `kn_module_call_duration_seconds{kind}`,
`kn_module_breaker_transitions_total{transition}`; no module or tenant label.
