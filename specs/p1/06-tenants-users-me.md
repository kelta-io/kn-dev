# P1.06 — Tenants, users, `/api/me`

> **Current contract:** For the current caller response, see [P2/40](../p2/40-jsonapi-conformance.md) for the JSON:API resources, [P8/27 R20–R21](../p8/27-workspace-home-notifications.md) for the own profile and editable fields, [P9/02 R27](../p9/02-assignments-and-tokens.md) for organization binding, and [P10/09 R33](../p10/09-wire-ids.md) for caller and relationship wire IDs.

> **Status:** ✅ Built (2026-11-01). Merged: kelta-io/kn-sdk-rust#9 `v0.7.0`, kelta-io/kn-core#8 `v0.7.0`, kelta-io/kn-protocol#6 and #7, kelta-io/kn-acceptance#12, and kn-dev (this spec's build PR); after Craig's review, kelta-io/kn-sdk-rust#8 (the assertion verifier, released as `v0.8.1` after a rebase on `v0.8.0`) and kelta-io/kn-core#9 (core-authz, released as `v0.10.0`: `v0.9.0` went to kn-core#11 in a race). Slice 08 built the anonymous `/api/tenants` view left here; atomic operations are a later inventory row (spec 08 §9). §9 "As built" lists what differs from the text, marked "(build 2026-11-01)".
> Spec reviewed 2026-11-01 by the reviewer bot (kn-dev#33 comment 6555568220) and the main Claude session under Craig's delegation: all findings accepted, P1–P4 and Q1–Q13 accepted as amended. Security slice (Q11): Craig reviews this spec and every PR that touches a security path; those PRs carry a CODEOWNERS entry and never auto-merge, and every other PR of the slice auto-merges (build 2026-11-01: rule 10 by path). The security paths are: the `Kn-Assertion` verifier and its test signer; core's permission stages and grant checks; the platform-admin grant and revoke API and `LAST_PLATFORM_ADMIN`; the internal-API caller check; principal resolution; the claim-link mint permission (slice 09a); `core_settings::authz`.
> Written for spec 02's new database (no system tenant, no shared rows, tenant and platform
> tables, `uuid` ids, each slice's own migration) and Craig's principles of 2026-11-01: keep
> every job today's Kelta does, with the simplest sound design; make data of what a tenant or
> operator could want different; do not build what production never used.
> **Repos:** kn-core, kn-sdk-rust, kn-protocol (review 2026-11-01: kn-sdk-rust holds `TenantStatus` and the assertion verifier) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** subagent of kn-dev orchestrator session, 2026-11-01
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
2026-11-01; no identifier is copied here. "Finding N" is item N of the review comment named in
the status line.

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
- **Caller identity** (review 2026-11-01, finding 2): the verifier of the edge-signed
  assertion in kn-sdk-rust `kn-service`, and how core builds its caller and spec 03's `Actor`
  from it (Caller identity contract, C22).
- **The internal tenancy API** (`/internal/tenants…`, `/internal/principals…`,
  `/internal/users…`): what kn-edge (slice 10) and kn-identity (slices 09a, 09b) read from core.
  Neither process reads a core table (spec 04 C21, spec 05 Q4).
- One kn-core migration, `NNNN_tenants_users.sql` (head + 1 when the slice lands).

Gate suites moved: the `@contract` rows for `/me` (Phase 1 gate: "the `@contract` rows for
record CRUD, tenant resolution, `/me`, …"). Tenant resolution's `@contract` row belongs to slice
10 (`edge.tenant-resolution`); this slice supplies its data. Every Phase 1 journey signs in as a
user that this slice's provisioning or users API created.

Out of scope, owned elsewhere:

- **Slice 10:** tenant resolution at the edge, JWT and PAT authentication, the route check, and
  the assertion signer (Caller identity contract).
- **Slices 09a and 09b:** credentials, sign-in, claim links (P2), sessions and token revocation.
- **Slice 07 and spec 02 Q10:** the data schema's contents and its name rule.
- **Phase 2:**
  - `core.authz.profiles`: profiles' object and field permissions, Cedar and the permissions
    catalog. It lifts the Phase 1 read-only flag of `profiles` and `profile-system-permissions`
    (C25, X1).
  - `core.identity-data.invites-resets`: invites and admin password reset, with kn-notify.
  - Setting another tenant's protected values (spec 04 Q23; X10).
- **Later:**
  - Self-profile `/api/me/profile` (`core.identity-data.self-profile`).
  - Anonymization (`core.identity-data.anonymization`).
  - Custom domains and `/api/whoami`.
  - Tenant deletion (a later platform job, spec 02 Q11).
- **Phase 5:** portal sign-in and JIT provisioning.
- **Phase 4:** module service principals (`SERVICE` users) and per-caller internal credentials
  (spec 04 Q6).
- **Phase 6:** sandboxes (`parentTenantId`, kn-environments).
- **The feature that creates them:** per-tenant database logins (spec 02 Q3).

Dependencies: slice 03 (kernel, write pipeline, `apply_package`, `package_state`, the `Actor`),
slice 04 (edition check, `tenancy.default-tier`, the user locale and timezone defaults,
`PrincipalScopes`), slice 05 (outbox, `ConfigChanged`, `inval` events). `specs/p1/README.md`
lists 03, 04 and 05 (Q12; review 2026-11-01).

### Terms

| Term | Meaning |
|---|---|
| tenant registry | The in-process `ConfigRegistry` of every tenant row: id, slug, status, edition and data schema. |
| routable | (new) A tenant whose status is `ACTIVE`. Only a routable tenant answers requests or lets its users sign in (C3, P1). The rule is one function, `TenantStatus::is_routable`, in kn-sdk-rust, used by core and the edge. |
| provisioning | Creating a tenant. One `PlatformTx` writes the tenant row, the core package and the first admin user, then commits (C1). |
| assertion | (review 2026-11-01) The short-lived ES256 JWT that the edge signs for every request it forwards, in the header `Kn-Assertion`. A service learns its caller only from it (Caller identity contract, C22). |
| effective grant | (review 2026-11-01) A `platform_admin` row that is not revoked, whose user is `ACTIVE` in a routable tenant. `LAST_PLATFORM_ADMIN` counts effective grants (C10). |
| platform admin | (spec 04 Terms; review 2026-11-01) A principal whose user holds an effective grant. The grant is platform data. No tenant can confer it on itself (C10), and only platform admins manage a grant holder's account (C23). |
| principal | The signed-in caller as core sees it: tenant id, user id, email, user type, status, profile id, the profile's system permissions, and the platform-admin flag. Core reads it by the verified assertion's `tid` and `sub` (C22). |
| trusted write | (review 2026-11-01, finding 11) A write through slice 08's write pipeline whose actor is not an API caller: spec 03's `Actor::PlatformAdmin` (the platform tenant API, provisioning included) or `Actor::Platform` (`migrate`, a package install). Spec 03's stage 1 (read-only, R4 there) and stage 4 (system-maintained, R6 there) bind `Actor::User` only; every other stage runs (Q2). |

### Tables and migration

`NNNN_tenants_users.sql` follows spec 02's conventions. `kn_db::testing::check_catalog` checks
them. Kernel tables and columns are spec 03's: that slice's migration creates `platform_user`
and `profile`, and adds `name`, `edition`, `status` and `parent_tenant_id` to `tenant`. The
Converter column says what `kn-migrate-from-kelta` (Phase 7) does with a moving tenant's rows,
in addition to spec 03's Tables section.

| Table | Kind | This migration | Today's source | Converter |
|---|---|---|---|---|
| `tenant` | self-scoped (spec 02 `0001`) | `CHECK (slug ~ '^[a-z][a-z0-9-]{1,61}[a-z0-9]$')`; `0001` has only `UNIQUE` and a length check. No new column. | `tenant` (`MIG/V1__baseline.sql:2532-2555`, `:4607`) | Spec 03. Also: the row is imported with status `PROVISIONING` and set `ACTIVE` when the import ends (C4). `DECOMMISSIONED` tenants (15 in prod, all sandboxes) are not moved. |
| `platform_user` | tenant | `UNIQUE (tenant_id, email)`. (review 2026-11-01, finding 19) `CHECK (email = lower(email))`, so case variants cannot exist. A unique index on `(tenant_id, lower(username))` where `username` is not null. An index on `(tenant_id, status)`. | `platform_user` (`MIG/V1__baseline.sql:1907-1934`, `:4999`) | Spec 03. Also: imported rows are not re-validated (5 prod users have an email with no `@`; the pattern runs only when `email` is next written). (review 2026-11-01, finding 19) Emails are lower-cased on import. The dry-run report lists, and a decision is needed before cutover for: emails that collide once lower-cased, duplicate usernames ignoring case, a username equal to another user's email ignoring case (C14), and usernames outside the username pattern. `SERVICE` rows wait for their module (Phase 4 and 6). `phone_number`, `email_verified`, `email_verification_token`, `email_verification_expires_at` and `welcomed_at` are dropped (§4). |
| `profile_system_permission` | tenant; child of `profile` | (X1) `id`, `tenant_id`, `profile_id` (composite FK to `profile`, `ON DELETE CASCADE`), `permission_name` (`text`, ≤ 100), `granted` (`boolean`), the audit columns; `UNIQUE (tenant_id, profile_id, permission_name)` | `profile_system_permission` (6873 rows in 29 tenants) | The tenant's rows for core permissions (X1 lists them). `MANAGE_TENANTS` rows are dropped (C10). Module permission rows move with their module (Phase 6). |
| `platform_admin` | platform | `id`, `grantee_tenant_id`, `grantee_user_id`, `created_at`, `created_by` (`uuid`, no FK, spec 03 audit rule); (review 2026-11-01, finding 9) `revoked_at` and `revoked_by` (nullable; a revoke keeps the row, C26); FK `(grantee_tenant_id, grantee_user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT`; `UNIQUE (grantee_tenant_id, grantee_user_id) WHERE revoked_at IS NULL`. RLS forced, no policy. The columns are not named `tenant_id`: a platform table has no `tenant_id` (spec 02 convention 4; like `tenant_db_role.pinned_tenant_id`). This slice declares it as the platform resource `platform-admins` (spec 03 Terms; finding 15). The registry loads only rows with `revoked_at IS NULL`. | none. Today the grant is the profile permission `MANAGE_TENANTS` (17 prod users in 3 tenants hold it). | Nothing. The system tenant is not moved (spec 03 C26). After cutover the bootstrap admin (slice 09a) grants the operators' users (P3). |

### Caller identity contract (review 2026-11-01, finding 2)

Core learns who calls only from an assertion that the edge signs. Slice 06 builds the verifier;
slice 10 builds the signer. Today the gateway stamps identity headers (`X-User-Profile-Id` and
others) that the worker trusts, and a write with no identity headers is admitted as internal
(`W/listener/IdentityCollectionGuardHook.java:42`, `:138-140`): any pod that reaches the
worker's port can act as any user (C22).

- **The assertion.** For every request it forwards to a service, the edge (slice 10) signs a
  short-lived JWT and sends it in the header `Kn-Assertion`:
  - algorithm ES256, signed with `aws-lc-rs`; the JWT header's `kid` is the RFC 7638
    thumbprint of the signing key's public key;
  - claims: `iss` = `kn-edge`; `aud` = the target service name (`kn-core`, `kn-identity`, …);
    `iat`; `exp` at most 60 s after `iat`; `tid` = the resolved tenant id; and, when the request
    is authenticated, `sub` = the user id and `amr` = `oidc` or `pat`.
- **Stripping.** Before it forwards a request, the edge removes any client-supplied
  `Kn-Assertion` and every identity-like header (`X-User-*`, `X-Tenant-*`, `X-Forwarded-User`
  and the like; slice 10 names the full list).
- **Verification.** Every service verifies the assertion with one shared verifier in kn-sdk-rust
  `kn-service` (`kn_service::assertion`). It checks:
  - the signature, against `KN_ASSERTION_PUBLIC_KEYS`. This is a bootstrap value: one or more
    PEM P-256 public keys, so a key can rotate (the edge signs with a new key once every service
    lists it; the old key is removed after). It is bootstrap because services need it before
    the settings service is reachable (ROADMAP → Guiding rule 5). The `kid` picks the listed
    key; an unknown `kid` fails.
  - `iss`, and `aud` against the service's own name.
  - `exp`, allowing 5 s of clock skew. An assertion whose `exp` is more than 60 s after `iat`
    fails.
  - `tid` must equal the tenant of the URL the request addresses. Core resolves the URL's
    `/<slug>` prefix through its tenant registry.
- **Refusals.** A missing or invalid assertion answers `401` `UNAUTHORIZED`. Exceptions:
  - the actuator health endpoints (`/actuator/health/**`) need no assertion;
  - routes that the registry declares public still need an assertion, with `tid` only (no
    `sub`), for example the anonymous tenant view (R8).

  The internal API (`/internal/**`) is not an edge route. The edge never forwards it, and it
  authenticates with `KN_INTERNAL_TOKEN` instead (Internal tenancy API).
- **No other source.** Core never reads `X-User-*`, `X-Tenant-*` or any similar header. A request
  without a verified `sub` is anonymous. A missing identity never means "internal" or "trusted".
- **The actor.** The `Actor` that core passes to the write pipeline is spec 03's (finding 11;
  the slice 03 build adds it to spec 03's pipeline). This spec does not redefine it. Core builds
  it only from a verified assertion: `Actor::User` for an API caller, and
  `Actor::PlatformAdmin` on the platform tenant API once the grant check passed.
  `Actor::Platform(label)` is for platform writes that have no request (`migrate`, a package
  install). No write is actor-less.
- **Order in core.** For a forwarded request, core:
  1. verifies the assertion (`401`);
  2. resolves the URL's tenant (`404` `TENANT_NOT_FOUND` when it is unknown or not routable,
     C24);
  3. compares `tid` with it (`401`);
  4. on a non-public route, reads the principal by `sub` in the request's `TenantTx` (`401`
     when the user is missing or not `ACTIVE`, C24).
- **Tests before slice 10.** Phase 1 tests that run before slice 10 lands sign with a test
  signer (`kn_service::assertion::testing::TestSigner`). The test lists its public key in
  `KN_ASSERTION_PUBLIC_KEYS`. (slice p1/10 wiring, 2026-11-01) Slice 10 has landed in `kn`:
  `kn`'s tests and the kn-acceptance suites reach core through the edge with real access tokens;
  a service's own integration tests still sign with the test signer.
- Spec 01's bootstrap table gains a `KN_ASSERTION_PUBLIC_KEYS` row when this slice is built
  (§8). Slice 10 adds the signing key's bootstrap value.

### Tenant lifecycle contract

**Create** (`POST /api/admin/tenants`, platform admin only). Body attributes:

- `slug`, `name` and `adminEmail` are required.
- `edition`, `adminFirstName` and `adminLastName` are optional.

(review 2026-11-01, finding 16) The write is built from an allow-list: `slug`, `name` and
`edition` for the tenant, and the three `admin…` attributes for the first admin. Every other
attribute is ignored, including `status` and `parentTenantId`.
In one `PlatformTx` labelled `tenant-provision`:

1. Refuse with `503` `PACKAGE_NOT_CURRENT` (retryable) when this pod's embedded core package
   hash differs from `package_state` (spec 03 Q20; C21).
2. Trusted write of the `tenants` row with a new UUIDv7 id:
   - The slug is trimmed and lower-cased (R1), then checked against the kernel rules (R2) and the
     reserved segments (C6). A concurrent duplicate slug (`23505`) answers `400` `unique`, never
     `500` (finding 16).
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
6. Commit. On the writing pod the tenant registry applies the local echo. The edge, kn-identity
   and every other pod apply the broadcast (C11).

The actor of steps 2 and 4 is `Actor::PlatformAdmin`, which stamps `NULL` in the new tenant
(C26). The create writes one `security` log line (C26). The answer is `201` with the tenant
document and `meta.adminUserId`. Any error rolls the whole transaction back and leaves no row:
there is no `PROVISIONING` tenant to repair (C1).

**Status** (`PATCH /api/admin/tenants/{id}` with `status`). The allowed transitions are
`ACTIVE → SUSPENDED`, `SUSPENDED → ACTIVE`, and `ACTIVE` or `SUSPENDED → DECOMMISSIONED`.
`DECOMMISSIONED` is terminal and keeps the slug taken. `PROVISIONING → ACTIVE` is the converter's
alone. Any other transition answers `409` `INVALID_STATUS_TRANSITION` (C4). The write runs in the
target tenant's own `TenantTx` (rule 4: the registry gives its `TenantScope` whatever its status).
It is a trusted write with history, and it emits `ConfigChanged` `updated`. (review 2026-11-01)
A change that takes the tenant out of `ACTIVE` answers `409` `LAST_PLATFORM_ADMIN` when it would
leave no effective grant (C10, finding 7). Every status change writes one `security` log line
(C26).

**Other changes** (`PATCH /api/admin/tenants/{id}` with `name` or `edition`): a trusted write in
the target tenant's `TenantTx`. `slug` is immutable (C5): a different value answers `400`
`immutable` (spec 03 R7). (review 2026-11-01, finding 16) A PATCH is built from the allow-list
`name`, `edition` and `status`; every other attribute except `slug` is ignored. Any PATCH of a
`DECOMMISSIONED` tenant answers `409` `INVALID_STATUS_TRANSITION`.

**Delete**: not offered (spec 02 Q11). `DELETE /api/admin/tenants/{id}` answers `405`.

### Platform tenant API (C2)

Only a platform admin may call it. Anyone else gets `403` `FORBIDDEN`, detail `Platform admin
required`, checked before the body is read. (review 2026-11-01, finding 3) The check re-reads
the caller's grant row (`platform_admin` by `(tenant id, user id)`, not revoked) in a `PlatformTx`,
never the registry, so a revoke stops the caller at once. Core has already refused a caller that
is not `ACTIVE` or whose tenant is not routable (C24). It is reachable through any tenant URL the
platform admin is signed in to, like spec 04's platform routes (spec 04 Q23 follow-up). `admin` is
already a reserved `/api` segment (spec 04, Value API), so no collection can shadow it.

**Reads of the tenant list** (review 2026-11-01, finding 8). The `tenant` table is the platform's
list of tenants (self-scoped, spec 02). Three readers read it whole, each in one labelled
`PlatformTx` that reads no tenant table: the registry loader (`tenant-registry`), the internal
tenant reads (`internal-tenants`) and `GET /api/admin/tenants` (`tenants-list`). Agent guide rule
4 and spec 02 R7 name only `migrate` and the outbox relay; they gain "reads of the tenant list"
(X9). Every other cross-tenant step below loops tenants, one `TenantTx` each.

| Method | Path | Does |
|---|---|---|
| GET | `/api/admin/tenants` | Every tenant, as JSON:API `tenants` documents with `id`, `slug`, `name`, `edition`, `status`, `parentTenantId`, `createdAt`, `updatedAt`. Filters `filter[status][eq]`, `filter[slug][eq]`; `page[number]`, `page[size]` (clamped like slice 08's list). Ordered by `slug`. One `PlatformTx` labelled `tenants-list`. |
| GET | `/api/admin/tenants/{id}` | One tenant, or `404`. |
| POST | `/api/admin/tenants` | Provisioning (above). |
| PATCH | `/api/admin/tenants/{id}` | `name`, `edition`, `status` (above). |
| GET | `/api/admin/platform-admins` | Every grant that is not revoked: `granteeTenantId`, `granteeUserId`, the user's `email` and the tenant's `slug`, `createdAt`. (review 2026-11-01, finding 8) It reads `platform_admin` in a `PlatformTx`, then each grantee's email in that tenant's `TenantTx`, one per grantee tenant. The slug comes from the tenant registry (slugs never change, C5). |
| POST | `/api/admin/platform-admins` | `{granteeTenantId, granteeUserId}` → `201` with the grant (type `platform-admins`). The user must be an `ACTIVE` `INTERNAL` user of a routable tenant (else `400` with a pointer). A duplicate of a grant that is not revoked answers `409` `DUPLICATE`. (review 2026-11-01, finding 8) It reads the grantee in the grantee tenant's `TenantTx` with a share lock on the user row, then inserts the row in a `PlatformTx`, and holds the share lock until that commits (C23). Emits the platform event `kn.config.platform-admins.changed` and one `security` log line (C26). |
| DELETE | `/api/admin/platform-admins/{id}` | Revokes a grant → `204`: (review 2026-11-01, finding 9) it sets `revoked_at` and `revoked_by` and keeps the row. A grant already revoked answers `404`. A revoke that would leave no effective grant answers `409` `LAST_PLATFORM_ADMIN` (below). Emits the platform event and one `security` log line. |

**`LAST_PLATFORM_ADMIN`** (review 2026-11-01, finding 7). `409` `LAST_PLATFORM_ADMIN` refuses any
write that would leave no effective grant:

- a grant revoke;
- a status change that takes a tenant whose users hold grants out of `ACTIVE`;
- a users write that moves a grant holder out of `ACTIVE` (only a platform admin can make one,
  C23).

The writing transaction first takes one transaction-scoped advisory lock (`pg_advisory_xact_lock`
on a fixed platform key), then counts effective grants other than the ones it removes. The count
reads like the grant list: `platform_admin` in a `PlatformTx`, then each grantee in its tenant's
`TenantTx`, and the tenant's status from the tenant list. The lock serializes the three writers,
so two concurrent revokes cannot both succeed. The recovery when every platform admin is lost
anyway (for example a deleted identity credential) is the `kn-core` command that runs 09a's
bootstrap grant (`grant_platform_admin`).

**Security log** (review 2026-11-01, finding 9). Every grant, revoke, tenant create and tenant
status change writes one structured `tracing` event with target `security` at INFO: the actor's
tenant id and user id, the action, and the target (tenant id, and user id for a grant). It never
holds an email or a token.

### Users contract

The `users` kernel collection (spec 03; table `platform_user`; kind `data`) keeps generic CRUD
through `/api/users`, with these rules in its write path (validator hooks and permission
stage, so they hold for every write path, atomic operations and import included):

- **Permission.** (review 2026-11-01, findings 11 and 17) The users permission stage runs right
  after the read-only stage (spec 03 stage 1), before coercion and validation. A refused caller
  never learns from a validation error whether an email exists. It checks `Actor::User`: a
  create or update needs the principal's `MANAGE_USERS` or `MODIFY_ALL_DATA`. Without either it
  answers `403` `FORBIDDEN`, detail `Insufficient permissions to modify users` (R15). It admits
  `Actor::PlatformAdmin` and `Actor::Platform`. A read needs `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or
  `MANAGE_USERS` until Phase 2 adds object grants (C19). The edge's route check (slice 10) applies
  the same rule first.
- **Platform admins** (review 2026-11-01, finding 1; C23). A write that changes `email`,
  `username`, `status`, `userType` or `profileId` of a user who holds a `platform_admin` row
  that is not revoked answers `403` `FORBIDDEN`, detail `Platform admins are managed by platform
  admins`, unless the caller is a platform admin. The stage runs right after the permission
  stage. The write first locks the target user row, then reads the grant from `platform_admin` by
  `(tenant id, user id)` in a `PlatformTx`, never from the registry. With the grant create's share
  lock, this orders the check and a concurrent grant. A platform admin who is not a user of the
  holder's tenant revokes the grant first, or acts through a platform admin of that tenant.
- **Email** (R12, R13, C13): trimmed and lower-cased on create and on every update that sets it.
  The pattern is the field's `validation.pattern` (data). The value is unique per tenant
  (`unique: true`, so a duplicate answers the validator's `400` `unique`). (review 2026-11-01,
  finding 19) An email equal to another user's username, ignoring case, answers `400` `unique`,
  pointer `/data/attributes/email`.
- **Username** (C14): optional, trimmed. (review 2026-11-01, finding 19) It matches the field's
  `validation.pattern` (data), seeded `^[A-Za-z0-9._@+-]+$`: ASCII only, so "ignoring case"
  means the same in Rust and in Postgres `lower()`. It is unique per tenant, compared with
  `lower()`. It may not equal another user's email, ignoring case (`400` `unique`, pointer
  `/data/attributes/username`). Both directions are checked, so a login name resolves to at most
  one user.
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
  - (review 2026-11-01, finding 7) A write that moves a grant holder out of `ACTIVE` answers `409`
    `LAST_PLATFORM_ADMIN` when it would leave no effective grant.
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
(review 2026-11-01, finding 24) X1 lists the 15 core permission names. Phase 2 lifts `readOnly`
and adds the editor and Cedar. (finding 15) Phase 2's editor refuses a row that names a
platform-only permission (`MANAGE_TENANTS`) with `400`.

(review 2026-11-01, finding 5) `profiles` (spec 03's core package collection) is `readOnly: true`
in Phase 1 too (C25, X2). Phase 2 (`core.authz.profiles`) lifts it and adds
`kn.config.profiles.changed.<tenantId>` to the edge's principal-cache drops.

### `/api/me` contract (R22–R28)

Served by kn-core under the edge's `/<slug>` prefix. Each answer is built from the principal,
read in the request's `TenantTx` by the verified assertion's `sub` (C18, C22), with no cache.
(review 2026-11-01, finding 6) Core answers `401` `UNAUTHORIZED` when that user is missing from
the request's `TenantTx` or its `status` is not `ACTIVE`, and `404` `TENANT_NOT_FOUND` for a
tenant that is not routable (`TenantStatus::is_routable`). The edge checks first; core's checks
are not optional (C24).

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
  (`true` or `false`). (review 2026-11-01, finding 12) It always has `MANAGE_TENANTS`, which is
  `true` exactly when the principal holds an effective grant and `false` otherwise. It is never
  read from a profile row (C10).
- In Phase 1 `objectPermissions` and `fieldPermissions` are `{}`: Phase 1 has no object or field
  grants, and slice 10's route check enforces none. Today's client reads a missing collection as
  permissive and a missing field as `VISIBLE` (R27). So what `/api/me` says matches what the
  request path enforces (inventory note of `core.identity-data.me`). Phase 2 fills them from
  `core.authz.profiles`.
- A caller with no profile gets the three maps empty, except `MANAGE_TENANTS` when it holds the
  grant (R24).
- No token answers `401`. A caller without `API_ACCESS` gets `403` from the route check (R26).

### Internal tenancy API (what slices 09a, 09b and 10 build on)

Internal only: the edge never routes it (it answers `404` for `/internal/**` and
`/<slug>/internal/**`, slice 10). It is authenticated like every internal call
(`KN_INTERNAL_TOKEN`, spec 04 Q6), compared in constant time; a missing or wrong token answers
`401`. Every remote call has a timeout (rule 8). (review 2026-11-01, finding 3) Core answers
tenant data from the `tenant` table in a `PlatformTx` labelled `internal-tenants`, never from
its registry: a core pod that has not yet applied an event still answers the committed state.
User data comes from a `TenantTx` of the named tenant. (finding 20) `openapi/internal/tenancy.yaml`
names the callers of each route. With one shared token any internal caller can call every route;
per-caller credentials are the Phase 4 follow-up of spec 04 Q6.

| Method | Path | Answers | For |
|---|---|---|---|
| GET | `/internal/tenants` | Every tenant that is not `DECOMMISSIONED`: `id`, `slug`, `status`, `edition`. | Registry initial load of kn-edge (slice 10) and (review 2026-11-01, finding 20) kn-identity (slice 09a, which needs the slug-to-id map for sign-in). It replaces `/internal/tenants/slug-map` (C11). |
| GET | `/internal/tenants/{id}` | One tenant, or `404`. | Registry refresh of kn-edge and kn-identity on a `kn.config.tenants.>` delivery. |
| GET | `/internal/principals/{tenantId}/{userId}` | The principal: `userId`, `tenantId`, `email`, `userType`, `status`, `profileId`, `systemPermissions` (names granted), `platformAdmin`. `404` when the user or a routable tenant is missing. (review 2026-11-01) The grant is read from `platform_admin` by `(tenantId, userId)` in a `PlatformTx` (finding 3). `systemPermissions` never contains `MANAGE_TENANTS`; only `platformAdmin` carries the grant (finding 15). | Edge route check and principal cache (slice 10); kn-identity's status check (Q5). The edge drops a cached principal on `kn.inval.principal.<userId>`. (review 2026-11-01, finding 4) `kn.config.profile-system-permissions.changed.<tenantId>` drops every entry of that tenant; `kn.config.platform-admins.changed` drops every entry; a `reloaded` delivery on any of the three subscriptions drops the whole cache. An entry lives at most `edge.principal-cache.ttl-seconds`. |
| POST | `/internal/users/lookup` | `{tenantId, login}` → the one user whose email equals the normalized login or, failing that, whose username equals it ignoring case. Only an `ACTIVE`, non-`SERVICE` user of a routable tenant matches. Answers `{userId, email, profileId, userType, displayName}` or `404`. | Sign-in (09a; R19, C14, C20). Caller: kn-identity only. |
| POST | `/internal/users/{userId}/logins` | (review 2026-11-01, finding 18) Body `{tenantId}`. Core sets `lastLoginAt = now()` and adds 1 to `loginCount` in the tenant's `TenantTx`, and leaves `updatedAt` and `updatedBy` alone: it is a narrow update of the two system-maintained fields, not a pipeline write, so it writes no history and no record-change event (today's `W/filter/LoginTrackingFilter.java:366` is a direct update too). `204`. A missing or non-`ACTIVE` user answers `404`. | Sign-in success (09a; R20). Caller: kn-identity only. |

### What other slices get from this one

- **Slice 07:**
  - `tenant.data_schema` is written at provisioning, named from the slug (`t_` + the slug with
    hyphens as underscores, spec 02 Q10, which 07 confirms; migration `0210`). Provisioning creates no schema: 07's DDL engine creates it
    on first use (spec 07 Storage contract 1).
  - `TenantScope.data_schema` comes from the registry.
  - 07's reconcile step loops tenants from the registry loader, one `TenantTx` each (spec 07 Q9).
  - 07 never names a schema from a slug.
- **Slice 08:**
  - The write pipeline's trusted entry, for a `TenantTx` and for a `PlatformTx` with an explicit
    tenant (Q2). (review 2026-11-01) Every write carries spec 03's `Actor`; core builds
    `Actor::User` and `Actor::PlatformAdmin` only from a verified assertion (C22).
  - `tenants` is `readOnly` and self-scoped. The anonymous `/api/tenants` view carries only
    `name` and `slug` (spec 04 R3).
  - (review 2026-11-01, finding 5) `profiles` and `profile-system-permissions` are `readOnly` in
    Phase 1 (C25, X1).
  - `users` has a delete refusal, a permission stage and the grant-holder stage (C23). (review
    2026-11-01, finding 17) Both stages run right after the read-only stage, before coercion and
    validation.
- **Slice 09a:**
  - Sign-in reads users only through `/internal/users/lookup`, and records logins through
    `/internal/users/{userId}/logins`. It writes no core table (spec 05 Q4).
  - (review 2026-11-01, finding 20) kn-identity keeps its own slug-to-id map from
    `/internal/tenants` plus `kn.config.tenants.>`.
  - (review 2026-11-01) kn-identity verifies the edge's assertion with `kn-service`'s verifier on
    every route the edge forwards to it; its sign-in routes are public routes (`tid` only, C22).
  - Provisioning creates the first admin with no credential. 09a's claim link is the first
    access (P2). (review 2026-11-01, finding 10) The claim link meets P2's rules: at least 128
    bits from a CSPRNG; only its hash stored, as `Secret<T>`; bound to (tenant id, user id);
    works only while the user is `ACTIVE` with no credential; expires after an identity setting
    with an upper bound (seeded 24 h); revoked when redeemed, when a newer link is minted and on
    any `kn.inval.principal.<userId>`; never logged, never in a URL query (fragment or POST body
    only); shown with `Cache-Control: no-store`; every mint and redeem in the `security` log.
    In Phase 1 a platform admin mints links for any tenant's users, and a caller with
    `MANAGE_USERS` for its own tenant's users. 09a's tests: replay, expired, wrong tenant, after
    deactivation.
  - (review 2026-11-01, finding 10) Sign-in answers an unknown login and a wrong password with the
    same body and timing: it verifies a dummy hash when `/internal/users/lookup` answers `404`.
  - (review 2026-11-01, finding 1) No credential-setting flow (claim link, reset, invite,
    federation link) runs for a grant holder unless a platform admin or the user starts it.
  - The bootstrap step provisions the first tenant with core's `provision_tenant(&mut PlatformTx,
    NewTenant) -> ProvisionedTenant`, then calls `grant_platform_admin(&mut PlatformTx, TenantId,
    UserId)`. Both are core library functions, so in the all-in-one binary they are called
    directly. A split install runs them as a `kn-core` command, like `migrate`. Its values come
    from 09a's bootstrap config, never from code (rule 0). (review 2026-11-01, finding 7) The
    same command is the recovery when no effective grant is left.
  - The token `sub` is the user's UUID.
- **Slice 09b:**
  - It consumes `kn.inval.principal.<userId>` and ends the user's sessions and refresh tokens
    when `status` left `ACTIVE` (R17).
  - It decides whether an access token issued before a deactivation works again after a
    reactivation. Today's marker refuses it until it expires
    (`W/listener/UserSessionRevocationHook.java:34-36`). Spike h's revocation watch is the
    expected home.
    (spec 09b build 2026-11-01, its X11) Answered by spec 09b C12: a grant or session created
    before the user's or the tenant's `statusChangedAt` is dead, so a reactivation revives
    nothing; the edge refuses an access token whose `iat` is earlier (spec 10 X19).
  - (review 2026-11-01, finding 23) kn-identity refuses refresh for a tenant that is not
    routable, and ends every session of a tenant when the tenant leaves `ACTIVE` (from
    `kn.config.tenants.>`).
  - (review 2026-11-01, finding 1) No credential-setting flow (reset, password change by an
    admin) runs for a grant holder unless a platform admin or the user starts it.
- **Phase 2 and Phase 5 identity rows** (`core.identity-data.invites-resets`, federation and JIT;
  review 2026-11-01, finding 1): no credential-setting flow (invite, reset, federation link, JIT
  match by email) runs for a grant holder unless a platform admin or the user starts it.
- **Slice 10:**
  - (review 2026-11-01, finding 2) It signs the assertion of the Caller identity contract for
    every forwarded request, and strips any client-supplied `Kn-Assertion` and identity-like
    header. Its signing key is a bootstrap value of kn-edge. Test: `the edge strips client
    identity headers`.
  - Its tenant registry comes from `/internal/tenants` plus `kn.config.tenants.>`, and only a
    routable tenant is served. Every other slug answers `404` `TENANT_NOT_FOUND` (R6, C3).
  - The principal comes from `/internal/principals/…`, cached and invalidated as above. A
    principal whose user is not `ACTIVE` is refused with `401` (R17). (review 2026-11-01,
    finding 4) A `reloaded` delivery drops the whole cache, and an entry lives at most
    `edge.principal-cache.ttl-seconds`; tests in §6 (Q4 row).
  - Routes `/api/me/**` need `API_ACCESS` (R26). `/api/admin/tenants` and
    `/api/admin/platform-admins` need a signed-in user, and core checks the grant.
  - (review 2026-11-01, finding 13) `/internal/**` and `/<slug>/internal/**` answer `404`.
  - (review 2026-11-01, finding 14) Its own top-level path segments come from its router and the
    route registry (agent guide rule 7), never a hand-kept list. Its fixed routes are registry
    data, so provisioning reads every segment the edge serves from the registry (C6). Its
    route-table snapshot test asserts the router serves no top-level segment missing from that
    set.

### Settings (spec 04 definitions, core package)

| Key | Type | Default | Scope | Read by |
|---|---|---|---|---|
| `tenancy.reserved-slugs` | array of slug strings | (review 2026-11-01, finding 14) `[]`: it holds only operator additions (for example brand words). The edge's own segments are never listed here (C6). | platform | provisioning (C6) |
| `tenancy.admin-profile` | string (a core-package profile name) | `System Administrator`. (review 2026-11-01, finding 14) A value check at write refuses a name that is not a core-package profile (`400`). | platform | provisioning (C8) |
| `edge.principal-cache.ttl-seconds` | integer 1–3600 | (review 2026-11-01, finding 4) `300` | platform | slice 10's principal cache (Q4) |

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
| C4 | Status transitions are checked (Tenant lifecycle contract); another one answers `409` `INVALID_STATUS_TRANSITION`. `PROVISIONING` is set only by the converter's import. Today any enum value is accepted. (review 2026-11-01, finding 16) Any PATCH of a `DECOMMISSIONED` tenant, `name` and `edition` included, answers the same `409`. | yes | `DECOMMISSIONED` is terminal today in practice (sandboxes); the code should say so |
| C5 | `slug` is immutable after create (`immutableFields`). Today the API accepts a new slug, which strands the slug-named schema (`HOOKS/TenantLifecycleHook.java` has no update check; `:79-94` names the schema by slug). | yes: `400` `immutable` | Slugs are in bookmarked URLs and in OIDC redirect URIs (contract). A rename is a later platform job if it is ever needed |
| C6 | (review 2026-11-01, finding 14) Create refuses a slug equal to a top-level path segment the edge serves, or listed in the setting `tenancy.reserved-slugs`: `400`, constraint `reserved`, pointer `/data/attributes/slug`. The edge's segments come from its router and the route registry (agent guide rule 7), never a hand-kept list; the setting only adds to them (seeded `[]`). `migrate` logs a warning naming any tenant whose slug equals an edge segment, since a new edge route can land after the tenant. Today nothing refuses `api` or `auth`, and such a tenant can never be reached. | yes | Reference bug. The edge's segments are mechanism, so an operator cannot shrink them; an operator's additions are data (rule 1) |
| C7 | The data schema is named `t_` + the slug, hyphens as underscores (a name over 63 characters is shortened with an md5 suffix; migration `0210`); provisioning writes the name and creates no schema (slice 07 creates it on first use). Today it is the slug, created after commit with errors logged (`HOOKS/TenantLifecycleHook.java:79-94`). | no | Spec 02 Q10; spec 07 Storage contract 1 |
| C8 | The first admin user is made from `adminEmail` (required), `adminFirstName` and `adminLastName`. There is no `<slug>-admin` username, no `@kelta.local` placeholder email and no fixed "System" / "Administrator" names. The profile is the one named by `tenancy.admin-profile`. | yes | Rule 1; with a required email the placeholder and the later "set the admin's email" step are not needed |
| C9 | First access to a new tenant is a claim link from kn-identity (slice 09a) for a user with no credential. In Phase 1 the link is shown to the platform admin; from Phase 2 kn-notify mails it. `POST /api/tenants/{id}/admin-invite` and the transient invite at create are not ported. | yes | P2. Invites need kn-notify (Phase 2); 0 requests to admin-invite in 30 days |
| C10 | The platform-admin grant is a `platform_admin` row managed by platform admins, never a profile permission. `/api/me/permissions` reports it as `MANAGE_TENANTS`; a profile row named `MANAGE_TENANTS` is never shipped or imported, and `/internal/principals` never lists it (finding 15). (review 2026-11-01, finding 7) `LAST_PLATFORM_ADMIN` (`409`) refuses any write that would leave no effective grant: a revoke, a status change of a tenant whose users hold grants, and a users write that moves a grant holder out of `ACTIVE`. The count runs under one advisory lock. | yes: new API; a tenant cannot grant itself `MANAGE_TENANTS` | Spec 04 Q2, Q23: a tenant must never confer the grant on itself. Counting rows instead of effective grants lets a suspension or a deactivation lock every platform admin out |
| C11 | The edge sees a new or changed tenant within the broadcast delay (`kn.config.tenants.>`). Today it polls `/internal/tenants/slug-map` (43,942 requests in 30 days) and a new tenant can wait 60 s. | yes: faster | Rule 3; spec 05's broadcast |
| C12 | Users are not deleted through the API: `DELETE /api/users/{id}` answers `403`. Deactivation (`status`) is the way. | yes | 0 user deletes in today's setup audit trail since it began (2026-03-08), against 212 user updates; the UI says users are "deactivated rather than deleted" (`UI/pages/UsersPage/UsersPage.tsx:171`). A delete strands references to the user |
| C13 | `users.email` is declared `unique` with its pattern as `validation.pattern`, so the generic validator answers a duplicate (`400` `unique`) and a bad email (`400` `pattern`, "Value does not match required pattern"). Today a duplicate is a database error and the pattern is hook code with its own message "Invalid email format". | yes: error codes and text | Data over code (rule 1); the API definition matches the table's constraint |
| C14 | A login name resolves to at most one user. Usernames are unique per tenant ignoring case, and a username may not equal another user's email. Lookup tries the email first, then the username. Today the match is `(email = ? OR username = ?)` and the first unordered row wins (`A/service/KeltaUserDetailsService.java:51-77`). (review 2026-11-01, finding 19) The conflict is checked in both directions, ignoring case. Usernames match an ASCII `validation.pattern`, so Rust and `lower()` agree. Emails are stored lower-case (`CHECK`), and the converter lower-cases imported ones. | yes | Reference bug. Prod has 3 duplicate-username pairs and 2 usernames equal to another user's email: the converter's dry-run lists them |
| C15 | `lastLoginAt`, `loginCount` and `mfaEnabled` are `systemMaintained`: an API value answers `400` `systemMaintained` (spec 03 R6). Today an admin can write them. | yes | Only sign-in (and later MFA enrolment) knows these facts |
| C16 | Losing access goes through events. A user write that changes `status`, `profileId`, `userType`, `email` or `username` enqueues `kn.inval.principal.<userId>` in its transaction. The edge drops the cached principal and refuses the next request when the user is not `ACTIVE`; kn-identity ends the sessions. Today it is best-effort after-commit calls plus a `user:revoked:<tenant>:<user>` marker (`W/listener/UserSessionRevocationHook.java:23-37`). | no: same outcome, never lost | Rule 8: an event must not be lost (spec 05 C21) |
| C17 | Phase 1 ships each profile's system-permission grants read-only (`profile-system-permissions`, X1). `/api/me/permissions` answers `{}` for `objectPermissions` and `fieldPermissions` until Phase 2. Phase 2: spec p2/04 (built 2026-11-02) makes grants editable rows and fills both maps. | yes: empty maps | Phase 1 enforces only system permissions; R27 keeps the client permissive |
| C18 | `/api/me` and the principal are read per request by user id in a `TenantTx`. There is no profile-keyed permission cache (today `W/controller/UserPermissionsController.java:100-103`, `:157`). | no | One indexed read per request; no second invalidation path |
| C19 | In Phase 1 reading `users` needs `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS`. Today reads need the `users` collection grant or the Cerbos override permissions (`G/service/RouteConfigService.java:283-286`, `:348`); there are no object grants until Phase 2. | yes: a user admin with only `MANAGE_USERS` can list users | The user admin page is gated on `MANAGE_USERS` today |
| C20 | Sign-in refuses users of a tenant that is not routable. Today's login query never reads the tenant's status. | yes | Follows C3 |
| C21 | Create answers `503` `PACKAGE_NOT_CURRENT` while this pod's core package hash differs from `package_state` (during a rollout). | yes (rare) | Spec 03 Q20: only an up-to-date pod installs content |
| C22 | (review 2026-11-01, finding 2) A service learns its caller only from the edge-signed assertion (Caller identity contract). Core never reads identity headers, and a request with no verified identity is anonymous, never internal. Today the gateway stamps identity headers that the worker trusts, and a write with no identity headers is admitted as internal (`W/listener/IdentityCollectionGuardHook.java:42`, `:138-140`). | no (internal hop) | Any pod that reaches core's port could otherwise act as any user. One signed, short-lived, audience-bound proof is the simplest sound design; the module protocol already uses ES256 assertions |
| C23 | (review 2026-11-01, finding 1) A grant holder's account is managed only by platform admins: a write that changes its `email`, `username`, `status`, `userType` or `profileId` answers `403` `FORBIDDEN` for any other caller. Today only the system tenant's admins hold `MANAGE_TENANTS`, so a tenant admin never manages a platform admin. | yes: `403` for a tenant admin on a grant holder | Under P3 any tenant's user can hold the grant. Without this rule a tenant admin could move the holder's sign-in email to an address it controls and take over a platform admin |
| C24 | (review 2026-11-01, finding 6) Core itself refuses a user that is missing or not `ACTIVE` (`401`) and a tenant that is not routable (`404` `TENANT_NOT_FOUND`), on every request. Today the worker trusts the gateway's checks. | no: the edge answers the same first | During the broadcast delay, or with a stale edge cache, a deactivated user or a suspended tenant would otherwise still act through core |
| C25 | (review 2026-11-01, finding 5) `profiles` is `readOnly` in Phase 1: every API write answers `403` `READ_ONLY_COLLECTION`. Today profile writes need `MANAGE_USERS` or the collection grant (`G/service/RouteConfigService.java:347-349`). | yes: until Phase 2 | Phase 1 has no object grants, so a writable `profiles` would let any `API_ACCESS` caller delete the admin profile: `users.profileId` is set to `NULL` (tenant lockout) and no principal event is sent. ROADMAP Phase 1 says "profiles read". Phase 2: spec p2/04 (built 2026-11-02) lifts `readOnly`; writes need `MANAGE_USERS` or `MODIFY_ALL_DATA` |
| C26 | (review 2026-11-01, findings 9 and 21) Platform actions leave a durable trail outside the target tenant: a revoked grant keeps its row (`revoked_at`, `revoked_by`), and every grant, revoke, tenant create and tenant status change writes one `security` log line. A platform-admin write stamps `NULL` in the target tenant, with `change_source` `SYSTEM` (spec 03 C27). Today the grant is a profile permission whose changes are in the tenant's setup audit trail, and writes carry the actor's user id. | yes: `createdBy` and `updatedBy` are `null` on platform-admin writes | The platform event lasts 24 h; who granted what must outlive it. Another tenant's user id must not show in a tenant's audit columns, metadata versions or `ConfigChanged` `userId` |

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
| Setting a user to `LOCKED` or `PENDING_ACTIVATION` from a Phase 1 flow | The enum keeps both values (spec 03), but no Phase 1 code sets them; JIT (spec [p5/07](../p5/07-jit-provisioning.md), a provider's `provisioning.status` or a create with no mapped profile) and delegated admin set `PENDING_ACTIVATION` (Phase 5 and later), and lockout lives in identity's credential row | 0 prod users in either status; `W/controller/InternalBootstrapController.java:459`; `W/controller/DelegatedUserAdminController.java:163` |
| (review 2026-11-01) Gateway-stamped identity headers (`X-User-*`) and the "no identity headers means internal" admission | Replaced by the edge-signed assertion (C22) | `W/listener/IdentityCollectionGuardHook.java:42`, `:138-140` |

## 5. Open questions

(review 2026-11-01) Every product decision and design call below is accepted as recommended;
P2, P3, Q2, Q4, Q7, Q8 and Q11 as amended here. X9–X11 are added.

### Product decisions for Craig

- **P1. What does suspending a tenant do?** *Recommendation:* a `SUSPENDED` tenant is not
  routable. Its URL answers like an unknown slug and its users cannot sign in (C3, C20). Its data
  is kept, and a platform admin reactivates it. Today suspension only stops enforcing limits
  and the IP allowlist, the opposite of what the UI's suspend dialog promises. No prod tenant
  has ever been suspended, so nothing depends on today's behavior.
- **P2. First access to a new tenant in Phase 1.** Today the admin claims the account through
  an invite mail. Phase 1 has no mail (kn-notify is Phase 2). *Recommendation:* kn-identity
  (slice 09a) mints a claim link for a user with no credential. A platform admin requests the
  link and hands it over. In Phase 2 kn-notify mails the same link. The alternative is to have no
  claim path until Phase 2, which leaves every tenant except the bootstrap one unusable in Phase
  1, the acceptance stack included. (review 2026-11-01, finding 10) The link is the only way into
  a new tenant, so 09a must meet these rules:
  - The token has at least 128 bits from a CSPRNG. Only its hash is stored, as `Secret<T>`.
  - It is bound to (tenant id, user id). It works only while the user is `ACTIVE` and has no
    credential.
  - It expires after an identity setting with an upper bound (seeded 24 h).
  - It is revoked when it is redeemed, when a newer link is minted, and on any
    `kn.inval.principal.<userId>`.
  - It is never logged and never sent to a server in a URL query (fragment or POST body only).
    The response that shows it is `Cache-Control: no-store`.
  - Every mint and redeem writes a `security` log line (C26).
  - In Phase 1 a platform admin mints links for any tenant's users, and a caller with
    `MANAGE_USERS` for its own tenant's users, never for a grant holder (C23). Without the
    second rule every user a tenant admin creates in Phase 1 waits for a platform admin.
  - Sign-in answers an unknown login and a wrong password with the same body and timing: it
    verifies a dummy hash when `/internal/users/lookup` answers `404`.
- **P3. Who may be a platform admin, and what happens to today's?** *Recommendation:* any
  `ACTIVE` `INTERNAL` user of a routable tenant, granted by a platform admin or by the
  bootstrap step. There is no special operator tenant in code (spec 02 Q9). The converter does
  not carry today's holders over. Today 17 users in 3 tenants hold `MANAGE_TENANTS`, and the
  system tenant is not moved. The bootstrap admin grants the operators again after cutover.
  Craig should confirm the 3 tenants are expected. (review 2026-11-01, findings 1 and 7) A grant
  holder's account is managed only by platform admins (C23), and no write may leave no effective
  grant (C10); the bootstrap grant command is the recovery.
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
  - (review 2026-11-01, finding 11) The actor is spec 03's `Actor::PlatformAdmin`, built from the
    verified assertion once the grant check passed (C22).
  - (review 2026-11-01, finding 21) A platform-admin write stamps `NULL` in the target tenant,
    with `change_source` `SYSTEM` (spec 03 C27). The actor is recorded in the `security` log
    line (C26).
  - Slice 08 names the entry. Spec 03 R4 and R6 already bind "API callers" only.
- **Q3. Data schema at provisioning (spec 07 Storage contract 1).** Spec 07 settles it: the
  DDL engine creates the schema on first use (`CREATE SCHEMA IF NOT EXISTS … AUTHORIZATION
  kn_platform`), and tenant provisioning creates nothing for it. *Recommendation:* keep that.
  Provisioning only writes `tenant.data_schema` (C7), so it runs no DDL and a failed create
  leaves no schema to clean up. A tenant with no collections has no schema, which is harmless.
  This spec's earlier draft created the schema in the provisioning transaction; it now follows 07.
- **Q4. Principal resolution and caching.** *Recommendation:*
  - Core reads the principal per request in the request's `TenantTx` (one indexed join of
    `platform_user` and `profile_system_permission`), by the verified assertion's `sub` (C22),
    with no cache. The platform-admin flag comes from the platform-admin registry. The paths
    where the grant authorizes a write re-read `platform_admin` in a `PlatformTx`: the platform
    tenant API and the grant-holder rule (C23).
  - (review 2026-11-01, finding 6) Core answers `401` when the user is missing from the request's
    `TenantTx` or not `ACTIVE`, and `404` `TENANT_NOT_FOUND` for a tenant that is not routable.
    The edge checks first; core's checks are not optional (C24).
  - Only the edge caches, keyed by `(tenantId, userId)`. (review 2026-11-01, finding 4) It drops
    an entry on `kn.inval.principal.<userId>`, every entry of a tenant on
    `kn.config.profile-system-permissions.changed.<tenantId>`, every entry on
    `kn.config.platform-admins.changed`, and the whole cache on a `reloaded` delivery of any of
    the three subscriptions. An entry lives at most `edge.principal-cache.ttl-seconds` (seeded
    300), like spec 04 C11's backstop: `KN_INVAL` keeps messages only 5 minutes.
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
- **Q7. One set of reserved slugs.** (review 2026-11-01, finding 14) *Recommendation:*
  provisioning refuses every top-level path segment the edge serves plus
  `tenancy.reserved-slugs`. The edge's segments come from its router and the route registry
  (agent guide rule 7), never a hand-kept list: slice 10's fixed routes are registry data, and its
  route-table snapshot test asserts the router serves no top-level segment missing from that
  set. So a new edge route cannot silently collide with a new tenant, and an operator cannot
  shrink the set. `tenancy.reserved-slugs` holds only operator additions (for example brand
  words), seeded `[]`. `migrate` warns about an existing tenant whose slug equals an edge
  segment.
- **Q8. Which profile the first admin gets.** *Recommendation:* the setting
  `tenancy.admin-profile` (seeded `System Administrator`), not a name in code (rule 1). A kn-core
  test asserts the seeded value names a core-package profile. (review 2026-11-01, finding 14) A
  value check refuses, at write, a name that is not a core-package profile (`400`). If the
  profile is still missing after the install (a later package dropped it), provisioning rolls
  back and answers `500` (a configuration error, logged with the setting's key).
- **Q9. What the edge reads.** *Recommendation:* `/internal/tenants` returns status, and the edge
  applies `TenantStatus::is_routable` from kn-sdk-rust. So core and edge share one rule and the
  edge can answer `404` for a known but suspended slug without a call to core.
- **Q10. Reading users in Phase 1.** *Recommendation:* C19. Phase 2's object grants replace it.
- **Q11. Security handling of this slice.** The platform-admin grant, the users permission
  stage, the caller identity verifier and `/api/me` are kn-core and kn-sdk-rust authz paths
  (agent guide rule 10). *Recommendation:* the kn-core and kn-sdk-rust implementation PRs get
  CODEOWNERS review and are never auto-merged, and this spec gets the reviewer bot like 09a, 09b
  and 10. (review 2026-11-01) Accepted: slice 06 is a security slice. Craig reviews this spec and
  every code PR of the slice; `specs/p1/README.md` marks row 06 and lists it in its closing note.
- **Q12. Slice order.** *Recommendation:* 06 depends on 03, 04 and 05 in `specs/p1/README.md`:
  - 04: the edition check, the default tier, the user defaults and `PrincipalScopes`.
  - 05: the outbox, `ConfigChanged` and `inval`.
  - 07 creates the data schema on first use (Q3), so it is not a dependency.
- **Q13. Users of a decommissioned tenant.** *Recommendation:* they stay, and cannot sign in
  (C20). 15 prod users sit in decommissioned tenants, which the converter does not move.

### Mismatches with specs 02–05 and the agent guide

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

  (review 2026-11-01, finding 24) Today's `ALL_PERMISSIONS` has 28 names
  (`W/listener/TenantProvisioningHook.java:60-71`). The core package ships rows for these 15,
  each profile's `granted` value from today's provisioning grants:
  `API_ACCESS`, `CUSTOMIZE_APPLICATION`, `MANAGE_APPROVALS`, `MANAGE_CONNECTED_APPS`,
  `MANAGE_CREDENTIALS`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_GROUPS`, `MANAGE_LISTVIEWS`,
  `MANAGE_SHARING`, `MANAGE_USERS`, `MANAGE_WORKFLOWS`, `MODIFY_ALL_DATA`, `VIEW_ALL_DATA`,
  `VIEW_CREDENTIALS`, `VIEW_SETUP`. Their owners are core crates (ROADMAP → core workspace:
  `core-authz`, `core-flows`, `core-approvals`, `core-tenancy`'s credentials vault,
  `core-identity-data`, `core-ui-meta`). It ships no `MANAGE_TENANTS` row (C10). The other 12
  belong to the module that owns them (ROADMAP → Modules) and ship with it:

  | Module | Permissions |
  |---|---|
  | `kn-analytics` | `MANAGE_REPORTS`, `VIEW_ANALYTICS` |
  | `kn-billing` | `MANAGE_BILLING` |
  | `kn-campaigns` | `MANAGE_CAMPAIGNS` |
  | `kn-dataops` | `MANAGE_DATA` |
  | `kn-environments` | `MANAGE_SANDBOXES` |
  | `kn-external-data` | `MANAGE_API_SPECS`, `VIEW_API_SPECS` |
  | `kn-notify` | `MANAGE_EMAIL_TEMPLATES` |
  | `kn-support` | `MANAGE_SUPPORT_MAILBOX`, `VIEW_SUPPORT_MAILBOX` |
  | `kn-telehealth` | `MANAGE_CHAT` |
- **X2. Spec 03 Kernel contract: kernel declarations this slice changes.** Spec 03 keeps
  today's definitions "field for field" except where it says otherwise, and leaves endpoints and
  hooks to this slice. *Recommendation:* in its PR this slice changes the kernel declarations
  in `core-model`, and spec 03 gets a follow-up line listing them:
  - `tenants`: `readOnly: true` (C2) and `immutableFields: ["slug"]` (C5).
  - `users.email`: `unique: true` and `validation.pattern` (C13).
  - `users.username`: `validation.pattern` `^[A-Za-z0-9._@+-]+$` (C14; review 2026-11-01,
    finding 19).
  - `users`: `lastLoginAt`, `loginCount` and `mfaEnabled` become `systemMaintained: true` (C15).
  - `profiles`: `readOnly: true` in Phase 1 (C25; review 2026-11-01, finding 5).
- **X3. Spec 03 Kernel contract, `userType`.** The enum is `INTERNAL`/`PORTAL`. Prod has 6
  `SERVICE` rows (5 active) and today's `CHECK` allows `SERVICE` (`MIG/V220…:21`). There is no
  conflict in Phase 1. *Recommendation:* Phase 4 adds `SERVICE` to the stored values, and the
  API enum stays without it (R21). The converter imports `SERVICE` rows only after Phase 4.
- **X4. Spec 02 §6 R9 test map.** It names "slice 06's tenant registry" as the first repository
  tested under `predicate_only_tx`. The registry loads every tenant in a `PlatformTx`, with no
  tenant predicate to test. *Recommendation:* the first `predicate_only_tx` repositories are this
  slice's users repository, the `/api/me` principal read, and (review 2026-11-01, finding 8) the
  grantee reads of the grant list and the grant create (all `TenantTx`). Spec 02's line is
  updated to say so.
- **X5. Spec 04 R2 and its draft.** A member's `PATCH /api/tenants/{id}` answers `403`. With C2
  the code is `READ_ONLY_COLLECTION`, and it is answered for every caller before the body is
  parsed. This is consistent with spec 04's draft, which checks only the status. The
  malformed-body case relies on slice 08 running the read-only stage before parsing.
  *Recommendation:* no change to spec 04; slice 08 keeps that order.
- **X6. Spec 04 Q26 (a profile or user delete removes its setting values first).** This is
  moot in Phase 1: spec 04 Q29 removed profile and user values, and this slice deletes no user
  or profile (C12, C25). *Recommendation:* no change.
- **X7. Spec 04 Q23 and Terms.** "If slice 06 creates an operator tenant": it does not (P3). The
  grant is the platform table that Q23 recommends. `PrincipalScopes` gets its flag from the
  platform-admin registry. No mismatch.
- **X8. Spec 05 Q4 (kn-identity writes no core table until 09a decides).** The internal API
  gives 09a sign-in and login recording with no core table write by kn-identity.
  *Recommendation:* 09a adopts it, and spec 05 Q4's open point closes there.
- **X9. Agent guide rule 4 and spec 02 R7 (review 2026-11-01, finding 8).** Both allow a
  cross-tenant `PlatformTx` only for platform infrastructure (`migrate`, the outbox relay). This
  slice reads the tenant list (`tenant`, self-scoped) whole in three labelled `PlatformTx`s that
  read no tenant table: the registry loader, the internal tenant reads and
  `GET /api/admin/tenants`. Every other cross-tenant step loops tenants, one `TenantTx` each.
  *Recommendation:* both texts gain "reads of the tenant list" (follow-up, §8).
- **X10. Spec 04 Q23 (setting another tenant's protected values; review 2026-11-01, finding 22).**
  Spec 04 Q23 says this slice's platform tenant API calls `core-settings`' write function with
  that tenant's `TenantTx`. This slice does not offer that route. *Recommendation:* deferred to
  Phase 2, with tenant quotas. Until then, protected tenant-scope settings work at tier and
  platform level (spec 04 Q23). Spec 04 gets a follow-up line (§8).
- **X11. Spec 03's `Actor` and C27 (review 2026-11-01, findings 11 and 21).** This spec uses spec
  03's `Actor` and does not redefine it. It needs `Actor::PlatformAdmin` to stamp `NULL` with
  `change_source` `SYSTEM`, like `Actor::Platform` (C26). *Recommendation:* if the slice 03 build
  stamps the platform admin's user id instead, spec 03 gets this rule as a follow-up (§8).

## 6. Test map

(build 2026-11-01) The kn-core test names below are the spec's. §9 item 15 maps them to the
modules the build put them in.

`@contract` covers only `/api/me` (R22–R26, R28). Tenant resolution (R6) is contract but its
`@contract` test is slice 10's (`edge.tenant-resolution`); this slice adds a Kelta Next case for
the routable rule. Every other rule is a Kelta Next test (spec 03 Q22: system-collection and
admin APIs are not contract). Drafts: `acceptance-drafts/p1-06/`. (review 2026-11-01) kn-core
tests that need a caller sign with `kn_service::assertion::testing::TestSigner` (C22).

| Rule | Test | Where |
|---|---|---|
| R1 | `tenants.spec.ts › create trims and lower-cases the slug` | `acceptance/api/` (not yet run) |
| R2 | `tenants.spec.ts › create refuses a slug outside the pattern`, `› create refuses a duplicate slug`; `core_tenancy::provision::tests::slug_rules`, (review 2026-11-01, finding 16) `::concurrent_duplicate_slug_is_400_unique` | `acceptance/api/`; kn-core unit and integration |
| R3 | `tenants.spec.ts › create answers an ACTIVE tenant`; `provisioning.sh › a created tenant is ACTIVE with its data schema name`, `› a created tenant has the current core package`, `› a created tenant has one admin on the admin profile` | `acceptance/api/`, `acceptance/platform/` |
| R4 | `provisioning.sh › a created tenant has one admin on the admin profile`; `tenants.spec.ts › the first admin can claim the tenant` (runs when 09a lands) | `acceptance/platform/`, `acceptance/api/` |
| R5 | `tenants.spec.ts › a platform admin lists every tenant`, `› a platform admin changes name and edition`, `› suspend and reactivate` | `acceptance/api/` |
| R6 | slice 10's `@contract` case (unknown slug is 404); `tenants.spec.ts › a decommissioned tenant is not routable` | `kn-acceptance` `api/` (slice 10); `acceptance/api/` |
| R7 | spec 03's `system-collections.spec.ts › tenants lists only the caller's tenant`; spec 04's `tenant-settings.spec.ts › another tenant's row is 404` | `acceptance/api/`, `acceptance/platform/` (drafted there) |
| R8 | spec 04's `tenant-settings.spec.ts › anonymous tenant view has only name and slug` | `acceptance/platform/` (drafted there) |
| R9 | `tenants.spec.ts › a tenant admin cannot use the platform tenant API`, (review 2026-11-01, finding 13) `› a tenant admin cannot change its own tenant through the platform API`; spec 04's `› member cannot write tenant settings` | `acceptance/api/`, `acceptance/platform/` |
| R10 | `tenants.spec.ts › a decommissioned tenant keeps its slug` | `acceptance/api/` |
| R11 | `core_tenancy::api::tests::status_change_runs_in_the_target_tenant_tx` | kn-core integration (Postgres) |
| R12 | `users.spec.ts › create trims and lower-cases the email`, `› an update lower-cases the email`, `› an email outside the pattern is refused` | `acceptance/api/` |
| R13 | `users.spec.ts › a duplicate email is refused, whatever its case` | `acceptance/api/` |
| R14 | `users.spec.ts › defaults fill a new user` | `acceptance/api/` |
| R15 | `users.spec.ts › a member cannot write users`, (review 2026-11-01, finding 17) `› a member creating a user with an existing email gets 403`; `core_identity_data::users::tests::atomic_operations_check_the_permission`, (finding 11) `::permission_stage_by_actor` (`Actor::User` checked; `Actor::PlatformAdmin` and `Actor::Platform` admitted) | `acceptance/api/`; kn-core integration and unit |
| R16 | spec 03's `acceptance/api/validation.spec.ts` (R7 there) and `users.spec.ts › userType cannot change` | `acceptance/api/` |
| R17 | `users.spec.ts › a deactivated user's token stops working` (runs when 09a and 10 land) | `acceptance/api/` |
| R18 | `users.spec.ts › ANONYMIZED cannot be set through the API` | `acceptance/api/` |
| R19 | `core_identity_data::internal::tests::lookup_matches_email_then_username`, `::lookup_skips_inactive_and_service_users`; slice 09a's sign-in suites | kn-core integration; 09a |
| R20 | `core_identity_data::internal::tests::record_login_sets_last_login_and_count` (and leaves `updatedAt` and `updatedBy`; review 2026-11-01, finding 18), `::record_login_is_404_for_a_missing_or_inactive_user` | kn-core integration |
| R21 | `users.spec.ts › SERVICE cannot be created through the API`; `core_identity_data::users::tests::service_user_update_and_delete_refused` (fixture row) | `acceptance/api/`; kn-core integration |
| R22 | `me.spec.ts › identity answers the caller @contract`, `› a member's identity is its own @contract` | `kn-acceptance` `api/` `@contract` (today's Kelta first) |
| R23 | `me.spec.ts › permissions answers the three maps @contract` | `kn-acceptance` `api/` `@contract` |
| R24 | `core_identity_data::me::tests::no_profile_gives_empty_maps`. No black-box case: a caller with no profile holds no `API_ACCESS`, so the route check answers `403` first (R26) | kn-core unit |
| R25 | `me.spec.ts › a tenant admin holds its admin permissions @contract`, `› a member's permissions are its profile's @contract` ((review 2026-11-01, finding 12) each refused name is asserted `false`, not merely "not `true`", so a missing entry fails) | `kn-acceptance` `api/` `@contract` |
| R26 | `me.spec.ts › without a token /api/me is 401 @contract`, (review 2026-11-01, finding 12) `› a caller without API_ACCESS gets 403 @contract` (a Minimum Access user) | `kn-acceptance` `api/` `@contract` |
| R27 | `me.spec.ts › what /api/me says matches what the API enforces` (Kelta Next) | `acceptance/api/` |
| R28 | `me.spec.ts › a platform admin holds MANAGE_TENANTS @contract` | `kn-acceptance` `api/` `@contract` |
| C1 | `provisioning.sh › a failed create leaves nothing` (an `adminEmail` outside the pattern); `core_tenancy::provision::tests::failure_rolls_back_everything`, (review 2026-11-01, finding 13) `::every_written_row_has_the_new_tenant_id` (every tenant table: provisioning runs with RLS bypassed) | `acceptance/platform/`; kn-core integration |
| C2 | `tenants.spec.ts › tenants is read-only through the generic API`, `› a tenant admin cannot use the platform tenant API`; router snapshot of `/api/admin/tenants` | `acceptance/api/`; kn-core route-table snapshot |
| C3 | `tenants.spec.ts › a suspended tenant is not routable`; (review 2026-11-01, findings 3 and 13) `core_tenancy::internal::tests::tenant_read_is_current_before_the_registry_applies` (commit a status change, call the endpoint before the local echo is applied, expect the new status), `::tenants_excludes_decommissioned` | `acceptance/api/`; kn-core integration |
| C4 | `tenants.spec.ts › status transitions are checked`, (review 2026-11-01, finding 16) `› a decommissioned tenant cannot be changed`; `core_tenancy::lifecycle::tests::transition_table` | `acceptance/api/`; kn-core unit |
| C5 | `tenants.spec.ts › the slug cannot change` | `acceptance/api/` |
| C6 | `tenants.spec.ts › create refuses a reserved slug`; (review 2026-11-01, finding 14) `core_tenancy::provision::tests::reserved_segments_come_from_the_route_registry`, `::reserved_slugs_setting_only_adds`, `core_tenancy::migrate::tests::warns_about_a_tenant_on_an_edge_segment`; slice 10's route-table snapshot test (every served top-level segment is in the registry set) | `acceptance/api/`; kn-core unit; kn-edge |
| C7 | `provisioning.sh › a created tenant is ACTIVE with its data schema name` | `acceptance/platform/` |
| C8 | `provisioning.sh › a created tenant has one admin on the admin profile`, (review 2026-11-01, finding 14) `› tenancy.admin-profile refuses a name that is not a core profile`; `core_tenancy::provision::tests::admin_profile_setting_names_a_package_profile` | `acceptance/platform/`; kn-core unit |
| C9 | `tenants.spec.ts › the first admin can claim the tenant` (runs when 09a lands) | `acceptance/api/` |
| C10 | `tenants.spec.ts › platform admins are granted and revoked`, `› the last platform admin cannot be removed`; `me.spec.ts › a platform admin holds MANAGE_TENANTS @contract`; `core_tenancy::grant::tests::profile_rows_never_confer_the_grant`. (review 2026-11-01) Finding 13: `tenants.spec.ts › a tenant admin cannot grant itself platform admin`, `› a grant needs an ACTIVE INTERNAL user of a routable tenant`; `system-collections.spec.ts › profile-system-permissions is read-only`. Finding 7: `tenants.spec.ts › suspending the tenant of the last platform admin is refused`; `core_tenancy::grant::tests::concurrent_revokes_keep_one_effective_admin`, `::deactivating_the_last_holder_is_refused`. Finding 15: `core_identity_data::internal::tests::principal_never_lists_manage_tenants` | `acceptance/api/`, `api/`; kn-core integration |
| C11 | `tenants.spec.ts › create answers an ACTIVE tenant` (the new slug answers within `SETTLE_MS`) | `acceptance/api/` |
| C12 | `users.spec.ts › users cannot be deleted through the API` | `acceptance/api/` |
| C13 | `users.spec.ts › a duplicate email is refused, whatever its case`, `› an email outside the pattern is refused` | `acceptance/api/` |
| C14 | `users.spec.ts › a duplicate username is refused`, `› a username equal to another user's email is refused`, (review 2026-11-01, finding 19) `› an email equal to another user's username is refused`, `› a username outside the pattern is refused`; `core_identity_data::internal::tests::lookup_matches_email_then_username` | `acceptance/api/`; kn-core integration |
| C15 | `users.spec.ts › login fields are system-maintained` | `acceptance/api/` |
| C16 | `core_identity_data::users::tests::each_listed_field_enqueues_principal_inval` ((review 2026-11-01, finding 13) `status`, `profileId`, `email`, `username`, and `userType` through a trusted write; in the write's transaction; none on a rolled-back write); `users.spec.ts › a deactivated user's token stops working` | kn-core integration; `acceptance/api/` |
| C17 | `me.spec.ts › Phase 1 object and field permissions are empty` (`KN_PHASE` 1 only); `provisioning.sh › profile grants are installed read-only`; `system-collections.spec.ts › profile-system-permissions is read-only` | `acceptance/api/`, `acceptance/platform/` |
| C18 | `core_identity_data::me::tests::reads_the_principal_per_request` (a profile change shows on the next call with no event) | kn-core integration |
| C19 | `users.spec.ts › a member cannot write users` (and cannot read them) | `acceptance/api/` |
| C20 | `core_identity_data::internal::tests::lookup_refuses_users_of_a_suspended_tenant` | kn-core integration |
| C21 | `core_tenancy::provision::tests::refuses_while_the_package_is_behind` | kn-core integration |
| C22 | (review 2026-11-01, finding 2) `kn_service::assertion::tests::missing_assertion_is_401`, `::wrong_aud_is_401`, `::wrong_iss_is_401`, `::expired_is_401` (past `exp` plus 5 s), `::skew_within_5s_is_accepted`, `::lifetime_over_60s_is_401`, `::bad_signature_is_401`, `::unknown_kid_is_401`, `::rotated_key_is_accepted_while_listed` (and refused once removed); `core_api::identity::tests::tid_other_than_the_url_tenant_is_401`, `::forged_identity_headers_without_assertion_are_401`, `::public_route_takes_a_tid_only_assertion`, `::health_needs_no_assertion`, `::actor_comes_only_from_the_assertion`; `caller-identity.spec.ts › client identity headers are ignored`; slice 10's `the edge strips client identity headers` | kn-sdk-rust unit; kn-core integration; `acceptance/api/`; kn-edge |
| C23 | (review 2026-11-01, finding 1) `users.spec.ts › a tenant admin cannot change a platform admin's email or status`; `core_identity_data::users::tests::grant_holder_is_managed_by_platform_admins` (each listed field; `Actor::User` without the grant refused, with it admitted; a revoked grant no longer protects), `::grant_and_holder_write_are_ordered_by_the_row_lock` | `acceptance/api/`; kn-core unit and integration |
| C24 | (review 2026-11-01, findings 6 and 13) `core_identity_data::me::tests::inactive_user_is_401`, `::unknown_user_is_401`; `core_api::identity::tests::suspended_tenant_is_404_in_core`; `core_identity_data::internal::tests::principal_is_404_for_a_suspended_tenant` | kn-core integration |
| C25 | (review 2026-11-01, finding 5) `system-collections.spec.ts › profiles is read-only in Phase 1` | `acceptance/api/` |
| C26 | (review 2026-11-01, findings 9 and 21) `core_tenancy::grant::tests::revoke_keeps_the_row`; `core_tenancy::api::tests::platform_actions_write_a_security_log_line`, `::platform_admin_write_stamps_null_in_the_target_tenant`; `provisioning.sh › provisioning stamps no actor in the new tenant` | kn-core integration; `acceptance/platform/` |
| Q4 | (review 2026-11-01, finding 4) slice 10's `principal_cache::tests::reloaded_drops_everything`, `::profile_permissions_change_drops_the_tenant`, `::platform_admins_change_drops_everything`, `::entries_expire_after_the_ttl` | kn-edge unit |
| Internal API | (review 2026-11-01, finding 13) `core_api::internal::tests::missing_or_wrong_internal_token_is_401`; `caller-identity.spec.ts › the edge never routes the internal API` (`/internal/**` and `/<slug>/internal/**` answer `404`) | kn-core integration; `acceptance/api/` |
| X4 | every users and `/api/me` repository test under `predicate_only_tx` (by-id read and update of tenant B's user return nothing); (review 2026-11-01, finding 8) `core_tenancy::grant::tests::grantee_reads_are_tenant_bound` under `predicate_only_tx` | kn-core integration |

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
  `/internal/users/{userId}/logins` (body `{tenantId}`, review 2026-11-01). Generated Rust types
  are used by kn-edge and kn-identity. (review 2026-11-01, finding 20) Each route names its
  callers.
- (review 2026-11-01, finding 2) `schemas/internal/kn-assertion.v1.json` (new): the
  `Kn-Assertion` header and its claims (`iss`, `aud`, `iat`, `exp`, `tid`, `sub`, `amr`), the
  ES256 algorithm and the `kid` rule. kn-edge signs to it and `kn-service` verifies against it
  (rule 9).
- `openapi/core/system-collections.yaml` (slice 03's generated file): `tenants` read-only,
  `users` without `DELETE`, `profile-system-permissions` read-only, (review 2026-11-01)
  `profiles` read-only in Phase 1.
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
- Core package: setting definitions `tenancy.reserved-slugs`, `tenancy.admin-profile` and
  (review 2026-11-01) `edge.principal-cache.ttl-seconds`; the `profile-system-permissions`
  collection and its records (X1); the platform resource declaration `platform-admins`
  (`platform_admin`, finding 15).
- kn-sdk-rust:
  - `TenantStatus` with `is_routable` (shared by core and edge, Q9).
  - (review 2026-11-01, finding 2) `kn-service`: the assertion verifier
    (`kn_service::assertion`) and its test signer (`kn_service::assertion::testing::TestSigner`).
  - `kn-config`: the bootstrap value `KN_ASSERTION_PUBLIC_KEYS`.

## 8. Docs to update

- kn-core:
  - `docs/schema.md`: `platform_admin` (with `revoked_at`, `revoked_by`),
    `profile_system_permission`, the `tenant` slug `CHECK`, the `platform_user` indexes and the
    email `CHECK`.
  - `CLAUDE.md`: the `core-tenancy` and `core-identity-data` crates, the internal API, and how
    core builds its caller from the assertion.
  - `.claude/docs/tenancy.md` (new): provisioning, statuses, the platform-admin grant,
    effective grants and `LAST_PLATFORM_ADMIN`, the `security` log line.
- kn-sdk-rust (review 2026-11-01):
  - `CLAUDE.md` / README: `kn_service::assertion` (verifier, test signer, key rotation) and the
    `KN_ASSERTION_PUBLIC_KEYS` row of `kn-config`.
- `inventory/features.yaml`:
  - `core.tenancy.tenants`: owns `/api/admin/tenants` and `/api/admin/platform-admins` instead of
    `endpoint:worker:POST /api/tenants/{id}/admin-invite` (C9, moved to 09a's claim link); tests
    this spec's §6.
  - `core.identity-data.users`: tests.
  - `core.identity-data.me`: tests (the `@contract` rows), and notes drop "planned:" once they pass.
  - `edge.tenant-resolution`: `/internal/tenants` replaces `/internal/tenants/slug-map` (C11).

  Each row turns green when its `@contract` tests pass on both stacks and its Kelta Next tests
  pass on Kelta Next.
- `specs/p1/README.md`: (review 2026-11-01, done in the review PR) row 06 depends on 03, 04, 05
  (Q12), is marked "(security)", lists kn-sdk-rust and kn-protocol, and is in the closing note's
  list of security slices; status.
- Follow-ups for their owners, not edited here:
  - spec 03 Q2 and Kernel contract (X1, X2), and the `Actor::PlatformAdmin` stamp (X11);
  - spec 02's §6 R9 line (X4), and spec 02 R7 with agent guide rule 4: "reads of the tenant
    list" (X9);
  - spec 05 Q4 when 09a adopts the internal API (X8);
  - (review 2026-11-01) spec 01's bootstrap table gains a `KN_ASSERTION_PUBLIC_KEYS` row (one or
    more PEM P-256 public keys; required; read by `kn-service`) when slice 06 is built;
  - (review 2026-11-01, finding 22) spec 04 Q23: setting another tenant's protected values is
    deferred to Phase 2, with tenant quotas (X10);
  - (review 2026-11-01, finding 20) spec 04 Q6: per-caller internal credentials in Phase 4.
- kn-acceptance:
  - `api/README.md`'s `@contract` table gains the `/api/me` rows.
  - `api/support/tenants.ts` `provisionTenant` gets a Kelta Next branch: `POST
    /api/admin/tenants`, which answers `ACTIVE` at once, then the 09a claim link instead of the
    invite mail (a fixture, not contract).
- This status line.

## 9. As built (build 2026-11-01)

What was built:

- kn-protocol #6 and #7: the contracts, and the package schema regenerated with
  `profile-system-permissions`.
- kn-sdk-rust:
  - #9 (`v0.7.0`): `kn_service::TenantStatus`.
  - #8 (awaiting Craig, `v0.7.1`): `kn_service::assertion` and `KN_ASSERTION_PUBLIC_KEYS`.
- kn-core:
  - #8 (`v0.7.0`): migration `0005`, crates `core-tenancy` and `core-identity-data`, the
    `users` hooks, provisioning, the registry and the internal reads.
  - #9 (awaiting Craig, `v0.7.1`): crate `core-authz` (every route of this slice, the caller
    check, the grant and the `users` access stages) and the settings API mounted.
- kn-acceptance #12: the suites, gated on `KN_SLICES`.
- kn-dev: `kn` pinned to `v0.7.0`.

Where the build differs from the text above:

1. **Rule 10 by path** (status line). The slice's PRs split by path. Only the PRs that touch a
   security path (kn-sdk-rust #8, kn-core #9) wait for Craig. The rest auto-merged.
2. **Tenant registry API (for slice 07).**
   - `core_tenancy::TenantRegistry`:
     - `new(db)` and `load()`, one `PlatformTx` labelled `tenant-registry`;
     - `apply(&ConfigDelivery)`, the only mutation (rule 3);
     - `get(TenantId)`, `by_slug(&str)` and `snapshot()`, which give `Arc<Tenant>` and
       `Arc<Tenants>` with `iter()` and `routable()`;
     - `impl core_settings::TenantScopes` (`scope(TenantId)`). It answers for every status. A
       tenant the registry has not heard of yet is read from the table without changing the
       registry, since a scope never changes.
   - `Tenant` has `id`, `slug`, `name`, `edition`, `status` (`kn_service::TenantStatus`),
     `data_schema` (`kn_db::SchemaName`) and `status_changed_at`. `scope()` gives the
     `TenantScope` (07's `data_schema`). `is_routable()` is the routable check.
   - `core_tenancy::registry::read_all(&mut PlatformTx)` is the loader slice 07's reconcile
     loops: one `TenantTx` per tenant from `Tenant::scope()`.
3. **Provisioning** is `Provisioner::provision(&mut PlatformTx, &Actor, correlation_id,
   NewTenant) -> ProvisionedTenant { tenant, admin_user_id, pending }`. The caller commits with
   `Outbox::commit_platform(tx, pending)`. It is the `provision_tenant` of "What other slices get".
   - The core package is installed as the tenant row's own effect (`Pipeline::create_with`).
     The tenant row's history version needs the `tenants` definition row in the new tenant,
     so step 3 runs inside step 2, before the row's version is written.
   - The bootstrap grant is `core_authz::grant_platform_admin(&Emitter, &mut PlatformTx,
     TenantId, Uuid) -> BootstrapGrant { id, pending }`, in the provisioning transaction. It is
     idempotent.
   - The `kn-core` command that runs both for a split install, and as the recovery, is slice
     09a's: its values come from 09a's bootstrap config.
4. **Derived columns.** Triggers write `tenant.data_schema` (`t_` and the slug, C7) and `status_changed_at` on `tenant` and `platform_user` (X17). No write path computes
   them.
5. **Core package records** reference other records by natural key (`profileId: "System
   Administrator"`) and load in dependency order. The `granted` values of
   `profile-system-permissions` are today's provisioning grants, read from the reference's
   tenant provisioning hook, and `MANAGE_TENANTS` is left out. `tenancy.admin-profile` is checked
   by the `x-kn-check` `core-profile`.
6. **Reserved segments.** `kn_core::tenancy::CoreSegments` gives the first segments of core's
   served route table until slice 10's edge route registry replaces it. `kn migrate` gained the
   step `warn-tenants-on-edge-segments`, which logs a tenant whose slug is now a served segment.
7. **Routes under `/{slug}`.** `kn_service::Routes` has no middleware. Every tenant route is
   registered as `/{slug}/api/...`, and each handler calls `core_authz::Authenticator` first:
   `signed_in`, or `tenant` for a `tid`-only route. The settings API moved under `/{slug}`.
   `core_settings::api::PrincipalSource` now takes the request head and answers
   `Result<Principal, Refusal>`: `401`, `404` `TENANT_NOT_FOUND` or `503`.
8. **The assertion's audience** is `kn-core` (`kn_core::AUDIENCE`) in both binaries. The
   verifier also checks the claims `htm` and `htu` against the request as forwarded (spec 10
   X12), so an assertion cannot be replayed on another route.
9. **Trusted write.** `Actor::is_api_caller` is `Actor::User` only. A platform admin skips spec
   03's stages 1 and 4 like a platform writer, and the spec 03 test changed with it. The pipeline
   gained stage 1a, `AccessHook`, right after the read-only check. The `users` permission and
   grant-holder stages are its first hooks.
10. **`platform-admins` resource.** The granting user is the field `grantedBy` (column
    `created_by`), because the audit names are implicit. The table has RLS forced and no
    policy, so only a `PlatformTx` reads it.
11. **Error codes.**
    - A grant already in effect: `409` `DUPLICATE`.
    - An unknown or unroutable slug: `404` `TENANT_NOT_FOUND`, detail `Tenant not found:
      <slug>`.
    - `LAST_PLATFORM_ADMIN`: detail `This would leave no platform admin`.
    - A create without `slug`, `name` or `adminEmail`: `400` `VALIDATION_FAILED`, pointing at
      the attribute.
12. **The lock.** `LAST_PLATFORM_ADMIN` is `pg_advisory_xact_lock` on one fixed key, taken in
    the writer's own transaction:
    - the revoke's `PlatformTx`;
    - the status change's target `TenantTx`;
    - the users write's `TenantTx`.

    The count then reads `platform_admin` and the grantees in fresh transactions.
13. **`TenantStatus`** lives in `kn_service` (kn-sdk-rust), shared by core and the edge (Q9).
14. **The platform tenant list** uses static SQL with optional filters, one `PlatformTx`
    labelled `tenants-list`. It pages with `query.page-size.default` and
    `query.page-size.max-http`, like slice 08 (R9, R10).
15. **Test locations.** The integration tests are in kn-core.
    - `kn_core::tenancy::it` holds the tests named `core_tenancy::provision::tests::*`,
      `core_tenancy::internal::tests::*`, `core_tenancy::migrate::tests::*`,
      `core_identity_data::users::tests::*` (the hooks) and
      `core_identity_data::internal::tests::*` (the sign-in reads).
    - `kn_core::authz_it` holds:
      - `core_api::identity::tests::*`;
      - `core_identity_data::me::tests::{inactive_user_is_401, unknown_user_is_401,
        reads_the_principal_per_request}`;
      - `core_tenancy::grant::tests::*`;
      - `core_tenancy::api::tests::*`;
      - `core_identity_data::users::tests::{permission_stage_by_actor,
        grant_holder_is_managed_by_platform_admins,
        grant_and_holder_write_are_ordered_by_the_row_lock}`;
      - `core_api::internal::tests::*`;
      - `core_identity_data::internal::tests::{principal_never_lists_manage_tenants,
        principal_is_404_for_a_suspended_tenant, lookup_refuses_users_of_a_suspended_tenant}`;
      - X4's `principal_reads_are_tenant_bound`.
    - The unit tests stay where §6 names them: `core_tenancy::lifecycle`,
      `core_identity_data::me`, `core_authz::users` and the route snapshots.
16. **Not run yet, or covered another way.**
    - `public_route_takes_a_tid_only_assertion`. Core serves no public route before slice 08's
      anonymous tenant view. `Authenticator::tenant` is that path, and the test asserts that a
      `tid`-only assertion is `401` on a signed-in route.
    - `atomic_operations_check_the_permission`. Atomic operations are slice 08's. The stage is
      in the pipeline, so they inherit it; slice 08 adds the test.
    - C16's `userType` case. `userType` is immutable and no trusted update path changes it
      before slice 08. The hook lists it, and the test covers the other four fields.
    - R21's `SERVICE` row. The `platform_user` `CHECK` refuses `SERVICE` in Phase 1, so the test
      calls the hooks with a fixture record.
    - Every kn-acceptance suite of this slice (#12) is gated on `KN_SLICES` and waits for slices
      08, 09a and 10.
    - `KN_ASSERTION_PUBLIC_KEYS` joins compose and `kn` when `kn` pins kn-sdk-rust and kn-core
      `v0.7.1`, after Craig merges the security PRs. (Done 2026-11-01 with slice 07's kn-dev PR:
      `kn` on kn-core `v0.10.0` and kn-sdk-rust `v0.8.1`; compose sets a dev public key.)
17. **Slice 08 wires:**
    - the record read check `core_authz::users::may_read` for `users` (C19);
    - `Actor::User` built from `Authenticator::signed_in` on every record route;
    - its access stage beside the `users` hooks on stage 1a;
    - the anonymous `/api/tenants` view through `Authenticator::tenant` (`tid` only);
    - the atomic-operations permission test.

    The `users` stages already run for every pipeline write.
18. **Slice 08 as built (kn-core #21, security path, reviewed by Craig; kn-core `v0.14.1`):**
    - `users::may_read` and the `users-permission` stage are gone. `users`' `readPermission`
      `[VIEW_ALL_DATA, MODIFY_ALL_DATA, MANAGE_USERS]` and `writePermission` `[MANAGE_USERS,
      MODIFY_ALL_DATA]` are data, checked by core-authz's record gate and by the stage 1a hook
      `collection-permission` that every collection shares (spec 08 §9 item 7). R15's detail is
      now the gateway text of every collection: `Insufficient permissions for <create|edit|delete>
      on users`.
    - The record gate reads the caller through `Authenticator::tenant` and the principal read in
      the request's transaction, so a `tid`-only assertion is anonymous there and answers `401`.
    - The anonymous `/api/tenants` view is two static routes in core-authz (spec 08 §9 item 9).
    - `atomic_operations_check_the_permission` waits for atomic operations
      (`core.query.atomic-operations`, a later row); `every_write_path_checks_the_permission`
      proves the stage runs in the pipeline itself, so every write path inherits it.
19. (fix 2026-11-01) **Writes to `/api/tenants` answer `403`** (C2, X5). Only `GET` routes
    existed, so a write answered `405 METHOD_NOT_ALLOWED`. kelta-io/kn-core#33 (security path
    `core-authz`): `POST /api/tenants` and `PUT`, `PATCH` and `DELETE /api/tenants/{id}` answer
    `403 READ_ONLY_COLLECTION` `Collection 'tenants' is read-only` to every signed-in caller,
    platform admins included, before the body is read; without `sub` they answer `401`
    (`authz_it::tenants_writes_are_read_only`).
20. (decision 2026-11-01) **`platform` is not a reserved slug** (C6; spec 10 Q7). The reserved
    top-level words are the edge's segments from the registry (`actuator`, `api`, `internal`,
    `robots.txt`, `ui`) and the issuer base's first segment (`auth` on the stacks).
    `tenancy.reserved-slugs`, seeded `[]`, adds an operator's own words without a deploy. The
    kn/api tenants case checks those words and a word added through the setting, not a fixed
    `platform` (kelta-io/kn-acceptance#32).
