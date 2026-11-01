# P1.06 — Tenants, users, `/api/me`

> **Status:** ⚪ Draft
> Written for spec 02's new database (no system tenant, no shared rows, tenant and platform
> tables, `uuid` ids, each slice's own migration) and Craig's principles of 2026-11-01: keep
> every job today's Kelta does, with the simplest sound design; make data of what a tenant or
> operator could want different; do not build what production never used.
> **Repos:** kn-core, kn-protocol · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`,
`SYS/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/model/system/`,
`HOOKS/` = `kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`,
`UI/` = `kelta-ui/app/src/`, `SDK/` = `kelta-web/packages/sdk/src/`.
"Spec 02" to "spec 05" are the other Phase 1 specs in this folder. Their types and terms
(`TenantTx`, `PlatformTx`, `TenantScope`, `ConfigRegistry`, `ConfigDelivery`, `PrincipalScopes`,
`apply_package`, `enqueue_platform`, tenant table, platform table, platform event) are used here
as defined there. "Prod" numbers are aggregates read from today's production database on
2026-11-01; no identifier is copied here.

## 1. Scope

Inventory rows: `core.tenancy.tenants`, `core.identity-data.users`, `core.identity-data.me`.

This slice gives kn-core its tenants, its users and the caller's view of itself. It delivers:

- **The tenant registry** (`core-tenancy`): a `ConfigRegistry` of every tenant (id, slug,
  status, edition, data schema). It is the only producer of `TenantScope` (spec 02). It loads in a
  `PlatformTx` at startup and changes only on a `kn.config.tenants.>` delivery (rule 3).
- **The tenant lifecycle** (`core-tenancy`): provisioning in one `PlatformTx` (tenant row with
  its data schema name, core package, first admin user), status transitions, and the platform tenant API
  `/api/admin/tenants` (C1–C6).
- **The platform-admin grant** (`core-tenancy`): the platform table `platform_admin`, its API
  `/api/admin/platform-admins`, its registry, and the `PrincipalScopes` adapter spec 04 reads
  (spec 04 Q2, Q23).
- **Users** (`core-identity-data`): the write rules of the `users` kernel collection (hooks,
  permission check, status rules, principal invalidation) and, for Phase 1, the read-only
  system-permission grants of each profile (X1).
- **`/api/me`** (`core-identity-data`): `GET /api/me/identity` and `GET /api/me/permissions`.
  Both are external contract (ROADMAP → Guiding rule 1); their response shapes are kept
  exactly and pinned by `@contract` tests.
- **The internal tenancy API** (`/internal/tenants…`, `/internal/principals…`,
  `/internal/users…`): what kn-edge (slice 10) and kn-identity (slices 09a, 09b) read from core.
  Neither process reads a core table (spec 04 C21, spec 05 Q4).
- One kn-core migration, `NNNN_tenants_users.sql` (head + 1 when the slice lands).

Gate suites moved: the `@contract` rows for `/me` (Phase 1 gate: "the `@contract` rows for
record CRUD, tenant resolution, `/me`, …"). Tenant resolution's `@contract` row belongs to slice
10 (`edge.tenant-resolution`); this slice supplies its data. Every Phase 1 journey signs in as a
user that this slice's provisioning or users API created.

Out of scope, owned elsewhere:

- **Slice 10:** tenant resolution at the edge, JWT and PAT authentication, and the route check.
- **Slices 09a and 09b:** credentials, sign-in, claim links (P2), sessions and token revocation.
- **Slice 07 and spec 02 Q10:** the data schema's contents and its name rule.
- **Phase 2:**
  - `core.authz.profiles`: profiles' object and field permissions, Cedar and the permissions
    catalog.
  - `core.identity-data.invites-resets`: invites and admin password reset, with kn-notify.
- **Later:**
  - Self-profile `/api/me/profile` (`core.identity-data.self-profile`).
  - Anonymization (`core.identity-data.anonymization`).
  - Custom domains and `/api/whoami`.
  - Tenant deletion (a later platform job, spec 02 Q11).
- **Phase 5:** portal sign-in and JIT provisioning.
- **Phase 4:** module service principals (`SERVICE` users).
- **Phase 6:** sandboxes (`parentTenantId`, kn-environments).
- **The feature that creates them:** per-tenant database logins (spec 02 Q3).

Dependencies: slice 03 (kernel, write pipeline, `apply_package`, `package_state`), slice 04
(edition check, `tenancy.default-tier`, the user locale and timezone defaults, `PrincipalScopes`),
slice 05 (outbox, `ConfigChanged`, `inval` events). `specs/p1/README.md` lists only 03 (Q12).

### Terms

| Term | Meaning |
|---|---|
| tenant registry | The in-process `ConfigRegistry` of every tenant row: id, slug, status, edition and data schema. |
| routable | (new) A tenant whose status is `ACTIVE`. Only a routable tenant answers requests or lets its users sign in (C3, P1). The rule is one function, `TenantStatus::is_routable`, in kn-sdk-rust, used by core and the edge. |
| provisioning | Creating a tenant. One `PlatformTx` writes the tenant row, the core package and the first admin user, then commits (C1). |
| platform admin | (spec 04 Terms) A principal whose user has a `platform_admin` row and is `ACTIVE` in a routable tenant. The grant is platform data. No tenant can confer it on itself (C10). |
| principal | The signed-in caller as core sees it: tenant id, user id, email, user type, status, profile id, the profile's system permissions, and the platform-admin flag. |
| trusted write | A write through slice 08's write pipeline by a platform writer (`migrate`, a package install, provisioning, the platform tenant API) instead of an API caller. Spec 03's stage 1 (read-only, R4 there) and stage 4 (system-maintained, R6 there) bind API callers only; every other stage runs (Q2). |

### Tables and migration

`NNNN_tenants_users.sql` follows spec 02's conventions. `kn_db::testing::check_catalog` checks
them. Kernel tables and columns are spec 03's: that slice's migration creates `platform_user`
and `profile`, and adds `name`, `edition`, `status` and `parent_tenant_id` to `tenant`. The
Converter column says what `kn-migrate-from-kelta` (Phase 7) does with a moving tenant's rows,
in addition to spec 03's Tables section.

| Table | Kind | This migration | Today's source | Converter |
|---|---|---|---|---|
| `tenant` | self-scoped (spec 02 `0001`) | `CHECK (slug ~ '^[a-z][a-z0-9-]{1,61}[a-z0-9]$')`; `0001` has only `UNIQUE` and a length check. No new column. | `tenant` (`MIG/V1__baseline.sql:2532-2555`, `:4607`) | Spec 03. Also: the row is imported with status `PROVISIONING` and set `ACTIVE` when the import ends (C4). `DECOMMISSIONED` tenants (15 in prod, all sandboxes) are not moved. |
| `platform_user` | tenant | `UNIQUE (tenant_id, email)`. A unique index on `(tenant_id, lower(username))` where `username` is not null. An index on `(tenant_id, status)`. | `platform_user` (`MIG/V1__baseline.sql:1907-1934`, `:4999`) | Spec 03. Also: imported rows are not re-validated (5 prod users have an email with no `@`; the pattern runs only when `email` is next written). Duplicate usernames and usernames equal to another user's email are listed in the dry-run report and need a decision before cutover (C14). `SERVICE` rows wait for their module (Phase 4 and 6). `phone_number`, `email_verified`, `email_verification_token`, `email_verification_expires_at` and `welcomed_at` are dropped (§4). |
| `profile_system_permission` | tenant; child of `profile` | (X1) `id`, `tenant_id`, `profile_id` (composite FK to `profile`, `ON DELETE CASCADE`), `permission_name` (`text`, ≤ 100), `granted` (`boolean`), the audit columns; `UNIQUE (tenant_id, profile_id, permission_name)` | `profile_system_permission` (6873 rows in 29 tenants) | The tenant's rows for core permissions. `MANAGE_TENANTS` rows are dropped (C10). Module permission rows move with their module (Phase 6). |
| `platform_admin` | platform | `id`, `grantee_tenant_id`, `grantee_user_id`, `created_at`, `created_by` (`uuid`, no FK, spec 03 audit rule); FK `(grantee_tenant_id, grantee_user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT`; `UNIQUE (grantee_tenant_id, grantee_user_id)`. RLS forced, no policy. The columns are not named `tenant_id`: a platform table has no `tenant_id` (spec 02 convention 4; like `tenant_db_role.pinned_tenant_id`). | none. Today the grant is the profile permission `MANAGE_TENANTS` (17 prod users in 3 tenants hold it). | Nothing. The system tenant is not moved (spec 03 C26). After cutover the bootstrap admin (slice 09a) grants the operators' users (P3). |

### Tenant lifecycle contract

**Create** (`POST /api/admin/tenants`, platform admin only). Body attributes:

- `slug`, `name` and `adminEmail` are required.
- `edition`, `adminFirstName` and `adminLastName` are optional.

Every other attribute is ignored (spec 03 R17), including `status` and `parentTenantId`.
In one `PlatformTx` labelled `tenant-provision`:

1. Refuse with `503` `PACKAGE_NOT_CURRENT` (retryable) when this pod's embedded core package
   hash differs from `package_state` (spec 03 Q20; C21).
2. Trusted write of the `tenants` row with a new UUIDv7 id:
   - The slug is trimmed and lower-cased (R1), then checked against the kernel rules (R2) and the
     reserved list (C6).
   - `edition` is checked against `tier`; when it is absent, `tenancy.default-tier` fills it
     (spec 04 Q28).
   - `status` is `ACTIVE`.
   - `data_schema` is derived from the id (C7). Provisioning creates no schema: slice 07's DDL
     engine creates it on first use (Q3).
3. `apply_package(&mut tx, tenant_id, &core_package)` (spec 03 Loader contract). It installs every
   core package record, the seven profiles and their grants included (X1).
4. Trusted write of the first admin user:
   - `email` comes from `adminEmail` (R12, R13), and `firstName` and `lastName` from the request.
   - The profile is the one named by the setting `tenancy.admin-profile` (C8).
   - `userType` is `INTERNAL` and `status` is `ACTIVE`.
   - The user has no credential (C9).
5. Events go through the outbox in this transaction:
   - `ConfigChanged` `created` on `kn.config.tenants.changed.<id>`.
   - The package install's own events.
   - The record-change events for the admin user (spec 05).
6. Commit. On the writing pod the tenant registry applies the local echo. The edge and every
   other pod apply the broadcast (C11).

The answer is `201` with the tenant document and `meta.adminUserId`. Any error rolls the whole
transaction back and leaves no row: there is no `PROVISIONING` tenant to repair (C1).

**Status** (`PATCH /api/admin/tenants/{id}` with `status`). The allowed transitions are
`ACTIVE → SUSPENDED`, `SUSPENDED → ACTIVE`, and `ACTIVE` or `SUSPENDED → DECOMMISSIONED`.
`DECOMMISSIONED` is terminal and keeps the slug taken. `PROVISIONING → ACTIVE` is the converter's
alone. Any other transition answers `409` `INVALID_STATUS_TRANSITION` (C4). The write runs in the
target tenant's own `TenantTx` (rule 4: the registry gives its `TenantScope` whatever its status).
It is a trusted write with history, and it emits `ConfigChanged` `updated`.

**Other changes** (`PATCH /api/admin/tenants/{id}` with `name` or `edition`): a trusted write in
the target tenant's `TenantTx`. `slug` is immutable (C5): a different value answers `400`
`immutable` (spec 03 R7).

**Delete**: not offered (spec 02 Q11). `DELETE /api/admin/tenants/{id}` answers `405`.

### Platform tenant API (C2)

Only a platform admin may call it. Anyone else gets `403` `FORBIDDEN`, detail `Platform admin
required`, checked before the body is read. It is reachable through any tenant URL the platform
admin is signed in to, like spec 04's platform routes (spec 04 Q23 follow-up). `admin` is already
a reserved `/api` segment (spec 04, Value API), so no collection can shadow it.

| Method | Path | Does |
|---|---|---|
| GET | `/api/admin/tenants` | Every tenant, as JSON:API `tenants` documents with `id`, `slug`, `name`, `edition`, `status`, `parentTenantId`, `createdAt`, `updatedAt`. Filters `filter[status][eq]`, `filter[slug][eq]`; `page[number]`, `page[size]` (clamped like slice 08's list). Ordered by `slug`. One `PlatformTx` labelled `tenants-list`. |
| GET | `/api/admin/tenants/{id}` | One tenant, or `404`. |
| POST | `/api/admin/tenants` | Provisioning (above). |
| PATCH | `/api/admin/tenants/{id}` | `name`, `edition`, `status` (above). |
| GET | `/api/admin/platform-admins` | Every grant: `granteeTenantId`, `granteeUserId`, the user's `email` and the tenant's `slug`, `createdAt`. |
| POST | `/api/admin/platform-admins` | `{granteeTenantId, granteeUserId}` → `201` with the grant (type `platform-admins`). The user must be an `ACTIVE` `INTERNAL` user of a routable tenant (else `400` with a pointer). A duplicate answers `409` `DUPLICATE`. Written in a `PlatformTx`; emits the platform event `kn.config.platform-admins.changed`. |
| DELETE | `/api/admin/platform-admins/{id}` | Removes a grant → `204`. Removing the last grant answers `409` `LAST_PLATFORM_ADMIN`. Emits the platform event. |

### Users contract

The `users` kernel collection (spec 03; table `platform_user`; kind `data`) keeps generic CRUD
through `/api/users`, with these rules in its write path (validator hooks and permission
stage, so they hold for every write path, atomic operations and import included):

- **Permission.** A create or update needs the principal's `MANAGE_USERS` or `MODIFY_ALL_DATA`.
  Without either it answers `403` `FORBIDDEN`, detail `Insufficient permissions to modify users`
  (R15). A read needs `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS` until Phase 2 adds
  object grants (C19). The edge's route check (slice 10) applies the same rule first.
- **Email** (R12, R13, C13): trimmed and lower-cased on create and on every update that sets it.
  The pattern is the field's `validation.pattern` (data). The value is unique per tenant
  (`unique: true`, so a duplicate answers the validator's `400` `unique`).
- **Username** (C14): optional, trimmed. It is unique per tenant ignoring case. It may not equal
  another user's email in the tenant (`400` `unique`, pointer `/data/attributes/username`).
- **Defaults** (R14): `status` `ACTIVE`, `userType` `INTERNAL`, `loginCount` `0`, `mfaEnabled`
  `false` (kernel); `locale` and `timezone` from spec 04's settings.
- **System-maintained** (C15): `lastLoginAt`, `loginCount`, `mfaEnabled`. Only core's login
  recording (and, later, MFA enrolment) writes them.
- **Status** (R17, R18):
  - Any value of the enum may be written except `ANONYMIZED`. Writing it answers `409`
    `USER_ANONYMIZED`, detail `An anonymized user cannot be given another status`; only the
    later anonymization feature sets it.
  - A write that moves an `ANONYMIZED` user to another status, or gives it an email, answers the
    same `409`.
- **`SERVICE` users** (R21): the `userType` enum is `INTERNAL`/`PORTAL`, so a create with
  `SERVICE` answers `400` `enum`. An API update or delete of a `SERVICE` row (imported, Phase 4)
  answers `403` `FORBIDDEN`, detail `Service principals are managed by their module`.
- **No delete** (C12): `DELETE /api/users/{id}` answers `403` `FORBIDDEN`, detail `Users are
  deactivated, not deleted`. Only a later platform job removes a user row.
- **Principal invalidation** (C16): a committed write that changes `status`, `profileId`,
  `userType`, `email` or `username` enqueues, in the same transaction, the tenant `inval` event
  `kn.inval.principal.<userId>` (spec 05 C21). kn-edge drops its cached principal, and
  kn-identity ends the user's sessions when `status` left `ACTIVE`.

`profile-system-permissions` (X1): the core package collection over `profile_system_permission`.
It has kind `config` and `readOnly: true` in Phase 1. The core package ships one record per
profile and core permission, `granted` true or false, from today's provisioning grants. Two
kinds of grant are left out (spec 03 Q2): `MANAGE_TENANTS`, and every permission a module owns.
The core permission names are today's `ALL_PERMISSIONS` minus those
(`W/listener/TenantProvisioningHook.java:60-71`). Phase 2 lifts `readOnly` and adds the editor
and Cedar.

### `/api/me` contract (R22–R28)

Served by kn-core under the edge's `/<slug>` prefix. Each answer is built from the principal,
read in the request's `TenantTx` by the authenticated user id (C18), with no cache.

`GET /api/me/identity` → `200`:

```json
{ "userId": "<uuid>", "email": "<the user's email>", "profileId": "<uuid or null>" }
```

`GET /api/me/permissions` → `200`:

```json
{
  "systemPermissions": { "<PERMISSION_NAME>": true },
  "objectPermissions": { "<collection>": { "canCreate": true, "canRead": true, "canEdit": true, "canDelete": true } },
  "fieldPermissions": { "<collection>": { "<field>": "VISIBLE | READ_ONLY | HIDDEN" } }
}
```

- `systemPermissions` has one entry per `profile_system_permission` row of the caller's profile
  (`true` or `false`). It also has `MANAGE_TENANTS`, which is `true` exactly when the principal
  holds the platform-admin grant. It is never read from a profile row (C10).
- In Phase 1 `objectPermissions` and `fieldPermissions` are `{}`: Phase 1 has no object or field
  grants, and slice 10's route check enforces none. Today's client reads a missing collection as
  permissive and a missing field as `VISIBLE` (R27). So what `/api/me` says matches what the
  request path enforces (inventory note of `core.identity-data.me`). Phase 2 fills them from
  `core.authz.profiles`.
- A caller with no profile gets the three maps empty, except `MANAGE_TENANTS` when it holds the
  grant (R24).
- No token answers `401`. A caller without `API_ACCESS` gets `403` from the route check (R26).

### Internal tenancy API (what slices 09a, 09b and 10 build on)

Internal only: the edge never routes it. It is authenticated like every internal call
(`KN_INTERNAL_TOKEN`, spec 04 Q6). Every remote call has a timeout (rule 8). Core answers
tenant data from its registry and user data from a `TenantTx` of the named tenant.

| Method | Path | Answers | For |
|---|---|---|---|
| GET | `/internal/tenants` | Every tenant that is not `DECOMMISSIONED`: `id`, `slug`, `status`, `edition`. | Edge registry initial load (slice 10). It replaces `/internal/tenants/slug-map` (C11). |
| GET | `/internal/tenants/{id}` | One tenant, or `404`. | Edge registry refresh on a `kn.config.tenants.>` delivery. |
| GET | `/internal/principals/{tenantId}/{userId}` | The principal: `userId`, `tenantId`, `email`, `userType`, `status`, `profileId`, `systemPermissions` (names granted), `platformAdmin`. `404` when the user or a routable tenant is missing. | Edge route check and principal cache (slice 10). The cache is dropped on `kn.inval.principal.<userId>`, on `kn.config.profile-system-permissions.changed.<tenantId>` and on `kn.config.platform-admins.changed`. |
| POST | `/internal/users/lookup` | `{tenantId, login}` → the one user whose email equals the normalized login or, failing that, whose username equals it ignoring case. Only an `ACTIVE`, non-`SERVICE` user of a routable tenant matches. Answers `{userId, email, profileId, userType, displayName}` or `404`. | Sign-in (09a; R19, C14, C20). |
| POST | `/internal/users/{userId}/logins` | `{tenantId, at}` → sets `lastLoginAt`, increments `loginCount` (trusted write). `204`. | Sign-in success (09a; R20). |

### What other slices get from this one

- **Slice 07:**
  - `tenant.data_schema` is written at provisioning, named from the tenant id (`t_` + 32 hex,
    spec 02 Q10, which 07 confirms). Provisioning creates no schema: 07's DDL engine creates it
    on first use (spec 07 Storage contract 1).
  - `TenantScope.data_schema` comes from the registry.
  - 07's reconcile step loops tenants from the registry loader, one `TenantTx` each (spec 07 Q9).
  - 07 never names a schema from a slug.
- **Slice 08:**
  - The write pipeline's trusted entry, for a `TenantTx` and for a `PlatformTx` with an explicit
    tenant (Q2).
  - `tenants` is `readOnly` and self-scoped. The anonymous `/api/tenants` view carries only
    `name` and `slug` (spec 04 R3).
  - `users` has a delete refusal and a permission stage.
- **Slice 09a:**
  - Sign-in reads users only through `/internal/users/lookup`, and records logins through
    `/internal/users/{userId}/logins`. It writes no core table (spec 05 Q4).
  - Provisioning creates the first admin with no credential. 09a's claim link is the first
    access (P2).
  - The bootstrap step provisions the first tenant with core's `provision_tenant(&mut PlatformTx,
    NewTenant) -> ProvisionedTenant`, then calls `grant_platform_admin(&mut PlatformTx, TenantId,
    UserId)`. Both are core library functions, so in the all-in-one binary they are called
    directly. A split install runs them as a `kn-core` command, like `migrate`. Its values come
    from 09a's bootstrap config, never from code (rule 0).
  - The token `sub` is the user's UUID.
- **Slice 09b:**
  - It consumes `kn.inval.principal.<userId>` and ends the user's sessions and refresh tokens
    when `status` left `ACTIVE` (R17).
  - It decides whether an access token issued before a deactivation works again after a
    reactivation. Today's marker refuses it until it expires
    (`W/listener/UserSessionRevocationHook.java:34-36`). Spike h's revocation watch is the
    expected home.
- **Slice 10:**
  - Its tenant registry comes from `/internal/tenants` plus `kn.config.tenants.>`, and only a
    routable tenant is served. Every other slug answers `404` `TENANT_NOT_FOUND` (R6, C3).
  - The principal comes from `/internal/principals/…`, cached and invalidated as above. A
    principal whose user is not `ACTIVE` is refused with `401` (R17).
  - Routes `/api/me/**` need `API_ACCESS` (R26). `/api/admin/tenants` and
    `/api/admin/platform-admins` need a signed-in user, and core checks the grant.
  - The seeded `tenancy.reserved-slugs` contains every top-level path segment the edge serves
    (C6, Q7).

### Settings (spec 04 definitions, core package)

| Key | Type | Default | Scope | Read by |
|---|---|---|---|---|
| `tenancy.reserved-slugs` | array of slug strings | `["api", "actuator", "platform", "internal", "otel", "scim", "auth", "ws"]` (today's edge list, `G/filter/TenantSlugExtractionFilter.java:57-59`) | platform | provisioning (C6); slice 10's snapshot test (Q7) |
| `tenancy.admin-profile` | string (a core-package profile name) | `System Administrator` | platform | provisioning (C8) |

The existing keys `tenancy.default-tier`, `users.locale.default` and `users.timezone.default`
(spec 04) are used here unchanged.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant's slug is required; it is trimmed and lower-cased before any check. | `HOOKS/TenantLifecycleHook.java:45-52`, `:67-70` |
| R2 | A slug matches `^[a-z][a-z0-9-]{1,61}[a-z0-9]$` (3 to 63 characters) and is unique across all tenants. `name` is required, at most 200 characters. The edge matches the same pattern. | `SYS/CoreSystemCollections.java:29-34`; `MIG/V1__baseline.sql:2553`, `:4607`; `G/filter/TenantSlugExtractionFilter.java:48` |
| R3 | A new tenant gets the default profiles and their grants, its first admin user, and becomes `ACTIVE`. | `W/listener/TenantProvisioningHook.java:126-167`, `:188-252`, `:349-358` |
| R4 | The first admin is the person whose email the creator gave. The user is `ACTIVE`, `INTERNAL`, on the System Administrator profile, and has no usable credential until that person claims it. | `W/listener/TenantProvisioningHook.java:28-37`, `:47`, `:108-123`, `:288-326` |
| R5 | A platform admin lists every tenant, reads any one, creates tenants, and changes a tenant's name, edition and status (suspend, reactivate). | `W/filter/TenantManagementScopeFilter.java:20-37`; `SDK/admin/AdminClient.ts:430-497`; `UI/pages/TenantsPage/TenantsPage.tsx:442` |
| R6 | A request under an unknown slug answers `404` `TENANT_NOT_FOUND`, detail `Tenant not found: <slug>`. A `DECOMMISSIONED` tenant is never routable. | `G/filter/TenantSlugExtractionFilter.java:122-162`, `:232-237`; `W/repository/BootstrapRepository.java:24-27`; `W/controller/InternalBootstrapController.java:89-116` |
| R7 | A signed-in caller reads only its own tenant row; another tenant's row answers `404` (spec 03 R20, spec 04 R4). | `G/authz/RouteAuthorizationFilter.java:341-351`, `:484-503` |
| R8 | An anonymous caller reads its URL's tenant with only `name` and `slug`; the client reads it before sign-in (spec 04 R3). | `G/authz/RouteAuthorizationFilter.java:505-555`; `UI/utils/bootstrapCache.ts:223` |
| R9 | Only a platform admin creates or changes a tenant. A tenant admin cannot change its own tenant row: no new tenant's profile grants `MANAGE_TENANTS`. | `G/authz/RouteAuthorizationFilter.java:328-339`; `W/listener/TenantProvisioningHook.java:199-210` |
| R10 | Decommissioning keeps the tenant row with status `DECOMMISSIONED`; its slug stays taken. | `W/service/SandboxProvisioningService.java:443-447`; `MIG/V1__baseline.sql:4607` |
| R11 | Platform admins are users of an ordinary tenant; a platform admin acts on another tenant's data under that tenant's binding. | `W/service/TenantAdminInviteService.java:18-33`; `W/filter/TenantManagementScopeFilter.java:26-37` |
| R12 | A user's email is required, at most 320 characters, trimmed and lower-cased on create and update, and must match `^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$`. | `HOOKS/UserLifecycleHook.java:27`, `:35-45`, `:62-66`, `:77-95`; `SYS/CoreSystemCollections.java:67-68` |
| R13 | A user's email is unique within its tenant. | `MIG/V1__baseline.sql:4999` |
| R14 | A new user defaults to status `ACTIVE`, type `INTERNAL`, locale `en_US`, timezone `UTC`, login count `0`, MFA off (the locale and timezone values are spec 04's seeded settings). | `HOOKS/UserLifecycleHook.java:48-60`; `SYS/CoreSystemCollections.java:69-72`, `:80-100` |
| R15 | A user write on any path needs `MANAGE_USERS` or `MODIFY_ALL_DATA`; otherwise `403`, detail `Insufficient permissions to modify users`. | `W/listener/IdentityCollectionGuardHook.java:20-43`, `:130-155`; `G/service/RouteConfigService.java:283-286`, `:348` |
| R16 | `tenantId` and `userType` cannot change after create (spec 03 R7). | `SYS/CoreSystemCollections.java:62-63` |
| R17 | A user whose status leaves `ACTIVE` loses access: sessions and refresh tokens end, and access tokens issued earlier stop working. | `W/listener/UserSessionRevocationHook.java:23-37`, `:113-132` |
| R18 | `ANONYMIZED` is terminal and set only by anonymization: an API write that sets it, moves an anonymized user to another status or gives it an email answers `409` `USER_ANONYMIZED`. | `W/listener/UserSessionRevocationHook.java:44-48`, `:90-110`; `MIG/V217__user_status_anonymized.sql:1-6` |
| R19 | Sign-in finds the user by email or username within the tenant, `ACTIVE` only, never a `SERVICE` user. | `A/service/KeltaUserDetailsService.java:51-73`; `A/service/LoginTenantResolver.java:45-48` |
| R20 | A successful sign-in sets `lastLoginAt` and adds one to `loginCount`. | `W/filter/LoginTrackingFilter.java:52`, `:366` |
| R21 | A `SERVICE` user (module principal) is never updated or deleted through the users API: `Service principals are managed by their module`. | `W/listener/IdentityCollectionGuardHook.java:45-50`, `:89-110`, `:125-128`; `MIG/V220__module_service_principal.sql:21` |
| R22 | `GET /api/me/identity` answers `200` `{userId, email, profileId}` for the caller. `userId` is the user's UUID whatever form the token's subject has. | `W/controller/UserPermissionsController.java:59-85` |
| R23 | `GET /api/me/permissions` answers `200` with exactly `systemPermissions` (name → boolean), `objectPermissions` (collection → `canCreate`, `canRead`, `canEdit`, `canDelete` booleans) and `fieldPermissions` (collection → field → visibility). | `W/controller/UserPermissionsController.java:87-159` |
| R24 | A caller with no profile gets three empty maps. | `W/controller/UserPermissionsController.java:91-98` |
| R25 | `systemPermissions` has an entry for every permission row of the profile, granted or not. | `W/controller/UserPermissionsController.java:105-112`; `W/listener/TenantProvisioningHook.java:244-249` |
| R26 | `/api/me/**` needs a signed-in caller with `API_ACCESS`: no token is `401`, no `API_ACCESS` is `403`. | `G/service/RouteConfigService.java:185`, `:283-286`; `G/authz/RouteAuthorizationFilter.java:187-191` |
| R27 | The client treats a collection missing from `objectPermissions` as all-allowed, a field missing from `fieldPermissions` as `VISIBLE`, and a system permission as held only when its value is `true`. | `UI/hooks/useCollectionPermissions.ts:52-77`, `:96`; `UI/hooks/useSystemPermissions.ts:64` |
| R28 | A platform admin's `systemPermissions` has `MANAGE_TENANTS: true`; a new tenant's admin's does not. | `W/listener/TenantProvisioningHook.java:199-210`; spec 04 Terms |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Provisioning is one `PlatformTx`: create answers `201` with an `ACTIVE` tenant, or fails and writes nothing. Today the row commits as `PROVISIONING` and the seeding runs after, with errors logged and swallowed (`W/listener/TenantProvisioningHook.java:156-159`); 2 prod tenants are stuck in `PROVISIONING`. | yes: no polling for `ACTIVE`, no half-made tenant | One transaction is the simplest correct design; `apply_package` already takes a `PlatformTx` (spec 03) |
| C2 | Platform tenant management moves to `/api/admin/tenants` and `/api/admin/platform-admins`. The `tenants` collection is `readOnly` through the generic API: `POST`, `PATCH` and `DELETE /api/tenants` answer `403` `READ_ONLY_COLLECTION` for everyone. Today's `TenantManagementScopeFilter` rebinding (`W/filter/TenantManagementScopeFilter.java:20-37`) is gone. | yes: new paths | Generic CRUD runs in the URL tenant's `TenantTx`; a cross-tenant list needs a `PlatformTx`. A distinct route keeps rule 4 by type instead of a special case in the generic path |
| C3 | Only an `ACTIVE` tenant is routable. `SUSPENDED`, `PROVISIONING` and `DECOMMISSIONED` answer like an unknown slug (`404` `TENANT_NOT_FOUND`). Today `SUSPENDED` and `PROVISIONING` stay routable and suspension only drops limit and IP-allowlist enforcement (`W/repository/BootstrapRepository.java:24-37`), while the UI promises "Users will not be able to access this tenant's data". | yes | P1. 0 prod tenants are suspended. Today's suspension weakens security instead of stopping access |
| C4 | Status transitions are checked (Tenant lifecycle contract); another one answers `409` `INVALID_STATUS_TRANSITION`. `PROVISIONING` is set only by the converter's import. Today any enum value is accepted. | yes | `DECOMMISSIONED` is terminal today in practice (sandboxes); the code should say so |
| C5 | `slug` is immutable after create (`immutableFields`). Today the API accepts a new slug, which strands the slug-named schema (`HOOKS/TenantLifecycleHook.java` has no update check; `:79-94` names the schema by slug). | yes: `400` `immutable` | Slugs are in bookmarked URLs and in OIDC redirect URIs (contract). A rename is a later platform job if it is ever needed |
| C6 | Create refuses a slug in the setting `tenancy.reserved-slugs`: `400`, constraint `reserved`, pointer `/data/attributes/slug`. Today nothing refuses `api` or `auth`, and such a tenant can never be reached. | yes | Reference bug; the list is data (rule 1), seeded with today's edge segments |
| C7 | The data schema is named `t_` + the 32 hex digits of the tenant id; provisioning writes the name and creates no schema (slice 07 creates it on first use). Today it is the slug, created after commit with errors logged (`HOOKS/TenantLifecycleHook.java:79-94`). | no | Spec 02 Q10; spec 07 Storage contract 1 |
| C8 | The first admin user is made from `adminEmail` (required), `adminFirstName` and `adminLastName`. There is no `<slug>-admin` username, no `@kelta.local` placeholder email and no fixed "System" / "Administrator" names. The profile is the one named by `tenancy.admin-profile`. | yes | Rule 1; with a required email the placeholder and the later "set the admin's email" step are not needed |
| C9 | First access to a new tenant is a claim link from kn-identity (slice 09a) for a user with no credential. In Phase 1 the link is shown to the platform admin; from Phase 2 kn-notify mails it. `POST /api/tenants/{id}/admin-invite` and the transient invite at create are not ported. | yes | P2. Invites need kn-notify (Phase 2); 0 requests to admin-invite in 30 days |
| C10 | The platform-admin grant is a `platform_admin` row managed by platform admins, never a profile permission. `/api/me/permissions` reports it as `MANAGE_TENANTS`; a profile row named `MANAGE_TENANTS` is never shipped or imported. | yes: new API; a tenant cannot grant itself `MANAGE_TENANTS` | Spec 04 Q2, Q23: a tenant must never confer the grant on itself |
| C11 | The edge sees a new or changed tenant within the broadcast delay (`kn.config.tenants.>`). Today it polls `/internal/tenants/slug-map` (43,942 requests in 30 days) and a new tenant can wait 60 s. | yes: faster | Rule 3; spec 05's broadcast |
| C12 | Users are not deleted through the API: `DELETE /api/users/{id}` answers `403`. Deactivation (`status`) is the way. | yes | 0 user deletes in today's setup audit trail since it began (2026-03-08), against 212 user updates; the UI says users are "deactivated rather than deleted" (`UI/pages/UsersPage/UsersPage.tsx:171`). A delete strands references to the user |
| C13 | `users.email` is declared `unique` with its pattern as `validation.pattern`, so the generic validator answers a duplicate (`400` `unique`) and a bad email (`400` `pattern`, "Value does not match required pattern"). Today a duplicate is a database error and the pattern is hook code with its own message "Invalid email format". | yes: error codes and text | Data over code (rule 1); the API definition matches the table's constraint |
| C14 | A login name resolves to at most one user. Usernames are unique per tenant ignoring case, and a username may not equal another user's email. Lookup tries the email first, then the username. Today the match is `(email = ? OR username = ?)` and the first unordered row wins (`A/service/KeltaUserDetailsService.java:51-77`). | yes | Reference bug. Prod has 3 duplicate-username pairs and 2 usernames equal to another user's email: the converter's dry-run lists them |
| C15 | `lastLoginAt`, `loginCount` and `mfaEnabled` are `systemMaintained`: an API value answers `400` `systemMaintained` (spec 03 R6). Today an admin can write them. | yes | Only sign-in (and later MFA enrolment) knows these facts |
| C16 | Losing access goes through events. A user write that changes `status`, `profileId`, `userType`, `email` or `username` enqueues `kn.inval.principal.<userId>` in its transaction. The edge drops the cached principal and refuses the next request when the user is not `ACTIVE`; kn-identity ends the sessions. Today it is best-effort after-commit calls plus a `user:revoked:<tenant>:<user>` marker (`W/listener/UserSessionRevocationHook.java:23-37`). | no: same outcome, never lost | Rule 8: an event must not be lost (spec 05 C21) |
| C17 | Phase 1 ships each profile's system-permission grants read-only (`profile-system-permissions`, X1). `/api/me/permissions` answers `{}` for `objectPermissions` and `fieldPermissions` until Phase 2. | yes: empty maps | Phase 1 enforces only system permissions; R27 keeps the client permissive |
| C18 | `/api/me` and the principal are read per request by user id in a `TenantTx`. There is no profile-keyed permission cache (today `W/controller/UserPermissionsController.java:100-103`, `:157`). | no | One indexed read per request; no second invalidation path |
| C19 | In Phase 1 reading `users` needs `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS`. Today reads need the `users` collection grant or the Cerbos override permissions (`G/service/RouteConfigService.java:283-286`, `:348`); there are no object grants until Phase 2. | yes: a user admin with only `MANAGE_USERS` can list users | The user admin page is gated on `MANAGE_USERS` today |
| C20 | Sign-in refuses users of a tenant that is not routable. Today's login query never reads the tenant's status. | yes | Follows C3 |
| C21 | Create answers `503` `PACKAGE_NOT_CURRENT` while this pod's core package hash differs from `package_state` (during a rollout). | yes (rare) | Spec 03 Q20: only an up-to-date pod installs content |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET /api/whoami` | Its only caller is the client's custom-domain boot; custom domains are `later` | `W/controller/WhoAmIController.java:21-31`; `UI/context/TenantContext.tsx:9`, `:119-137`; no requests recorded in `inventory/usage/requests-30d.json` |
| `POST /api/tenants/{id}/admin-invite` and the transient `adminEmail` invite at create | Invites need kn-notify (Phase 2). Claim links replace them (C9, P2) | 0 requests in 30 days; `W/service/TenantAdminInviteService.java:18-33`; `W/listener/TenantProvisioningHook.java:329-344` |
| `POST /api/tenants/{id}/bootstrap-token` | Row `core.tenancy.bootstrap-token` is `later` | 0 requests in 30 days |
| Per-tenant `oidc_provider` seed row | kn-identity's issuer is its own configuration (slice 09a), not a core row per tenant | `W/listener/TenantProvisioningHook.java:259-279` |
| Cerbos policy sync at provisioning | Cerbos is replaced by Cedar (Phase 2) | `W/listener/TenantProvisioningHook.java:176-182` |
| `TenantManagementScopeFilter` | Replaced by the platform tenant API (C2) | `W/filter/TenantManagementScopeFilter.java:20-37` |
| The profile-keyed permission cache | Replaced by a per-request read (C18) | `W/controller/UserPermissionsController.java:100-103` |
| `LoginTrackingFilter` (login recorded by the worker on a request) | Sign-in records it once through core's internal API (R20) | `W/filter/LoginTrackingFilter.java:52`, `:366` |
| `platform_user` columns outside the API: `phone_number`, `email_verified`, `email_verification_token`, `email_verification_expires_at`, `welcomed_at` | Email verification and welcome mails are identity and notify features of later phases. Unused or write-only: | 0 phone numbers, 1 verified email, 113 `welcomed_at` set (a sent-mail marker with no reader in core) |
| User delete through the API | C12 | 0 user deletes in the setup audit trail since 2026-03-08 |
| `user:revoked:*` and `pat:revoked:*` markers | C16; PATs are Phase 2 | `W/listener/UserSessionRevocationHook.java:30-37` |
| Tenant schema named by slug | C7 | `HOOKS/TenantLifecycleHook.java:79-94` |
| Suspension dropping limits and IP-allowlist enforcement | Reference bug: suspension loosened security (C3) | `W/repository/BootstrapRepository.java:29-37` |
| Tenant delete | A later platform job (spec 02 Q11) | the client has no delete; `UI/pages/TenantsPage/TenantsPage.tsx` |
| Setting a user to `LOCKED` or `PENDING_ACTIVATION` from a Phase 1 flow | The enum keeps both values (spec 03), but no Phase 1 code sets them; JIT and delegated admin set `PENDING_ACTIVATION` (Phase 5 and later), and lockout lives in identity's credential row | 0 prod users in either status; `W/controller/InternalBootstrapController.java:459`; `W/controller/DelegatedUserAdminController.java:163` |

## 5. Open questions

### Product decisions for Craig

- **P1. What does suspending a tenant do?** *Recommendation:* a `SUSPENDED` tenant is not
  routable. Its URL answers like an unknown slug and its users cannot sign in (C3, C20). Its data
  is kept, and a platform admin reactivates it. Today suspension only stops enforcing limits
  and the IP allowlist, the opposite of what the UI's suspend dialog promises. No prod tenant
  has ever been suspended, so nothing depends on today's behavior.
- **P2. First access to a new tenant in Phase 1.** Today the admin claims the account through
  an invite mail. Phase 1 has no mail (kn-notify is Phase 2). *Recommendation:* kn-identity
  (slice 09a) mints a claim link for a user with no credential: single use, short-lived (a
  setting 09a names). A platform admin requests the link and hands it over. In Phase 2 kn-notify
  mails the same link. The alternative is to have no claim path until Phase 2, which leaves
  every tenant except the bootstrap one unusable in Phase 1, the acceptance stack included.
- **P3. Who may be a platform admin, and what happens to today's?** *Recommendation:* any
  `ACTIVE` `INTERNAL` user of a routable tenant, granted by a platform admin or by the
  bootstrap step. There is no special operator tenant in code (spec 02 Q9), and the last grant
  cannot be removed. The converter does not carry today's holders over. Today 17 users in 3
  tenants hold `MANAGE_TENANTS`, and the system tenant is not moved. The bootstrap admin grants
  the operators again after cutover. Craig should confirm the 3 tenants are expected.
- **P4. May a tenant admin rename its own tenant?** Today only a platform admin can. Nothing
  shows a need. *Recommendation:* no in Phase 1. If wanted later, the platform tenant API's
  `name` write gets a second, tenant-scoped route.

### Design calls (recommended; no decision needed unless Craig disagrees)

- **Q1. Path of the platform tenant API.** *Recommendation:* `/api/admin/tenants` and
  `/api/admin/platform-admins`. `admin` is already reserved under `/api`, so this needs no new
  reserved segment or slug. The other option was `/api/tenants` plus today's rebinding filter.
  That puts a cross-tenant branch into the generic CRUD path (rule 4).
- **Q2. How the platform API writes `tenants` and users.** *Recommendation:*
  - It uses the write pipeline's trusted entry: validation, defaults, hooks, history, events,
    without the read-only and system-maintained stages.
  - Changes to an existing tenant run in that tenant's `TenantTx`. Provisioning runs in one
    `PlatformTx` with an explicit tenant, like `apply_package`.
  - The audit columns stamp the platform admin's user id (no FK, spec 03 Q23).
  - Slice 08 names the entry. Spec 03 R4 and R6 already bind "API callers" only.
- **Q3. Data schema at provisioning (spec 07 Storage contract 1).** Spec 07 settles it: the
  DDL engine creates the schema on first use (`CREATE SCHEMA IF NOT EXISTS … AUTHORIZATION
  kn_platform`), and tenant provisioning creates nothing for it. *Recommendation:* keep that.
  Provisioning only writes `tenant.data_schema` (C7), so it runs no DDL and a failed create
  leaves no schema to clean up. A tenant with no collections has no schema, which is harmless.
  This spec's earlier draft created the schema in the provisioning transaction; it now follows 07.
- **Q4. Principal resolution and caching.** *Recommendation:*
  - Core reads the principal per request in the request's `TenantTx` (one indexed join of
    `platform_user`, `profile_system_permission` and the platform-admin registry), with no cache.
  - Only the edge caches, keyed by `(tenantId, userId)`, and drops entries on the three events
    in the internal API table.
  - This keeps one invalidation path, and a deactivated user's next request is refused within
    the broadcast delay (C16).
- **Q5. Invalidation subject.** *Recommendation:* the tenant `inval` event
  `kn.inval.principal.<userId>` (spec 05's `kn.inval.<cache>.<key>`, stream `KN_INVAL`), payload
  `{cache: "principal", key: <userId>}`. kn-identity reads the user's status through
  `/internal/principals/…` when it receives one. Slices 09b and 10 are its first consumers, as
  spec 05 planned.
- **Q6. Login lookup.** *Recommendation:* C14. The converter's dry-run lists every tenant with a
  duplicate username or a username equal to another user's email. The operator fixes them
  before cutover. Kelta Next refuses new ones.
- **Q7. One list of reserved slugs.** *Recommendation:* the setting `tenancy.reserved-slugs` is
  the list provisioning checks. Slice 10's route-table snapshot test asserts that every top-level
  path segment the edge serves is in the seeded default, so a new edge route cannot silently
  collide with a tenant. An operator may add entries (for example brand words).
- **Q8. Which profile the first admin gets.** *Recommendation:* the setting
  `tenancy.admin-profile` (seeded `System Administrator`), not a name in code (rule 1). A kn-core
  test asserts the seeded value names a core-package profile. When the named profile is missing
  after the install, provisioning rolls back and answers `500` (a configuration error, logged
  with the setting's key).
- **Q9. What the edge reads.** *Recommendation:* `/internal/tenants` returns status, and the edge
  applies `TenantStatus::is_routable` from kn-sdk-rust. So core and edge share one rule and the
  edge can answer `404` for a known but suspended slug without a call to core.
- **Q10. Reading users in Phase 1.** *Recommendation:* C19. Phase 2's object grants replace it.
- **Q11. Security handling of this slice.** The platform-admin grant, the users permission
  stage and `/api/me` are kn-core authz paths (agent guide rule 10). *Recommendation:* the
  kn-core implementation PR gets CODEOWNERS review and is never auto-merged, and this spec gets
  the reviewer bot like 09a, 09b and 10.
- **Q12. Slice order.** *Recommendation:* 06 depends on 03, 04 and 05 in `specs/p1/README.md`:
  - 04: the edition check, the default tier, the user defaults and `PrincipalScopes`.
  - 05: the outbox, `ConfigChanged` and `inval`.
  - 07 creates the data schema on first use (Q3), so it is not a dependency.
- **Q13. Users of a decommissioned tenant.** *Recommendation:* they stay, and cannot sign in
  (C20). 15 prod users sit in decommissioned tenants, which the converter does not move.

### Mismatches with specs 02–05

- **X1. Spec 03 Q2 (profile grants in Phase 2) against what Phase 1 needs.** Spec 03 Q2 ships
  the seven profiles in Phase 1 and their grants with `profile-system-permissions` in Phase 2.
  Three things in Phase 1 need each profile's system permissions:
  - spec 04's handler checks (`VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_USERS`; spec 04 §1
    Out of scope);
  - slice 10's route check (`API_ACCESS`, R26);
  - `/api/me/permissions` (R23, R25).

  ROADMAP Phase 1 also lists "profiles read". *Recommendation:* ship `profile-system-permissions`
  in Phase 1 with `readOnly: true`. Its table is created by this slice's migration, and its
  records are the seven profiles' grants from spec 03 Q2's list. Phase 2 lifts `readOnly` and
  adds the editor. Spec 03 Q2 then reads "grants ship read-only in Phase 1 (spec 06 X1)".
- **X2. Spec 03 Kernel contract: kernel declarations this slice changes.** Spec 03 keeps
  today's definitions "field for field" except where it says otherwise, and leaves endpoints and
  hooks to this slice. *Recommendation:* in its PR this slice changes the kernel declarations
  in `core-model`, and spec 03 gets a follow-up line listing them:
  - `tenants`: `readOnly: true` (C2) and `immutableFields: ["slug"]` (C5).
  - `users.email`: `unique: true` and `validation.pattern` (C13).
  - `users`: `lastLoginAt`, `loginCount` and `mfaEnabled` become `systemMaintained: true` (C15).
- **X3. Spec 03 Kernel contract, `userType`.** The enum is `INTERNAL`/`PORTAL`. Prod has 6
  `SERVICE` rows (5 active) and today's `CHECK` allows `SERVICE` (`MIG/V220…:21`). There is no
  conflict in Phase 1. *Recommendation:* Phase 4 adds `SERVICE` to the stored values, and the
  API enum stays without it (R21). The converter imports `SERVICE` rows only after Phase 4.
- **X4. Spec 02 §6 R9 test map.** It names "slice 06's tenant registry" as the first repository
  tested under `predicate_only_tx`. The registry loads every tenant in a `PlatformTx`, with no
  tenant predicate to test. *Recommendation:* the first `predicate_only_tx` repositories are this
  slice's users repository and the `/api/me` principal read (both `TenantTx`). Spec 02's line is
  updated to say so.
- **X5. Spec 04 R2 and its draft.** A member's `PATCH /api/tenants/{id}` answers `403`. With C2
  the code is `READ_ONLY_COLLECTION`, and it is answered for every caller before the body is
  parsed. This is consistent with spec 04's draft, which checks only the status. The
  malformed-body case relies on slice 08 running the read-only stage before parsing.
  *Recommendation:* no change to spec 04; slice 08 keeps that order.
- **X6. Spec 04 Q26 (a profile or user delete removes its setting values first).** This is
  moot in Phase 1: spec 04 Q29 removed profile and user values, and this slice deletes no user
  or profile (C12). *Recommendation:* no change.
- **X7. Spec 04 Q23 and Terms.** "If slice 06 creates an operator tenant": it does not (P3). The
  grant is the platform table that Q23 recommends. `PrincipalScopes` gets its flag from the
  platform-admin registry. No mismatch.
- **X8. Spec 05 Q4 (kn-identity writes no core table until 09a decides).** The internal API
  gives 09a sign-in and login recording with no core table write by kn-identity.
  *Recommendation:* 09a adopts it, and spec 05 Q4's open point closes there.

## 6. Test map

`@contract` covers only `/api/me` (R22–R26, R28). Tenant resolution (R6) is contract but its
`@contract` test is slice 10's (`edge.tenant-resolution`); this slice adds a Kelta Next case for
the routable rule. Every other rule is a Kelta Next test (spec 03 Q22: system-collection and
admin APIs are not contract). Drafts: `acceptance-drafts/p1-06/`.

| Rule | Test | Where |
|---|---|---|
| R1 | `tenants.spec.ts › create trims and lower-cases the slug` | `kn-acceptance` `kn/api/` (not yet run) |
| R2 | `tenants.spec.ts › create refuses a slug outside the pattern`, `› create refuses a duplicate slug`; `core_tenancy::provision::tests::slug_rules` | `kn-acceptance` `kn/api/`; kn-core unit |
| R3 | `tenants.spec.ts › create answers an ACTIVE tenant`; `provisioning.sh › a created tenant is ACTIVE with its data schema name`, `› a created tenant has the current core package`, `› a created tenant has one admin on the admin profile` | `kn-acceptance` `kn/api/`, `kn/platform/` |
| R4 | `provisioning.sh › a created tenant has one admin on the admin profile`; `tenants.spec.ts › the first admin can claim the tenant` (runs when 09a lands) | `kn-acceptance` `kn/platform/`, `kn/api/` |
| R5 | `tenants.spec.ts › a platform admin lists every tenant`, `› a platform admin changes name and edition`, `› suspend and reactivate` | `kn-acceptance` `kn/api/` |
| R6 | slice 10's `@contract` case (unknown slug is 404); `tenants.spec.ts › a decommissioned tenant is not routable` | `kn-acceptance` `api/` (slice 10); `kn/api/` |
| R7 | spec 03's `system-collections.spec.ts › tenants lists only the caller's tenant`; spec 04's `tenant-settings.spec.ts › another tenant's row is 404` | `kn-acceptance` `kn/api/`, `kn/platform/` (drafted there) |
| R8 | spec 04's `tenant-settings.spec.ts › anonymous tenant view has only name and slug` | `kn-acceptance` `kn/platform/` (drafted there) |
| R9 | `tenants.spec.ts › a tenant admin cannot use the platform tenant API`; spec 04's `› member cannot write tenant settings` | `kn-acceptance` `kn/api/`, `kn/platform/` |
| R10 | `tenants.spec.ts › a decommissioned tenant keeps its slug` | `kn-acceptance` `kn/api/` |
| R11 | `core_tenancy::api::tests::status_change_runs_in_the_target_tenant_tx` | kn-core integration (Postgres) |
| R12 | `users.spec.ts › create trims and lower-cases the email`, `› an update lower-cases the email`, `› an email outside the pattern is refused` | `kn-acceptance` `kn/api/` |
| R13 | `users.spec.ts › a duplicate email is refused, whatever its case` | `kn-acceptance` `kn/api/` |
| R14 | `users.spec.ts › defaults fill a new user` | `kn-acceptance` `kn/api/` |
| R15 | `users.spec.ts › a member cannot write users`; `core_identity_data::users::tests::atomic_operations_check_the_permission` | `kn-acceptance` `kn/api/`; kn-core integration |
| R16 | spec 03's `kn/api/validation.spec.ts` (R7 there) and `users.spec.ts › userType cannot change` | `kn-acceptance` `kn/api/` |
| R17 | `users.spec.ts › a deactivated user's token stops working` (runs when 09a and 10 land) | `kn-acceptance` `kn/api/` |
| R18 | `users.spec.ts › ANONYMIZED cannot be set through the API` | `kn-acceptance` `kn/api/` |
| R19 | `core_identity_data::internal::tests::lookup_matches_email_then_username`, `::lookup_skips_inactive_and_service_users`; slice 09a's sign-in suites | kn-core integration; 09a |
| R20 | `core_identity_data::internal::tests::record_login_sets_last_login_and_count` | kn-core integration |
| R21 | `users.spec.ts › SERVICE cannot be created through the API`; `core_identity_data::users::tests::service_user_update_and_delete_refused` (fixture row) | `kn-acceptance` `kn/api/`; kn-core integration |
| R22 | `me.spec.ts › identity answers the caller @contract`, `› a member's identity is its own @contract` | `kn-acceptance` `api/` `@contract` (today's Kelta first) |
| R23 | `me.spec.ts › permissions answers the three maps @contract` | `kn-acceptance` `api/` `@contract` |
| R24 | `core_identity_data::me::tests::no_profile_gives_empty_maps`. No black-box case: a caller with no profile holds no `API_ACCESS`, so the route check answers `403` first (R26) | kn-core unit |
| R25 | `me.spec.ts › a tenant admin holds its admin permissions @contract`, `› a member's permissions are its profile's @contract` | `kn-acceptance` `api/` `@contract` |
| R26 | `me.spec.ts › without a token /api/me is 401 @contract` | `kn-acceptance` `api/` `@contract` |
| R27 | `me.spec.ts › what /api/me says matches what the API enforces` (Kelta Next) | `kn-acceptance` `kn/api/` |
| R28 | `me.spec.ts › a platform admin holds MANAGE_TENANTS @contract` | `kn-acceptance` `api/` `@contract` |
| C1 | `provisioning.sh › a failed create leaves nothing` (needs `ALLOW_MUTATION`); `core_tenancy::provision::tests::failure_rolls_back_everything` | `kn-acceptance` `kn/platform/`; kn-core integration |
| C2 | `tenants.spec.ts › tenants is read-only through the generic API`, `› a tenant admin cannot use the platform tenant API`; router snapshot of `/api/admin/tenants` | `kn-acceptance` `kn/api/`; kn-core route-table snapshot |
| C3 | `tenants.spec.ts › a suspended tenant is not routable` | `kn-acceptance` `kn/api/` |
| C4 | `tenants.spec.ts › status transitions are checked`; `core_tenancy::lifecycle::tests::transition_table` | `kn-acceptance` `kn/api/`; kn-core unit |
| C5 | `tenants.spec.ts › the slug cannot change` | `kn-acceptance` `kn/api/` |
| C6 | `tenants.spec.ts › create refuses a reserved slug` | `kn-acceptance` `kn/api/` |
| C7 | `provisioning.sh › a created tenant is ACTIVE with its data schema name` | `kn-acceptance` `kn/platform/` |
| C8 | `provisioning.sh › a created tenant has one admin on the admin profile`; `core_tenancy::provision::tests::admin_profile_setting_names_a_package_profile` | `kn-acceptance` `kn/platform/`; kn-core unit |
| C9 | `tenants.spec.ts › the first admin can claim the tenant` (runs when 09a lands) | `kn-acceptance` `kn/api/` |
| C10 | `tenants.spec.ts › platform admins are granted and revoked`, `› the last platform admin cannot be removed`; `me.spec.ts › a platform admin holds MANAGE_TENANTS @contract`; `core_tenancy::grant::tests::profile_rows_never_confer_the_grant` | `kn-acceptance` `kn/api/`, `api/`; kn-core integration |
| C11 | `tenants.spec.ts › create answers an ACTIVE tenant` (the new slug answers within `SETTLE_MS`) | `kn-acceptance` `kn/api/` |
| C12 | `users.spec.ts › users cannot be deleted through the API` | `kn-acceptance` `kn/api/` |
| C13 | `users.spec.ts › a duplicate email is refused, whatever its case`, `› an email outside the pattern is refused` | `kn-acceptance` `kn/api/` |
| C14 | `users.spec.ts › a duplicate username is refused`, `› a username equal to another user's email is refused`; `core_identity_data::internal::tests::lookup_matches_email_then_username` | `kn-acceptance` `kn/api/`; kn-core integration |
| C15 | `users.spec.ts › login fields are system-maintained` | `kn-acceptance` `kn/api/` |
| C16 | `core_identity_data::users::tests::status_change_enqueues_principal_inval` (in the write's transaction; none on a rolled-back write); `users.spec.ts › a deactivated user's token stops working` | kn-core integration; `kn-acceptance` `kn/api/` |
| C17 | `me.spec.ts › Phase 1 object and field permissions are empty` (`KN_PHASE` 1 only); `provisioning.sh › profile grants are installed read-only` | `kn-acceptance` `kn/api/`, `kn/platform/` |
| C18 | `core_identity_data::me::tests::reads_the_principal_per_request` (a profile change shows on the next call with no event) | kn-core integration |
| C19 | `users.spec.ts › a member cannot write users` (and cannot read them) | `kn-acceptance` `kn/api/` |
| C20 | `core_identity_data::internal::tests::lookup_refuses_users_of_a_suspended_tenant` | kn-core integration |
| C21 | `core_tenancy::provision::tests::refuses_while_the_package_is_behind` | kn-core integration |
| X4 | every users and `/api/me` repository test under `predicate_only_tx` (by-id read and update of tenant B's user return nothing) | kn-core integration |

## 7. Contracts touched

kn-protocol:

- `openapi/core/me.yaml` (new): `GET /api/me/identity`, `GET /api/me/permissions`, with the
  schemas `me-identity` and `me-permissions` (R22–R25). External contract: a change needs Craig.
  It matches kn-acceptance's shapes `api/tests/__shapes__/endpoints/apps-me.spec.ts/me-identity.json`
  and `me-permissions.json`.
- `openapi/core/platform-admin.yaml` (new): `/api/admin/tenants`, `/api/admin/tenants/{id}`,
  `/api/admin/platform-admins`, `/api/admin/platform-admins/{id}`.
- `openapi/internal/tenancy.yaml` (new): `/internal/tenants`, `/internal/tenants/{id}`,
  `/internal/principals/{tenantId}/{userId}`, `/internal/users/lookup`,
  `/internal/users/{userId}/logins`. Generated Rust types are used by kn-edge and kn-identity.
- `openapi/core/system-collections.yaml` (slice 03's generated file): `tenants` read-only,
  `users` without `DELETE`, `profile-system-permissions` read-only.
- Events (slice 03's `config-changed.v1` and spec 05's `cache-invalidated.v1`; no new schema):
  - `kn.config.tenants.changed.<tenantId>`;
  - `kn.config.profile-system-permissions.changed.<tenantId>`;
  - the platform event `kn.config.platform-admins.changed`;
  - `kn.inval.principal.<userId>`.

  The event catalog's subject list gains them.
- `errors.yaml`:
  - new codes `PACKAGE_NOT_CURRENT` (503), `INVALID_STATUS_TRANSITION` (409),
    `LAST_PLATFORM_ADMIN` (409);
  - new constraint code `reserved`;
  - kept code `USER_ANONYMIZED` (409).
- Core package: setting definitions `tenancy.reserved-slugs` and `tenancy.admin-profile`; the
  `profile-system-permissions` collection and its records (X1).
- kn-sdk-rust: `TenantStatus` with `is_routable` (shared by core and edge, Q9).

## 8. Docs to update

- kn-core:
  - `docs/schema.md`: `platform_admin`, `profile_system_permission`, the `tenant` slug `CHECK`,
    the `platform_user` indexes.
  - `CLAUDE.md`: the `core-tenancy` and `core-identity-data` crates and the internal API.
  - `.claude/docs/tenancy.md` (new): provisioning, statuses, the platform-admin grant.
- `inventory/features.yaml`:
  - `core.tenancy.tenants`: owns `/api/admin/tenants` and `/api/admin/platform-admins` instead of
    `endpoint:worker:POST /api/tenants/{id}/admin-invite` (C9, moved to 09a's claim link); tests
    this spec's §6.
  - `core.identity-data.users`: tests.
  - `core.identity-data.me`: tests (the `@contract` rows), and notes drop "planned:" once they pass.
  - `edge.tenant-resolution`: `/internal/tenants` replaces `/internal/tenants/slug-map` (C11).

  Each row turns green when its `@contract` tests pass on both stacks and its Kelta Next tests
  pass on Kelta Next.
- `specs/p1/README.md`: row 06 depends on 03, 04, 05 (Q12); status.
- Follow-ups for their owners, not edited here:
  - spec 03 Q2 and Kernel contract (X1, X2);
  - spec 02's §6 R9 line (X4);
  - spec 05 Q4 when 09a adopts the internal API (X8).
- kn-acceptance:
  - `api/README.md`'s `@contract` table gains the `/api/me` rows.
  - `api/support/tenants.ts` `provisionTenant` gets a Kelta Next branch: `POST
    /api/admin/tenants`, which answers `ACTIVE` at once, then the 09a claim link instead of the
    invite mail (a fixture, not contract).
- This status line.
