# The route table

Routes are data (rule 7). Each package declares its own routes; kn-edge holds no list of routes
in code. The contract is spec p1/10 → Route registry contract; the entry schema is kn-protocol
`schemas/internal/edge-route.v1.schema.json`. kn-sdk-rust's `kn-routes` generates the types
and holds the one validator that both `kn migrate` and the edge run.

## How a package declares a route

A system package lists its routes in `routes.json` (kn-protocol
`packages/system-modules/<package>/routes.json`; kn-edge's own copy is
`crates/kn-edge-core/package/routes.json`):

```json
{
  "formatVersion": 1,
  "owner": "kn-edge",
  "routes": [
    { "id": "edge.robots", "base": "root", "tenant": false, "path": "/robots.txt",
      "methods": ["GET", "HEAD"], "target": { "handler": "robots" }, "auth": "public" }
  ]
}
```

`kn migrate` then does the following:

1. It replaces the owner's whole set in core's platform table `edge_route`.
2. It runs the validator on the resulting table, in the same transaction.
3. It bumps `edge_route_version`.
4. It emits one `kn.config.edge-routes.changed` event.

A table the validator refuses fails the migration and commits nothing. In Phase 1, `migrate` is
the only writer. The module host becomes the second writer in Phase 3.

The edge reads core's `GET /internal/edge-routes` (`{version, routes}`) at startup (startup
task 4). It reads the whole table again on every `edge-routes` event and on `reloaded`. Only the
handler swaps the table (rule 3). The swap is atomic, and a lower `version` is ignored.

## Entry fields

| Field | Meaning |
|---|---|
| `id` | `^[a-z0-9][a-z0-9.-]{0,127}$`, unique; names the route in logs and metrics. |
| `owner` | The declaring package; `migrate` replaces a whole owner's set. |
| `base` | `root` or `issuer`: where the path starts. |
| `tenant` | `true`: the first segment after the base is the slug. |
| `path` | Literal segments, `*` (one segment), a final `**` (any rest, none included); `/` alone matches only the empty rest. |
| `methods` | Absent: `GET HEAD POST PUT PATCH DELETE OPTIONS`. `TRACE` and `CONNECT` are never routed. |
| `target` | `{"service": "kn-core" \| "kn-identity" \| "kn-shell"}` or `{"handler": "robots" \| "not-found"}`. |
| `auth` | `public` (no credential read), `optional` (a credential is checked when sent), `required`, `guest` (a sent credential is checked as on `required`; none goes through [guest admission](operations.md#guest-admission)). Only core's `tenant: true` routes can be `guest`, never `admin`-tagged, `issuer` or `ws` ones. |
| `permission` | The system permission the principal needs (Cedar). Not allowed on `public`. |
| `tags` | Inputs to the route policies (Phase 1: `admin`). |
| `kind` | `http`, `sse` or `ws` (a WebSocket handshake, then a tunnel: below). A `ws` route has `methods` exactly `["GET"]`, a `service` target, `auth` `required` and `cors` `edge`. |
| `timeouts` | `{connectMs, readMs, writeMs, idleMs}` overrides of `edge.upstream.*`. |
| `maxBodyBytes` | Overrides `edge.request.max-body-bytes`. |
| `forwardCredentials` | `true`: `Authorization` and `Cookie` reach the upstream (only on `public`). |
| `cors` | `edge` (default: the edge answers CORS) or `upstream` (the service does; its preflights are forwarded without a credential). |
| `responseHeaders` | The response-header profile, default `api`. A profile value may hold three placeholders: `{issuerOrigin}` (the issuer base's origin), `{imageOrigins}` (the setting `edge.image-origins`) and `{scriptHashes}` (filled per response from the upstream's `Kn-Script-Hashes`); docs/operations.md → Response headers. |

## Matching

1. **Base.** When the issuer base has its own origin, a request on the issuer's host uses base
   `issuer`. When the issuer base has a path, a path that starts with it uses base `issuer` on
   any host, and the prefix is removed. Everything else uses `root`. Tenantless `root` routes
   also match on the issuer's host. `Host` is compared lowercased, with no trailing dot and no
   default port. An issuer base with its own origin takes that whole host: only tenantless
   `root` routes and kn-identity answer there.
   - **1a.** `GET`/`HEAD` on exactly
     `/.well-known/oauth-authorization-server{issuer path}/{slug}` is handled as RFC 8414's
     appended form. kn-identity receives `/{slug}/.well-known/oauth-authorization-server`.
     Every other `/.well-known/` path is `404`.
2. **Tenantless first.** A first segment equal to a tenantless route's first literal matches
   only tenantless routes.
3. **Tenant.** Else a slug-shaped segment is the slug. An unknown or unroutable tenant is `404`
   `TENANT_NOT_FOUND`.
   - **3a.** `internal` or `actuator` right after the slug is `404` on every base.
4. **Otherwise** `404 NOT_FOUND`.
5. **Specificity.** Among the routes whose pattern matches, only those whose methods include
   the request's method count.
   - More literal segments win; then a route without `**`; then a route that lists methods.
   - Equal routes on different bases prefer `issuer`; then the lower `id`.
   - Table order never matters. Two routes with the same base, tenant flag, pattern and
     methods conflict, and the table is refused.
6. **Path hygiene** (`400 INVALID_PATH`): any of the following refuses the request.
   - An encoded unreserved character (`%61pi`, `%2e`).
   - `.` or `..`; an empty segment (`//`).
   - `;` or `\`.
   - A raw or encoded control character.
   - A malformed `%`, a raw byte `>= 0x80`, a space or `#`.
   - A target that is not origin-form.

   Literals are compared byte for byte, and `%2F` stays inside one segment. The target is
   forwarded unchanged.
7. **Method.** Patterns match but none allows the method: `405 METHOD_NOT_ALLOWED`. Its `Allow`
   header is the union of the matching patterns' methods.

Because the most specific route wins, core's `/{slug}/api/**` shadows nothing: a longer literal
prefix (a module's `/{slug}/api/modules/{id}/**`) always wins.

## Validation: the whole table or nothing

The edge refuses a fetched table whole and keeps the one it has. It logs one `error` naming the
route ids and counts `kn_edge_route_table_rejected_total`. A refused first table keeps the edge
not ready. The shared validator refuses a table when:

- it fails the schema, or two entries share an `id`;
- two entries conflict;
- a pattern after a slug starts with `internal` or `actuator`;
- a `public` route names a `permission`, or a `forwardCredentials` route is not `public`;
- a `ws` route lists methods other than exactly `GET`, has a handler target, `auth` other than
  `required`, or `cors` `upstream`;
- a `guest` route is not `tenant: true`, is tagged `admin`, is on the `issuer` base, or belongs to
  a package other than core's;
- a route under `/{slug}/api/<segment>` targets a service other than kn-core, and `<segment>`
  is not listed for it in kn-protocol `public-api/api-prefixes.yaml`.

The edge adds the address check: a `target.service` with no upstream address refuses the table.
The exception is `kn-shell`, whose address is optional. Without one, the shell routes answer
`503 SERVICE_UNAVAILABLE`.

## `ws` routes

kn-dev spec p2/02 (E1–E10). Phase 2 has one: core's `realtime.socket`, `/{slug}/ws/realtime` (a
tenant route like every other: the slug names the tenant, and the root `/ws/realtime` is no
socket).

- **The upgrade first** (`upgrade::check`, E7): HTTP/1.1, `Upgrade: websocket`, `Connection`
  naming `upgrade`, `Sec-WebSocket-Version: 13`, a `Sec-WebSocket-Key` of 16 base64 bytes. Anything
  else is `400 BAD_REQUEST` `WebSocket upgrade required` (a version refusal also carries
  `Sec-WebSocket-Version: 13`), before the credential is read and never forwarded. Another method
  is the table's `405`; its `Allow` is the union of every matching pattern's methods.
- **The credential** (`credential::Offered`, E2–E4): an access token from exactly one source,
  `Authorization: Bearer` or one `kn.bearer.<token>` entry of `Sec-WebSocket-Protocol` (every such
  header read as one comma-separated list, entries trimmed; the prefix is exact). Both sources,
  two bearer entries or an empty one: `401` `Invalid or expired JWT token`. Neither: `401`
  `Missing Authorization header`. A `klt_` token: `401` `Invalid or expired JWT token` before any
  lookup. The entry is read on `ws` routes only; elsewhere `Sec-WebSocket-Protocol` is never a
  credential. Then the token checks, the principal and the route check run as on every route
  (E5, E6).
- **The forwarded handshake** (`forward::ws_request_edits`, E9, E10): `Upgrade: websocket` and
  `Connection: Upgrade` set again after step 3 stripped the client's; `Sec-WebSocket-Protocol` as
  one header with the offered entries minus the bearer entry, in order (none left: no header);
  `Sec-WebSocket-Extensions` removed (no `permessage-deflate`); `Authorization` removed; the
  target byte for byte. The assertion adds `cexp` and `cjti` (the token's `exp` and `jti`), so
  core ends the socket at expiry and on revocation without seeing the token. No log, span or
  event records a header value, so the bearer entry is never logged.
- **The tunnel** (the adapter, E8): only a `ws` route's peer allows the upgrade
  (`HttpUpstreamRequestPolicy::standard()`); every other route keeps `deny_upgrades()`, and a
  `101` there is `502`. Core's `101` passes with its own headers (its `Kn-*` ones removed,
  `X-Request-Id` added, no profile); any other status passes as a normal response. Each direction
  of the tunnel ends after `edge.upstream.ws-idle-timeout-ms` (default 1 h, or the route's
  `timeouts.idleMs`) without a byte: core's pings keep a live socket busy. The tunnel holds its
  connection slot (`edge.downstream.max-connections`) and ends at the edge's shutdown deadline
  (the client sees `1006` and reconnects). The upstream is always HTTP/1.1. Pingora carries the
  upgrade-race fix, fork patch (f) (docs/pingora.md).
- **Not done at the edge, on purpose**: no `Origin` check (the socket's credential is never
  ambient, so a cross-site page cannot open it as the user), no CORS (it does not apply to
  WebSockets), and no per-tenant or per-user socket limit (core owns them).

## Reserved top-level segments

The first literal segments of the tenantless `root` routes (Phase 1: `actuator`, `api`,
`internal`, `robots.txt`), plus the first segment of the issuer base's path. Core refuses these
as slugs (spec 06 C6).
