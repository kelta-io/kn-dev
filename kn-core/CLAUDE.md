# kn-core — agent guide

Shared rules for every `kn-*` repo: [`kn-dev/CLAUDE.md`](https://github.com/kelta-io/kn-dev/blob/main/CLAUDE.md).
Read it first. This file adds what is specific to this repo.

**Security paths** (`crates/core-authz/`, `crates/core-modules/`, see `.github/CODEOWNERS`): human
review, never auto-merge. Check a PR that touches them ~10 minutes after creating it.

## Package map

| Crate | Owns | Spec |
|---|---|---|
| `crates/kn-core` | `service()` (the core `Service` value), `routes` (the core router), `cli` (`serve`/`migrate`), the `kn-core` binary | p1/01 |
| `crates/kn-core` | `schema` (`migrations/`, history `_kn_migrations_core`), `migrate` (the job and its post-migrate `steps()`), the `schema check` startup task | p1/02 |

The database contract (roles, conventions, policy form, tables, CNPG shape) is
[`docs/schema.md`](docs/schema.md). Change it in the PR that changes the schema.

The ROADMAP's crate list (`core-model`, `core-storage`, `core-api`, …) arrives slice by slice;
each new crate stays small (Gate 0 build budget).

## Binaries and wiring

- `main()` (`src/main.rs`) → `cli::main()`: parse arguments (exit `2`), read the bootstrap config
  with `kn_service::read_bootstrap()` (exit `78`), then `serve` or `migrate`.
- `serve` runs `kn_service::serve(BUILD, &bootstrap, |b| Ok(vec![service(b, MIGRATE_COMMAND)?]))`.
  kn-dev's all-in-one `kn` calls the same `kn_core::service` with `"kn migrate"`, so nothing
  differs between topologies but the list and the command the schema check names. `service()`
  builds the lazy pool; its `schema check` startup task keeps the process not ready until the
  schema is at head.
- `migrate` (`migrate::main()`) is the only schema writer and reads only `DATABASE_*`; `serve`
  never migrates and writes nothing at start (spec p1/01, C19; p1/02, C15, C22; tested).

## Database

- **No statement outside a `TenantTx` or `PlatformTx`.** Request paths use
  `db.begin_tenant(&scope)`; cross-tenant work loops tenants or uses
  `db.begin_platform("label")`. Never `SET`, `set_config` or `SET ROLE` here: CI's sql guard
  fails the build (they live in kn-db).
- **Static SQL in a `TenantTx` carries the predicate**: `tx.tenant_predicate(TableTenancy::Tenant)`
  for a tenant table (`tenant_id = $n`), `TableTenancy::SelfScoped` for `tenant` (`id = $n`).
  Platform tables are read only in a `PlatformTx`. Every repository test runs twice: normally
  and under `kn_db::testing::predicate_only_tx` (RLS off, so only the predicate isolates).
- **Add a migration**: `crates/kn-core/migrations/<head + 1, 4 digits>_<description>.sql`. It runs
  in its own transaction as `kn_platform`. Never edit an applied file (its checksum fails the
  job); fix forward with a new one. Follow `docs/schema.md` → Schema conventions: a tenant table
  gets `tenant_id`, the `tenant_isolation` policy, RLS enabled and forced; a platform table gets
  RLS enabled and forced and no policy (revoke the app role's default grant on a platform table
  the app role must not read). Then accept the `core_tables_are_exactly` snapshot and update
  `docs/schema.md` → Tables. `catalog_follows_conventions` names anything you missed. A
  deliberate exception to a convention is a `kn_db::testing::Exception` (table, convention,
  reason) in that test, with the spec that decided it.
- **Add a post-migrate step**: append a `kn_db::migrate::Step` to `migrate::steps()`. It gets
  the `Db` and opens its own `PlatformTx`s (one per tenant for per-tenant work, each labelled
  and committed as it finishes). It runs on every `migrate` run, and a failed run leaves what
  it committed, so it must be idempotent. A step that checks many items pushes each failure
  into `Failures` and fails once.
  Seed rows and package installs go here or in a migration, never in `serve` (C22).

## Adding to the core service

Everything goes through `service()` in `src/lib.rs`, explicitly:

- **Route:** add it in `routes::routes()` with `Routes::get/post/…`, then accept the new
  `route_table` snapshot (`cargo insta review`). No catch-all under `/api`.
- **Startup task** (must succeed before ready; retried with backoff):
  `.startup_task(StartupTask::new("name", || async { … }))`.
- **Background task** (starts once ready, gets a `CancellationToken`):
  `.background_task(BackgroundTask::critical(…))` or `::restartable(…)`.
- **Health check** (aggregate `/actuator/health` only, 2 s timeout):
  `.health_check(HealthCheck::new("name", || async { … }))`.
- **Shutdown step:** `.shutdown_step(ShutdownStep::new("name", ShutdownPhase::Storage, …))`.

## Tests

`/verify` runs everything. Database tests need Postgres and PgBouncer:
`eval "$(~/GitHub/kn-dev/scripts/test-db.sh up)"` first (CI's `postgres: true` does the same).
Each is a `#[sqlx::test(migrations = false)]` test on its own database, provisioned with the role
contract by `kn_db::testing::TestDatabase`; `testing::migrated` runs core's migrate job on it.
Always pass `migrations = false`: without it sqlx applies `migrations/` itself, as the superuser.

`crates/kn-core/tests/process.rs` runs the real binary: exit codes, `migrate` (exit `0`, a second
run changes nothing, no listener), and SIGTERM → readiness `503` during the 5 s drain → exit `0`.

## Dependencies

`kn-config`, `kn-db` and `kn-service` come from the private `kn-sdk-rust` repo by git tag
(`v0.3.0`); `kn-db`'s `testing` feature is a dev-dependency only. `sqlx` matches kn-db's version
and features (`sqlx::migrate!` embeds `migrations/`). CI reads it
with the read-only deploy key in the `KN_DEPLOY_KEYS` secret (kn-dev CLAUDE.md → CI); locally,
`.cargo/config.toml` makes cargo use the git CLI and your own GitHub credentials.
