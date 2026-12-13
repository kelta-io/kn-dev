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
| `base` | `root` or `issuer`: where the path starts. (kn-dev spec p4/16 C13 removed p4/14's `isolated-ui` base: a routes file that names it does not parse.) |
| `tenant` | `true`: the first segment after the base is the slug. |
| `path` | Literal segments, `*` (one segment), a final `**` (any rest, none included); `/` alone matches only the empty rest. |
| `methods` | Absent: `GET HEAD POST PUT PATCH DELETE OPTIONS`. `TRACE` and `CONNECT` are never routed. |
| `target` | `{"service": "kn-core" \| "kn-identity" \| "kn-shell"}` or `{"handler": "robots" \| "not-found" \| "module-routes" \| "apple-app-site-association" \| "protected-resource-metadata"}`. |
| `auth` | `public` (no credential read), `optional` (a credential is checked when sent), `required`, `guest` (a sent credential is checked as on `required`; none goes through [guest admission](operations.md#guest-admission)). Only core's `tenant: true` routes can be `guest`, never `admin`-tagged, `issuer` or `ws` ones. |
| `permission` | The system permission the principal needs (Cedar). Not allowed on `public`. |
| `tags` | Inputs to the route policies (Phase 1: `admin`; `session-only`, `credential-issuance`). One tag is read by the assertion instead: `credential-source` (kn-dev spec p6/09 C2), on which the edge signs a PAT's `cexp`/`cpid` or a connected app token's `capp`, so the service records the credential that made the request. |
| `kind` | `http`, `sse` or `ws` (a WebSocket handshake, then a tunnel: below). A `ws` route has `methods` exactly `["GET"]`, a `service` target, `auth` `required` and `cors` `edge`. |
| `timeouts` | `{connectMs, readMs, writeMs, idleMs}` overrides of `edge.upstream.*`. `idleMs` bounds each read of an `sse` or `ws` stream, and of an `http` route that sets it (a module route whose `responseMode` is `stream`, kn-dev spec p4/16), in place of `readMs`. |
| `maxBodyBytes` | Overrides `edge.request.max-body-bytes`. |
| `forwardCredentials` | `true`: `Authorization` and `Cookie` reach the upstream (only on `public`). |
| `cors` | `edge` (default: the edge answers CORS), `upstream` (the service does; its preflights are forwarded without a credential) or `public` (kn-dev spec p8/07 C3: any origin, `Access-Control-Allow-Origin: *` with no credentials, a preflight answered `204`; only with the `protected-resource-metadata` handler, which takes it always). |
| `oauthResource` | `true` only on a module's derived `required` acting route whose path has no `*` or `**` (kn-dev spec p8/07 C1): an OAuth protected resource (Module routes → OAuth protected resources). Serialized only when `true`. |
| `customHosts` | Kn-dev spec p9/10 R21: how the route answers on a tenant's custom host. `tenant` (the default of a `tenant: true` `root` route): a tenant path of the host's holder; `shared` (a tenantless `root` route whose path starts with a literal: `edge.robots`, `edge.custom-host`, `shell.assets`); `refresh` (a tenant `issuer` route whose path starts with a literal: `identity.token`, `identity.revoke`); `none` (every other route's default): never on a custom host. The handler `custom-host` (`GET /ui/shell/host.json`) is on one `shared` route only. |
| `responseHeaders` | The response-header profile, default `api`. A profile value may hold four placeholders: `{issuerOrigin}` (the issuer base's origin), `{imageOrigins}` (the setting `edge.image-origins`), `{connectOrigins}` (the setting `edge.connect-origins`, kn-dev spec p6/04 C16), `{scriptHashes}` (filled per response from the upstream's `Kn-Script-Hashes`); docs/operations.md → Response headers. |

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

## Module routes

kn-dev spec p4/06 (C8–C12). A tenant's installed modules serve routes under
`/{slug}/modules/{moduleId}/…`. They are not rows of the route table: each tenant document
(`GET /internal/tenants/{id}/edge-route-policies`) carries the tenant's served routes in
`moduleRoutes`, as `edge-route.v1` routes that core derived from each install's
`module-routes.json` (kn-sdk-rust `kn_routes::module::compile`).

- **The handler.** Core's table has one row, `core.modules.routes` (`/modules/**`, tenant, public,
  `target: {handler: module-routes}`). A request that matches it is decided at step 7 against the
  tenant's `moduleRoutes`, held in memory, and the matched derived route is the route for every
  later step: its `auth`, `permission`, `kind`, `maxBodyBytes`, `timeouts` and the `module`
  profile. A derived route always targets `kn-core`, which makes the signed module call: the
  edge resolves no module, connects to none and signs for none.
- **The order** (`Edge::module_route`): (a) a CORS preflight is answered by step 8 on
  `core.modules.routes`, before any match, from the CORS settings; (b) a request with no
  credential (no `Authorization`, no `kn.bearer.` entry) that no `public` route matches by path
  and method is `401`; (c) no match is `404`, a method miss included: no `405` and no `Allow`
  under the module prefix. An anonymous caller so learns only a tenant's public routes.
- **A miss with a credential** first verifies the credential as a `required` `http` route
  would, matches again, then asks core's `authz-head` once and, behind it, reloads the document
  and matches a last time (kn-dev spec p2/14's refresh). A signed-in caller reaches a route as
  soon as its install's apply commits. A request without a verified credential never drives a
  call to core; an anonymous caller may meet the old set until the reload.
- **Reloads.** `tenant-modules` is one of `tenant_policies::INPUT_NAMES`, so
  `kn.config.tenant-modules.changed.<tenantId>` and every `reloaded` delivery reload the tenant's
  document (rule 3). The match reads the last loaded document even while the snapshot is closed;
  a `required` route is then decided by the route check, which needs a usable snapshot, and core
  reads the install again before it calls the module.
- **A refused member.** The edge runs `kn_routes::module::check_document` on `moduleRoutes`. A
  member it refuses is refused on its own: the rest of the document loads, every request under
  that tenant's module prefix (preflights aside) answers `503 SERVICE_UNAVAILABLE`, a `warn` names
  the route ids, `kn_edge_module_routes_refused_total` counts it, and each reload checks the member
  again. A document without the member (a core older than this edge) loads as no routes.
- **Credentials.** A `required` route checks the credential and the route's permission; a
  module's own principal token (`amr` `service`) is `403` on every derived route. A `public`
  route reads no credential. `Authorization` and `Cookie` never reach core. A `ws` route is
  admitted as the realtime socket is (above). An `sse` route takes access tokens only (a `klt_`
  token is `401` before any lookup), and its assertion carries `cexp` and `cjti` as a `ws`
  route's does, so core ends the stream with the credential. A delegated token (`amr`
  `delegated`) is `403` on every module path, a miss included (kn-dev spec p5/01 C12).
- **Acting routes** (kn-dev spec p5/01 C1, C13). A derived route with `actsFor: "caller"`
  (`Route.acts_for`; only a `required` `http` or `sse` route) has its assertion carry the source
  credential: `cexp` and `cjti` for an access token, `cexp` and `cpid` (the PAT's id from the
  `pat-lookup.v1` answer) for a PAT. No other route carries `cpid`. An acting `sse` route admits
  a PAT, and core ends that stream on the `pid.<id>` marker; every other `sse` route keeps
  refusing a PAT.
- **Admission and counting.** Preauth runs before the tenant is known and sees only
  `core.modules.routes`; a `klt_` token there spends `pat-ip` on every module path. The module
  prefix is an API target: the edge's own errors are JSON:API documents, and a verified caller's
  request takes the tenant's rate admission. API call counting counts `required` derived routes
  only. Metrics, spans and logs name every derived route `module`, never a module id or a key.

### OAuth protected resources

kn-dev spec p8/07 C2–C5. A derived route with `oauthResource` is a **resource route**. Its
resource URI is `{platform.public-base-url}/{slug}{route path}` (`kn_routes::module::route_resource_uri`;
kn-mcp's is `https://<base>/<slug>/modules/kn-mcp`). The edge reads `platform.public-base-url`
(kn-core's setting, in `settings::PREFIXES`); while it is blank no route is a resource here:
the metadata is `404`, no `401` names it, and no token passes as a resource token.

- **The metadata** (`edge.oauth-protected-resource`, the edge's package route:
  `/.well-known/oauth-protected-resource/**`, root, `tenant: false`, `public`, `GET`, `cors: public`,
  handler `protected-resource-metadata`, profile `module`). The rest of the path, one trailing `/`
  removed, is the resource URI's path (RFC 9728 §3.1 inserts the well-known prefix between the
  origin and the path). The edge answers from the tenant document **as held**
  (`TenantPolicies::module_routes`, `Tenants::routable`): it never learns a slug from core, never
  waits on or refreshes the document, never calls `authz-head`. `200 application/json`,
  `Cache-Control: public, max-age=300` (the profile's `no-store` and `Pragma` replaced; its other
  headers stay), `Access-Control-Allow-Origin: *`, and
  `{resource, authorization_servers: [<tenant issuer>], bearer_methods_supported: ["header"]}`.
  An unknown slug, module or route, an unflagged route, a disabled install (its routes leave the
  document), a document not loaded or refused, and the origin root are `404`.
  `kn_edge_protected_resource_metadata_total{outcome=ok|not-found}` counts the answers.
- **The challenge.** Every `401` of a request whose path and method match a resource route of the
  document as held (the anonymous `401` of step 7 included) carries
  `WWW-Authenticate: Bearer resource_metadata="<metadata URL>"`, plus `error="invalid_token"` when a
  token was sent (`errors::name_resource_metadata`). Every other `401` is unchanged.
- **The resource audience** (check 6a, `jwt::Expected.resource` and `resource_prefix`). An `aud`
  that names a URI under `{public base}/{slug}/modules/` passes only on that URI's resource route,
  only as exactly `[<URI>]` (or the one string), and only with `auth_method` `app`; anything else
  naming one (another method, the API audience beside it, a second value) is `401 invalid_token`
  everywhere. An API token's rule is unchanged. On a resource route an `app` token that is not its
  resource token is `403` (every resource route acts for its caller, kn-dev spec p5/08 C17). The
  assertion of a resource token carries `amr` `app`, `cexp`, `cjti` and `rsrc` (the URI checked).
- A resource token reaches a route only through a document the edge already holds: a request
  with a resource token on a route this edge has not loaded yet is verified against the
  `module-routes` handler's own route and is `401`, so it never drives the miss refresh.

## Custom hosts

On a tenant's custom host (kn-dev spec p9/10 R21; operations.md → Custom hosts) the steps of
Matching are replaced, the holder's slug `S` known from the host registry:

1. No base selection, and no step 1a.
2. A first segment equal to `S` is removed, and the rest matched among the `tenant` routes; the
   target is forwarded as it is.
3. Otherwise a first segment that is a `shared` route's first literal matches the `shared` routes
   only, forwarded as it is; one that is a `refresh` route's matches the `refresh` routes only,
   forwarded as the issuer base's path, then `/S`, then the request's target.
4. Otherwise the path is matched among the `tenant` routes as if `/S` preceded it (step 3a
   applies), and forwarded as `/S` followed by the request's target.
5. No match is `404 NOT_FOUND`; a `none` route is never a candidate. A sign-in is never on a
   custom host: `GET /oauth2/authorize` there is `404`.

Validation (kn-routes) refuses a `customHosts` value on the wrong kind of route, a `shared` or
`refresh` path that does not start with a literal, and two groups that claim the same first
segment. `kn_routes::custom_host_reserved_segments` gives the first literals of the `shared` and
`refresh` routes, which a tenant's own path never shadows on a custom host.

## Reserved top-level segments

The first literal segments of the tenantless `root` routes (Phase 1: `actuator`, `api`,
`internal`, `robots.txt`), plus the first segment of the issuer base's path. Core refuses these
as slugs (spec 06 C6).
