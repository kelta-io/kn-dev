# Tenancy and users in kn-core (spec p1/06)

The contract is kn-dev `specs/p1/06-tenants-users-me.md`. This page maps it onto the code.
The HTTP routes (`/{slug}/api/admin/tenants`, `/{slug}/api/admin/platform-admins`,
`/{slug}/api/me/**`, `/internal/tenants`, `/internal/principals`, `/internal/users/**`), the
caller check, the principal read, the users permission and grant-holder stages and the
platform-admin grant are security paths: crate `core-authz` (CODEOWNERS, never auto-merged).

## Data

| What | Where | Written by |
|---|---|---|
| Tenants | `tenant` (self-scoped; collection `tenants`, kind `config`, read-only through the generic API) | `Provisioner::provision`; the status change of the platform tenant API |
| `data_schema` | `tenant.data_schema` | the `tenant_data_schema` trigger: `t_` and the id's 32 hex digits (C7) |
| `statusChangedAt` | `tenant.status_changed_at`, `platform_user.status_changed_at` | the `*_status_changed_at` triggers, on every status change (X17) |
| Users | `platform_user` (collection `users`, kind `data`) | the pipeline, with the `users` hooks; `signin::record_login` for `lastLoginAt` and `loginCount` |
| Profile grants | `profile_system_permission` (collection `profile-system-permissions`, read-only) | the core package (`records/profile-system-permissions.json`) |
| Platform-admin grant | `platform_admin` (platform resource `platform-admins`; RLS forced, no policy: `PlatformTx` only) | `core_authz::Grants` (the platform API) and `grant_platform_admin` (slice p1/09a's bootstrap) |
| Reserved slugs | `CoreSegments` (the served route table, the edge route registry, and the first segment of the optional issuer base `KELTA_AUTH_ISSUER_URI`'s path, spec p1/10 Q7) plus `tenancy.reserved-slugs` | code and bootstrap (mechanism) and the setting (operator additions) |

## The tenant registry

`core_tenancy::TenantRegistry` holds every tenant row by id and by slug.

- `service()` builds it in `settings::connect` and passes it to `settings::over` (it is the
  settings' `TenantScopes`) and to `settings::dispatcher`, which registers its `tenants` handler
  before the settings handlers.
- The `settings load` startup task subscribes to `KN_CONFIG`, then calls `TenantRegistry::load`
  (one `PlatformTx` labelled `tenant-registry`), then loads the settings registry.
- After the load it changes only in `TenantRegistry::apply`: a `tenants` delivery re-reads that
  one row; `reloaded` re-reads every row (rule 3).
- `TenantScopes::scope` answers from the registry, else reads the row without changing the
  registry. A tenant's scope never changes, so this keeps a tenant created on another pod a
  moment ago usable before its event arrives.
- The internal reads (`core_tenancy::reads`) never use the registry: they read the table, so a
  pod that has not applied an event yet answers the committed state (C3, finding 3).

## Provisioning

`Provisioner::provision(&mut tx, &actor, correlation_id, NewTenant)` runs in one `PlatformTx`
labelled `tenant-provision`; the caller commits it with `ProvisionedTenant::pending`
(`Outbox::commit_platform`) or rolls it back. Steps:

1. `PACKAGE_NOT_CURRENT` (`503`) when `package_state` holds another hash (C21).
2. The slug is trimmed and lower-cased; a reserved slug is `400` `reserved` (C6).
3. `Pipeline::create_with` writes the `tenants` row in `Tx::PlatformFor(tx, id)`: the kernel
   rules, `edition` from `tenancy.default-tier`, `status` `ACTIVE`. Its own effect installs the
   core package (`Loader::install`), so the tenant's definitions exist when the row's version
   is written. A concurrent duplicate slug is `23505` on `tenant_slug_key`: `400` `unique`.
4. The first admin is created through the pipeline on the profile named by
   `tenancy.admin-profile` (`500` when the package has no such profile).
5. One `security` log line names the actor.

The bootstrap of slice p1/09a calls the same function with values from its own config.

## The `users` hooks (`core_identity_data::users::bind`)

| Name | Stage | Rule |
|---|---|---|
| `login-names` | normalize | email trimmed and lower-cased, username trimmed, blank username none (R12) |
| `login-names-unique` | validator | no username equals another's username or email, ignoring case, nor the reverse (C14) |
| `anonymized-status` | validator | only a platform writer sets or leaves `ANONYMIZED` (`409`, R18) |
| `service-users` | validator | a `SERVICE` user changes only by a platform writer (`403`, R21) |
| `principal-inval` | effect | a change to `status`, `profileId`, `userType`, `email` or `username` enqueues `kn.inval.principal.<userId>` in the write's transaction (C16) |
| `no-delete` | delete guard | users are deactivated, not deleted (`403`, C12) |

Effect hooks return the receipts of the events they enqueue; the pipeline commits them with
the write.

## Sign-in reads (`core_identity_data::signin`)

`lookup(&mut TenantTx, login)` finds the one `ACTIVE`, non-`SERVICE` user whose email equals
the trimmed, lower-cased login, else whose username equals it ignoring case (R19, C14).
`record_login` sets `last_login_at` and adds one to `login_count`, and nothing else (R20). The
internal routes over them refuse a tenant that is not routable first (C20).

Email verification (kn-dev spec p5/03 C9): `users.emailVerifiedAt` (column `email_verified_at`,
migration `0101`) is system-maintained. Only `PlatformWriter::FEDERATION` supplies it (a JIT
create whose ID token said `email_verified: true`) and `verify_email` stamps it: one narrow
`UPDATE` like `record_login` (no history, no event, `updated_at` kept) of an `ACTIVE`,
non-`SERVICE` user whose stored email is the given one, keeping a time already set. The trigger
`platform_user_email_verification_cleared` sets it to `NULL` on every change of `email`, whatever
the write path. `by_email` is the lookup's `anyStatus` form: the normalized email in any status,
`SERVICE` excluded, never a username. Every lookup answer and the principal carry
`emailVerified`; `/api/me` serves `emailVerifiedAt`.

## The caller (`core_authz::caller`, C22, C24)

`Authenticator::signed_in(&RequestHead)` runs, in order: verify `Kn-Assertion`
(`kn_service::assertion::Verifier`, audience `kn-core`, keys `KN_ASSERTION_PUBLIC_KEYS`; `htm` and
`htu` bind the method and the path as forwarded) → `401`; resolve the URL's first segment
through the registry, routable only → `404` `TENANT_NOT_FOUND`; `tid` equals that tenant →
else `401`; read the principal by `sub` in that tenant's `TenantTx` (`principal::read`), the
grant from `platform_admin` in a `PlatformTx` (`principal::grant_held`) → `401` unless the user
is `ACTIVE`. `Authenticator::tenant` stops after step 3 (a public route: `tid` only). Nothing
is cached and no header but the assertion is read. It is also the settings API's
`PrincipalSource` (`portal` = `userType` `PORTAL`).

kn_service `Routes` has no middleware, so every tenant route is registered under `/{slug}` and
each handler calls the check first; the snapshot and `CoreSegments` see `/{slug}` as a
parameter, not a segment.

## The platform tenant API (`core_authz::api`, C2)

Every handler first requires `principal.platform_admin` (`403` `Platform admin required`), before
the body is parsed. Writes use `Actor::PlatformAdmin` (a trusted write: stamps `NULL`).

- `POST /tenants`: the allow-list → `NewTenant` → `Provisioner::provision` in `tenant-provision`;
  commit, then echo the receipts so this pod serves the tenant at once (C11).
- `PATCH /tenants/{id}`: `name`, `edition`, `status`, and `slug` (so a different value is
  `400` `immutable`); a `DECOMMISSIONED` tenant is `409`; `check_transition` (`409`
  `INVALID_STATUS_TRANSITION`); out of `ACTIVE` with grant holders takes the lock and keeps one
  effective grant; `Pipeline::update` in the target tenant's own `TenantTx` (R11); echo.
- `GET /tenants` (`tenants-list`): static SQL with optional filters, paged like slice p1/08
  (`query.page-size.default`, `query.page-size.max-http`).
- `/platform-admins`: `Grants::list`, `Grants::grant`, `Grants::revoke`.

## The grant (`core_authz::grant`, C10, C23, findings 7–9)

- `Grants::grant`: the grantee read `FOR SHARE` in its `TenantTx` (`ACTIVE` `INTERNAL`, routable
  tenant, else `400`), the insert in a `PlatformTx` (`409` `DUPLICATE` on the partial unique
  index), the platform event `kn.config.platform-admins.changed`, then the share lock ends.
- `Grants::revoke`: sets `revoked_at`/`revoked_by` (the row stays); `404` when not in effect.
- `LAST_PLATFORM_ADMIN`: the writer takes `grant::lock` (`pg_advisory_xact_lock`) in its own
  transaction, then `ensure_one_remains(excluded)` counts effective grants (not revoked, tenant
  `ACTIVE`, user `ACTIVE`: `platform_admin` in a `PlatformTx`, users in one `TenantTx` per
  tenant). Writers: revoke, the tenant status change, the grant-holder stage.
- `grant_platform_admin(&emitter, &mut PlatformTx, tenant, user)`: slice p1/09a's bootstrap and
  the recovery command, in the caller's transaction (it may have just provisioned the tenant);
  idempotent.
- `security(actor, action, tenant, user)`: the one `security` log line (no email, no token).

## The `users` access stages

Bound in `kn_core::wiring::bind`; the pipeline runs them as stage 1a (`AccessHook`, after the
read-only check, before coercion):

| Name | Rule |
|---|---|
| `collection-permission` (every collection, `core_authz::records`) | `Actor::User` writing needs one of the collection's `writePermission` (for `users`: `MANAGE_USERS` or `MODIFY_ALL_DATA`), read in the write's transaction → `403` `Insufficient permissions for <create\|edit\|delete> on users` |
| `grant-holders` (`core_authz::users`) | an update changing `email`, `username`, `status`, `userType` or `profileId` of a grant holder needs a platform admin (`Actor::PlatformAdmin`, `Actor::Platform`, or an `Actor::User` holding a grant) → `403`; moving a holder out of `ACTIVE` keeps one effective grant (`409`) |

The pipeline read the stored row `FOR UPDATE`, which orders this stage with a concurrent grant's
share lock. Reads of `users` need one of its `readPermission` (C19), checked by the record
routes' gate (`core_authz::RecordGate`, spec p1/08).

## The internal API (`core_authz::internal`)

Each route checks `KN_INTERNAL_TOKEN` first (`kn_service::is_internal_caller`, constant time) →
`401`. Tenants come from `core_tenancy::reads` (the table); a principal, a lookup or a login of
a tenant that is not routable is `404` (C20, C24).

`POST /internal/users/{userId}/email-verifications` (kn-core `internal::email_verifications`,
kn-dev spec p5/03 C9) also needs a `Kn-System-Call` with `sub` `kn-identity` (audience
`kn-internal://kn-core/internal/port-calls`, the port-call verifier and replay map), whose
`tenant_id` equals the body's `tenantId` (`403` otherwise). Body `{tenantId, email}`; `204`,
`404 NOT_FOUND` (missing or not `ACTIVE`), `409 EMAIL_CHANGED` (another address).

## Tests

`kn_core::tenancy::it` (database): provisioning, the registry and reads, the `users` hooks and
the sign-in reads. `kn_core::authz_it` (database, NATS, the core process over HTTP): the caller
check, `/api/me`, the platform tenant API, the grant and `LAST_PLATFORM_ADMIN` (concurrent
revokes included), the `users` access stages, the security log and the internal API.
`core_authz::users::tests`, `core_authz::api::tests` (paging). Unit tests: `core_tenancy::lifecycle::tests`, `core_identity_data::me::tests`,
`kn_core::tenancy::tests`, `core_settings::value::tests::admin_profile_setting_names_a_package_profile`.
