# Settings in kn-core (spec p1/04)

The contract is kn-dev `specs/p1/04-settings.md`. This page maps it onto the code.

## Data

| What | Where | Written by |
|---|---|---|
| Definitions | `setting_definition` (platform) | `migrate`, from each package's `platform/setting-definitions.json` (core's: `metadata/system/platform/`) |
| Tiers | `tier` (platform) | `migrate`, from `platform/tiers.json` |
| Platform and tier values | `setting_platform_value` (platform) | `SettingsService::put/delete` (`Target::Platform`, `Target::Tier`) |
| Tenant values | `setting_value` (tenant; collection `setting-values`, kind `config`) | `SettingsService::put/delete` (`Target::Tenant`), or generic CRUD through the pipeline (slice p1/08) |
| A tenant's tier | `tenant.edition` | the `tenants` collection (slice p1/06 provisions) |

Resolution is `user → profile → tenant → tier → platform → default` (kn-sdk-rust
`kn_settings::resolve`). Phase 1 stores tenant values only (Q29).

## Reading

- `kn_settings::Settings` holds the registry (definitions, tiers, platform and tier values) and
  a bounded cache of tenant snapshots. `core_settings::DbLayers` loads both: the registry in one
  `PlatformTx("settings.registry")`, a tenant in its own `TenantTx` (scope from
  `TenantScopes`: kn-core passes `core_tenancy::TenantRegistry`, spec p1/06).
- Before the first load every lookup answers the embedded definitions' defaults
  (`core_settings::definitions::fallback_registry()`).
- `migrate` and `streams sync` read `core_settings::layers::job_registry(db)`: the tables when
  they exist, plus every embedded definition the database lacks.
- kn-edge and kn-identity read `/internal/settings/layers?prefix=…&tenantId=…` with
  `kn_settings::HttpLayers` and `KN_INTERNAL_TOKEN`; the same resolver runs on both sides.
  Core answers it from the database (`DbLayers`: the platform layers in a `PlatformTx`, the
  tenant's in its `TenantTx`), never from its registry or snapshot cache, under the request
  deadline `api.request-timeout-seconds` (`503` past it). Those readers react to a
  `ConfigChanged` the outbox sent after the commit, so the database has the write; core's
  registry may not have applied the same event yet (spec p1/04 §9).

## Invalidation (agent guide rule 3)

- `kn_core::settings::dispatcher` registers `Settings::apply` for every name in
  `kn_settings::CONFIG_NAMES` (`setting-values`, `tenants`, `setting-platform-values`,
  `setting-definitions`, `tiers`), then pushes the log filter and the sample ratio to
  `kn_telemetry::controls()`.
- The `settings load` startup task subscribes first, then loads (so no event is lost between);
  the `settings events` background task runs the subscription with the backstop
  (`cache.backstop-ttl-seconds`, a periodic `reloaded` delivery).
- A writer echoes its own receipts (`ConfigDispatcher::echo`), so it reads its write at once
  (R9); every other process applies the event from `KN_CONFIG` (≤ 1 s, C16).

## Writing

`SettingsService::put(actor, request_id, key, &target, value)` runs checks 2, 3, 5, 6 and 7; the
API (`core_settings::api`, under `/{slug}` on core's router) runs 1 to 5 in order first (signed
in, key visible, scope allowed, permission, tier exists), then reads the body. Check 1 is the
`PrincipalSource`: core-authz's `Authenticator` (the assertion, the tenant, the principal; spec
p1/06), which answers `401`, `404` `TENANT_NOT_FOUND` or `503`.

- Value checks (`core_settings::value::check`): the size (`settings.value-max-bytes`, alone when
  it fails, code `maxBytes`), every failing schema keyword (codes `type`, `nullable`, `enum`,
  `minValue`, `maxValue`, `minLength`, `maxLength`, `pattern`, `format`, …), then the check the
  schema names in `x-kn-check` (`tier-code`, `time-zone`, `log-filter`, `window-of`,
  `response-header-profiles`).
- Tenant writes: the pipeline on `setting-values` in the caller's `TenantTx` (row, version and
  `ConfigChanged` commit together, C9). Its `setting-value-checks` validator runs checks 2, 3
  and 6 for generic CRUD too.
- Platform and tier writes: one upsert or delete in a `PlatformTx("settings.write")` with a
  platform `ConfigChanged` on `kn.config.setting-platform-values.changed`, no version.
- A delete of nothing is a success with no event (C13).

## Hooks (`core_settings::hooks`, bound in `kn_core::wiring::bind`)

- `tenants` defaults `default-tier`: a blank `edition` becomes `tenancy.default-tier`.
- `tenants` validator `edition-names-a-tier`: a non-blank `edition` names a `tier` row (`enum`).
- `users` defaults `default-locale-and-timezone`: `users.locale.default` and
  `users.timezone.default`, effective for the user's tenant.
- `setting-values` validator `setting-value-checks`.

## Live knobs (`src/settings.rs`)

Each is a `Live<T>` closure over `settings.platform()`, read at every use: `relay`
(`events.outbox.relay.*`, `events.outbox.stats-interval-ms`), `broadcast`, `timings`
(`service.*`), `regex_backtrack_limit`, `max_payload`, `backstop`, `request_deadline`
(`api.request-timeout-seconds`, the layers endpoint's bound); the pool's `TxTimeouts` is
`SettingsTimeouts` (`db.*`). Values that cannot change while running stay bootstrap.

## Tests

- Unit: `core-settings` (`schema`, `definitions`, `value`, `authz`, `tier`, `seed`).
- Integration: `kn_core::settings::it` (database, NATS, two core processes, the API over HTTP;
  the layers endpoint beside a core registry that has not applied a write:
  `internal_layers_answer_a_write_core_has_not_applied`, `consumer_ahead_of_core_keeps_the_write`).
  Its timing tests (`cold_load_p99`, `two_instances_see_write_within_budget`) run with no other
  test beside them (`.config/nextest.toml`).
- `seed::defaults_match_appendix_a` pins every seeded default to spec Appendix A: a new
  definition adds its row there.
