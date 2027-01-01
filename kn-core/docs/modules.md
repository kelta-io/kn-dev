# Modules: signed calls, principal tokens, service principals, installs, routes and UI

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

## Ports in the plan (kn-dev spec p4/07 C1–C5, C29)

A module declares the ports it `provides` and the ports it `requires`. This part builds the
manifest rules and the plan; the broker (`POST /api/port-calls`), native calls and kn-notify's move
are later parts of the slice.

- **At fetch** (`manifest::reference_problems`, every source, the seed included), each
  `422 INVALID_MANIFEST` at its pointer: a provided port's first segment is the module's id
  (`portNamespace` at `/provides/<n>/port`), so a port's provider is unique by construction and
  `PORT_CONFLICT` cannot occur (C4); a port is named `<namespace>.<name>` (at least two segments,
  `pattern`); an `op` matches `^[a-z][a-z0-9-]{0,62}$` and is unique within its port; a port has
  1–50 operations; a port is listed once in `provides` and once in `requires` (`unique`); a module
  does not require a port it provides (`portSelf` at `/requires/<n>/port`); an `http` operation
  needs `baseUrl` (`baseUrlRequired`). A job's `timeoutMs` is 1–120000 for `http` and 1–3600000 for
  `native` (C19).
- **The `provides` contributor** (`contributors::provides`, C2) lifts `MODULE_CAPABILITY_UNSUPPORTED`
  at `/provides`. Its plan lists each port as `{kind: "port", port, version, operations, runtime}`;
  its apply writes nothing: the broker reads the installed version's manifest per call, so there is
  no port table and no cache (rule 3).
- **Required ports** (`plan::requires`, C3): met by the module the port's namespace names, when an
  enabled install of the tenant (its installed version) or the non-withdrawn distribution version
  provides the port at the required version or later. The consent's `requires` entry is
  `{port, version, optional, provider, description}` (`provider` the module id or `null`,
  `description` the provider's). Unmet is the blocker `PORT_UNAVAILABLE` at `/requires/<n>`, or its
  warning for an `optional` port. Enable reruns the plan, so the check holds there too.
- **`MODULE_PORT_IN_USE`** (`plan::in_use`, C5): the uninstall plan of a provider is blocked while
  another enabled install requires one of the installed version's ports without `optional`; the
  upgrade plan when the new version drops such a port or serves it below the dependant's version.
  `meta.dependants` lists `{tenantModule, moduleId, port, version}`. Disable is never refused: it
  is the kill switch.
- **Packaged templates** (`contributors::templates`, C29): a `message-templates` row of a module's
  package has a `key` starting with the module id (`-` written `_`) and a dot
  (`acc_example.welcome`), else the blocker `MODULE_TEMPLATE_KEY_NOT_OWN` (`meta.type`, `meta.key`,
  `meta.file`). `message-templates` is core's collection with `moduleWrite: user` (C28, C29): the
  rows are written as the consenting admin with provenance, so the tenant may edit them and an
  upgrade keeps the edits.
- **Packaged validation and seal rules** (`plan::packaged_rules`, kn-dev spec p6/01 C9, p2/47): `validation-rules` and `seal-rules`
  is `moduleWrite: user`, so a package may ship rules, written as the consenting admin like its
  collections. Each rule's `collectionId` names a collection the same package creates, else the
  blocker `MODULE_COLLECTION_NOT_OWN` (`meta.type`, `meta.key`, `meta.file`, `meta.collection`): a
  module never adds a rule to core's or another module's or the tenant's collection. Uninstall
  removes the rules with their collections.

## Invocation (kn-dev spec p4/04)

What an installed module does when the platform calls it: module settings, call admission, the
breaker and the health check, then action calls, module tasks, job calls and credential reads.
`actions` and `jobs` are no longer `MODULE_CAPABILITY_UNSUPPORTED`: `contributors::actions`,
`contributors::jobs` and `contributors::credentials` are plan checks over the manifest and the
package's rows, called from the install API beside the contributor list (their apply writes
nothing: the rows are the package's).

**Action calls** (`actions`, C1–C7). A manifest `actions[]` entry and the package's `flow-tools` row
`<moduleId>.<key>` of kind `module` (owner `module:<moduleId>`) are one action. The flow engine
hands a task of that kind to the module host through `core_flow_runs::ModuleTool`
(`actions::ActionCalls`, put in `core_flow_runs::ModuleSlot` by `main()`), outside any
transaction. One call: `admission::load`, the action from the installed version's manifest (none
is `Module.Unavailable`), `admit` (a refusal is `Module.Unavailable`, and the module is not
called), the action's `permission` against the run's actor's profile in the compiled bundle
(`AuthzState::profile_holds`; no actor, an inactive user or a converging bundle is
`Module.Forbidden`), then `POST {baseUrl}/actions/{key}` signed (`CallKind::Action`) with
`Kn-Access-Token`, `caller` `{sub, user_type, source}` and the body of kn-protocol
`action-call.v1`. The deadline is the least of the action's `timeoutMs` and what is left of the
task's timeout; the answer is capped at `modules.actions.max-response-bytes`.

| Answer | The task |
|---|---|
| `200 {"output": {…}}` valid against the row's `outputSchema` | its result |
| `200 {"error": {name, cause?}}`, `name` in the row's `errors` | raises `name` |
| `202` from an `async` action | waits for its module task |
| the deadline | `States.Timeout` |
| no connection, TLS, a blocked destination, no token or signing key, `502`–`504` | `Module.Unavailable` |
| any other status, another body, an unlisted name, an output outside the schema, an answer over the cap, `202` from a sync action | `States.TaskFailed` |

Core never repeats a call: a retry is the task's. The call id (`callId`, `Idempotency-Key`) is per
attempt: the visit's call id (spec p3/10 C3) for the first attempt and a UUIDv5 of it and the
attempt number for each retry (`module_tasks::attempt_call_id`), so a step repeated after a crash
repeats its key and a retry gets a new one.

**Module tasks** (`core_flow_runs::module_tasks`, `tasks_api`, C10–C15a). For an `async` action the
host inserts a `module_task` row in its own committed transaction before the call, unique by the
attempt's call id, expiring after the least of `async.maxDurationSeconds`, the task's remaining
timeout and `modules.tasks.max-duration-seconds`; an install at
`modules.tasks.max-pending-per-install` raises `Module.Unavailable`. After the call the engine
finds the task by the call id and settles the step (`engine::settle_call`): a `202` parks the run
`WAITING` with `waiting.moduleTask` and a job at the deadline; a `200` or an error cancels a
pending task; a task the module already completed is the result even when the call then failed.
The module completes it with `PATCH /api/module-tasks/{id}` as its install's `SERVICE` principal:
not that principal is `403`, not its task `404`, a bad body `400`, an outcome outside the row's
contract `422 MODULE_TASK_OUTCOME_INVALID`, a final or expired task `409 MODULE_TASK_FINAL`
(`meta.status`); the same outcome again is `200`. The write happens under the root run's row lock
and enqueues the step's resume job. `POST /api/module-task-heartbeats` sets `lastHeartbeatAt` and
answers the install's current token with its expiry (`Cache-Control: no-store`); it never extends
the task. At the deadline a pending task becomes `EXPIRED` and the step raises `States.Timeout`. A
run that ends, a disable and an uninstall make pending tasks `CANCELLED`. There is no task token.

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

**Credential types and credential reads** (`contributors::credentials`, kn-core
`vault::module_read`, C22–C25; a security path, [`vault.md`](vault.md) → `modules.credential`).
`credential-types` is `moduleWrite: host`, so a package may ship its own types. The plan
(`contributors::credentials::plan`, called beside the action and job checks) refuses:

| Finding | When |
|---|---|
| blocker `MODULE_CREDENTIAL_TYPE_INVALID` (`meta {type, key, file, member}`, and `pointer` for a contract problem) | a packaged `credential-types` row whose key does not start `<moduleId>-`, whose `owner` is not `module:<moduleId>`, whose `scopes` is not `["tenant"]`, that is `testable`, or that breaks `credential-type-schema.v1` (a member `format` other than `uri` or `hostname`, at `meta.pointer`) |
| blocker `CREDENTIAL_TYPE_UNKNOWN` at `/credentials/<n>/type` | a manifest `credentials[]` entry whose `type` is a row of neither the package nor the tenant's catalog |
| warning `CREDENTIAL_UNBOUND` at `/credentials/<n>` | the entry's type has no host-valued binding property, so the secret is usable anywhere |

A host-valued binding property is a `propertiesSchema.properties` entry with
`x-kn-secret-binding: true` and `format` `uri` or `hostname` (`credentials::host_bindings`, the one
rule the plan and the read share). The apply writes nothing for credentials: the consent record
(`tenant_module_apply.egress` and `.credentials`) is what a read checks, through
`installs::store::consent`; `installs::store::by_principal` finds the install of a principal.

A module reads a credential with `POST /api/module-credential-reads` (attributes `key`, optional
`purpose`) on its principal token. `credentials::bound_to` is the destination check: each
host-valued binding property's host must be the host of a consented egress entry, and a URL that
names a port needs that exact `host:port`; a property with no value, or one that names no host, is
refused. The checks, their order and the answer are in `vault.md`.

**Schedules of a module's job type** (C16). `scheduled-jobs.jobType` cascades: a schedule goes
with the `job-types` row it names. A package may ship schedules of its own job types (the `jobs`
contributor checks them), and a tenant may add its own. An uninstall deletes the type, so the
plan's `destructive` lists the type and each schedule that goes with it, the tenant's own included
(`plan::Assembly::destructive` adds a cascade member that has no delete step of its own), and the
apply needs `allowDestructive`.

**Job calls** (`jobs::JobCalls`, C17, C18). Core's scheduler and queue own every run. A type owned
by `module:<id>` runs in a registered core handler, else through core-jobs' port when it reaches
the module (kn-notify, until slice 07), else through `core_jobs::ModuleJobs`, which `JobCalls`
implements. One attempt: `admission::load` in a short `TenantTx`, committed before the call;
`admission::admit`; then `POST {baseUrl}/jobs/{key}` as `CallKind::ScheduleRun` with the principal
token, no `caller`, `Idempotency-Key` = the run's id on every attempt, and the `job-call.v1` body
`{runId, job, dueAt, attempt, parameters, settings, timeoutMs}`. The deadline is the least of the
manifest job's `timeoutMs` and the run's remaining timeout; the answer is read up to
`jobs.run.max-output-bytes` plus the wrapper. `Monitor::record` takes every sent call's outcome.

| Outcome | The run |
|---|---|
| `200 {"output": <object>}` | `SUCCEEDED` with the output |
| a `4xx` | `FAILED` `HANDLER_FAILED`: the first JSON:API error `code`, else `HTTP <status>`; never retried, never counted |
| a `5xx`, the deadline, a connection or TLS failure, no token, no signing key | transient: the type's `retry` |
| `202`, another status, a malformed or oversized `200` | `FAILED` `HANDLER_FAILED` `MODULE_ANSWER_INVALID` |
| no install, or the version declares no such job | `FAILED` `TARGET_MISSING` |
| install not `active` | `SKIPPED`, reason `MODULE_NOT_ACTIVE` (a run now too) |
| breaker open | transient `MODULE_UNAVAILABLE` |
| base URL not the consented one | `FAILED` `HANDLER_FAILED` `MODULE_NOT_CONSENTED` |

Metrics: `kn_module_calls_total{kind,outcome}`, `kn_module_call_duration_seconds{kind}`,
`kn_module_breaker_transitions_total{transition}`; no module or tenant label.

## Module routes (kn-dev spec p4/06)

A module version declares its HTTP routes, streams, sockets and inbound webhooks in its package's
`module-routes.json` (kn-protocol `module-routes.v1`; kn-sdk-rust `kn_routes::module`). An install
serves them under its module prefix, `/{slug}/modules/{moduleId}/…`. The edge matches them and
routes them to core; core makes the signed module call (`kn_core::module_routes`, below), so the
edge never connects to a module.

**The file at fetch** (`core_modules::package::check`, C2). `check` takes the version's `Source`:

- A fetched or registered version's `module-routes.json` must pass `kn_routes::module::check`,
  else `422 INVALID_PACKAGE` with `meta.file` (the package document), `meta.entry`
  `module-routes.json`, `meta.problem` `ROUTES`, and `meta.pointer` and `meta.constraint` when one
  entry is at fault. A version with the file and no `baseUrl` is `ROUTES` too ("Routes need a base
  URL"). Nothing is stored. The checked file is `Checked::routes`; it stays out of the metadata
  package (`core_model::package::MODULE_FILES`).
- The edge's files (`EDGE_FILES`: `routes.json`, `route-policies.cedar`) are the distribution's.
  A fetched or registered version that holds one is `PLATFORM_CONTENT_NOT_ALLOWED` at that file,
  whatever its tier. A seeded version holds no `module-routes.json`.

**The routes contributor** (`core_modules::contributors::routes`, C5). It serves a package file,
so it uses the contributors' package hooks: `Contributor::plan_package(&PackageInput)` and
`Contributor::apply_package(tx, target, files)`.

- Plan: the file is checked again; each `required` route's permission must resolve in the
  tenant's catalog or the package's own permission rows, else the blocker `PERMISSION_UNKNOWN`
  (`meta.file: "module-routes.json"`, pointer `/routes/<n>/permission`). Each route is a consent
  capability `{kind: "route", key, path, methods, routeKind, auth, permission}` (plus
  `requestHeaders` when the route lists any); a `public` route and an `API_ACCESS` route carry a
  `disclosure`.
- Widening (`plan::route_widening`, C6): an added route, a route that becomes `public`, a changed
  `permission`, an added method, a changed `kind` or `path`, a newly listed request header, as `capability` entries with
  `file: "module-routes.json"` and a pointer `/routes/<n>`.
- Apply: install and upgrade replace the install's rows with `kn_routes::module::compile`'s
  derived routes, then run `check_set` on the tenant's whole set in the same transaction;
  uninstall deletes them. Enable, disable and a notice settle write no row.

**The table** `tenant_module_route` (migration 0076, tenant-scoped, RLS forced; `core_modules::routes`):
`tenant_id`, `tenant_module_id` (`ON DELETE CASCADE`), `module_id`, `route_key`, `definition`
(the derived route), primary key `(tenant_module_id, route_key)`. The **served set** is the rows
whose install's `status` is `active`, in one query joined to `tenant_module`: `routes::served`
(all of a tenant's, sorted by route id) and `routes::served_of(tx, module_id)` (one module's
install, base URL, principal and routes: what a route call reads).

**The tenant document** (`GET /internal/tenants/{id}/edge-route-policies`, C8). `moduleRoutes` is
the served set, always present. It is part of the authorization bundle: the loader reads it with
the other inputs (`core_authz::loader::SERVED_MODULE_ROUTES`), `inputHash` covers it, and
`tenant-modules` is one of `TenantAuthorization::INPUT_NAMES`. The transactions that change the
served set (install, upgrade, uninstall, enable, disable, and a settle that changes `status`) call
`core_events::authz::advance` last, so the tenant's `authz_revision` moves and every replica
rebuilds the bundle; a settle that changes only `acknowledgedVersion` advances nothing. As on
every authorization change, the tenant's record writes in flight then fail with the retryable
`503`.

**Request headers** (`requestHeaders`, kn-dev spec p5/14 C4). A `required` route may list 1–8
header names a protocol it speaks needs (kn-mcp's `MCP-Protocol-Version`). `kn_routes::module::check`
refuses (`notAllowed` at `/routes/<n>/requestHeaders/<i>`) a name on kn-routes'
`PUBLIC_STRIPPED`/`PUBLIC_STRIPPED_PREFIXES` or `REQUIRED_FORWARDED` (the lists
`module_routes::headers` uses, so the check and the call never diverge), a credential-like name
(`Sec-*`, `*-Token`, `*-Key`, `*-Auth*`, `*Session*`, `*Cookie*`) and the conditional and framing
headers; duplicates compare case-insensitively. The routes contributor stores the list in
`tenant_module_route.request_headers` (migration 0100; `ServedRoute::request_headers`), the
capability lists it, and a newly listed name widens. At call time `headers::forwarded` passes each
listed header beside the allowlist when the request carries it exactly once, `Connection` does not
name it, and its value is at most 256 bytes of visible ASCII and spaces; otherwise that header is
dropped. The derived edge route does not carry the list, and a platform module's routes (read from
`edge_route`) list none.

**The platform route** `core.modules.routes` (`metadata/system/routes.json`): `/{slug}/modules/**`,
handler `module-routes`, `auth: public`, `cors: edge`. `modules` is a reserved first segment of
`ui-routes` paths.

**Settings** (`modules.routes.*`, platform scope, guards): the body and answer caps, the answer
media types (the value check `passive-media-types` refuses types a browser runs or renders), the
stream limits and the in-flight caps. The route proxy reads them.

### Tree scope (kn-dev spec p9/06 R43–R49)

A route declares `tree` (`module-routes.v1`): `reach`, `self`, `root-only` (the default) or
`public` (only with `auth: public`). The derived edge route carries it, and the edge's guard and
core's tree gate read it for an owner `module:<id>` that has no entry in kn-protocol's
`generated/tree-operations.json` (`kn_routes::tree::TreeTable::route_scope`); a route with no
`tree` stays `403 ORG_NODE_NOT_ENFORCED` to a binding below the root.

- **`self` needs `actsFor: caller`** (`ROUTES`, constraint `treeNeedsActsFor`): every core call
  the module makes for the route uses the delegated token bound to the caller's assignment, so
  core enforces the reach. The module promises to serve its own stored data only for that caller
  at `Caller::node()`; the install consent lists each route opened below the root, and opening
  one (or moving it from `self` to `reach`) is a widening.
- **`reach` only for an in-tree module** whose owner is in `tree-state.json`'s
  `enforcingOwners`; a fetched version is `ROUTES` with `treeReachNotEnforced`.
- **Call claims carry the binding**: `caller.nid` and `caller.aid` on every route and port call
  (and a root run's module task), never on a delivery or a job. Core decides nothing from the
  module's copy: `POST /internal/modules/record-access` reads the assertion core signed.
- **Module work stays at the root**: jobs, deliveries, ports, `module-actions` and
  `module-action-calls` act as the install principal (a root assignment); a module task in a
  flow run below the root fails the run with `Flow.ModuleTaskAtNode` before any call (R20).
- **Events name a node**: `event-delivery.v1`'s `event.orgNodeId`; a module publishes at the
  node `POST /api/module-events` names in `relationships.orgNode`, else the root (R48).

## The route proxy (kn-dev spec p4/06 C13–C21)

`kn_core::module_routes` is core's route `/{slug}/modules/{moduleId}{rest}` (**security path**).
The edge matched the request, checked the credential and the route's permission, and forwarded it
with its `Kn-Assertion`. Core checks again from the database at the moment of the call: the edge's
document may lag a disable by its reload, and disable is the kill switch.

**The checks** (`ModuleRoutes::admit`), in this order; nothing is called before the last passes:

1. The assertion verifies (the record gate). A delegated assertion is `403 FORBIDDEN`. An `amr`
   `service` assertion whose `sub` is the principal of one of the tenant's installs is
   `403 FORBIDDEN`, read in (4)'s transaction (`installs::store::by_principal`): a module never
   calls another module's routes with its principal token. A connected app's principal (also
   `service`, kn-dev spec p5/08) passes and is checked like any caller in (5) (kn-dev spec p6/02
   C6; DB tests `modules_it::route_calls::{an_install_principal_is_refused,
   an_app_principal_is_checked_for_the_permission}`).
2. A rest holding `%2F` or `%5C` (either case) is `400 INVALID_PATH`.
3. The replica's and the tenant's in-flight caps (`503 MODULE_BUSY`, `Retry-After: 1`), held to the
   call's end.
4. One read transaction: `routes::served_of` (the `active` install) and `kn_routes::module::find`
   (the route for the rest and the method). Anything missing is `404 NOT_FOUND`.
5. A `required` route: the caller is `ACTIVE` (`401`) and holds `API_ACCESS` and the route's
   permission (`403`). A `public` route takes the tenant's public cap too.
6. A request `Content-Encoding` other than `identity` is `415 CONTENT_ENCODING_UNSUPPORTED`.
7. The body: a declared `Content-Length` over the cap (the smaller of the route's `maxBodyBytes`
   and `modules.routes.max-body-bytes`) is `413` before a byte is read; the cap's bytes are
   reserved from `modules.routes.max-buffered-bytes` (`503`); the read runs under the route's
   `timeoutMs` (`408 REQUEST_TIMEOUT`).
8. Slice p4/04's call admission (`core_modules::admission::admit`, read in step 4's transaction):
   an open breaker is `503 MODULE_UNAVAILABLE` with `Retry-After`. The call's outcome then counts
   for the breaker (`health::Monitor::record`, `module_routes::count_of`): no usable answer, the
   deadline or a `5xx` is a failure; a `4xx` is the caller's and counts for nothing.

**The call** (`core_modules::call::RouteCall`, `CallClient::send_route` / `upgrade_route`). The URL
is `{baseUrl}/routes{rest}` and the raw query, byte for byte; the body is the request's bytes. A
`required` route forwards only `Accept`, `Accept-Language`, `If-Match` and `Last-Event-ID` (plus
`Content-Type` and `Idempotency-Key`, which the call client signs); a `public` route forwards
every end-to-end header but the denylist of `module_routes::headers`. The assertion carries
`route: {key, url}` (`url` is `{platform.public-base-url}` and the request target), `caller` on a
`required` route, and `route.client` (the assertion's `cip`, never `X-Forwarded-For`) on a
`public` one. `http` and `sse` calls carry the principal token; a socket's handshake carries none.
M14 (a `route` claim exactly on a `/routes` path) is checked before anything is signed.

**The answer** (`core_modules::route_answer::head`). `2xx` and `4xx` pass. A `401` on a `required`
route is `502 MODULE_CALL_REFUSED`; a `5xx` is `502 MODULE_ERROR` (`meta.status`); a `1xx` or
`3xx`, a media type outside `modules.routes.response-media-types`, a `Content-Encoding`, or a body
over `modules.routes.max-response-bytes` is `502 MODULE_RESPONSE_INVALID` (`meta.reason`). Only
`Content-Type`, `Content-Length`, `Content-Disposition`, `Content-Language` and `Retry-After`
reach the caller, and every type but JSON, plain text, an event stream and images is sent as
`Content-Disposition: attachment` (the module's `filename` kept). The body streams as it arrives;
past its cap or the route's deadline the response is aborted, never completed. A call that
cannot be made is `502 MODULE_UNREACHABLE` (`meta.reason`: `CONNECT`, `TLS`, `BLOCKED`, `RESET`),
a late status line `504 MODULE_TIMEOUT`. No answer names the module's address.

**Downloads** (kn-dev spec p4/16, `responseMode: stream`). A `GET`-only `http` route may declare
`responseMode: stream`; its derived route has `timeouts.idleMs` (the only `http` route that does,
which is how core reads the mode: `core_modules::routes::streams_answer`, so a platform module's
`edge_route` row carries it too). Its `2xx` passes through unbuffered (`module_routes::download_of`;
a platform module's call through `NativeClient::send_streaming`). Before the status line the
answer rules hold and the module's `Content-Length` must be there (`502 MODULE_RESPONSE_INVALID`
`CONTENT_LENGTH`) and at most `modules.routes.max-stream-bytes` (`TOO_LARGE`, `meta.limit`); no
byte has gone. `timeoutMs` bounds the head; after it the body is bounded by
`modules.routes.stream-idle-timeout-ms` between chunks, `modules.routes.stream-max-seconds` in all
and a byte counter against the `Content-Length`: a short body, an overrun, an idle gap or the
life limit aborts the response (no clean end), so the caller never gets a short file that looks
complete. The call holds its in-flight slots to its end. Any other status of a stream route is an
ordinary answer within `modules.routes.max-response-bytes`. A buffered answer is unchanged: a
`Content-Length` over `max-response-bytes` is `502 TOO_LARGE` (now with `meta.limit`) before
anything is sent, and an undeclared body that passes the cap after the status line is aborted,
never completed.

**Streams** (`module_routes::streams`). An `sse` route's `2xx` (`text/event-stream`, passed chunk
by chunk) and a `ws` route's socket need the access token's claims (`cexp`, `cjti`, which the edge
signs on those routes) and a slot of `modules.routes.max-streams` / `-per-tenant`. Each is
registered with its tenant, install, route and caller, and ends at the earliest of: the module
closing it; `modules.routes.stream-idle-timeout-ms` of silence; `modules.routes.stream-max-seconds`;
the token's expiry or its revocation marker (core's realtime revocation view, swept every
250 ms); the stream check failing; shutdown. The check (`Streams::on_config`, registered after
every other `ConfigChanged` handler; `kn.inval.principal.<userId>`; a `reloaded` delivery) reads
the install and the route again (still `active`, served unchanged) and the caller (`ACTIVE`,
`API_ACCESS`, the route's permission); a tenant that is no longer routable ends all its streams.
A check that cannot run is retried, and a stream unchecked for 2 s ends.

**Sockets** (`module_routes::socket`). Core opens the module's socket first (kn-egress `upgrade`,
the handshake signed, no extension offered, the caller's subprotocol entries offered) and checks
the `101` as RFC 6455 §4.1 has a client do: a wrong `Sec-WebSocket-Accept`, an unoffered
subprotocol or any extension is `502 MODULE_RESPONSE_INVALID` (`HANDSHAKE`). Any other module
answer is an ordinary one. Then it relays messages both ways; a message over
`modules.routes.ws-max-message-bytes` closes both legs with `1009`. Close codes: either side's
close is passed on; `4001` to the caller at the token's expiry, its revocation or a failed caller
check; `1001` when the install or route check fails, at the idle or life limit; `1012` at shutdown.

Metrics: `kn_module_route_calls_total{outcome,kind,auth}`,
`kn_module_route_call_duration_seconds{kind}`, `kn_module_route_streams_open{kind}`; no tenant,
module or route label. The span `module route call` records `kind`, `auth` and `status` only.

## Redirect answers, the shell base and settings on a route call (kn-dev spec p4/12 C19, C33, C34)

**A redirect answer.** A `required`, `POST`-only route of `module-routes.json` may declare
`answer: {kind: "redirect", hosts: […]}` (`kn_routes::module::check` refuses it anywhere else:
`422 INVALID_PACKAGE`, `ROUTES`, `/routes/<n>/answer`). The derived edge route does not carry it:
the routes contributor stores it beside the route in `tenant_module_route.answer`, and
`routes::served_of` hands the proxy its hosts. For such a route the proxy
(`module_routes::redirect_of`) reads every module `2xx` itself, at most 16 KiB, and
`route_answer::redirect_document` checks it: a JSON:API document whose `data.attributes.url` is an
absolute `https` URL with no userinfo, the default port and a host among the declared ones. Core
then answers `200` with a document it writes: `data.type` and `data.id` copied, the URL
re-serialized from its parsed form, nothing else. Anything else is `502 MODULE_ANSWER_REFUSED`
with `meta.route` the route's key, and the module's URL is never shown. Any other status passes
as on every route. The plan lists the answer under the route's capability; a new redirect answer
or an added host widens at `/routes/<n>/answer`.

**The route claim** (`module_routes::route_claim`) also signs:

- `ui`: the tenant's shell base, `platform.ui-base-url` (else `platform.public-base-url`) joined
  with `/{slug}`, no trailing slash. A module builds return URLs from it, never from its caller.
- `settings`: the install's resolved settings (`routes::settings_of`, the defaults of the installed
  version's `module-settings.json` overlaid by the install's values), present exactly when the
  version declares settings. They are read with the install in the call's `TenantTx`. The claims
  are one request header, so resolved settings past 8 KiB are never signed: the call answers
  `503 MODULE_SIGNING_UNAVAILABLE`.

**`moduleRoutes` in the UI manifest.** `GET /api/ui/manifest` has the attribute `moduleRoutes`
(`core_api::ui_manifest::module_routes`): the `required` routes of the tenant's `active` installs
whose permission the caller holds, by module then key, each `{module, key, path, methods}` and
`answer` when declared. `path` is the file's path, below `/{slug}/modules/{module}`. No `public`
route and no route of an install that is not `active` is listed. It is computed with the manifest
on each read and is under its `version` stamp; the install's `manifest.changed` event (spec p4/08
C8) tells an open shell to read it again.

**A collection only its module writes** (C32). A collection a module's package creates may set
`writableBy: module`; see [authorization](authorization.md#collections-only-their-module-writes-kn-dev-spec-p412-c32).

## Acting routes and delegated tokens (kn-dev spec p5/01)

**Declaring.** A `required` `http` or `sse` route may declare `actsFor: "caller"`
(`kn_routes::module::check` refuses it on a `public` or `ws` route). A manifest may also declare
`permissions.delegated`, the same shape as `permissions`: what the module may use **for a caller**,
never what its principal holds. The plan checks a delegated system permission against the
catalog's `delegationGrantable` instead of `serviceGrantable` (`PERMISSION_NOT_GRANTABLE`,
`meta.reason: "delegated"`; `installs::grants::check_delegated`), keeps the system-collection
write rule and the consenting admin's bound, and warns `DELEGATED_UNUSED` when a version declares
delegated grants and no acting route. `consent.delegated` lists the grants, an acting route's
capability says `actsFor` with its disclosure (`contributors::routes::ACTS_FOR_DISCLOSURE`), and
the plan digest adds `delegatedGrantsDigest` (only when the version declares delegated grants or
has an acting route, so other plans keep their digests). Adding `actsFor` or a delegated grant
widens consent (`plan::route_widening`, `plan::grant_widening`).

**Every user collection** (kn-dev spec p5/14 C5). Only `permissions.delegated` may also declare
`userCollections: {actions}` (1–4 distinct record actions): those actions on every collection
that is not a system collection, now and later. `consent.delegated.userCollections` lists it as
`{kind: "userCollections", actions, dataWide: true, disclosure}`
(`installs::grants::USER_COLLECTIONS_DISCLOSURE`). The consenting admin must hold a catalog
permission whose `dataActions` has each action (`CONSENT_EXCEEDS_CALLER` at
`/permissions/delegated/userCollections/actions`, `meta.grant` `{userCollections: <action>}`); the
field bounds do not apply. Adding it or an action widens (`plan::user_collections_widening`). The
stored `delegatedGrants` carry it as `userCollections`, and `set_delegated_grants` writes it to the
delegation profile's `delegatedUserCollections`, which the bundle compiles (docs/authorization.md
→ Delegated requests).

**The delegation profile.** An install with delegated grants gets a second service profile,
`module-<install>-delegated` (`profiles.delegation = true`, migration
`0092_delegated_tokens.sql`), written by `principals::set_delegated_grants` as
`PlatformWriter::MODULE_HOST`. No user ever holds it: the trigger
`kn_delegation_profile_unheld` on `platform_user` and the `users` validator refuse it. Its id is
`tenant_module.delegation_profile_id`, and the internal principal read answers it as
`delegationProfileId` (with `tenantModuleId`) for the install's `SERVICE` user, so the edge and
core decide the second side from it.

**A call.** For an acting route, `ModuleRoutes::admit` takes the caller's credential from the
assertion: an `oidc` access token (`Source::AccessToken`, its `cjti`) or, on an acting route only,
a PAT (`Source::Pat`, its `cpid`, which must be the caller's live token). A source whose marker
is revoked drops its cached tokens and answers `401`. `TokenClient::delegated` then gets a
delegated token from kn-identity's `POST /internal/oauth2/token` (a `kn-delegation-grant+jwt`
signed by the `principal-grant` ring), cached per replica by `(install, caller, source)`. A cached
token is reused only while it has more than half its lifetime left and more than the route's
timeout. The cache holds at most `modules.delegated-token.cache-entries` entries (100 to 100000,
default 10000; least recently used goes first). Entries drop on either user's
`kn.inval.principal`, on the source's marker and on the install's change. The route call
(`call::RouteCall` with a `Delegation`) carries the delegated token as `Kn-Access-Token` in
place of the principal token, and the claim's `route.actsFor`. A failed mint answers
`503 MODULE_TOKEN_UNAVAILABLE`, and nothing is sent. An `sse` stream opened with a PAT ends on its
`pid.` marker (`streams::Admitted.marker`). Metric: `kn.module.delegated_tokens{outcome}`
(`cached`, `minted`, `failed`).

**What a delegated token reaches** is the caller's grants intersected with the delegation
profile's, decided at the edge and in core; see [authorization](authorization.md).

### The install principal's token on a `principal` route (kn-dev spec p5/01 C22–C28)

**Declaring.** An acting `required` `http` route whose permission is not `API_ACCESS` and that
has no `oauthResource` may declare `principal: true` (`kn_routes::module::check`). Core stores it
as `tenant_module_route.principal` (migration `0200`; `routes::replace`, `ServedRoute.principal`).
The plan's route capability says `principal` with `contributors::routes::PRINCIPAL_DISCLOSURE`;
gaining it widens (`plan::route_widening`). The warnings `PRINCIPAL_UNUSED` (no `permissions`)
and `PRINCIPAL_PLATFORM_REACH` (with `tree: self`, a grant on a collection the package does not
own) are `installs::grants::{principal_unused, principal_platform_reach}`.

**A call.** `module_routes::call_of` sets `Delegation.principal` from the route row read for this
call, on an `http` call only. `call::sign` then takes `TokenClient::delegated_pair(who, route)`:
the delegated and the acting principal token share one cache entry, each call checks only the
halves it sends, and the principal half is minted (a principal grant with `acting`, `max_exp` the
entry's delegated expiry) under the entry's single flight. A principal token whose `max_exp` does
not outlive the route's timeout is never sent (`token::outlives_route`); a failure is
`503 MODULE_TOKEN_UNAVAILABLE` and nothing is sent. The call carries `Kn-Principal-Token` (a
reserved, sensitive header) bound by the assertion's `pth`. `call::Sent` keeps the tokens the call
carried: `ModuleRoutes::principal_answer` logs the caller, the route and the token's `jti`
(`call::Sent.principal_jti`), and refuses an answer whose headers or buffered body hold either
token (`502 MODULE_ANSWER_REFUSED`, `kn.module.route.reflected_tokens`, the `security` line
`module_answer.token_reflected`). Metric: `kn.module.acting_principal_tokens{outcome}` (`cached`,
`minted`, `failed`). Tests: `modules_it::route_calls::*principal*`, `core_modules::call::tests`,
`core_modules::token::tests`.

### Delegated reads of another module's route (kn-dev spec p8/06 R7, p8/05 C9)

Craig's decision, 2026-12-08. A delegated token (`amr` `delegated`, `act` = the calling install's
principal) reaches a module route only when all of these hold; anything else is `403 FORBIDDEN`
(a missing route too, so a delegated caller cannot probe which routes exist):

- **The route opts in.** It declares `delegatedCallers: true` (`kn_routes::module::check`: a
  `required`, non-acting route whose methods include `GET`). The flag travels in the derived
  route's JSON (`edge-route.v1` `delegatedCallers`), like `oauthResource`; no column.
- **`GET` only.** The edge (`kn-edge-core` pipeline, refusal `delegated-module-route`) and core
  (`ModuleRoutes::admit`) admit a delegated token on that route's `GET` and nothing else.
- **The calling install consented.** The install whose principal is `act` is `active` and its
  manifest declares `permissions.delegated.moduleRoutes: [{module, routes: [routeId…]}]`, stored in
  its grants (`installs::grants::Grants.module_routes`, `allows_module_route`); adding an entry
  widens (`plan::module_routes_widening`). Core reads the consent at
  the moment of the call (`module_routes::consented_route`).
- **Both sides hold the route's permission.** Step (5) decides it through the delegated
  principal (`delegated::holds`), so the permission must also be in the calling install's
  `delegated.system` (p8/06 Q5) and held by the user.

**The token is never forwarded.** The route call carries the target install's own principal
token, as for any other caller, and core signs `caller.via = {type: "module", userId: <act>}`
into the module-call assertion (kn-jose `CallerVia`). A target that asks
`POST /internal/modules/record-access` with that assertion gets the two-sided answer (the user's
grants intersected with the calling install's delegation profile, `record_tools::
principal_record_access(..., via, ...)`), and audits `Actor::user_via`. DB tests:
`modules_it::route_calls::{delegated_get_on_delegated_callers_carries_via_not_the_token,
delegated_post_on_delegated_callers_is_403, delegated_without_consent_is_403}`,
`authz_it::record_access::module_record_access_is_two_sided`,
`authz_it::delegated::a_module_route_refuses_a_delegated_caller`.

### OAuth resources (kn-dev spec p8/07)

**Declaring.** An acting route whose path holds no `*` or `**` may declare `oauthResource: true`
(`kn_routes::module::check`). Its consent capability says `oauthResource: true` and its disclosure
adds `contributors::routes::OAUTH_RESOURCE_DISCLOSURE` (people can connect agents by signing in
with OAuth, and anyone can see that the workspace offers it). A route that gains the flag widens
(`plan::route_widening`: `before.oauthResource` null, `after.oauthResource` true). The flag is
stored with the derived route in `tenant_module_route.definition`, so the tenant document's
`moduleRoutes` carries it (`edge-route.v1` `oauthResource`, serialized only when `true`). Such a
route may also declare a `title` (kn-dev spec p8/41 R27; 1 to 80 characters), stored in
`tenant_module_route.title` (migration `0445`; `routes::replace`, `ServedRoute.title`) and never sent
to the edge. A changed title widens nothing: it grants nothing.

**The resource URI** of such a route is `{platform.public-base-url}/{slug}/modules/{moduleId}{route
path}` (`kn_routes::module::route_resource_uri`, the one builder the edge, core and kn-identity
share; an inbound value loses one trailing `/`, `normalize_resource`, and is then compared as a
string).

**A call with a resource token.** The edge admits an `app` token whose `aud` is exactly that URI
on that route only and signs the URI as the assertion's `rsrc`. On an acting route
`ModuleRoutes::admit` takes an `amr` `app` caller only when its credential is an access token
(`cjti`), its `rsrc` equals the URI built from core's own route row, and that row carries
`oauthResource: true`, read at the moment of the call; any other `app` caller is
`403 FORBIDDEN`. The source is then `Source::AccessToken` as for an `oidc` token (same cache key,
marker and `min_lifetime`), and the delegation grant request carries the URI as
`claims.resource` (kn-protocol `delegation-grant.v1`; `token::DelegatedFor.resource`), which
kn-identity checks. **Core's own `401`** on a resource route (a revoked source, a source too
short-lived to mint, no credential claims) carries `WWW-Authenticate: Bearer
resource_metadata="{base}/.well-known/oauth-protected-resource/{slug}/modules/{moduleId}{route
path}", error="invalid_token"` (`module_routes::metadata_url`); kn-edge serves that metadata
document itself (route `edge.oauth-protected-resource`).

**kn-identity's read.** `GET /internal/oauth-resources/{tenantId}?resource=<uri>[&caller=<userId>]`
(`crate::oauth_resources`, kn-protocol `openapi/internal/modules.yaml`,
`schemas/internal/oauth-resource.v1`; behind `KN_INTERNAL_TOKEN`, `no-store`) answers the resource
route the URI names (`core_modules::routes::oauth_resource`: an `active` install's served route
with the flag) as `{resource, moduleId, installId, principalId, title, permission, callerHolds}`,
one `TenantTx`, nothing written. `title` is the installed version's name, then `: ` and the route's
own `title` when it has one (`routes::resource_title`: the module's name always comes first and is
the part that is cut, at 200 characters); `callerHolds` (with
`caller`) is whether that `ACTIVE` user holds `API_ACCESS` and the route's permission, else
`null`. A disabled install, an unflagged route, a URI written otherwise, an unknown tenant or
caller is `404`; a malformed tenant or query `400`; no body but on the `200`. kn-identity reads it
at authorize, at every refresh and when it checks a delegation source. DB tests:
`modules_it::route_calls::{an_app_source_*, rsrc_of_another_route_is_403,
the_grant_request_carries_the_resource}`, `internal_it::oauth_resources`.

## Module events (kn-dev spec p4/05)

A module subscribes to events in its manifest's `subscriptions` (`key`, `eventTypes`, optional
`collections`, `timeoutMs`) and publishes its own `event-types` entries. Neither reaches NATS:
core delivers, and core publishes.

**Subscriptions** (`core_modules::contributors::subscriptions`, C3–C5). An apply writes the
install's `tenant_module_subscription` rows (one per key, event type and collection) and the
consent lists them. A record subscription names collections the install's grants read. The
install's `deliveries_from` is set on install and on every enable: an older event is never sent
(C8). A package's own `records/event-types.json` rows carry `owner: module:<id>`
(`contributors::event_types`, C20); an entry a flow's trigger names blocks its removal
(`EVENT_TYPE_IN_USE`, C24).

**The fan-out** (`kn_core::module_fanout`, C6, C7). Two durables, `kn-core-module-records` on
`KELTA_RECORDS` and `kn-core-module-events` on `KELTA_EVENTS` (critical tasks `module record events`
and `module catalog events`), read each event once per process group. For every active
install with a matching row, except the install whose principal made the event, they publish one
message to `KN_MODULE_DELIVERIES` (a work-queue stream) on
`kn.module.delivery.<tenantId>.<installId>.<key>`, with `Kn-Delivery-Id` and `Nats-Msg-Id` the
delivery id: a v5 UUID of the event id, the install and the key, so a redelivered event is the
same delivery. The event is acked only once every copy is published.

**The install's consumer** (`kn_core::module_deliveries`, C10, C11). The supervisor (critical task
`module deliveries`) keeps one durable `kn-module-<installId>` per install with subscriptions,
filtered to its subject. It changes them only in a `ConfigChanged` handler on `tenant-modules`
(rule 3): an install creates it, an uninstall deletes it and purges the subject, and a settings
change (`modules.events.max-in-flight`, `modules.events.backoff-seconds`) updates every durable in
place. Startup (`module delivery consumers`) removes the durables of installs that no longer
exist. Each replica runs every durable, so two replicas share one queue per install.

The handler (`DeliveryHandler`, then `core_modules::deliveries::Deliveries`) admits the delivery
(the install is active, the breaker allows it, the event is not older than `deliveries_from`; a
replay compares `Kn-Replayed-At` instead), reads a record event's record as the install's principal
reads it now (`record_tools::principal_projection`: hidden fields left out, an unreadable record
dropped as `not_readable`), and sends `POST {baseUrl}/events/{key}` (kn-protocol
`event-delivery.v1`) with `Idempotency-Key` the delivery id, `attempt`, and the subscription's
deadline. No caller claim is sent.

**What an answer means** (`deliveries::verdict`, C13). A `2xx` acks. `408`, `425`, `429`, a `5xx`,
the deadline, a transport or TLS failure, no principal token and a degraded breaker are retried
after the delay for the attempt's number from `modules.events.backoff-seconds` (a degraded install
waits until the breaker's `retryAt`, and is not called meanwhile). Any other status and a blocked
destination dead-letter at once. After the last attempt (the list's length plus one) the delivery
is dead-lettered. Only the deadline, a transport failure and a `5xx` count against the breaker.
Each delivery is counted in `kn.module.deliveries{outcome}` and timed in
`kn.module.delivery.duration`.

**Dead letters** (`core_modules::dead`, C16–C19). A dead-lettered delivery is an
`event_dead_letter` row with `tenant_module_id`, `subscription`, `event_type` and `last_error` a
code (`MODULE_STATUS_400`, `TIMEOUT`, …), never the module's text. Admins read them through the
read-only collection `tenant-module-dead-letters` (`VIEW_SETUP`, `filter[tenantModule]`), and the
install's `deadLetters` counts them. `POST /api/tenant-module-dead-letter-replays` and `DELETE
/api/tenant-module-dead-letters/{id}` (`MANAGE_MODULES`; `core_modules::dead_api`) and `kn events
dead replay|discard` share `dead::replay` and `dead::discard`. A replay is an outbox row in the
transaction that deletes the row: the stored body on the stored subject, `Kn-Delivery-Id` kept,
`Kn-Replayed-At` set and a new `Nats-Msg-Id`, so it reaches that install alone at attempt 1 with the
same `Idempotency-Key`. A replay for an install that is not `active` is `409 MODULE_NOT_ACTIVE` and
keeps the row. Each is audited (`tenant-module.dead-letter-replayed`, `-discarded`).

**Publishing** (`core_modules::publish`, C22, C23). `POST /api/module-events` as the install's
principal. The checks run in order: a `SERVICE` principal of an install (`403 FORBIDDEN`); the
install `active` (`409 MODULE_NOT_ACTIVE`); `eventType` an entry the module owns (`403
EVENT_TYPE_NOT_OWNED`, also for an unknown name); the body: `data.id` a UUID (`400 format`),
`occurredAt` at most 5 minutes ahead (`400 maxValue`), the `run` relationship's id a UUID (`400
reference`), the payload at most `modules.events.max-payload-bytes`, and at most a set
`events.max-payload-bytes` (`400 maxBytes`), and inside
the entry's `inputSchema` (`422 EVENT_PAYLOAD_INVALID`, `meta.constraint`); the named run one of
the tenant's (`400 reference`); the install's rate, `modules.events.publish-max-per-minute`
(`tenant_module_budget.events_published`, `429` with `Retry-After`). Then one `TenantTx` enqueues
the envelope on core's outbox for `kelta.event.<tenantId>.<eventType>`: `eventId` the given id or
a new UUIDv7 (also the `Nats-Msg-Id`), `userId` the principal, `correlationId` the named run's
root run id or the request's id, `timestamp` `occurredAt` or now. The answer is `201` with no
`Location`. A repeat with the same id is the same message, which the stream's duplicate window
drops.

## Ports and the broker (kn-dev spec p4/07)

A module **provides** a port in its manifest (`provides`: the port, its version and its
operations, each with a `runtime` and an optional `timeoutMs`) and **requires** one in
`requires`. A port is named in its provider's namespace (`<module id>.<name>`), so a tenant has at
most one provider of a port: the tenant's install of that module, or, for a namespace starting
`kn-`, the distribution version of that module (C4, C10). Nothing registers a provider: the broker
(`core_modules::ports`) reads it per call, so a disable or an upgrade on one replica holds for the
next call on every replica (rule 3 without a registry).

**The public route** `POST /{slug}/api/port-calls` (route `core.port-calls`, `ports::add`, C8)
runs as an install's principal. The checks run in order, and none calls anything: the caller is
the `SERVICE` principal of an install (`403 FORBIDDEN`); the install is `active` (`409
MODULE_NOT_ACTIVE`); the body (`port`, `op`, `input` an object, optional `idempotencyKey` and
`timeoutMs` 100–30000; `400` at the member's pointer, `input` over `modules.ports.max-payload-bytes`
is `400 maxBytes`); the port is in the `requires` of the install's **last apply** (the consent
the admin gave, stored as `tenant_module_apply.requires`, never the manifest alone: `403
PORT_NOT_DECLARED`); the install's rate, `modules.ports.max-calls-per-minute`
(`tenant_module_budget.port_calls`, `429 RATE_LIMIT_EXCEEDED` with `Retry-After`). Then the
provider is found (`ports::find`, one short `TenantTx` for an install's provider or one platform
read for a distribution provider) and called. The answer is `201` of type `port-calls` with
`Cache-Control: no-store` and no `Location`: `id` the `callId`, `port`, `op`, `version`,
`provider`, `outcome` (`output` or `error`), `output`, `error` and `durationMs`.

**The provider** (`ports::choose`, C10). `503 PORT_PROVIDER_UNAVAILABLE` with `meta.reason`:
`no-provider` (no install of the namespace's module, its version does not provide the port at the
caller's version, or the seed's distribution version is missing or withdrawn), `not-active`,
`degraded` (the breaker is open; `Retry-After` from `retry_at`), `not-deployed` (a native
provider without an address in this process, or an `http` operation of a distribution module,
which has no install to call) and `unreachable`. An operation the provider does not offer is `422 PORT_OPERATION_UNKNOWN`
(`meta.op`). The tenant's provider is never searched in another tenant.

**Where a provider is found** is where its module came from, never its name (kn-dev spec p4/13
C8): a module the seed holds or ever held (any `distribution` version, withdrawn or not) is served
by its non-withdrawn distribution version alone and never by an install, so one whose versions are
all withdrawn serves nothing; any other module is served by the tenant's install. A registered
module may therefore carry a `kn-` id (kn-billing's `kn-billing.entitlements`). The install plan's
`requires` check agrees: an install of a seeded id provides no port there. The registry refuses
to register such an id: `422 MODULE_ID_RESERVED` (`meta.id`, `meta.pointer` `/id`), checked in the
registration's transaction against every distribution version (`store::platform::seeded`).

**The dispatch seam.** `ports::Provider` holds a `ports::Transport`: `Http(InstallCall)` for an
install's operation, `Native { module_id }` for a native one. `ports::dispatch` sends `Http` with
the module call client (`call::CallClient`, `CallKind::Provides`) and `Native` as a native call
(below) to `POST {native address}/ports/{port}/{op}`, with the same body, `Idempotency-Key` and
`caller` claim, and no access token.

**The system route** `POST /internal/port-calls` (`kn_core::internal`, C9): a system module's
port call (kn-identity's mail). `KN_INTERNAL_TOKEN` opens it and names no one; the caller and the
tenant come from the `Kn-System-Call` header, a `kn-system-call+jwt` signed with kn-identity's
access-token ring (`kn_jose::system_call`: `iss` the issuer base, `aud`
`kn-internal://kn-core/internal/port-calls`, `sub`, `tenant_id`, `body_sha256`, a single-use
`jti`, at most 60 s). Core reads kn-identity's JWKS from `GET {identity internal}/internal/jwks`
with the token (5 s, 64 KiB, again on an unknown `kid` at most every 10 s, one read at a time) and
keeps each `jti` until it expires (a map per process). Checks in order: the token, the system call
(each `401` with no body; `503` while the keys cannot be read), the body (a plain object of the
public route's members; `module` or `tenantId` is `400`), `sub` a `system`-tier distribution
module whose manifest `requires` the port (`403 PORT_NOT_DECLARED`), `tenant_id` an `ACTIVE`
tenant (`404 TENANT_NOT_FOUND`), then the provider as above with the caller `{sub: <module id>,
user_type: "SYSTEM", source: "port"}`. The answer is `200` with the result as a plain object,
`no-store`. No rate limit.

**What the provider gets** (C7). `POST {baseUrl}/ports/{port}/{op}` signed with the `module-call`
ring, `Kn-Access-Token` the **provider install's own** principal token (never the caller's),
`Idempotency-Key` the `callId`, `traceparent` when the request had a valid one, and the assertion's
`caller` claim `{sub: <caller principal>, user_type: "SERVICE", source: "port"}` (kn-jose
`SOURCE_PORT`). The body is `port-call.v1`: `callId`, `port`, `version` (the caller's required
version), `op`, `input` (the caller's bytes, verbatim), `caller` (`{module, tier, tenantModule}`)
and `timeoutMs`.

**Idempotency** (C11). With `idempotencyKey`, `callId` is the UUIDv5
(`5fe5ef97-380a-4c88-8200-b3f11752057a`) of the tenant id, the caller (`tenant-module:<id>` or
`module:<id>`), the port, the operation and the key, each followed by a newline (`ports::call_id`;
kn-protocol `port-call-vectors.json`). Without it, a new UUIDv7. Core never retries a port call.

**The answer** (`ports::answer`, C12). A `200` of exactly `{"output": {…}}` or `{"error": {"name",
"cause"?}}` within the payload cap is the outcome. The deadline (the least of the operation's
`timeoutMs`, default 10 s, and the caller's) is `504 PORT_TIMEOUT`, enforced by `kn_egress::Limits`
and an outer timer; a connection, TLS or blocked failure, no principal token, and the provider's
`502`, `503` or `504` are `503 PORT_PROVIDER_UNAVAILABLE` `unreachable`; any other status is `502
PORT_ANSWER_INVALID` with `meta.status`, and a body of neither shape or over the cap is `502` with
`meta.reason` `shape` or `too-large`. The breaker counts the call as spec p4/04 C29 says.

**Settings** (C13; platform scope, guard settings): `modules.ports.max-calls-per-minute` (1–60000,
default 600) and `modules.ports.max-payload-bytes` (1024–4194304, default 262144; the input and the
answer each). The route's edge limits allow the largest payload and the longest deadline
(`maxBodyBytes` 4259840, `readMs` 35000).

**Bodies are never logged.** `input` and `output` are `ports::Sensitive<Bytes>` from parse to send
(no `Debug`, `Display` or `Serialize`), and `call::Body`'s `Debug` prints only its length. Each call
and each refusal is counted in `kn.module.port_calls{caller_kind, outcome}` and timed in
`kn.module.call.duration{kind="port"}`; a refusal logs its code and reason only.

## Native calls (kn-dev spec p4/07 C14–C18, C23)

A distribution module's capability with `runtime: native` (an action, a job, a port operation, or
a credential test of a type it owns) is a signed call at the module's **native address**,
`KN_NATIVE_MODULE_URLS` (bootstrap: `<module id>=<url>,…`, absolute `http(s)` without userinfo,
query or fragment, each id once; a bad value exits `78`; `core_modules::native::NativeAddresses`).
`kn serve` hands core one loopback entry per native module it composes. The startup task `module
registry seed` warns once about an address whose module no distribution version declares a native
capability for.

- **The call** (`native::NativeClient`): not through `kn-egress` (the address is the operator's),
  no redirect, no proxy, `modules.calls.connect-timeout-ms`, the call's deadline and the call
  kind's cap. Signed with the `module-call` ring: `aud` the native base `kn-native://<id>`, `htu`
  the native base followed by the path below the address and the query, `sub` the module id, no
  `Kn-Access-Token` and no `ath`. The one platform-scope call is a `platform` credential type's
  `POST /credential-tests/{type}`: no `tenant_id` or `tenant_slug`, `scope: "platform"`.
- **Admission** (`native::admit`, C17): a non-withdrawn distribution version declares the
  capability natively, this process has the address, and the tenant is `ACTIVE`. Else the action
  raises `Module.Unavailable` (`not deployed`), the job run is transient `MODULE_UNAVAILABLE`, the
  port call is `503 PORT_PROVIDER_UNAVAILABLE` (`not-deployed`) and the credential test `503`.
  A module with a distribution version runs only natively, never through an install. No breaker,
  no install, no health probe; a native call carries `settings: {}`. A native action cannot be
  `async` (no install holds its task).
- **Its keys** (C18): `GET /internal/modules/module-call-jwks` (`module_signing`, behind
  `KN_INTERNAL_TOKEN`, `no-store`) answers the `module-call` ring's `next`, `current` and
  `previous`: a split native module is not behind the edge that serves the public set.
- The registry is read per call (`native::distribution`, one labelled platform read): a seed on
  one replica holds for the next call on every replica.

## Native installs (kn-dev spec p5/14 C1, C2)

A distribution version whose tier is `tenant`, with no `baseUrl` and every capability
`runtime: native` (one with only routes counts: `core_modules::seed::installs_natively`,
`version_installs_natively`), is a **tenant-tier native version**. A tenant installs it like any
registry version (plan, consent, apply, enable, disable, upgrade, uninstall); its code is the
platform's, served at the module's native address. kn-mcp is the first one. No kn-core source names
it: the tests use the generic fixture `testing::tenant_native_module`.

- **Seed** (`core_modules::seed::route_problems`): such a version may hold `module-routes.json`
  with any route an install may (spec p4/06), except `ws` (`MODULE_ROUTE_NOT_ALLOWED`: a socket
  call carries no token, which an installed native call must). Its routes are written per install
  at apply, never as platform `edge_route` rows. A withdrawn version keeps serving the installs
  on it; a newer one reaches an install only by an upgrade.
- **Install**: no lifecycle notice, no health probe, no breaker; the install is `active` at apply.
  `InstallCall::is_native` skips the consented-base-URL check (there is none) and
  `ModuleRoutes::counted` records nothing for the breaker.
- **Package grants** (C7, any module package): `records/profile-system-permissions.json` may name
  only a non-`setupGrade` permission the same package's `records/permissions.json` declares
  (`MODULE_PERMISSION_NOT_ALLOWED` otherwise). The module host writes the rows
  (`plan::host_types`), so the built-in profiles' lock, which binds API callers, still holds for
  an admin, and an uninstall removes them.
- **Short-lived source** (C10): an acting call whose source token has less than the route's
  `min_lifetime` left (`Source::outlives`) is `401 UNAUTHORIZED` with
  `WWW-Authenticate: Bearer error="invalid_token"` before any mint.
- **Route call** (`kn_core::module_routes::send_route`): when the served install has no base URL
  and its version installs natively, core calls `{native address}/routes{rest}?{raw query}`
  through `CallClient::send_route_native` on `NativeClient`'s client (no kn-egress, no redirect,
  `modules.calls.connect-timeout-ms`), and reads the answer with kn-egress's `streamed_answer`,
  so the answer rules and the stream limits are an `http` install's. It is signed as an `http`
  install's route call with the base URL `kn-native://<id>`: `aud` that base, `htu` the base and
  the path and query, `sub` the **install id**, the tenant claims, the `route` claim, and
  `Kn-Access-Token` with `ath` (the principal token, or the caller's delegated token on an acting
  route). A module tells it from spec p4/07's native call by `sub` (`kn_jose::call::is_installed_native_call`).
- **Not deployed**: a version whose native address this process lacks answers
  `502 MODULE_UNREACHABLE` with `meta.reason: "NOT_DEPLOYED"`, and nothing is called.
- **`route.deadline`** (C18): every route call's claim carries the call's start plus the route's
  timeout in Unix epoch milliseconds (`module_routes::deadline_of`); the SDK bounds the module's
  platform calls by it.
- **Streams** count against `modules.routes.max-streams-per-tenant` like any `sse` route: an MCP
  `POST` holds one for the second or less its answer is open, so a tenant's cap bounds its
  concurrent MCP requests too.

## Direct action calls (kn-dev spec p5/16 C1–C7)

A module may mark an action `direct` (`manifest.v2` `actions[].direct`): a user who holds the
action's permission may then call it outside any flow. The flow engine is unchanged: a direct
action still runs from flows. Source: `core_modules::direct` (**security path**).

- **Manifest checks** (C1, `core_modules::manifest::direct_problems`, the SDK's `pack` and
  kn-protocol's `module-manifest.mjs`): a direct action declares a `permission` in the module's own
  namespace (`directNeedsPermission`, `directNeedsOwnPermission`) and is not `async`
  (`directNotAsync`), all `INVALID_MANIFEST` at `/actions/<n>/direct`. At fetch and seed
  (`manifest::direct_package_problems`) the permission must also be one the package's
  `records/permissions.json` declares. So no direct action is gated by `API_ACCESS` or a core
  permission.
- **Consent** (C1, C6): the action capability gains `direct: true` and the disclosure
  `contributors::actions::direct_disclosure`; a native direct action is listed too. Turning
  `direct` on or changing a direct action's permission widens (`plan::widened`); turning it off
  alone narrows. `permissions.delegated.directActions` is listed as
  `{kind: "directActions", dataWide: true, disclosure}`, widens (kind `system`, pointer
  `/permissions/delegated/directActions`) and is stored as the delegation profile's
  `delegatedDirectActions` (migration `0102`). Every delegated consent carries
  `consent.delegated.disclosure` (approvals).
- **`GET /{slug}/api/module-actions`** and **`…/{id}`** (C3, edge route `core.module-actions`):
  `direct::callable` reads, in one `TenantTx`, the tenant's `active` installs, their installed
  versions' direct actions and the `flow-tools` rows they own, and keeps the ones
  `AuthzState::may_call_direct` admits. Ordered by id; `filter[module]`; `page[size]` 100 by
  default, at most 200. An action the request may not call is absent and `404` by id. A service
  principal or connected app is `403`.
- **`POST /{slug}/api/module-action-calls`** (C4, edge route `core.module-action-calls`,
  `readMs` 125000, `maxBodyBytes` 4194304). Checks, in order: (1) a user (`direct::user`); (2) the
  rate (`direct::take_rate`): the action's module prefix names the install, then one call of the
  caller's budget (`installs::store::take_caller_budget`, table `tenant_module_caller_budget`,
  `modules.actions.max-direct-calls-per-minute`) and, once that passed, of the install's
  (`Budget::DirectCall`, `tenant_module_budget.direct_calls`,
  `modules.actions.max-direct-calls-per-minute-per-install`); (3) the body (`direct::parse`,
  `parameters` at most `modules.actions.max-response-bytes`); (4) the action is a direct action of
  the install that `may_call_direct` admits, with its row, else `404` at
  `/data/attributes/action`; (5) the install is `active`, else `409 MODULE_NOT_ACTIVE`; (6)
  `parameters` against the row's `inputSchema`; (7) the named `record` read as the caller
  (`core_api::records::get_with`), else `404` at `/data/relationships/record`; (8) admission.
- **The call** (C2, C4): `actions::direct_body` (`direct: true`, no run, `visitId` the call id),
  signed with `CallKind::Action` and the install's principal token; `caller` is
  `direct::caller_claim` (the user, `via` the acting install's principal on a delegated request).
  An `http` install goes through `CallClient::send`, a native install through
  `CallClient::send_native` at its native address. The deadline is the least of the action's and
  the body's `timeoutMs`, plus an outer timer. `direct::call_id` is the UUIDv5 (namespace
  `a72e0767-…`) of the install, the caller, the action and the `idempotencyKey`, else a UUIDv7.
- **The answer** (C5, `actions::direct_answer`): `201` `module-action-calls`, not stored,
  `Cache-Control: no-store`. `504 MODULE_TIMEOUT`, `503 MODULE_UNAVAILABLE` (`unreachable`,
  `module-status`, `degraded`, `not-deployed`) and `502 MODULE_RESPONSE_INVALID` (`meta.status` or
  `meta.reason`: `accepted`, `shape`, `output`, `error-name`, `too-large`). An `http` install's
  breaker counts the call; a native install has none. Every call that reached the module writes
  the audit event `module-action.called` (details `tenantModule`, `outcome`, `errorName`,
  `durationMs`; never the parameters or the output), and counts
  `kn.module.action_calls{caller="direct", outcome}` (`refused` for a refusal before the call).
- **Settings** (C7; platform scope, guard settings): `modules.actions.max-direct-calls-per-minute`
  (1–6000, default 60) and `modules.actions.max-direct-calls-per-minute-per-install` (1–60000,
  default 600).
- **A view's `module` invoke** (kn-dev spec p6/06 C15, core-authz `views::TenantCatalog`,
  `Catalog::adapter`): the view checker admits `adapter: "module"` with operation
  `<moduleId>.<key>` when it is a direct action of an install. The install row records its
  version's direct actions as tool keys, `tenant_module.direct_actions` (migration `0108`,
  `direct::tool_keys`: the same filter as a call's), written by the apply with the version; a
  registered version's manifest is a platform row, so the checker reads this column. One query
  on the caller's transaction, bound to the operations the definition names, needs the key in
  the install's `direct_actions` and the module's own `flow-tools` row of kind `module`
  (`owner = module:<moduleId>`). Anything else is `VIEW_ADAPTER_UNAVAILABLE` at
  `/actions/<id>/adapter` (a draft's warning, a publish's error). A caller without `VIEW_SETUP`
  (the read of installed manifests) learns no direct action: every well-formed key answers as
  found, as a flow name does without `MANAGE_WORKFLOWS` (spec p3/12 C13). The install row is
  written after the package's rows, so a package apply carries its version's direct actions
  (`PackageTree::direct_actions`, `ApplyContext::direct_actions`): an operation of the module
  being installed or upgraded is checked against them alone, never the old row. `service` stays
  refused. DB tests: `authz_it::module_installs::view_actions`.

## Module quotas (kn-dev spec p6/08 C16)

A module declares a metered platform limit in its manifest's `quotas[]` (at most 10: `key`,
`period` `day` or `month`, `default` an integer or `null` for no limit, `title`, `description`).
Only a version the platform operator registers (`POST /{slug}/api/admin/module-versions`) may
declare one: a tenant admin's fetch or a seeded version is `422 INVALID_MANIFEST` at `/quotas`,
constraint `quotasNeedRegistry` (`core_modules::manifest`, kn-protocol `module-manifest.mjs`).

- **Derived definitions.** The registration upserts, in its `PlatformTx`, one platform setting
  definition per entry (`core_modules::quotas::derive`): key `<moduleId>.quota.<key>`, owner
  `module:<moduleId>`, category `quota`, `quota` `{counter: period, period}`, schema
  `{"type": ["integer", "null"], "minimum": 0}`, the declared default, scopes platform, tier and
  tenant, `protected`, `exposure: admin`. Each changed row enqueues a `ConfigChanged` of
  `setting-definitions`, which `Settings` and `Quotas` apply on every pod (rule 3). A later
  registration moves the default; a row whose key another owner holds is `409 CONFLICT`
  (`meta.setting`). The derived definition passes the settings' own checks first
  (`quotas::problems`), so a key ending in a unit word is refused at `/quotas/<n>/key` before
  anything is stored. A definition is never deleted: a withdrawn version's stays, unused. The
  operator sets tier values as for any quota (`.claude/docs/settings.md` → Quotas and tiers).
- **Consent.** The install plan lists the version's quotas in `consent.quotas`
  (`key`, `setting`, `period`, `title`, `default`).
- **Consume.** `POST /{slug}/api/module-quota-consumptions` (edge route
  `core.module-quota-consumptions`, `maxBodyBytes` 4096), body `{quota, amount}` (amount
  1–100000). Checks in order: the caller is the `SERVICE` principal (`amr` `service`) of an
  `active` install (`403`); the body (`400`); the installed version declares the quota (`404
  NOT_FOUND`, also for another module's key); then `QuotaMeter::consume` in the tenant's
  `TenantTx`. `201` (`no-store`, not stored) answers `quota`, `amount`, `used`, `limit`,
  `periodStart`, `periodEnd`. Over the limit: `409 QUOTA_EXCEEDED` with `meta.quota` (the setting
  key), `meta.limit`, `meta.used`, `meta.kind: tenant`, and the transaction rolls back, so nothing
  is consumed. Until this process's quota catalog holds the definition: `503
  SERVICE_UNAVAILABLE`, `Retry-After: 1`. kn-module's `PlatformClient::consume_quota` is the
  client.

## Module UI (kn-dev spec p4/08, p4/16)

A module's UI is **catalog views**: its package's `ui-views`, `ui-routes`, `ui-slot-assignments`
and `ui-messages` rows, which place first-party catalog components by key. Kn-dev spec p4/16
retired module UI code: no bundle, file route, isolated origin, `moduleBundles` or
`isolatedModules` remains.

**No UI code** (p4/16 C1, C2, C6). `core_modules::manifest::check` refuses a manifest `ui` member
before the schema runs: `422 INVALID_MANIFEST`, `meta.pointer` `/ui`, constraint `uiCodeRetired`.
It runs on every door: a tenant admin's fetch, an operator's registration and the distribution
seed (`seed::check_with_files` also refuses any file the manifest does not name, so `kn migrate`
fails naming the module). A version stored before p4/16 keeps its row (`uiSha256` non-null only
there; `fetch::Kind::UiManifest`/`UiAsset` stay so the stored rows parse), and
`seed::read_distribution_without` skips such a distribution version. A plan to install, upgrade to
or enable it carries the blocker `MODULE_UI_RETIRED` at `/ui` (`plan::retired_ui`, from
`installs/api.rs::assemble`, whose enable is an upgrade to the current version).

**The package rows** (C13; p4/16 C5). `ui-views`, `ui-routes`, `ui-slot-assignments` and
`ui-messages` are `moduleWrite: user`, as are `reports` and `report-folders` (written as the consenting admin). `components` has no
`moduleWrite`: a package's `records/components.json` is `PACKAGE_TYPE_NOT_ALLOWED` with
`meta.file`, and the seed refuses it. Names start `<moduleId>.`, a message key
`module.<moduleId>.`, a route path `/m/<moduleId>`; any other is `MODULE_NAME_NOT_ALLOWED`. The
tenant-prefix checks of routes, slot assignments and messages admit a module's namespace only in
the package apply of that module (`ApplyContext::module`, from the package key `module:<id>`). A
module message key's placeholders come from its package. A disabled install keeps its rows. A
module view reads its module through `module-route` sources (core-views `Catalog::module_route`:
query keys are `name` or `name[name]`, never `page`, which the runtime owns).

**Reports** (kn-dev spec p11/07 R19; `package_reports.rs`, kn-core's `reports/packaged.rs`). `reports`
and `report-folders` are `moduleWrite: user` too, under `<moduleId>.<name>`. They have no owner, so each
is a report of the workspace: an `owner` in the file is refused. Whoever installs, upgrades or
uninstalls needs `PUBLISH_REPORTS` (`CONSENT_EXCEEDS_CALLER`, `meta.grant.system`). The plan checks each
definition as that person: `MODULE_REPORT_INVALID` with `meta.problems`. On a collection the same package
brings or changes only the names of the collections and fields are looked for, since the rest is not
there yet. The blocker depends on the caller, so it is not in the plan digest, and the apply asks again.
An enable asks nothing: the rows were never gone. A plan that removes reports carries the warning
`REPORT_SCHEDULES_REMOVED` with how many schedules of people go with them. A person who takes over a
module's report keeps its dotted name, and can publish it again only under another.

**Uninstalls** (C18). A host row a surviving row places blocks an uninstall, or an upgrade that
drops it, as `MODULE_ROW_IN_USE` with `meta.type`, `meta.key` and `meta.dependants`. A removed
permission still takes its grant rows as a cascade.

**Migrations** (p4/16 C4, C13). `kn migrate`'s `remove-module-ui-settings`
(`kn_core::settings::remove_module_ui_settings_step`) deletes the stored values of
`modules.ui.max-file-bytes`, `modules.ui.max-bytes`, `modules.ui.max-files` and
`modules.ui.cache-bytes`, and `retire-isolated-ui-settings` (`kn_core::edge::retire_isolated_ui_step`)
deletes `edge.isolated-ui.origin` and rewrites a stored `edge.response-headers` without the
`isolated-ui` profile and with `'none'` for `{isolatedUiOrigin}`; each change is one
`ConfigChanged`, and a second run changes nothing. core-settings admits no `{isolatedUiOrigin}`
placeholder.

**The manifest.** `/{slug}/api/ui/manifest` has no module bundle member. A `tenant-modules` change
is still a manifest input (its `moduleRoutes` reads the active installs), so the socket sends
`manifest.changed`.

## The modules pages (kn-dev spec p4/09)

The modules screens are rows of core's package, never compiled pages (spec p2/41): nine setup
routes, seven setup views, the hub category `extensions` and their copy
([`metadata-package.md`](metadata-package.md) → The modules pages). The views place the generic
blocks (`kn.record-list`, `kn.record-detail`, `kn.setup-tabs`, `kn.page-header`) and the setup
bundle's six module blocks and two record actions, whose code is kn-shell's. Two server members
exist for them:

- **`package` on `module-versions`** (C14; `core_modules::api`). `GET /api/module-versions/{id}`
  and `GET /api/admin/module-versions/{id}` carry the stored package document as the attribute
  `package` only when `fields[module-versions]` names it. A list that names it is
  `400 INVALID_QUERY` at `fields[module-versions]`: one document is up to
  `modules.package.max-bytes`. The tenant route reads it through `store::file` (spec p4/01 C15),
  which answers only for a version the tenant can read, after the version's own `404`; the admin
  route reads the registry's blob in its labelled read. No default fieldset has it.
- **`ownership` on `config-items`** (C15; `core_authz::config_api`). A row with package provenance
  says `created` or `adopted` (its `package_resource` row's ownership, spec p4/03 C8); a deleted
  package row is `created`; a tenant or platform row is `null`.

The tenant pages are under `/setup/modules`, not `/modules`: `modules` is a reserved first segment
(spec p4/06 C9: the edge sends `/{slug}/modules/**` to the module route proxy).

## Distribution modules (kn-dev spec p4/01 C21–C23, p4/07 C27, C28, D7)

A distribution module is a platform registry row `origin: distribution`, written by a **seeder**:
core's `migrate` step `seed-module-registry` for the modules of its own index (`metadata/modules/`,
the compiled seed `core_modules::seed::modules()`), and another service's own migrate step for its
module (kn-notify's `seed-notify-module`, after its `provision-notify-stream`, in `kn migrate` and
`kn-notify migrate`). Core's index (`metadata/modules/index.json`) lists only the modules core
registers: kn-edge, kn-identity and kn-shell. kn-protocol's `modules/index.json` lists every
distribution module; each id of core's index must be in kn-protocol's, and the build reads its files
in place through the link `kn-core/modules`, as tests read a module outside the index (kn-notify's,
through `testing::kn_notify` and `with_kn_notify`).

**Registering** (`kn_core::module_seed`, security path). A seeder builds each module from its two
files with `core_modules::seed::check(id, manifest_bytes, package_bytes)` (C7's `seed` source, the
package pin, the package document), then calls:

- `register(db, &module, &mut items)`: spec p4/01 C22's checks against the registry of core and the
  distribution set with this module (`platform_package_problems`, one owner per setting namespace),
  then the package's platform content (setting definitions and platform records, through the
  loader), its `routes.json` (`edge::apply_routes`, that owner's set only), its route policies, and
  **last** the `module_version` row and its blobs. Each change enqueues its config event through
  core's outbox. Because the row comes last, a stored row means its content is there, which is what
  the serve checks read. The same id and version with other digests is refused before anything is
  written ("bump its version"). A rerun writes nothing. A module outside core's index may not ship
  `route-policies.cedar`: the route policies are one platform set, which core's migrate writes.
  Core's own step leaves its index's edge files to the `edge-routes` and `edge-route-policies`
  steps that follow it, so a fresh install still bumps each table's version once.
  The writes are one `PlatformTx` per resource (the loader's and the route table's), not one for
  the whole module; the row-last order is what makes a partial run safe to retry.
  The set it checks in is core's index and the registry's other distribution modules, with this
  module in place of its id's versions, which are not read (`read_distribution_without`): a
  version an earlier core accepted never blocks its replacement. A module outside core's index
  then installs that set into every tenant (`Loader::run`, as `load-core-metadata-package` does:
  each tenant whose install is not current, then `package_state`), since core's step ran before
  it: its tenant content (kn-notify's `smtp-login`, permissions, schedules, templates) reaches the
  tenants that exist, and `package_state` is the set's hash.
- `seed(db, ids, &modules, &mut items)`: `register` for each, then withdraws the distribution
  versions of `ids` (the seeder's own module ids) that `modules` no longer has. It never touches
  another seeder's module, so core's step leaves kn-notify's version, and kn-notify's `2.0.0`
  withdraws the `1.0.0` an earlier core seeded.
- Both run alone: one seeder at a time in a database, so the migrate Jobs of several services may
  start together (C27). A seeder holds the advisory lock `SEED_LOCK` (`kn_db::Db::exclusively`)
  from its read of the distribution set through its install and its withdrawals. Otherwise two
  seeders could each install a set without the other's module, and `package_state` would keep a hash
  that no serving process computes ("metadata behind: … the installed core package differs"). The
  loader's own advisory lock does not cover this: it is one tenant's transaction. The lock is held
  by an open transaction on a connection outside the pool, so it works through PgBouncer in
  transaction mode and with a pool of one; a waiting seeder asks every 250 ms and holds no server
  connection between asks. A seeder whose lock connection fails stops with an error, and its rerun
  finishes. Core's own migrate is not ordered by this lock (`load-core-metadata-package` installs
  the set its process loaded at start): run it before the other services' migrates, as both
  topologies do (`authz_it::notify_seed::seeders_at_the_same_time_leave_the_hash_serve_checks`).
- `seeder_step(name, source, out)`: the `kn_db::migrate::Step` of a seeder outside kn-core, which
  reports the loader's JSON lines under `name`.
- `version_check(db, modules, migrate_command)`: that service's startup task `module registry
  seed`, not done until each of its versions is stored with equal digests (naming its migrate
  command until then). Core's own `module registry seed` checks its index the same way.

**Reading** (C28, D7). Distribution content is read from the **distribution set**,
`core_modules::seed::distribution()`: the compiled index in index order, then every other
non-withdrawn distribution version in the registry, by id (one per id: the highest). Serve builds
it before the system collection registry, in `module_seed::load_distribution`: one platform read
labelled `distribution-modules-read` (`core_modules::seed::read_distribution`, which reads each
version's two blobs and re-checks them), on its own connection and current-thread runtime within
the pool's acquire timeout (20 s), since `kn_core::service` is synchronous. The deadline bounds the
whole call: connect, read and close run under one timeout, the pool is closed only after a read that
succeeded (a refused `BEGIN` leaves its connect pending until kn-db's `ACQUIRE_TIMEOUT_CAP`, 120 s,
and `close` would wait for it), and the runtime shuts down without waiting for its tasks
(`module_seed::tests::a_refused_database_read_returns_within_its_deadline`,
`an_unroutable_database_read_returns_within_its_deadline`). The readers of the set:

- the system collection registry (`wiring::registry`, `registry_with`): its module packages, so the
  Core/module tenant graph, packaged records, provenance installs and the configuration plan;
- the platform's credential types (`vault::embedded_types`, kn-notify's `smtp-login`);
- the edge routes core reads (`edge::route_sources`, `declared_routes`, `top_level_segments`,
  `module_api_prefixes`: reserved tenant slugs and collection names);
- the reserved view prefixes (`core_authz::views::hooks`);
- `core_modules::seed::packages` and `metadata_packages` (settings and schema counts in tests).

Core's index modules always come from the compiled seed: the registry holds the same bytes
(serve's check proves it), and a pod with an older seed serves its own during a rollout. Every
process that builds the registry loads the set first, so they all install and check one package
hash (tenant provisioning refuses a `package_state` of another, `PackageNotCurrent`): serve,
`migrate` (`migrate::run_with`, before its steps are built; a database without the schema yet leaves
the compiled index), the operator commands `protection`, `config refresh` and `ui reset`
(`cli::load_distribution`), and another service's runner that provisions tenants (kn-identity's `kn bootstrap` must call the
public `module_seed::load_distribution` before it builds the registry). Tests read the compiled index
unless they call `testing::with_kn_notify`. The setting definitions themselves are read from
`setting_definition` by the settings service, as before.

**D7: startup only.** The set is loaded once and never reloaded: the registry is a process-wide
immutable value that the pipeline, the loader, the authorization runtime and the router hold, so a
`ConfigChanged` reload of it would rebuild most of the service. A new distribution version of a
module outside core's index (a kn-notify release) reaches core when core's replicas restart. Both
topologies run every seeder's migrate before core serves. A database that is down or a schema that
is behind at startup leaves the compiled index (C10: the process still starts); core's
`module registry seed` then stays not ready, naming a restart, while the registry holds modules
outside the index that the process did not load ([`runbooks/modules.md`](runbooks/modules.md) →
A distribution module changed).

`message-templates`' collection definition is core's (`metadata/system/collections/`, C28); kn-notify's
package ships the packaged templates.
