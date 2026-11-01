# Tenancy and users in kn-core (spec p1/06)

The contract is kn-dev `specs/p1/06-tenants-users-me.md`. This page maps it onto the code.
The HTTP routes (`/api/admin/tenants`, `/api/admin/platform-admins`, `/api/me/**`,
`/internal/tenants`, `/internal/principals`, `/internal/users/**`), the principal read, the
users permission and grant-holder stages and the platform-admin grant are security paths
(core-authz, CODEOWNERS): they land in their own PR.

## Data

| What | Where | Written by |
|---|---|---|
| Tenants | `tenant` (self-scoped; collection `tenants`, kind `config`, read-only through the generic API) | `Provisioner::provision`; the status change of the platform tenant API |
| `data_schema` | `tenant.data_schema` | the `tenant_data_schema` trigger: `t_` and the id's 32 hex digits (C7) |
| `statusChangedAt` | `tenant.status_changed_at`, `platform_user.status_changed_at` | the `*_status_changed_at` triggers, on every status change (X17) |
| Users | `platform_user` (collection `users`, kind `data`) | the pipeline, with the `users` hooks; `signin::record_login` for `lastLoginAt` and `loginCount` |
| Profile grants | `profile_system_permission` (collection `profile-system-permissions`, read-only) | the core package (`records/profile-system-permissions.json`) |
| Platform-admin grant | `platform_admin` (platform resource `platform-admins`) | the grant and revoke API (security PR) |
| Reserved slugs | `CoreSegments` (the served route table) plus `tenancy.reserved-slugs` | code (mechanism) and the setting (operator additions) |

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

## Tests

`kn_core::tenancy::it` (database): provisioning, the registry and reads, the `users` hooks and
the sign-in reads. Unit tests: `core_tenancy::lifecycle::tests`, `core_identity_data::me::tests`,
`kn_core::tenancy::tests`, `core_settings::value::tests::admin_profile_setting_names_a_package_profile`.
