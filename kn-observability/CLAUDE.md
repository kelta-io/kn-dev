# kn-observability — agent guide

`kn-observability/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). Read the
root [`CLAUDE.md`](../CLAUDE.md) first. Git, CI and releases follow the root guide and
[`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to
kn-observability. Paths below are relative to `kn-observability/` unless they start at the kn-dev
root. The approved behavior is [Phase 5 slice 17](../specs/p5/17-observability.md).

kn-observability is the tenant's request log, request detail and log viewer: a **native platform
distribution module** (spec C9) built on `kn-module`. Core calls its three routes at its native
address for every tenant (C20); it reads the platform's trace store (Tempo) and log store (Loki)
and adds the tenant matcher itself. It calls no platform API and holds no tenant data.

**Security paths** (rule 10, spec C30): `crates/kn-observability/src/query/`, `src/scope.rs`,
`src/backends/credential.rs` and `ui/**`. The entries in the root `.github/security-paths.yaml`
are added with the slice; a PR that touches them waits for Craig's review.

## Package map

| Path | Owns | Spec |
|---|---|---|
| `crates/kn-observability/src/lib.rs` | `service(bootstrap, config, topology, binary, migrate_command)`, `SERVICE_NAME` (`observability`), `SERVICE_NAMES`, `BUILD` | C28 |
| `src/config.rs` | `VARS` (`KN_CORE_INTERNAL_URL` and the `kn-module` variables; any other `KN_OBSERVABILITY_*` is refused), `Config`, `Topology`, the native `ModuleConfig` (JWKS defaults to core's internal module-call JWKS) | C28 |
| `src/scope.rs` | `TenantScope`: made only from a verified route call's `tid` (`TenantScope::of`); no literal, `Default` or serde | C11 |
| `src/routes.rs`, `routes/params.rs` | the route handlers: every query parameter parsed into a typed filter, JSON:API answers, `links.next`, `meta.sampleRatio`, the `424`/`404` errors | C13, C15, C17 |
| `src/query.rs` | `TelemetryQuery` (the port), `Backends` (the adapter, settings read at each call), the cursor (`filter_hash`, bound to its filters and range), the bounded HTTP client (no redirect, deadline, byte cap, org id and credential only on the configured origin) | C12, C16, C17 |
| `src/query/render.rs` | the one renderer of TraceQL and LogQL: the tenant conjunct first, every value a quoted literal (`quote`, `regex_escape`), `MAX_LITERAL_BYTES` | C14 |
| `src/query/tempo.rs`, `query/loki.rs` | the two backends: a trace is looked up through the scoped search before it is fetched, and every row without the tenant (or, for logs, without `kn_visible = "true"`) is dropped and counted | C15, C16 |
| `src/backends/credential.rs` | `CredentialReader`: the `observability.backends.credential` read over core's `module.platform-credential` capability, cached 60 s, dropped on `platform-credentials` `ConfigChanged`, never logged | C18 |
| `src/settings.rs` | the `observability.*` settings and their readers; `exposed-attributes` never holds the tenant or user key | C19 |
| `src/wiring.rs` | the native mount `BASE_PATH` (`/modules/kn-observability`), the config task, the module task (the module is built once settings load), `CoreTenants`, health | C28 |
| `src/migrate.rs` | `MIGRATE_COMMAND`, the one step `seed-module` (`kn_core::module_seed`) | C9 |
| `crates/kn-observability/module` | a link to kn-protocol `modules/kn-observability/` (`monorepo/symlinks.txt`): the manifest, the package and the built UI bundle `ui/`, which the manifest's `ui` pins | C9, C22 |
| `crates/kn-observability/build.rs` | embeds the bundle: one `include_bytes!` per file `ui/ui-manifest.json` lists (`package::UI_FILES`), served by the module and passed to the seed (`seed::check_with_files`) | C22 |
| `kn-conformance.json` | the kit's fixtures for the three routes | C29 |
| `ui/` | the UI source: `kn-observability.request-list`, `.request-detail`, `.log-list` on `@kn/shell-api`, built by `knModule` into kn-protocol `modules/kn-observability/ui/`, which also writes the package's `records/components.json` | C26 |
| `Dockerfile` | the split image (module calls on 8080, health on 8081) | C28 |

## Rules

- **The tenant is the call's.** A query takes a `TenantScope`, and only `TenantScope::of` makes
  one, from the verified claim. No request value names a tenant.
- **One renderer.** TraceQL and LogQL text is built only in `query/render.rs`: the tenant
  conjunct first, then the filters, each value a quoted literal. A new filter is a new `Field`
  or `Stage` with a hostile-corpus case in `render/tests.rs`.
- **Every answer row is checked again.** A backend row without the scope's tenant (or a log
  record not `kn_visible`) is dropped and counted (`kn_observability_rows_dropped_total`), never
  shown.
- **No tenant literal in a `.rs` file.** Use `kn_telemetry::tenant::{ATTRIBUTE, LOKI_ATTRIBUTE,
  VISIBLE_ATTRIBUTE}`; CI's guard refuses the literals outside kn-telemetry.
- **The UI renders text only.** No HTML, Markdown, auto-linking or `dangerouslySetInnerHTML`
  (a source test enforces it); links only from ids `api.ts` validated; pages are opened by route
  name.
- **A backend failure is `424`**, never an empty list (`meta.backend` names it).

## Tests

From the kn-dev root:

```bash
cargo nextest run --locked -j 4 -p kn-observability          # unit, routes, the conformance kit in process
cargo test --doc --locked -p kn-observability                # the TenantScope compile_fail doctests
cargo clippy --locked --all-targets --all-features -p kn-observability -- -D warnings
cargo nextest run -p kn-observability --run-ignored only     # lgtm_it: grafana/otel-lgtm by digest, needs docker (nightly)
pnpm --filter @kn/observability-ui run typecheck && pnpm --filter @kn/observability-ui run test
pnpm --filter @kn/observability-ui run check                 # the committed bundle and components.json are the build's
```

After a change under `ui/src/`, run `pnpm --filter @kn/observability-ui run build` (it rewrites
kn-protocol `modules/kn-observability/ui/` and `package/records/components.json`), then
`node kn-protocol/scripts/module-packages.mjs` (the package digest moves) and set the manifest's
`ui.manifest.sha256` to the new `ui/ui-manifest.json`'s; `package::tests` fail until both pins
match. A changed bundle is a new module version (bump `version` in the manifest, `Cargo.toml` and
`ui/vite.config.ts` together).

## Operations

[`docs/runbooks/observability.md`](docs/runbooks/observability.md): the backend settings, the
credential, what a `424 TELEMETRY_UNAVAILABLE` means, and the ingest boundary.
