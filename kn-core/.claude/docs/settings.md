# Settings in kn-core (spec p1/04)

The contract is kn-dev `specs/p1/04-settings.md`. This page maps it onto the code.

## Data

| What | Where | Written by |
|---|---|---|
| Definitions | `setting_definition` (platform) | `migrate`, from each package's `platform/setting-definitions.json` (core's: `metadata/system/platform/`) |
| Tiers | `tier` (platform) | `migrate`, once, from `platform/tiers.json` (seed content, spec p2/06); then the tier admin API |
| Platform and tier values | `setting_platform_value` (platform) | `SettingsService::put/delete` (`Target::Platform`, `Target::Tier`) |
| Tenant values | `setting_value` (tenant; collection `setting-values`, kind `config`) | `SettingsService::put/delete` (`Target::Tenant`), or generic CRUD through the pipeline (slice p1/08) |
| A tenant's tier | `tenant.edition` | the `tenants` collection (slice p1/06 provisions); the `edition-code` hook stores the tier's code |
| Period quota usage | `quota_usage` (tenant) | `QuotaMeter` (spec p2/06) |

Resolution is `user → profile → tenant → tier → platform → default` (kn-sdk-rust
`kn_settings::resolve`). `setting_value` holds tenant, profile and user values (spec p2/23). The
layers and every cached view carry tenant and profile values; a user value is read in the request
that needs it (`SettingsService::own_values`) and nothing caches it (C3). `/api/me/settings` is the
only read that resolves one, through `View::with_profile` and `View::with_user`;
`/api/admin/settings/{key}?profileId=` previews a profile. Own writes are
`core_settings::own` (`/api/me/setting-values`): personal rows through `Pipeline::for_owner`, no
version and no event (C4), and no admin route reaches one (C2).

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
  `at-least-twice`, `holds`, `map-tile-url`, `response-header-profiles`). `map-tile-url`
  (kn-dev spec p2/45 R24) reads its sibling: a `ui.map.tile-url` value is refused, code
  `required`, while `ui.map.attribution` is empty.
- Tenant writes: the pipeline on `setting-values` in the caller's `TenantTx` (row, version and
  `ConfigChanged` commit together, C9). Its `setting-value-checks` validator runs checks 2, 3
  and 6 for generic CRUD too. Checks 2 and 4 run at stage 1a in core-authz's `setting-access`
  hook on every tenant path, from `authz::sees` and `authz::permits`: `Actor::User` only, `key`
  from the stored row on update and delete, an undefined key left to stage 8, a hidden key
  answered as an undefined one. Under an apply both hooks read the frozen definitions
  (`ApplyContext::definitions`, spec p2/31 R30). The settings route keeps its own early call of
  the same functions, for tier and platform scope and for its check order.
- A `guard` definition (spec p2/31 R49) refuses a PAT, `403 DESTRUCTIVE_NEEDS_SESSION`: tenant
  writes in `setting-access`; platform-admin routes (`/tenants/{id}/setting-values`, and the
  platform and tier scopes of `setting-values`) in `api::guard_refused`, where only a stated
  `amr` of `pat` refuses.
- An explicit `null` of `setting-values.value` is a value, not a missing one: the generic validator
  (`core_metadata::validate::null_is_judged_by_schema`) leaves a `JSON` field with `schemaFrom` to
  the schema check above (an absent `value` still fails `required`), and the store keeps it as
  JSON `null`, never SQL `NULL`. A definition whose schema allows `null` (`quota.*`: no limit)
  accepts it; one that does not answers the schema's `type` error.
- Platform and tier writes: one upsert or delete in a `PlatformTx("settings.write")` with a
  platform `ConfigChanged` on `kn.config.setting-platform-values.changed`, no version.
- A delete of nothing is a success with no event (C13).

### Node admins (kn-dev spec p9/07 R28–R30)

- A definition may set `nodeAdminEditable: true` only with the `org-node` scope, not `protected`
  and not a `quota` (`definitions::node_admin_problems`, `400 notApplicable` at
  `/nodeAdminEditable`). `nodeAdminChoices` names an unmarked list setting with the `org-node`
  scope whose items reference the same type as the marked key (`x-kn-ref`). Both are columns of
  `setting_definition` (migration `0170_node_admin_settings.sql`), read per request. Core marks
  `ui.theme.active`, `ui.messages.set`, `ui.home.route` (with `ui.theme.choices`,
  `ui.messages.choices`, `ui.home.choices`) and `ui.brand.name`.
- On `/api/admin/setting-values` a binding below the root is a node admin
  (`node_admin::NodeAdmin::of`): it lists and reads only marked values at nodes in its reach
  (`sees`), and writes only them (`check_write`): its binding node and below, the definition's
  write permission on its bound profile, and for a key with choices a name in the effective list at
  that node (`400 notAChoice` at `/data/attributes/value`). Any other key or scope is
  `403 FORBIDDEN` `meta.reason: nodeAdmin`; a node out of reach `400 orgNodeNotInReach`.
- `GET /api/setting-choices?filter[key]=&filter[orgNode]=` (`node_admin::add`) answers each
  choice at the node as `{name, displayName}`, for a marked key with choices and a caller who may
  write it there. The choice lists' `x-kn-ref` are `restrict`: a theme a list names, at a node or
  the tenant, is `409 IN_USE` on delete.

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
`SettingsTimeouts` (`db.*`). The module deliveries read `modules.events.backoff-seconds` and `.max-in-flight` per delivery and update each install's durable in place on a settings change (`module_deliveries::work_settings`, spec p4/05 C10). Values that cannot change while running stay bootstrap.

## Quotas and tiers (spec p2/06)

A quota is a setting: a definition with a `quota` member (`setting_definition.quota`; check 7 in
`core_settings::quota::check_definition`: schema `["integer","null"]` with `minimum` 0, scopes
`P`/`T`/`N`, protected, category `quota`, a `count` counter's collection and fields exist). The
limit is the effective value (`null` = unlimited); tier values are core seed content
(`platform/setting-platform-values.json`).

- `core_settings::quota::Quotas`: the catalog (definitions with a quota), changed only in
  `apply` (a `setting-definitions` `ConfigChanged` or a reload; `kn_core::settings::follow_quotas`
  registers it; rule 3) and loaded by the `settings load` task. It implements core-metadata's
  `QuotaRules`: the rules of a collection and a tenant's limit.
- **Write stage 8b** (`core_metadata::quota::check`, `Pipeline::with_quota`): on a write by any
  actor but `Platform` that makes a row count (a create, or an update that starts matching the
  `where`), it takes the advisory lock `kn.quota:{tenant}:{key}:{per}` in the write's
  transaction, counts the other matching rows (`store::count_matching`) and refuses at the limit
  with `409 QUOTA_EXCEEDED` (`meta.quota`, `limit`, `used`, `parentId`). A failing count fails
  the write (C11). Seats count `ACTIVE`, `LOCKED` and `PENDING_ACTIVATION` users.
  Platform writers skip the stage unless `PlatformWriter::runs_quota` says otherwise
  (`PORTAL_SIGNUP`, kn-dev spec p5/11; `FEDERATION`, JIT provisioning, spec p5/07 C12; the
  sandboxes').
- **The org tree's quotas** (kn-dev spec p9/01 R15, R16, R23): `quota.max-org-nodes` is a `count`
  quota on `org-nodes`, the root included (FREE 1, the root alone; PROFESSIONAL 1,000; ENTERPRISE
  and UNLIMITED 10,000; platform default 1,000; maximum 10,000). Its schema is `"integer"`, never
  `null`: check 7 accepts a quota without `null`, since an unlimited tree would make the closure
  unbounded. `quota.max-tree-depth` (1–12, default 8, no tier values) is a protected setting but no
  counter: the `org-nodes` validator reads it in the write's transaction and refuses a create or a
  move whose deepest node would sit below it (`409 QUOTA_EXCEEDED`, `meta.quota` the key,
  `meta.used` the depth the write would make). `org-tree.lock-timeout-ms` (100–30,000, default
  2,000) bounds the wait for a tenant's tree lock; past it a node write is `503 DATABASE_BUSY`
  (`kn_core::settings::org_tree_lock_timeout`).
- **`expires`** (kn-dev spec p5/11): a `count` quota may name a `DATETIME` field of its
  collection; a row whose value is set and not in the future does not count, in the stage 8b
  count (`store::count_unexpired`), the in-memory match and the usage. Check 7 refuses another
  type, a missing field, and `expires` on a `period` or owned count. `quota.max-portal-users`
  names `signupPendingUntil`, so an expired self-signup holds no seat.
- **Member quotas** (kn-dev spec p4/13 C5–C7, `core_metadata::quota::member`): `member-quotas` is a
  config type (table `member_quota`); a row is a `count` quota per owner whose limit is read from
  the owner's `user-entitlements` row, else the default row (the row with no `user`), through
  `limit_meaning`: `false` is 0, `true` and `null` no limit, an integer that limit, an array, an
  absent key and no row at all the quota's own `default`. Stage 8b runs it after the tenant quotas
  (so the locks are taken in one order: quotas by key, then member quotas by `name`) for every
  actor but `Platform`: `store::member_quotas` (one indexed read on `(tenant_id, collection)
  WHERE active`, in the write's transaction, no cache), the owner (`ownerField`, else `createdBy`;
  a null `LOOKUP` owner or a `createdBy` of a create is the actor), the owner's `userType` against
  `appliesTo`, the lock `kn.member-quota:{tenant}:{name}:{owner}`, the count (kn-dev
  spec p9/11 R34, Craig 2026-12-13: the trigger-kept tenant-wide counter `member_quota_usage`,
  read by `store::member_quota_used`, so a caller bound below the root still counts the owner's
  rows at every node) and `409 QUOTA_EXCEEDED` with `meta.kind: "member"`, `quota`,
  `entitlement`, `limit`, `used`, `owner`. Spec p2/06's own refusals carry `meta.kind: "tenant"`.
  The write checks of `member-quotas` (`member::bind`): `MEMBER_QUOTA_COLLECTION_INVALID` (not a
  tenant data collection, a `writableBy` one, or `meta.reason: "owner-scope"`),
  `MEMBER_QUOTA_WHERE_INVALID`, `MEMBER_QUOTA_LIMIT` (the setting
  `quotas.member.max-per-collection`, platform, 1–100, default 20), all `422`.
  `user-entitlements` (table `user_entitlement`): one row per member and one default row (a unique
  index on `coalesce(user_id, nil)`), the `values` field of the built-in type `ENTITLEMENTS`
  (kn-protocol `entitlements/values.v1`: its `$defs/fieldSchema` is the type's `schema`; the key
  pattern, 200 keys and 16 KiB are `core_metadata::entitlements::problems`, codes `pattern`,
  `maxProperties`, `maxLength`), owner `user` with `ownerScope: PORTAL` and
  `nullOwnerReadable`: the one named exception to spec p2/25 R7, a row with no owner is readable
  by every reader of the collection (the `OwnerRule.ownerless_readable` policy and the
  `Condition::Any` of `read_scope::owner_condition`; security path `crates/core-authz/`).
- **Node quotas** (kn-dev spec p9/11, `core_metadata::quota::node`): `node-quotas` (table
  `node_quota`, a root config type) caps a meter (`records` of one node-scoped collection with an
  optional `where`, `seats`, `portal-seats`, `nodes`) for the nodes of chosen `nodeTypes`. A node's
  cap is its `org-nodes.entitlementOverrides[entitlement]`, else its `node-entitlements` row's
  value, else the quota's `default` (R3; `false` 0, `true`/`null` no limit). The counters
  (`org_node_usage`, direct per node, none at the root) are kept by `kn_node_meter()` statement
  triggers on each capped table (`DdlOp::AddNodeMeter`, built when the quota is saved) and by the
  seat triggers on `org_assignment` and `platform_user`. Stage 8c runs after 8b for every actor
  but `Platform`: for each capped node at or above the written row's node, the lock
  `kn.node-quota:{tenant}:{quota}:{node}`, the subtree's sum and `409 QUOTA_EXCEEDED`
  `meta.kind: "node"`; a cap above the caller's binding answers `meta.scope: "ancestor"` with no
  node, limit or used (R7). `quotas.node.max-active` (platform, 1–200, default 50) bounds the
  active quotas. Repairs: `kn-core org-tree recount-usage --tenant <id>`; the migrate step
  `build-quota-meters`; `reconcile-collection-tables` reports a trigger without a quota and the
  reverse as `ORPHANED` items. `rate.node-share` (an `org-node` setting) is the node's share of the
  tenant's rate budget (Rate admission → Node key).
- **Usage**: `/{slug}/api/admin/settings` adds the quota spec to a quota's definition and
  `meta.usage` (`core_settings::quota::usage`: `count` from the store, `period` from
  `quota_usage`), read in one `TenantTx`; a failed read omits the usage and logs a warning.
- **`QuotaMeter`** (`period` quotas): `record` adds to the UTC period's row, `consume` refuses
  past the limit; both are one conditional upsert. `POST /internal/quota-usage`
  (`core_settings::internal::quota_usage`, internal token) takes the edge's batches
  (`{"entries":[{"tenantId","key","periodStart","amount"}]}`, ≤ 1000 entries): a bad entry refuses the
  whole batch (`400`), an unknown or decommissioned tenant is skipped, one `TenantTx` per tenant.
- **Tiers** (`core_settings::tiers`, platform admins only): `/{slug}/api/admin/tiers[/{code}]`
  creates, renames and deletes `tier` rows in one `PlatformTx` with a platform `ConfigChanged`
  on `tiers`; a tier a tenant's `edition` or `tenancy.default-tier` names is `409 TIER_IN_USE`.
  A delete removes the tier's values too (one `setting-platform-values` `deleted` event each).
- **Another tenant's settings** (`core_settings::tenant_settings`, platform admins only):
  `/{slug}/api/admin/tenants/{id}/settings[/{key}]` and `/setting-values[/{value}]`, written in
  the target tenant's `TenantTx` as `Actor::PlatformAdmin` (`NULL` stamps, history `SYSTEM`),
  one `security` line per write (admin, tenant, key; never the value). Scope `tenant` only.
- **Seed content**: `docs/metadata-package.md` → Apply rules.
- **Request concurrency** (R12, C12, C12a): `kn_core::concurrency` caps a tenant's API requests in
  flight per process at `tenancy.request-concurrency`; one over it waits first-in, first-out up to
  `tenancy.request-concurrency-wait-ms`, then answers `503 TENANT_CONCURRENCY_LIMIT`
  (`kn-core/CLAUDE.md` → Tenant request concurrency).

## The offboarding settings (kn-dev spec p9/12 R30, R34, R37, R39)

| Key | Scopes | Default | Read by |
|---|---|---|---|
| `org-tree.offboarding.quiesce-timeout-ms` | platform, tier | 60000 (1000–600000) | the export's quiesce (R30): past it `EXPORT_BUSY` |
| `org-tree.exports.max-tenant-bytes` | platform, tier, tenant (`protected`) | 2147483648 | the export, under the tenant's advisory lock before each part commits (R34): past it `EXPORT_TOO_LARGE` |
| `org-tree.offboarding.unconfirmed-days` | platform, tier, tenant | 30 (1–90) | `core.org-node.export-expiry`: an `EXPORTED` or `EXPORT_FAILED` row older is cancelled, `errorCode` `UNCONFIRMED` (R37) |
| `org-tree.offboarding.export-retention-days` | platform, tier, tenant | 30 (1–90) | the expiry: a purged node's export is erased past `purgedAt` plus this (R37) |
| `org-tree.offboarding.purge-delay-hours`, `org-tree.offboarding.min-purge-delay-hours` | see R39 | 24, 0 | the confirm (R39; not built yet) |

The ledger drain reads `retention.batch-size` (each `records.erased` event names at most 500 ids).

## Tests

- Unit: `core-settings` (`schema`, `definitions`, `value`, `authz`, `tier`, `seed`, `quota`,
  `tiers`, `internal`); core-metadata's quota stage (`pipeline::tests::quota_stage_*`) and seed
  content (`loader::tests::seed_*`).
- Integration: `kn_core::authz_it::member_quotas` and `::user_entitlements` (spec p4/13: the stage
  over a user collection, the concurrency, the write checks, the read scope), `kn_core::quota::it` (the meter, the stage under 20 concurrent writes, the
  internal report), `schema::tests::phase1_tiers_become_seeded`,
  `authz_it::nested_setting_write_stamps_null_and_logs`.
- Integration: `kn_core::settings::it` (database, NATS, two core processes, the API over HTTP;
  the layers endpoint beside a core registry that has not applied a write:
  `internal_layers_answer_a_write_core_has_not_applied`, `consumer_ahead_of_core_keeps_the_write`).
  Its timing tests (`cold_load_p99`, `two_instances_see_write_within_budget`) run with no other
  test beside them (the root `.config/nextest.toml`).
- `seed::defaults_match_appendix_a` pins every seeded default to spec Appendix A: a new
  definition adds its row there.

## The `wasm.*` settings (kn-dev spec p4/11 → Limits)

28 definitions, category `wasm`, each an integer whose schema maximum is its hard cap in
`core_wasm::caps` (`kn_core::extensions::tests::wasm_settings_definitions` holds the seed, the
table `core_modules::wasm_settings::DEFINITIONS` and the caps equal). Scopes are platform and
tier, or platform only: a tenant's own admin cannot raise its limits. `core-wasm` clamps every
value to its cap whatever a row says.

Writing `wasm.write.budget-ms`, `api.request-timeout-seconds` or
`db.idle-in-transaction-timeout-ms` is refused (`400`, code `crossCheck`) unless the budget stays
at most the request timeout and below the idle timeout (`core_settings::hooks::budget_refusal`).

## The `apis.*` settings (kn-dev spec p6/10 C14)

Seeded in `core_settings::seed` (platform, tier and tenant scopes; admin, protected) and read by
`kn_core::api_calls::caller` when a call runs, so a change applies to the next call:

- `apis.call.default-timeout-seconds` (30) and `apis.call.max-timeout-seconds` (120): the end and
  the clamp of the timeout chain (task, operation, API, default). The flow save rule reads the max
  too (`core_metadata::flows::tool_max_timeout`).
- `apis.call.connect-timeout-ms`, `apis.call.max-request-bytes`, `apis.call.max-response-bytes`.
- `apis.call.private-hosts`: the exact `host:port` entries whose private addresses an API call may
  reach (the test stacks' stand-in). It is the call policy's only allowance:
  `net.egress.allowed-hosts`, which other consumers use, never opens an API call.
- `apis.call.max-per-minute` and `apis.call.max-deferrals`: the tenant's call budget
  (`api_call_budget`, one row per tenant under its lock) and how often a step is deferred before
  `Api.BudgetExceeded`.
- `apis.max-operations`: the operations one `apis` item may hold.
- The quotas `quota.apis` (50) and `quota.egress-hosts` (20) count the two config types.

## The `atomic.*` settings (kn-dev spec p10/02 R2, R12, R19, R20)

Seeded in `core_settings::seed`, read by `core_api::atomic` at each request (`Limits::of`) and by
`core.atomic.idempotency.retention`. `t` is platform, tier and tenant with `at-most-inherited`; `p`
is platform only; `p n` is platform and tenant.

| Key | Scope | Default | Range | Bounds |
|---|---|---|---|---|
| `atomic.max-operations` | t | 100 | 1-1000 | operations per request or `record.transaction` step (`400 maxItems`, `meta.limit`); exposure `client`, so a create form's line grids stop adding at it (kn-dev spec p8/32 R18) |
| `atomic.max-body-bytes` | p | 1048576 | 1024-16777216 | the request body (`413`, `meta.limit`) |
| `atomic.max-written-rows` | t | 1000 | 1-10000 | records written, cascades and derived writes counted (`422 ATOMIC_TOO_LARGE`) |
| `atomic.deadline-ms` | p | 20000 | 1000-28000 | the request, clamped to `service.shutdown.deadline-ms` less 2000 (`504 ATOMIC_TIMEOUT`, nothing stored) |
| `atomic.max-errors` | p | 50 | 1-500 | errors collected before the pass stops (`meta.errorsTruncated`) |
| `atomic.idempotency-ttl-hours` | p n | 24 | 1-168 | how long a key and its answer live; the retention window, in hours |
| `atomic.idempotency-retention.dry-run` | p n | false | | `core.atomic.idempotency.retention` counts and deletes nothing |
| `atomic.max-stored-response-bytes` | p | 262144 | 1024-4194304 | an answer over it is stored as type and id per result and replays with `meta.replayedCompact` |

## The `bulk.*` settings (kn-dev spec p6/09 C10, C11, C13, C15)

Seeded in `core_settings::seed` and read by `kn_core::bulk_jobs` at each create and each batch,
so a change applies to the next create or batch of a running job. Scope `t` is platform, tier and
tenant (each with `at-most-inherited`: a tenant or tier may only lower the value); `p` is
platform only.

| Key | Scope | Default | Range | Bounds |
|---|---|---|---|---|
| `bulk.max-rows` | t | 10000 | 1–100000 | data rows per file (`422 BULK_TOO_MANY_ROWS`) |
| `bulk.max-columns` | t | 200 | 1–1000 | columns per file |
| `bulk.max-file-bytes` | t | 10485760 | 1–52428800 | the decoded file (`422 BULK_FILE_TOO_LARGE`); the create's body cap derives from it |
| `bulk.max-active-jobs` | t | 2 | 1–20 | `QUEUED` or `RUNNING` jobs per tenant (`409 BULK_JOB_LIMIT`) |
| `bulk.max-active-jobs-per-user` | t | 2 | 1–20 | the same, per owner |
| `bulk.rows-per-second` | t | 100 | 1–1000 | a job's average write rate (the next batch's `runAt`) |
| `bulk.batch-size` | t | 200 | 1–1000 | rows per batch |
| `bulk.batch-max-seconds` | p | 10 | 1–60 | a batch stops taking rows after this; it bounds how long a batch holds its job's row lock and the authorization fence |
| `bulk.batch-timeout-seconds` | p | 60 | 5–300 | the queue kind's timeout; `at-least-twice` `batch-max-seconds` |
| `bulk.batch-retry.max-attempts` | p | 5 | 1–20 | attempts of a transient batch failure |
| `bulk.batch-retry.backoff-seconds` | p | 5 | 1–300 | the first retry's delay, doubling |
| `bulk.cancel-lock-timeout-ms` | p | 15000 | 100–60000 | a cancel's wait for the job's row lock (`503 DATABASE_BUSY` past it) |
| `bulk.max-concurrent-creates` | p | 2 | 1–64 | creates parsing a file at once per process (`503 BULK_BUSY`) |
| `bulk.xlsx.max-uncompressed-bytes` | p | 104857600 | 1048576–524288000 | bytes inflated from one `.xlsx`, counted, never declared sizes |
| `bulk.xlsx.max-entries` | p | 10000 | 10–100000 | zip entries of one `.xlsx` |
| `bulk.retention.max-age-days` | t | 90 | 1–3650 | `core.bulk-jobs.retention`'s window (no `at-most-inherited`) |
| `bulk.retention.dry-run` | platform, tenant | `true` | | the retention type counts and deletes nothing |

**`at-least-twice`** (new with this slice, `core_settings::value::CHECKS`, kn-protocol
`definition-schema.v1`): the object form `{"name": "at-least-twice", "sibling": "<last key
segment>"}` on an integer schema; the value must be at least twice the sibling key's effective
value in the write's context (`bulk.batch-timeout-seconds` names `batch-max-seconds`), code
`minValue`. Unlike `window-of` (which may add `atLeast`), it takes exactly `name` and `sibling`.

**`holds`** (kn-dev spec ops/ui-portability R7, `core_settings::value::CHECKS`, kn-protocol
`definition-schema.v1`): the object form `{"name": "holds", "value": "<string>"}` on an array
schema; the value must list that string, code `contains` ("must hold …"). The subset has no
`contains` keyword, so the rule is a named check: `ui.portability.required-renderers` names
`{"name": "holds", "value": "web"}`, so web can never be dropped from the required renderers.

## The `records.*` settings (kn-dev spec ops/ui-portability R27)

`records.rich-text.max-bytes` (262144, 1024–16777216, platform and tenant, admin): the most bytes of
one `RICH_TEXT` value's document, serialized. Seeded in `core_settings::seed` and read per write by
`core_metadata::pipeline` through `QuotaRules::limit_in` (the write's tenant view), with the seeded
default when no reader is bound; more answers `400 maxLength` at the field. A protected field's
value is not measured (it is sealed).

## The `reports.*` settings (kn-dev specs p11/01 R42, p11/02 R32, p11/03 R17)

Scopes platform, tier and tenant; `x-kn-check: at-most-inherited`, so a tenant or tier only lowers
the inherited value. Read from the caller's view at each request.

| Key | Default | Range | Bounds |
|---|---|---|---|
| `reports.max-groups` | 5000 | 1–50000 | row-by-column groups of a dataset; more is `tooLarge`, never a cut table |
| `reports.max-records` | 2000 | 1–10000 | rows of a `records` dataset; more is `more: true` |
| `reports.max-live-seconds` | 20 | 1–25 | one run; `core_settings::hooks` keeps it below `api.request-timeout-seconds` |
| `reports.max-path-depth` | 2 | 1–3 | references a path follows |
| `reports.max-definition-bytes` | 262144 | 1024–1048576 | the definition |
| `reports.concurrency.per-user` | 2 | 1–20 | one person's runs at once, per process |
| `reports.concurrency.per-tenant` | 4 | 1–100 | a tenant's runs at once, per process |
| `reports.concurrency.wait-ms` | 2000 | 0–10000 | the wait for a place before `429 REPORT_BUSY` |
| `reports.max-background-seconds` | 300 | 1–1800 | one run in the background (p11/02 R27) |
| `reports.background.max-per-user` | 2 | 1–20 | one person's background runs, waiting or running, before `429 REPORT_BUSY` |
| `reports.results.retention-hours` | 24 | 1–168 | how long a background result is kept |
| `reports.runs.retention-days` | 90 | 1–730 | how long a run's row is kept |
| `reports.max-per-user` | 200 | 1–5000 | the reports one person owns |
| `reports.max-shares` | 50 | 1–500 | the shares of one report |
| `reports.versions.max-per-report` | 50 | 1–500 | the versions kept of one report, the present one included; a lower value applies at its next save (kn-dev spec p11/04 R6) |
| `reports.grantees.max-per-minute` | 60 | 5–600 | one person's searches for whom to share with |
| `reports.paper.size` | `A4` | `A4`, `LETTER`, `A3`, `LEGAL` | the page size of a report's PDF when the report names none (kn-dev spec p11/05 R1); a tenant sets its own |
| `reports.files.max-pages` | 100 | 1–500 | a report with more pages has no PDF |
| `reports.files.max-records` | 50000 | 1–100000 | the rows one list of records has in Excel or CSV, never above `data-export.max-rows` |
| `reports.files.retention-hours` | 24 | 1–168 | how long a file is kept, sealed |
| `reports.files.max-per-user-per-hour` | 30 | 0–1000 | the files one person makes in an hour; `0` stops them |
| `reports.files.max-bytes` | 10485760 | 1 KiB–32 MiB | one file |
| `reports.files.max-tenant-bytes` | 1073741824 | 1 MiB–100 GiB | all kept files of a tenant. Checked when a file is asked for, so files being made at once can pass it a little |
| `reports.files.summary-seconds` | 30 | 0–120 | how long a file waits for its summary |
| `reports.schedules.min-interval-minutes` | 15 | 1–1440 | how close together the times of one schedule may be, and Send now to the run before it; `at-least-inherited` (kn-dev spec p11/06 R6) |
| `reports.schedules.max-per-user` | 20 | 0–1000 | one person's schedules |
| `reports.schedules.max-recipients` | 200 | 1–2000 | whom one run reaches, after profiles and org nodes are looked up; a run with more fails |
| `reports.schedules.max-runs-per-day` | 200 | 0–10000 | the runs of one person's schedules in 24 hours, tests not counted |
| `reports.schedules.max-tests-per-hour` | 10 | 0–100 | the tests one person sends themself |
| `reports.deliveries.max-at-once` | 1 | 1–10 | the messages a workspace makes at once; each holds one of `jobs.max-concurrent-per-tenant`, which its flows use too |
| `reports.deliveries.max-delay-minutes` | 120 | 5–1440 | how long a message may wait for the hourly limit (kn-notify's `notify.reports.max-sends-per-hour`) before it is `late` |
| `reports.deliveries.max-tenant-bytes` | 1073741824 | 1 MiB–100 GiB | the files that wait for their mail; past it the next message waits |
| `reports.deliveries.figures-in-mail` | `true` | a boolean | off: a schedule's mail is a title and a button, without files; a tenant sets its own |
| `reports.reuse.max-seconds` | 900 | 0–86400 | how old a person's own figures may be where a page asks for ready ones (blocks, Home); `0`: always run (kn-dev spec p11/07 R5) |
| `reports.flow.max-groups` | 200 | 1–2000 | the groups of one data set `report.run` answers a flow with |
| `reports.flow.max-sends-per-day` | 500 | 0–10000 | the runs all flows of a workspace begin with `report.send` in 24 hours, apart from people's schedules |
| `reports.copies.allowed-domains` | `[]` | 100 domains | the outside mail domains a copy may go to, exact matches; empty: none. A tenant sets its own, and it is read again before each message |

`reports.ai.*` (kn-dev spec p11/03 R15–R17; read by kn-core `reports::ai::Ai::of` before every call to a
model). The first six decide what is sent and to whom: a tenant sets them, with `MANAGE_LLM_MODELS`
(`guard` definitions, so in a signed-in session or an approved plan, never by a token). The rest are
bounds at platform, tier and tenant (`at-most-inherited`).

| Key | Default | Range | What it does |
|---|---|---|---|
| `reports.ai.drafts` | false | | people may ask for a report in their own words |
| `reports.ai.summaries` | false | | a report's page may carry a few sentences about its figures |
| `reports.ai.model` | none | an active `llm-models` name | the model of both; while it is named, `409 IN_USE` for its delete |
| `reports.ai.leave-out-personal` | true | | fields classified `pii` or `sensitive`, and people, are not named to the model |
| `reports.ai.instructions` | empty | 2000 characters | the workspace's own words, sent with each request |
| `reports.ai.min-group-records` | 5 | 2–1000 | a figure made from fewer records is not told to the model; `x-kn-check: at-least-inherited`: a tenant or tier only raises it |
| `reports.ai.max-requests-per-user-per-hour` | 30 | 1–1000 | questions and summaries of one person; then `429 REPORT_AI_LIMIT`, or a run without a summary |
| `reports.ai.max-attempts` | 3 | 1–5 | a question's answers, repairs included |
| `reports.ai.max-seconds` | 120 | 10–600 | one question or summary, without its wait for the calls per minute |
| `reports.ai.max-catalog-bytes` | 65536 | 4096–524288 | what the fields sent with a question may take; more has the collections chosen first |
| `reports.ai.max-facts` | 120 | 1–500 | the figures a summary is told |
| `reports.ai.retention-hours` | 24 | 1–168 | how long a question with its answer, and a summary, are kept sealed |

## Reports on Home (kn-dev spec p11/07 R9)

`ui.home.max-reports` (6, 0–20, `client`) is how many cards Home draws and lets a person add. `ui.home.reports`
(user only, `client`, `userEditable`, default `[]`) holds them: `{report: <id>, parameters}`, 20 at most. kn-core
checks the shape and reads nothing from it.

## The `ui.layout.collapsed` user setting (kn-dev spec ops/ui-portability R20)

Seeded in `core_settings::seed` and `metadata/system/platform/setting-definitions.json`: scope
user only, exposure `client`, `userEditable`, default `{}`, an object from `<view>/<node>` to a
boolean. kn-core serves it in `GET /api/me/settings` and stores each user's value through
`/api/me/setting-values` like `ui.list.mode-choices`; `settings.value-max-bytes` bounds it, and
`@kn/blocks`' `UserPrefs` keeps the newest 500 entries. kn-core reads nothing from it: it is the
user's section collapse state, read and written only by the UI.

## The `ui.layout.dismissed` user setting (kn-dev spec p2/44 R23)

Seeded beside `ui.layout.collapsed`, with the same scope, exposure and storage: an object from
`<view>/<node>` to the dismissal's time (a string of at most 40 characters), default `{}`. The
shared core writes it when a `kn.alert` is dismissed and keeps the newest entries; a dismissed
alert stays dismissed until the author changes its node id. kn-core reads nothing from it.

## The `ui.layout.split` user setting (kn-dev spec p2/45 R39)

Seeded beside `ui.layout.collapsed`, with the same scope, exposure and default: an object from
`<view>/<node>` to the primary pane's share of a `kn.split-view`, a number from 0.2 to 0.6. The
UI core writes it by read-modify-write when the user moves the divider and keeps the newest 500
entries; kn-core reads nothing from it.

## The provider console's client settings (kn-dev spec p9/13 R11, R18)

Seeded in `core_settings::seed` and `metadata/system/platform/setting-definitions.json`, both
core-owned, exposure `client` (served through the manifest's settings), scopes platform and tenant
only, so never a node admin's (no `org-node` scope, not `nodeAdminEditable`) and one value per
tenant:

- `ui.org-console.usage-warn-ratio`: a number 0.5–0.99, default 0.8. kn-ui-core's
  `org_node_usage::health` shows a node `near` its cap when a meter with a limit above 0 has
  `used ≥ limit × ratio`.
- `ui.org-switcher.menu-items`: an integer 1–20, default 7. The most live assignments the user
  menu's switch group lists before "All places…".

kn-core reads neither. Test: `core_settings::seed::tests::console_settings_definitions`.
