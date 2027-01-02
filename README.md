# Kelta Next

Kelta Next is a multi-tenant, metadata-driven application platform: tenants define their own
collections, fields, views, flows, approvals and permissions as data, and the platform serves
them through a standard JSON:API, a web shell, a CLI, native Apple apps and an MCP server. It is
written as a small Rust **core** plus **modules**, with a UI **shell** that loads
micro-frontends declared by those modules.

It is a ground-up rebuild of the original Kelta platform (called "today's Kelta" or "the
reference" throughout the docs; it is not public). The rebuild keeps every job its users need
done and redesigns how each is done; it is not API-compatible with the original.

> **Status: pre-1.0, under active development.** APIs, schemas and configuration change without
> notice, and there are no stability guarantees yet. Do not run it in production.

## What is in it

| Area | Highlights |
|---|---|
| Data | Collections and fields defined at runtime, row-level tenant isolation in Postgres, field-level security and encryption, formulas, search, versioned records |
| Automation | Flows (a state-machine language with tasks, timeouts and retries), approvals, scheduled jobs, a transactional outbox to NATS JetStream |
| Security | Built-in OpenID Connect provider (`kn-identity`), OIDC federation, TOTP MFA, Cedar policies at the edge, a vault for credentials |
| Modules | A versioned module protocol: modules add collections, routes, flow tools and UI, and run out of process (Rust SDK) or as WASM |
| Clients | The web shell and setup UI, `@kn/*` web SDK and components, the `kelta` CLI, a SwiftUI app for iPhone, iPad and Mac, an MCP server for AI agents |
| Operations | One all-in-one binary (`kn`) or one service per binary, configuration as code (`kn config plan/apply`, git workflow), OpenTelemetry traces, logs and metrics |

## Quick start

You need git, curl and Docker with Compose v2, on macOS, Linux or Windows (in WSL 2). Nothing else:
no account, no token, no build.

```bash
git clone --filter=blob:none https://github.com/kelta-io/kn-dev.git
```

```bash
cd kn-dev && ./dev
```

It downloads the newest published version that fits your checkout (about 330 MB the first time),
starts it, waits until sign-in works, prints this and opens your browser:

```text
Kelta Next is ready.

  Address    http://localhost:8080/dev/
  Username   admin@example.test
  Password   kn-dev-correct-horse-battery
```

- **The password works on this computer only.** It is public, so the platform refuses it at any
  address but the stack's own on `localhost`. Never put real data in this stack.
- **Ports.** When 8080, 5432 or 4222 is in use, it takes the next free port and says so.
  `KN_DEV_HTTP_PORT`, `KN_DEV_POSTGRES_PORT` and `KN_DEV_NATS_PORT` set them.
- **After that**: `./dev stop` keeps your data, `./dev reset` deletes it, and `./dev status` and
  `./dev logs` show what runs. Run `./dev` again after a `git pull` for the newer version.

The published version does not hold your own changes: `./dev --build` builds your checkout (about 20
minutes the first time). The stack and its options are described in
[`.claude/docs/stacks.md`](.claude/docs/stacks.md).

To build and test from source, see [CONTRIBUTING.md](CONTRIBUTING.md).

## Repository layout

The platform is one repository. Each top-level `kn-*` directory is one component with its own
`README.md` and `CLAUDE.md` (its package map, idioms and test commands).

| Directory | What |
|---|---|
| [`kn-core/`](kn-core/) | The core service: metadata, records, query, flows, approvals, authorization, settings, vault, jobs |
| [`kn-identity/`](kn-identity/) | The identity service: OpenID provider, sessions, MFA, federation |
| [`kn-edge/`](kn-edge/) | The edge proxy (on a fork of Cloudflare's Pingora): routing, authentication, rate admission |
| [`kn-notify/`](kn-notify/), [`kn-files/`](kn-files/), [`kn-mcp/`](kn-mcp/), [`kn-observability/`](kn-observability/) | Platform modules: notifications, files, the MCP server, the observability query port |
| [`kn/`](kn/) | The all-in-one `kn` binary that links every service |
| [`kn-protocol/`](kn-protocol/) | The contracts: OpenAPI, JSON Schema, AsyncAPI, WIT and module packages |
| [`kn-sdk-rust/`](kn-sdk-rust/), [`kn-sdk-web/`](kn-sdk-web/) | The module SDKs, also released to read-only mirrors for out-of-tree modules |
| [`kn-shell/`](kn-shell/), [`kn-ui-core/`](kn-ui-core/), [`kn-apple/`](kn-apple/) | The web shell, the shared UI core (WASM and native), the SwiftUI app |
| [`kn-cli/`](kn-cli/) | The `kelta` command line |
| [`acceptance/`](acceptance/) | The black-box acceptance suites (Playwright) and the phase gate tooling |
| [`specs/`](specs/) | One spec per slice of work, written before the code |
| [`inventory/`](inventory/) | The feature inventory: every job the original platform does, and its decision here |
| [`compose.yaml`](compose.yaml), [`compose.split.yaml`](compose.split.yaml), [`compose/`](compose/) | The two base stacks (all-in-one and split) at the root; their test, gate and phase overlays in [`compose/overlays/`](compose/overlays/) |
| [`scripts/`](scripts/), [`monorepo/`](monorepo/) | Tooling, the CI affected-set map |

## Documentation

Start at the [documentation hub](docs/README.md). The [documentation workflow](docs/documentation-workflow.md) explains how to generate a complete status and reference catalog from the current revision.

- [`ROADMAP.md`](ROADMAP.md): the architecture, the stack and the phased plan, with every major
  decision and why.
- [`CLAUDE.md`](CLAUDE.md): the engineering rules every change follows (tenant isolation by type,
  config changes broadcast, secrets as types, contracts first, …). It is written for coding
  agents and humans alike.
- [`specs/`](specs/): the slice specs. Each records the rules, the design calls and the test map of
  one piece of work; [`specs/_template.md`](specs/_template.md) is the format.
- [`.claude/docs/`](.claude/docs/): CI, the `kn` binary, the stacks, the gate, releases and the
  acceptance suites.
- Each component's `README.md`, `CLAUDE.md` and `docs/`.

## How it is built

Work is planned in phases (see `ROADMAP.md` → Phases). Each slice of a phase starts with a spec
in `specs/`, is built with its unit and black-box tests, and a phase ends when its gate, the
acceptance suites against a pinned `distribution.yaml`, passes twice in a row on both the
all-in-one and the split topology. Phase gate results and parity reports are in
[`reports/`](reports/). Much of the code is written by AI coding agents working from those specs,
and every change touching a security path is reviewed by a maintainer.

## Contributing

Contributions are welcome: read [CONTRIBUTING.md](CONTRIBUTING.md) first. Everyone taking part
follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Security

Please do not open a public issue for a vulnerability. Report it privately as described in
[SECURITY.md](SECURITY.md).

## License

Kelta Next is licensed under the [Apache License, Version 2.0](LICENSE). Copyright 2026 RZWare
LLC; see [NOTICE](NOTICE).
