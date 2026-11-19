# kn-mcp — agent guide

`kn-mcp/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). Read the root
[`CLAUDE.md`](../CLAUDE.md) first. Git, CI and releases follow the root guide and
[`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to kn-mcp. Paths
below are relative to `kn-mcp/` unless they start at the kn-dev root. The approved behavior is
[Phase 5 slice 14](../specs/p5/14-mcp.md).

kn-mcp is an MCP server (Streamable HTTP, stateless) for AI agents that act as the signed-in
user: record tools and collection resources generated per request from the caller's view of the
tenant. It is a **`tenant`-tier native distribution module** on `kn-module` (spec C1, C6): a tenant
admin installs it like any module version, core calls its one route `mcp` (an `sse` route,
`actsFor: caller`) at its native address for that install (C2), and every tool reaches the
platform API at `KN_MODULE_API_BASE` with the caller's delegated token (C11–C14). It keeps no
state between requests, holds no tenant data and opens no database in `serve` (C20).

**Security path** (rule 10): kn-mcp is the security surface of an agent that acts as the user. Its
paths are the entries for `kn-mcp/` in the root `.github/security-paths.yaml`; a PR that touches
one waits for Craig's review.

## Package map

| Path | Owns | Spec |
|---|---|---|
| `crates/kn-mcp/src/lib.rs` | `service(bootstrap, config, topology, binary, migrate_command)`, `SERVICE_NAME` (`mcp`), `SERVICE_NAMES`, `BUILD`; the package tests (`version_files`, `route_table_only_grows`, `module_settings_parse`, `instructions_fit_the_route_settings_bound`) | C6, C17, C20 |
| `src/config.rs` | `VARS` (`KN_CORE_INTERNAL_URL` and the `kn-module` variables; `KN_MODULE_API_BASE` required in split, the edge's own listener in `kn`; `KN_MODULE_BASE_URL` and any `KN_MCP_*` refused), `Config`, `Topology`, the native `ModuleConfig` (JWKS defaults to core's internal module-call JWKS) | C3, C20, C21 |
| `src/settings.rs` | the platform settings it reads: `platform.public-base-url` (the issuer when `KN_MODULE_ISSUER` is unset), `service.*`, `events.*`, `telemetry.*`; no setting of its own (its knobs are module settings, C17) | C20 |
| `src/wiring.rs` | the native mount `BASE_PATH` (`/modules/kn-mcp`), the route paths `/modules/kn-mcp/routes` and `…/routes/` (`GET`, `POST`), the config task (`module-signing-keys` and the settings), the module task, `CoreTenants`, health, the NATS drain | C3, C20 |
| `src/transport.rs` | Streamable HTTP, stateless: `Mcp::new(version)`, `Mcp::register(builder)` | C8, C9 |
| `src/platform.rs` | the platform API seam over `kn-module`'s `PlatformClient` (the delegated token, the deadline) | C11, C13, C18 |
| `src/catalog.rs`, `src/tools.rs`, `src/resources.rs` | the per-request tool catalog, `tools/call`, the collection resources | C11–C13, C15 |
| `src/metrics.rs` | the closed-label instruments | C19 |
| `src/migrate.rs` | `MIGRATE_COMMAND` (`kn-mcp migrate`), the one step `seed-mcp-module` (`kn_core::module_seed`) | C6 |
| `src/package.rs` | the manifest and package (`include_bytes!` through the link), `version_files`, `seed_module` | C6 |
| `crates/kn-mcp/module` | a link to kn-protocol `modules/kn-mcp/` (`monorepo/symlinks.txt`): the manifest and the package | C6 |
| `crates/kn-mcp/kn-conformance.json` | the kit's route fixture (`initialize`) | C23 |
| `docs/agents/`, `instructions.md` | what agents read | C15, C17 |
| `Dockerfile` | the split image (module calls on 8080, health on 8081) | C20 |

## Connecting a client

The endpoint is `<origin>/<slug>/modules/kn-mcp` (C6). Two ways reach it (kn-dev spec p5/22):

- **`kelta mcp install <client>`** writes a stdio entry that runs `kelta mcp serve --profile
  <profile>`: the CLI forwards each message to the endpoint with the profile's session, so the
  client's file holds no token. The clients are kn-protocol `cli/mcp-clients.json`.
- **The created-token dialog** (kn-shell `src/account/ApiTokens.tsx`): with `KN_MCP__USE`, a
  person who mints a personal access token sees an HTTP client's configuration with the endpoint
  and `Authorization: Bearer <token>`, rendered from the same catalog's `http` templates.

## Rules

- **The caller's, never more.** Every platform call carries the call's delegated token; kn-mcp
  holds no credential of its own and never widens what the caller may do.
- **Nothing kept between requests.** The catalog is built per request; no session map, no cache,
  no rate limiter (C11, C18).
- **The route table only grows.** One binary serves every version an install may still be on: a
  route key, path, method or kind never changes or goes (C1, `route_table_only_grows`).
- **Record content is data.** Nothing from a record steers the server; the packaged instructions
  tell the agent so.

## Tests

From the kn-dev root:

```bash
cargo nextest run --locked -j 8 -p kn-mcp       # unit tests and the conformance kit in process
cargo clippy --locked --all-targets -p kn-mcp -- -D warnings
cargo nextest run --locked -j 8 -p kn -E 'test(kn_mcp) | test(mcp_initialize_through_the_edge)'
```

A change to kn-protocol `modules/kn-mcp/package/` needs `node kn-protocol/scripts/module-packages.mjs`
(the package digest moves) and is a new module version (bump `version` in the manifest and
`Cargo.toml` together).
