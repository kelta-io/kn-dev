# kn-core — agent guide

Shared rules for every `kn-*` repo: [`kn-dev/CLAUDE.md`](https://github.com/kelta-io/kn-dev/blob/main/CLAUDE.md).
Read it first. This file adds what is specific to this repo.

**Security paths** (`crates/core-authz/`, `crates/core-modules/`, see `.github/CODEOWNERS`): human
review, never auto-merge. Check a PR that touches them ~10 minutes after creating it.

## Package map

| Crate | Owns | Spec |
|---|---|---|
| `crates/kn-core` | `service()` (the core `Service` value), `routes` (the core router), `cli` (`serve`/`migrate`), the `kn-core` binary | p1/01 |

The ROADMAP's crate list (`core-model`, `core-storage`, `core-api`, …) arrives slice by slice;
each new crate stays small (Gate 0 build budget).

## Binaries and wiring

- `main()` (`src/main.rs`) → `cli::main()`: parse arguments (exit `2`), read the bootstrap config
  with `kn_service::read_bootstrap()` (exit `78`), then `serve` or `migrate`.
- `serve` runs `kn_service::serve(BUILD, &bootstrap, |b| vec![service(b)])`. kn-dev's all-in-one
  `kn` calls the same `kn_core::service`, so nothing differs between topologies but the list.
- `migrate` is the only schema writer; `serve` never migrates (spec p1/01, C19, tested).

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

`/verify` runs everything. `crates/kn-core/tests/process.rs` runs the real binary: exit codes,
and SIGTERM → readiness `503` during the 5 s drain → exit `0`.

## Dependencies

`kn-config` and `kn-service` come from the private `kn-sdk-rust` repo by git tag. CI reads it
with the read-only deploy key in the `KN_DEPLOY_KEYS` secret (kn-dev CLAUDE.md → CI); locally,
`.cargo/config.toml` makes cargo use the git CLI and your own GitHub credentials.
