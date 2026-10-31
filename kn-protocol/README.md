# kn-protocol

The contracts of Kelta Next. Every interface that crosses a repo boundary is defined here as
OpenAPI or JSON Schema before any code exists. Rust and TypeScript types are generated from it.

Plan: [`kn-dev/ROADMAP.md`](https://github.com/kelta-io/kn-dev/blob/main/ROADMAP.md), sections
"Module protocol v2" and "Repos".

## Contents (planned)

| Path | What |
|---|---|
| `module/openapi.yaml` | Module protocol v2: the manifest, actions, hooks, events, services, routes, UI contributions and settings. It grows from the external-module protocol v1 in today's Kelta (`docs/module-protocol/openapi.yaml`). |
| `module/manifest.schema.json` | The JSON Schema of the module manifest, including the embedded metadata package |
| `internal/` | The internal contract for system modules (edge, identity): principal resolution, tenant and domain resolution, the route registry feed, policy sets, rate-limit config |
| `public-api/` | The snapshot of today's public surface: the captured `/api/docs`, the endpoint index and the error catalog. Kelta Next must keep it black-box compatible. |
| `events/` | Event schemas: platform events, record and config changes, module triggers |
| `crates/kn-protocol-types` | Generated Rust types |
| `packages/protocol` | Generated `@kn/protocol` TypeScript types |
| `crates/kn-conformance` | A CLI that checks a running module against the protocol |

## Rules

- **Change order:** a protocol change is released here first, then the SDKs, then the consumers (bumped by Renovate).
- **No breaking changes in place:** a breaking change gets a new major version, which ships beside the old one.

## License

MIT (see `LICENSE`), so that a third-party module in any language can implement the protocol.
This matches today's module protocol and SDKs (kelta-io/kelta#2131).
