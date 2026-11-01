# P1.10 — Edge (security): Pingora; tenant resolution, JWT + PAT auth, routing from the registry, Cedar route check, security headers

> **Status:** ⚪ Draft
> Security slice: the implementation PRs get CODEOWNERS review and are never auto-merged; this
> spec gets the reviewer bot and Craig's review. It carries three decisions of the spec 09a
> review that bind the edge (relayed by the orchestrator, 2026-11-01): the bearer-token header
> rules (R5), the end-to-end assertion smoke test (§6, C7) and the sign-in timing assumption
> (§1 Assumptions). Where they differ from spec 09a as merged, this spec says so (X3). Checked
> against spec 08 as reviewed (#40): X2 resolved, X11 new.
> **Repos:** kn-edge; kn-core (the route registry resource and its internal feed, X1); kn-protocol;
> kn-sdk-rust (the shared error renderer, Q11); kn-dev (the all-in-one wiring, the dev stack) ·
> **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`GY` = `kelta-gateway/src/main/resources/application.yml`,
`KA/` = the `kn-acceptance` repository (reference suites, read at its `main`).
"Spec 01" to "spec 09a" are the other Phase 1 specs in this folder; their terms (`TenantTx`,
`PlatformTx`, `ConfigChanged`, `ConfigRegistry`, platform event, `reloaded`, routable, principal,
assertion, `Secret<T>`, startup task, drain delay, shutdown deadline) are used as defined there.
"Spike b", "spike h" and "spike i" are `spikes/b-cedar/`, `spikes/h-no-redis/` and
`spikes/i-pingora-edge/` (their `RESULT.md`).

## 1. Scope

Inventory rows: `edge.tenant-resolution`, `edge.jwt-auth`, `edge.routing`, `edge.route-authz`,
`edge.security-headers`. The edge side of `edge.pat-auth` is specified here and built with the
PAT slice (Q1).

This slice puts one process in front of every Kelta Next service. It delivers:

- **The proxy** (kn-edge): Pingora 0.9 with the pins, patches and wrappers of spike i, one
  public listener, an optional health listener, per-route upstream timeouts, and graceful
  shutdown inside spec 01's lifecycle.
- **The route registry**: routes are data that each package declares. kn-core stores them as a
  platform resource and broadcasts every change; the edge loads them and swaps its table
  atomically (rule 7, rule 3).
- **Tenant resolution** by the URL's slug, from spec 06's tenant registry. The URL is the only
  tenant source.
- **Credentials**: kn-identity's access tokens (RS256 JWT, per-tenant issuer, spec 09a) and,
  with the PAT slice, personal access tokens (`klt_…`), with a revocation view fed by a NATS KV
  watch (spike h).
- **The principal**: spec 06's principal, read from core and cached with spec 06's
  invalidation rules.
- **The route check**: an in-process Cedar decision (spike b) over the route's required
  permission and the principal. The policies are data.
- **The assertion**: the edge signs spec 06's `Kn-Assertion` for every forwarded request and
  strips every client-supplied identity header.
- **Responses**: one error envelope for every answer the edge gives itself, security headers
  and CSP from setting profiles, CORS from settings.

Gate suites moved: the `@contract` rows "tenant resolution" and (with the PAT slice) "PAT" of
the Phase 1 gate; every black-box Phase 1 suite, because they all reach services through the
edge.

Out of scope, owned elsewhere:

- **The PAT store and its API** (`core.identity-data.pats`: minting, listing, revoking under
  `/api/me/tokens`): the PAT slice (Phase 2 in the inventory; Q1).
- **Phase 2 edge rows:** rate limits and the daily API quota (`edge.rate-limiting`), the tenant
  IP allowlist (`edge.ip-allowlist`), realtime and presence (`edge.realtime`, `edge.presence`),
  guest access (`core.authz.guest-access`), the tenant-compiled Cedar policy sets (the policy
  compiler).
- **Later:** custom domains (`edge.custom-domain-routing`), geo enrichment (`edge.geo`), module
  routes (the module host, Phase 3), TLS termination in the edge (Q9).
- **Slice 09b:** which revocation markers kn-identity writes, and in which bucket (Q5).
- **Slice 11:** the shell's own routes and its CSP profile values (What other slices get).

Dependencies: slice 01 (lifecycle, health, bootstrap config), slice 04 (settings and their
delivery), slice 05 (NATS, `ConfigChanged`, `KN_INVAL`, KV writes through the outbox), slice 06
(tenant registry, principal, assertion verifier, internal token), slice 09a (issuer, keys,
`GET /internal/jwks`, the routes kn-identity declares). `specs/p1/README.md` lists 06 and 09a
(X10).

### Assumptions

- **A1. Sign-in timing (spec 09a review decision 3).** kn-identity gives failed sign-ins a
  minimum response time. The edge must not add variance that depends on the request's outcome
  on kn-identity's routes. Those routes are `public` (no credential check, no principal read,
  no route check), so the edge's own work on them is the same for every sign-in attempt. This
  is an assumption, not a rule: no test can bound network variance. A change that makes the
  edge's work on `public` routes depend on the request body or on the upstream's answer must
  revisit it.
- **A2. Traefik in front.** TLS terminates at Traefik, which sends the PROXY protocol to the
  edge on Kubernetes (ROADMAP Library picks; spike i decision 1). The compose dev stack has no
  Traefik and no PROXY.

### Terms

| Term | Meaning |
|---|---|
| route | One entry of the route registry: what requests it matches, where they go, and what they need (Route registry contract). |
| route table | The edge's compiled, validated, immutable view of every route. It is swapped as a whole. |
| base | Where a route's path starts: `root` (the origin's root, any host) or `issuer` (the issuer base of spec 09a: its host when it has its own origin, plus its path). |
| tenant route | A route whose first segment after the base is the tenant slug. |
| upstream | A service a route forwards to (`kn-core`, `kn-identity`; later a module). Its address is a deployment fact (bootstrap), never route data. |
| edge-local route | A route the edge answers itself with a named handler (`root`, `robots`, `health`, `not-found`). |
| credential | The bearer token of a request: an access token (JWT) or a PAT. |
| access token | A JWT that kn-identity issued for API calls: header `typ` `at+jwt` (R5). An ID token is not one. |
| revocation view | The edge's in-memory set of revocation markers, built from a NATS KV watch (spike h §3). |
| response-header profile | A named set of response headers the edge sets (Security headers). |
| edge error | A response the edge writes itself, never an upstream's answer. |

### Request pipeline

For every request on the public listener, in this order. The first step that answers ends the
request. Every answer, edge errors included, gets step 14.

1. **Connection.** PROXY header handling and the connection cap (Listeners and trust).
2. **Request id.** A new UUIDv7. Any client `X-Request-Id` is replaced (spec 08 Q15).
3. **Strip.** Remove every client header the edge owns (Forwarding → Stripped headers).
4. **Client address.** Resolve the client IP (Listeners and trust).
5. **Method and path hygiene.** `TRACE` and `CONNECT` answer `405`. A path with a dot segment
   (`.` or `..`, raw or percent-encoded) answers `400` `INVALID_PATH`. The header bytes over
   `edge.request.max-header-bytes` answer `431`.
6. **Base and tenant.** Pick the base; resolve the tenant from the slug (Tenant resolution).
7. **Route.** Match the route table (Route registry contract → Matching).
8. **CORS.** On an `edge`-CORS route, a request from a disallowed origin answers `403`, and a
   preflight (`OPTIONS` with `Origin` and `Access-Control-Request-Method`) is answered here
   (CORS). No credential is read.
9. **Body limit.** Over the route's limit answers `413` (Limits).
10. **Credential.** By the route's `auth` mode: none, optional or required (Credentials).
11. **Principal.** For an authenticated request, read the principal (Principal).
12. **Route check.** Cedar, when there is a principal (Route check).
13. **Forward** to the upstream with the assertion, or run the edge-local handler (Forwarding).
14. **Response headers.** The route's response-header profile, CORS headers, `X-Request-Id`.

## Route registry contract (rule 7)

Routes are data. Each package declares its own routes; no list of routes exists in code.

### Sources

| Owner | Declared in | Phase 1 routes |
|---|---|---|
| kn-edge | `kn-protocol/packages/system-modules/kn-edge.routes.json` | `GET`/`HEAD` `/` (handler `root`), `/robots.txt` (handler `robots`), `/actuator/**` (handler `health`), `/internal/**` (handler `not-found`) |
| kn-core | the `routes` section of core's package | `/{slug}/api/**` → `kn-core`, `auth` `required`, permission `API_ACCESS`; `/{slug}/api/admin/**` the same plus tag `admin`; the anonymous tenant view `GET /{slug}/api/tenants` and `GET /{slug}/api/tenants/*` with `auth` `optional` and permission `API_ACCESS`, which applies when a credential is sent (spec 06 R7, R8) |
| kn-identity | `kn-protocol/packages/system-modules/kn-identity.routes.json` | base `issuer`: `/{slug}/**` → `kn-identity`, `auth` `public`, `forwardCredentials` true, CORS `upstream`, profile `identity`; `POST /{slug}/claim-links` → `kn-identity`, `auth` `required`, no permission (spec 09a Topology 4) |
| modules | module manifests (Phase 3) | — |

`kn migrate` applies each system package's `routes` like its settings (spec 04 Q5): it
replaces the owner's set in the platform table `edge_route` (X1) and emits one platform event,
`kn.config.edge-routes.changed` (spec 05 C27). In Phase 1, `migrate` is the only writer. The
module host becomes the second writer in Phase 3.

### Entry

The JSON Schema is `kn-protocol/schemas/internal/edge-route.v1.json` (§7).

| Field | Type | Rule |
|---|---|---|
| `id` | string, `^[a-z0-9][a-z0-9.-]{0,127}$` | Unique in the table. Names the route in logs, traces and metrics. |
| `owner` | string | The package that declared it. `migrate` replaces a whole owner's set. |
| `base` | `root` \| `issuer` | Where the path starts (Terms). |
| `tenant` | boolean | `true`: the first segment after the base is the slug. |
| `path` | string | The pattern after the base and the slug. Segments are literals or `*` (one segment); a final `**` matches any rest, none included. `/` alone matches only the empty rest. |
| `methods` | array of methods, or absent | Absent: `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`. |
| `target` | `{service}` or `{handler}` | `service`: an upstream name. `handler`: an edge-local handler. |
| `auth` | `public` \| `optional` \| `required` | Credentials. |
| `permission` | string or absent | The system permission a principal needs (Route check). Not allowed on a `public` route. |
| `tags` | array of strings | Inputs to the route policies (Phase 1: `admin`). |
| `kind` | `http` \| `sse` \| `ws` | Timeout defaults and streaming. `ws` is refused in Phase 1 (Pingora → M2). |
| `timeouts` | `{connectMs?, readMs?, writeMs?, idleMs?}` | Overrides of the `edge.upstream.*` defaults (Upstream timeouts). |
| `maxBodyBytes` | integer or absent | Overrides `edge.request.max-body-bytes` for this route. |
| `forwardCredentials` | boolean, default `false` | `true`: the client's `Authorization` and `Cookie` headers reach the upstream. |
| `cors` | `edge` \| `upstream`, default `edge` | Who answers CORS (CORS). |
| `responseHeaders` | string, default `api` | The response-header profile. |

### Matching

1. **Base.** When the issuer base has its own origin (an empty path), a request whose `Host`
   equals the issuer's host uses base `issuer`. When the issuer base has a path, a request whose
   path starts with that path's segments uses base `issuer` on any host, and that prefix is
   removed. Every other request uses base `root`. Tenantless `root` routes also match on the
   issuer's host, so health and `robots.txt` answer on every host.
2. **Tenantless routes first.** If the next segment equals the first literal segment of a
   tenantless route of the base, only tenantless routes are matched.
3. **Tenant.** Else, if the next segment matches the slug pattern, it is the slug: Tenant
   resolution runs, and the rest of the path is matched against the base's tenant routes.
4. **Otherwise** `404` `NOT_FOUND`.
5. **Specificity.** Among matching routes, the one with more literal segments wins; then a route
   without `**` over one with it; then a route that lists methods over one that does not.
   Matching never depends on table order. Two routes with the same base, tenant flag, pattern
   and methods are a conflict, and the table is refused.
6. **Decoding.** Literal segments are compared after percent-decoding each segment once, never
   splitting on a decoded `/`. This is how the upstreams' routers (axum) read the path, so
   `api%2Fadmin` is one segment and `%61pi` is `api` (`G/authz/RouteAuthorizationFilter.java:306-309`).
   Matching is case-sensitive. The request target is forwarded as received, byte for byte
   (Forwarding).
7. **Method.** A matched pattern whose methods do not include the request's method answers
   `405` `METHOD_NOT_ALLOWED` with an `Allow` header.

Because the most specific route wins, core's `/{slug}/api/**` shadows nothing: a module route
(`/{slug}/api/modules/{id}/**`, Phase 3) has more literal segments (the agent guide's
catch-all pitfall). An unknown collection is core's `404` (spec 08 C1); the edge keeps no
collection list.

### Validation (the whole table or nothing)

The edge compiles a fetched table and refuses it whole when any entry fails. It keeps the
table it has, logs one `error` naming the route ids and the reasons, and counts
`kn_edge_route_table_rejected_total`. A refused first table keeps the edge not ready. A table is
refused when:

- it fails the JSON Schema, or two entries share an `id`;
- a `target.service` has no address (Bootstrap config) or a `target.handler` is unknown;
- two entries conflict (Matching 5);
- a pattern after a slug starts with `internal` or `actuator` (a service's internal API or its
  actuator would be exposed);
- a `public` route names a `permission`, or a `forwardCredentials` route is not `public`;
- a route has `kind` `ws` (Phase 1);
- a route under `/{slug}/api/<segment>` targets a service other than kn-core, and `<segment>` is
  not listed for that service in kn-protocol's `public-api/api-prefixes.yaml` (spec 08 finding
  22: kn-core reserves exactly those names as collection names, so an unlisted prefix could
  shadow a tenant's collection).

Core validates the same schema when `migrate` applies a package, so a bad package fails the
migration first.

### Feed

- `GET /internal/edge-routes` on core (`KN_INTERNAL_TOKEN`, spec 04 Q6) answers
  `{"version": <int>, "routes": [ … ]}`. `version` grows with every change to `edge_route`.
- The edge loads it at startup (a startup task). On every `kn.config.edge-routes.>` delivery
  and on `reloaded` it loads the whole table again. The handler is the only place the route
  table changes (rule 3). A fetched `version` lower than the one held is ignored, so deliveries
  out of order cannot roll back.
- The swap is atomic (`ArcSwap`, spike i decision 10): a request runs entirely on the table it
  started with.

### Reserved top-level segments (for spec 06 C6)

The edge's top-level segments are the first literal segments of the tenantless `root` routes
(Phase 1: `actuator`, `internal`, `robots.txt`) plus the first segment of the issuer base's
path, if it has one. Core reads the same set from `edge_route` to refuse a slug (spec 06 C6).
Core does not know the issuer base today (Q7). A route-table snapshot test asserts that the
edge serves no top-level segment outside this set (spec 06's request).

## Tenant resolution

- **The slug.** The segment after the base, when it matches `^[a-z][a-z0-9-]{1,61}[a-z0-9]$`
  (spec 06 R2; `G/filter/TenantSlugExtractionFilter.java:48`).
- **The registry.** spec 06's tenant registry: loaded from `GET /internal/tenants` at startup,
  updated from `GET /internal/tenants/{id}` on a `kn.config.tenants.>` delivery, reloaded whole
  on `reloaded`. It changes only in that handler (rule 3).
- **Routable only.** A slug that is unknown or whose tenant is not `ACTIVE`
  (`TenantStatus::is_routable`) answers `404` `TENANT_NOT_FOUND`, detail
  `Tenant not found: <slug>`, before any credential is read (spec 06 R6, C3; C3 here).
- **The URL is the only source.** `X-Tenant-ID` and `X-Tenant-Slug` select nothing; they are
  stripped (C2). A credential never selects a tenant: it must match the URL's.

## Credentials

### Modes (from the route)

| `auth` | No `Authorization` header | `Authorization` header present |
|---|---|---|
| `public` | Forward with a `tid`-only assertion. | Not read by the edge. Forwarded only when `forwardCredentials`, else removed. |
| `optional` | Forward with a `tid`-only assertion. | Verified like `required`. A bad credential answers `401`; it never falls back to anonymous. |
| `required` | `401` `Missing Authorization header`. | Verified; then the principal and the route check. |

The scheme must be `Bearer` (case-insensitive, RFC 9110 §11.1). Any other scheme answers `401`
`Invalid Authorization header format. Expected 'Bearer <token>'`
(`G/auth/JwtAuthenticationFilter.java:121-125`). A token that starts with `klt_` is a PAT;
every other token is a JWT (`:131`).

### Access tokens (JWT)

Verified with `aws-lc-rs` only (`cargo deny` bans `rsa` and the RustCrypto signature crates, as
spec 09a does). Every check below must pass; any failure answers `401` `UNAUTHORIZED` with the
one detail `Invalid or expired JWT token` (`G/auth/JwtAuthenticationFilter.java:179-183`), so a
caller cannot probe which check failed. The reason is logged (`security`, `auth.refused`) and
counted by reason.

1. Compact JWS with three parts and valid base64url JSON.
2. Header `typ` equals `at+jwt` (RFC 9068 §2.1; spec 09a review decision 1). A missing or other
   `typ` fails. This refuses ID tokens and any other token kn-identity signs.
3. Header `alg` equals `RS256`. `none`, `HS*`, `ES*` and `PS*` fail before any key is looked up.
4. Header `kid` names a key of the JWKS cache (Keys). An unknown `kid` triggers one refresh
   (Keys); still unknown fails.
5. The RS256 signature verifies with that key.
6. `iss` equals `{issuer base}/{slug}` for the request's tenant (spec 09a C1). Another tenant's
   token fails here.
7. `tenant_id` equals the resolved tenant id.
8. `exp` is after now and `nbf` (when present) is not after now, each with
   `edge.jwt.clock-skew-seconds` of skew (`GY:201`). `iat` more than the skew in the future
   fails.
9. `sub` is a UUID: the user id.
10. `token_type` is not `refresh` (`G/auth/DynamicReactiveJwtDecoder.java:161-171`).
11. `jti` is present and not in the revocation view (Revocation view).

`auth_method` `internal` (spec 09a) becomes the assertion's `amr` `oidc`; a missing or unknown
`auth_method` fails. The edge does not check `aud`: any client of the tenant's issuer may call
the API, as today (Q12).

**Cost.** RS256 verification with `aws-lc-rs` replaces the ES256 `rust_crypto` cost spike i
measured (300 µs). A criterion bench in kn-edge records verify and sign costs; it is not a gate
(spike i decision 12). There is no verified-token cache.

### Keys

- **Source.** kn-identity's `GET /internal/jwks` on its internal listener (spec 09a X12),
  with `KN_INTERNAL_TOKEN`, at `KN_IDENTITY_INTERNAL_URL` (or the address `main()` hands over in
  the all-in-one binary). All tenants share the set in Phase 1; the cache is one set.
- **Startup.** The first load is a startup task. A set with no usable RSA key fails the task.
- **Refresh.** Every `edge.jwks.refresh-interval-seconds` (default 300). An unknown `kid` starts
  one refresh at most every `edge.jwks.min-refresh-interval-seconds` (default 10); concurrent
  requests wait for the same refresh (single flight).
- **Failure.** A failed or invalid fetch keeps the old set (log, `kn_edge_jwks_refresh_failed_total`).
  Keys are never dropped because a fetch failed. A request whose `kid` is unknown answers `503`
  `SERVICE_UNAVAILABLE` when the refresh it triggered failed, and `401` when that refresh
  succeeded. A `503` lets the client retry; a `401` would push a browser into a sign-in loop
  while kn-identity is down (agent guide pitfall).
- **Rotation (spec 09a Keys).** kn-identity's rule "wait at least the JWKS cache age plus the
  edge's key refresh" means `edge.jwks.refresh-interval-seconds`. The unknown-`kid` refresh makes
  a new key usable at once in practice.
- **Not `ConfigChanged`.** The key set is not configuration in a table: it changes only when
  kn-identity restarts with new keys, and every edge pod refreshes on its own timer. Rule 3 is
  about configuration rows; this is a pull of another service's state, like the JWKS of an
  external issuer.

### PATs (built with the PAT slice, Q1)

1. The token is `klt_` plus 40 characters (`core.identity-data.pats`). Another shape answers
   `401` `Invalid or expired token`. The key is the lowercase hex SHA-256 of the whole token
   (`G/auth/PatAuthenticationFilter.java:327-335`).
2. A `pat.<sha256>` marker in the revocation view answers `401` `Token has been revoked`
   (`:138-148`). This check comes first.
3. The PAT cache (moka) maps the hash to `{tenantId, userId, expiresAt}`, TTL
   `edge.pat.cache-ttl-seconds` (default 300). A miss calls core
   `GET /internal/pats/{sha256}` (§7); concurrent misses for one hash make one call.
   `404` answers `401` `Invalid or expired token` (`:158-172`). A failed or timed-out call
   answers `503`: the edge never admits a PAT it could not check.
4. `expiresAt` in the past answers `401` `Token has expired` (`:216-229`).
5. `tenantId` other than the resolved tenant answers `401` `Token is not valid for this tenant`
   (`:242-251`).
6. The user is the principal's `userId`; `amr` is `pat`.
7. **Last used.** The edge records each hash it admitted and, every
   `edge.pat.last-used-window-seconds` (default 300), sends one
   `POST /internal/pats/last-used` with at most `edge.pat.last-used-max-tokens` hashes and the
   window's end time. A failed send is logged and dropped: `lastUsedAt` is informational
   (`:285-299`; spike h decision 16).
8. **Cache invalidation.** A `pat.<sha256>` marker evicts the entry. Every NATS reconnect and
   every `reloaded` flushes the cache (spike h §5).

Today's grace cache, which kept a PAT working while the worker was unreachable
(`:185-205`), is not ported (C17).

### Revocation view

- One `RevocationView` (spike h §3) watches the KV bucket `KN_REVOCATIONS` (name: Q5) with
  `watch_with_history(">")`. It replays the last value of each key, then applies live changes,
  and recreates the watch from the last revision on any error **and on every reconnect** (spike
  h run 1: without this, markers arrived about 9 s late).
- Keys: `j.<jti>` (an access token), `pat.<sha256>` (a PAT), `user.<tenantId>.<userId>` (every
  token of a user issued at or before `revokedAtMs`). Value `{"revokedAtMs": <int>,
  "expiresAtMs": <int>?}`. An entry also expires locally at `expiresAtMs`, or at `revokedAtMs`
  plus the bucket's `max_age` (NATS sends no event on `max_age` expiry, spike h §3).
- The writers are core (PATs, through the outbox, spec 05 C21) and kn-identity (09b). The edge
  only reads. Bucket `max_age` ≥ the longest access-token lifetime and ≥
  `edge.pat.cache-ttl-seconds`; 2 h covers both (spike h decision 6).
- The first replay is a startup task (spike h: 100,000 markers load in 0.58 s).
- **While NATS is down** the edge keeps enforcing the markers it holds (spike h failure modes).
  A marker written during the outage is enforced after the reconnect. JWTs stay bounded by
  their lifetime; the PAT cache is flushed on reconnect, so a PAT revoked during the outage is
  re-checked against core.

## Principal

Spec 06's rules, built here:

- `GET /internal/principals/{tenantId}/{userId}` (spec 06), timeout
  `edge.internal-call.timeout-ms`. A `404` answers `401` `User is not active`. A principal whose
  `status` is not `ACTIVE` answers `401` `User is not active` (spec 06 R17). A failed or
  timed-out call answers `503`.
- A moka cache keyed by `(tenantId, userId)`, TTL `edge.principal-cache.ttl-seconds` (default
  300). It caches the answer, `404` included, so a removed user's token cannot make every request
  call core. Concurrent misses for one key make one call.
- Invalidation (spec 06 Q4): `kn.inval.principal.<userId>` drops that user's entries;
  `kn.config.profile-system-permissions.changed.<tenantId>` drops the tenant's entries;
  `kn.config.platform-admins.changed` drops everything; a `reloaded` delivery on any of these
  subscriptions drops everything; every NATS reconnect drops everything (spike h §5).
- The principal is not sent upstream. Core reads its own principal from the assertion's `sub`
  (spec 06 C22, C24). The edge needs it only for the status check and the route check.

## Route check (Cedar)

An in-process `cedar-policy` 4.14 decision (spike b) for every request with a principal. A
request without a principal (a `public` route, or an `optional` route called anonymously) has no
route check.

- **Schema** (`kn-protocol/cedar/edge-route.cedarschema`, §7):

  ```cedar
  entity User = { permissions: Set<String>, userType: String, platformAdmin: Bool };
  entity Route = { id: String, permission?: String, tags: Set<String> };
  action "route" appliesTo { principal: [User], resource: [Route] };
  ```

  `permissions` is the principal's `systemPermissions`; `userType` and `platformAdmin` are the
  principal's fields. The route entity comes from the matched route.
- **Policies** (`kn-protocol/packages/system-modules/kn-edge.route-policies.cedar`, data):

  ```cedar
  // A route that names a permission needs it.
  permit (principal, action == Action::"route", resource)
  when { !(resource has permission) || principal.permissions.contains(resource.permission) };

  // Portal users never reach admin routes (G/authz/RouteAuthorizationFilter.java:286-292).
  forbid (principal, action == Action::"route", resource)
  when { resource.tags.contains("admin") && principal.userType == "PORTAL" };
  ```

  The set is validated strictly against the schema in kn-edge's build and at startup (a startup
  task). Cedar denies by default.
- **Refusals.** A deny because of the permit's condition answers `403` `FORBIDDEN`,
  `Insufficient permissions: <permission> required`. A deny by a `forbid` answers `403`
  `FORBIDDEN`, `Access denied`. Both are logged (`security`, `authz.denied`) with the route id.
- **Phase 1 meaning.** Every core API route needs `API_ACCESS` (spec 06 R26, spec 08), the
  platform tenant API included; core then checks the platform-admin grant itself (spec 06).
  This is today's rule: every `/api/` path gets the `API_ACCESS` check
  (`G/authz/RouteAuthorizationFilter.java:173-175`, `:188-195`).
- **Phase 2.** The policy compiler adds each tenant's compiled set (spike b: request slices,
  rebuilt on `ConfigChanged`). The request shape above is the seam; Phase 2 decides whether
  route checks move into the tenant set.

## Forwarding

### Assertion (spec 06 Caller identity contract)

- Every forwarded request carries a fresh `Kn-Assertion`: ES256, signed with `aws-lc-rs`;
  header `kid` = the RFC 7638 thumbprint of the signing key's public key; claims `iss`
  `kn-edge`, `aud` = the route's `target.service`, `iat` now, `exp` = `iat` + 30 s, `tid` = the
  resolved tenant id, and `sub` and `amr` when a credential was verified. The schema is spec
  06's `schemas/internal/kn-assertion.v1.json`.
- 30 s is a protocol constant, not a setting: the verifier refuses more than 60 s and allows
  5 s of skew (spec 06), and the assertion is checked when the request arrives, so a longer
  lifetime buys nothing.
- **The key.** `KN_EDGE_ASSERTION_SIGNING_KEY`: a PEM PKCS#8 P-256 private key, a `Secret<T>`.
  Missing, unreadable, or not P-256 refuses to start (exit `78`). Rotation follows spec 06: every
  service lists the new public key in `KN_ASSERTION_PUBLIC_KEYS`, then the edge restarts with
  the new private key, then the old public key is removed.
- **All-in-one.** In `kn serve`, `KN_ASSERTION_PUBLIC_KEYS` may be unset: `main()` hands the
  signing key's public key to every in-process verifier. When it is set, it must contain that
  public key, else `kn` refuses to start (`78`).
- Edge-local routes have no upstream and no assertion.

### Stripped headers

Before any step reads a header (pipeline step 3), the edge removes from the request:

| Header | Why | Reference |
|---|---|---|
| every header starting with `Kn-` | `Kn-` is the edge's own namespace; only the edge sets these (`Kn-Assertion`) | spec 06 |
| every header starting with `X-User-`, `X-Tenant-`, `X-Kelta-`, `X-Geo-` | identity, tenant, client-IP and geo headers the reference gateway stamped | `G/filter/IdentityHeaderStripFilter.java:39-56` |
| `X-Forwarded-User`, `X-Forwarded-Groups`, `X-Forwarded-Roles`, `X-Connected-App-Id`, `X-Cerbos-Scope` | same | `:39-56`; `G/filter/HeaderTransformationFilter.java:46-53` |
| `X-Request-Id` | the edge sets its own | spec 08 Q15 |
| `X-Forwarded-For`, `X-Forwarded-Proto`, `X-Forwarded-Host`, `X-Real-IP`, `Forwarded` | read for the client address only from a trusted proxy, then replaced | `G/geo/ClientIpResolver.java:26-36` |
| `Authorization`, `Cookie` | removed after the credential step unless the route has `forwardCredentials` | C7 |

Prefix rules cover headers a list would miss. The list is the test's input
(`strip::tests::every_listed_header_is_removed`), and a black-box case sends each one.

### Headers the edge sets

`Kn-Assertion`; `X-Request-Id`; `X-Forwarded-For` = the resolved client address (one value);
`X-Forwarded-Proto` = the scheme the client used (from a trusted proxy's header, else the
listener's); `X-Forwarded-Host` = the client's `Host`. `Host` is kept. W3C trace context
(`traceparent`, `tracestate`) passes through and the edge's span joins it.

### Path

The request target is forwarded byte for byte (spike i §2.4: no decode and re-encode). The
slug stays in the path, and each service checks the assertion's `tid` against it: kn-core then
strips `/{slug}` before its router (spec 06; spec 08 Request contract step 2), and kn-identity
routes under it (spec 09a Topology 1). For base `issuer`, the issuer base's path is removed
first (spec 09a Topology 1). A query string is never touched.

### Request id

UUIDv7 per request (pipeline step 2), sent upstream as `X-Request-Id`, recorded on the span, set
on every response the edge sends (forwarded or its own), and used as `meta.requestId` in edge
errors. Core takes it as its request id (spec 08 C4, Q15).

## Responses

### Edge errors

Every edge error is spec 08's envelope: `{"errors": [{"status": "<status>", "code", "title",
"detail", "meta": {"requestId", "path"}}]}`, `Content-Type` `application/json` or
`application/vnd.api+json` by `Accept` (spec 08 C31). `title` is the HTTP reason phrase.
`meta.path` is the path after the base and the slug (`/api/users`), as today's gateway reports
it. One renderer serves the edge and core (Q11).

| Status | `code` | `detail` | When |
|---|---|---|---|
| 400 | `INVALID_PATH` | `The path contains a dot segment` | pipeline step 5 |
| 401 | `UNAUTHORIZED` | `Missing Authorization header` | `required` route, no header |
| 401 | `UNAUTHORIZED` | `Invalid Authorization header format. Expected 'Bearer <token>'` | other scheme |
| 401 | `UNAUTHORIZED` | `Invalid or expired JWT token` | any access-token check |
| 401 | `UNAUTHORIZED` | `Invalid or expired token` · `Token has been revoked` · `Token has expired` · `Token is not valid for this tenant` | PAT checks |
| 401 | `UNAUTHORIZED` | `User is not active` | principal `404` or not `ACTIVE` |
| 403 | `FORBIDDEN` | `Insufficient permissions: <permission> required` · `Access denied` | route check |
| 403 | `FORBIDDEN` | `Invalid CORS request` | CORS |
| 404 | `TENANT_NOT_FOUND` | `Tenant not found: <slug>` | Tenant resolution |
| 404 | `NOT_FOUND` | `No route for <METHOD> <path>` | Matching 4; the `not-found` handler |
| 405 | `METHOD_NOT_ALLOWED` | `Method <METHOD> is not allowed` | `TRACE`, `CONNECT`, Matching 7 |
| 413 | `PAYLOAD_TOO_LARGE` | `The request body is larger than <n> bytes` | Limits |
| 431 | `REQUEST_HEADERS_TOO_LARGE` | `The request headers are larger than <n> bytes` | pipeline step 5 |
| 502 | `UPSTREAM_UNAVAILABLE` | `The service is unavailable` | upstream refused or reset before a response |
| 503 | `SERVICE_UNAVAILABLE` | `The service is unavailable` | not ready; a key refresh, principal or PAT call failed |
| 504 | `UPSTREAM_TIMEOUT` | `The service did not answer in time` | an upstream timeout |

Every `401` also carries `WWW-Authenticate: Bearer` (RFC 6750 §3), with `error="invalid_token"`
when a token was sent (C6). No edge error names an upstream, a host or an internal address.

### Security headers

The edge sets the headers of the route's response-header profile on every response it sends,
its own errors and preflights included. A header in the profile replaces the upstream's; a
header not in the profile passes through from the upstream unchanged. The profiles are the
platform setting `edge.response-headers` (rule 1), validated by a schema: each header name must
be a token, each value a valid field value, and `Set-Cookie`, `Content-Type`, `Content-Length`,
`Transfer-Encoding`, `Location`, `Kn-*` and `Access-Control-*` may not appear.

Seeded profiles (the defaults):

| Header | `api` | `identity` |
|---|---|---|
| `X-Content-Type-Options` | `nosniff` | `nosniff` |
| `X-Frame-Options` | `DENY` | `DENY` |
| `Strict-Transport-Security` | `max-age=31536000; includeSubDomains` | same |
| `Referrer-Policy` | `strict-origin-when-cross-origin` | — (kn-identity sends `no-referrer`) |
| `Permissions-Policy` | `camera=(), microphone=(), geolocation=()` | same |
| `Cache-Control` | `no-store` | — (kn-identity sets its own) |
| `Pragma` | `no-cache` | — |
| `Content-Security-Policy` | `default-src 'none'; frame-ancestors 'none'` | — (kn-identity sends its page CSP, spec 09a) |

The `api` values are today's (`G/filter/SecurityHeadersFilter.java:40-46`) except the CSP:
today's page CSP on a JSON API is replaced by the OWASP API policy (C13). Slice 11 adds a `shell`
profile with the shell's CSP (`script-src 'self'` and import-map `integrity`, ROADMAP UI §5).

### CORS

For routes with `cors` `edge` (every core route):

- **Allowed origins.** `edge.cors.allowed-origin-patterns`: platform value, replaced by the
  tenant's value when the tenant has one (spec 04 scopes `P N`). A pattern is an origin
  (`scheme://host[:port]`) in which `*` matches any characters; the whole origin must match
  (Spring's `allowedOriginPatterns`, `G/config/SecurityConfig.java:69-78`). A lone `*` is refused
  by the setting's schema, because credentials are allowed (`:60-76`). The seeded value is `[]`.
- **Allowed request.** Methods `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS` (`:79`);
  headers `edge.cors.allowed-headers` (seeded with today's list, `:83-87`); credentials allowed;
  `Access-Control-Max-Age` `edge.cors.max-age-seconds` (3600, `:89`); exposed headers
  `edge.cors.exposed-headers` (today's list `:90-92` plus `X-Request-Id`, C14).
- **A preflight** from an allowed origin answers `204` with the CORS headers, before any
  credential is read (`G/auth/JwtAuthenticationFilter.java:99-103`). It is never forwarded.
- **A request whose `Origin` is not allowed** answers `403` `Invalid CORS request`, preflight or
  not, as today (Spring's `DefaultCorsProcessor` behind `:94-96`). A request whose `Origin`
  equals its own scheme and host is not cross-origin and is not checked.
- **Every response** to an allowed origin carries `Access-Control-Allow-Origin` (the origin),
  `Access-Control-Allow-Credentials: true`, the exposed headers and `Vary: Origin`, edge errors
  included (`:53-56`).

Routes with `cors` `upstream` (kn-identity's) pass `OPTIONS` and `Origin` to the upstream and add
no CORS header. kn-identity answers CORS from `identity.cors.allowed-origins` (spec 09a R24).

### Root endpoints

`GET`/`HEAD` `/` answers `200` `application/json` `{"service": <edge.root.service-name>, "docs":
<edge.root.docs-url>}`; `/robots.txt` answers `200` `text/plain` `User-agent: *\nDisallow: /`
(`G/config/RootEndpointsFilter.java:34-66`). They are kn-edge's registry routes (C22).

## Limits and upstream timeouts (rule 8)

| What | Default | Setting / route field | Answer |
|---|---|---|---|
| Request body | 10 MiB (`GY:46-48`) | `edge.request.max-body-bytes`; route `maxBodyBytes` | `413` at once when `Content-Length` is over; a chunked body is counted and the request ends with `413` when it passes the limit |
| Request header bytes | 16384 (`GY:52`) | `edge.request.max-header-bytes` | `431` |
| Upstream connect | 5000 ms (`GY:50`) | `edge.upstream.connect-timeout-ms`; route `timeouts.connectMs` | `504` |
| Upstream read (time to the next response bytes) | 120000 ms (`GY:51`) | `edge.upstream.response-timeout-ms`; `timeouts.readMs` | `504` before the response starts; the connection is closed after |
| Upstream write | 30000 ms | `edge.upstream.write-timeout-ms`; `timeouts.writeMs` | `504` before the response starts |
| Idle, `sse` routes | 300000 ms (spike i) | `edge.upstream.sse-idle-timeout-ms`; `timeouts.idleMs` | stream closed |
| Idle, `ws` routes (Phase 2) | 3600000 ms (spike i) | `edge.upstream.ws-idle-timeout-ms`; `timeouts.idleMs` | tunnel closed |
| Pooled upstream connection idle | 30000 ms (`GY:55`) | `edge.upstream.idle-timeout-ms` | closed |
| Pooled upstream connections kept | 2000 (`GY:54`) | `KN_EDGE_UPSTREAM_POOL_MAX` | — |
| Internal calls (tenants, routes, principals, PATs, JWKS) | 2000 ms | `edge.internal-call.timeout-ms` | `503` on a request path; a startup task retries with backoff |
| Downstream keep-alive idle | 120000 ms | `edge.downstream.keepalive-timeout-ms` | connection closed |
| Downstream connections | 10000 | `edge.downstream.max-connections` | a new connection over the cap is closed at accept |

- `http` routes have no total-duration cap, so large downloads work; the read and write
  timeouts bound a stalled upstream.
- **Retries.** An idempotent request (`GET`, `HEAD`, `OPTIONS`, `PUT`, `DELETE`) is retried once
  on another connection when a reused pooled connection fails before any byte was sent. Nothing
  else is retried.
- **Keep-alive with Traefik** (spike i decision 8). The edge's keep-alive idle timeout (120 s)
  is longer than Traefik's backend idle timeout (90 s default), so Traefik closes first and
  never sends on a connection the edge has closed. During the drain delay, every response
  carries `Connection: close`.
- An upstream connect failure answers `502` `UPSTREAM_UNAVAILABLE` at once (spike i §2.4).

## Listeners and trust

- **Public listener** on `SERVER_PORT`. `KN_EDGE_PROXY_PROTOCOL` is `off` (default; compose) or
  `required` (Kubernetes behind Traefik).
- **PROXY (`required`)**: a connection from a peer in `edge.proxy-protocol.trusted-senders` must
  send a PROXY v1 or v2 header within `edge.proxy-protocol.header-timeout-ms` (default 3000), or
  it is closed. A connection from any other peer is closed at once (spike i decision 4: policy
  `refuse`). The trust decision comes before the peek, so a silent untrusted client cannot hold
  the accept path (spike i §5.3). `required` with an empty sender list keeps the edge not ready
  and logs why.
- **Client address.** The PROXY source address when PROXY is used, else the peer. Then, only when
  that address is in `edge.trusted-proxies`, `X-Forwarded-For` is walked right to left, skipping
  trusted hops; the first untrusted hop is the client; a hop that is not an address literal stops
  the walk (`G/geo/ClientIpResolver.java:26-36`). Two lists (spike i decision 3): who may send
  PROXY, and whose `X-Forwarded-For` hops are believed. Both are protected platform settings.
- **Health listener** on `KN_EDGE_HEALTH_PORT` when set (spec 01 Q9): only spec 01's health and
  info routes, no PROXY, no registry. Kubelet probes use it when the public listener requires
  PROXY.
- **Connection cap.** `edge.downstream.max-connections`: spike i measured about 58 KiB per
  long-lived proxied connection (spike i decision 14).

## Startup, readiness and shutdown

**Startup tasks** (spec 01; each retried with backoff; every one registered in `main()` before
any listener serves, so readiness can never count tasks that have not registered yet):

1. the settings `edge.*` (kn-settings, spec 04);
2. the NATS connection and the config dispatcher's consumers (spec 05);
3. the tenant registry;
4. the route table: fetched, compiled, valid, every upstream addressed;
5. the JWKS cache: at least one usable key;
6. the revocation view: replayed up to the bucket's last revision at the time the watch started;
7. the Cedar schema and policies: parsed and strictly validated;
8. the PROXY settings, when `KN_EDGE_PROXY_PROTOCOL` is `required`: a non-empty sender list.

Readiness answers `200` only when every task has finished (spec 01 R2, C9), and stays `UP`
afterwards (spec 01 R3): a later NATS or core outage does not make the edge unready. Requests on
the public listener before readiness answer `503`. The edge has no database.

**After ready**, a failed reload keeps the current state: a refused route table, a failed JWKS
refresh or a failed tenant fetch is logged and counted, never applied half.

**Shutdown** (spec 01 lifecycle): SIGTERM flips readiness to `503`; for the drain delay (5 s)
the listeners still serve and every response carries `Connection: close`; then accepting stops,
in-flight requests finish until the shutdown deadline (30 s), the upstream pool and NATS close,
and the process exits `0` (or `1` when forced). Pingora installs no signal handler of its own:
kn-service's shutdown token drives Pingora's graceful shutdown, and Pingora's grace settings are
set inside the deadline (M6). Phase 1 has no long-lived streams; the slice that adds the first
`sse` route raises the edge's deadline and the pod grace period together (spec 01 Q12; spike i
decision 6).

## Pingora: pins, patches and the fallback (spike i)

| # | Risk (spike i) | Mitigation in this slice |
|---|---|---|
| M1 | tokio 1.54 panics on every accepted connection in `pingora-core` 0.9.0 (§5.1) | `tokio = "=1.53.0"` in kn-edge and in the `kn` workspace; a Renovate rule holds `tokio` below 1.54 while `pingora-core` is `0.9.x`; the smoke test `proxies_one_request` runs the real server on every CI run, because a compile-only CI misses the panic (decision 15). kn-sdk-rust must not require tokio ≥ 1.54 while the pin holds (X9). |
| M2 | WebSocket upgrade race: 0.05–0.45 % of WS connections reset (§5.2) | Phase 1 has no `ws` route, and the route table refuses `kind` `ws`. The slice that adds the first `ws` route carries the fix as `[patch.crates-io]` (after an upgrade, end the loop only on `UpgradedBody(_, true)`, `proxy_h1.rs:331`, `:611`), files the upstream issue, and adds a 2,000-connection burst test with zero resets. |
| M3 | No PROXY protocol on plaintext listeners (§5.3) | Spike i's `ServerApp` wrapper (`ppp`, 288 lines with tests), trust decision before the peek, header timeout (Listeners and trust). |
| M4 | Kubelet probes cannot send PROXY | The health listener (Listeners and trust). |
| M5 | Pingora logs client disconnects at ERROR (§5.4) | `suppress_error_log` for downstream-closed errors; they are counted in `kn_edge_downstream_closed_total` instead (decision 17). |
| M6 | Fixed shutdown timing: default 300 s grace, 5 s `CLOSE_TIMEOUT` (§5.5) | Pingora's `grace_period_seconds` = the drain delay and `graceful_shutdown_timeout_seconds` = the deadline minus the drain delay. No fd-transfer upgrade: Kubernetes replaces the edge with a rolling update (decision 5). |
| M7 | h2 upstream needs `Host` before `set_raw_path`; no RFC 8441 (§5.6) | `Host` is set before the path is rewritten; `ws` routes always use h1 upstream. |
| M8 | About 58 KiB per long-lived connection; glibc keeps freed pages (§4) | The connection cap; `tikv-jemallocator` as the global allocator (it builds on the static musl image of `kn/Dockerfile`). |
| M9 | CPU grows with threads (§4) | `KN_EDGE_THREADS` (default: the CPUs the cgroup allows). |
| M10 | Pre-1.0 API churn (§5.8) | Pingora is an adapter only. Everything else (tenant resolution, matching, credentials, principal, Cedar, assertion, stripping, headers, CORS, errors) lives in `kn-edge-core`, a crate with no Pingora type in its API, tested without a socket. |

**Fallback trigger (axum + hyper, spike i §6, 1–2 weeks).** Switch the adapter when any of
these holds: the M2 burst test still shows resets with the patch, and the first `ws` route is
due; a Pingora release needed for a security fix breaks the smoke test and no pin or patch
restores it within one sprint; or Pingora cannot run under kn-service's shutdown token (M6). The
decision is recorded in kn-edge `docs/pingora.md`. Because of M10, the switch replaces only the
adapter.

## Settings (spec 04 definitions, kn-edge package)

`kn-protocol/packages/system-modules/kn-edge.settings.json` (spec 04 Q5). Scopes as in spec 04
(P platform, T tier, N tenant). "04" = already a spec 04 row; "new" = added here.

| Key | Type | Default | Scope | Row |
|---|---|---|---|---|
| `edge.trusted-proxies` | array of CIDRs, protected | `[]` | P | 04 |
| `edge.proxy-protocol.trusted-senders` | array of CIDRs, protected | `[]` | P | new |
| `edge.proxy-protocol.header-timeout-ms` | integer 100–30000 | 3000 | P | new |
| `edge.root.service-name` | string | `kelta-api` | P | 04 |
| `edge.root.docs-url` | URL | spec 04's | P | 04 |
| `edge.principal-cache.ttl-seconds` | integer 1–3600 | 300 | P | 06 (spec 04 names it `edge.identity-cache.ttl-seconds`, X4) |
| `edge.jwt.clock-skew-seconds` | integer 0–300 | 30 | P | 04 |
| `edge.jwks.refresh-interval-seconds` | integer 30–86400 | 300 | P | new |
| `edge.jwks.min-refresh-interval-seconds` | integer 1–3600 | 10 | P | new |
| `edge.internal-call.timeout-ms` | integer 100–30000 | 2000 | P | new |
| `edge.upstream.connect-timeout-ms` | integer 100–60000 | 5000 | P | 04 |
| `edge.upstream.response-timeout-ms` | integer 1000–600000 | 120000 | P | 04 |
| `edge.upstream.write-timeout-ms` | integer 1000–600000 | 30000 | P | new |
| `edge.upstream.sse-idle-timeout-ms` | integer 1000–86400000 | 300000 | P | new |
| `edge.upstream.ws-idle-timeout-ms` | integer 1000–86400000 | 3600000 | P | new |
| `edge.upstream.idle-timeout-ms` | integer 1000–600000 | 30000 | P | 04 |
| `edge.downstream.keepalive-timeout-ms` | integer 1000–600000 | 120000 | P | new |
| `edge.downstream.max-connections` | integer 100–1000000 | 10000 | P | new |
| `edge.request.max-body-bytes` | integer 1024–1073741824 | 10485760 | P T N | 04 |
| `edge.request.max-header-bytes` | integer 1024–1048576 | 16384 | P | 04 |
| `edge.cors.allowed-origin-patterns` | array of origin patterns; a lone `*` refused | `[]` | P N | 04 |
| `edge.cors.allowed-headers` | array of header names | today's list (`G/config/SecurityConfig.java:83-87`) | P | new |
| `edge.cors.exposed-headers` | array of header names | `X-RateLimit-Limit`, `X-RateLimit-Remaining`, `X-RateLimit-Reset`, `Retry-After`, `ETag`, `X-Request-Id` | P | new |
| `edge.cors.max-age-seconds` | integer 0–86400 | 3600 | P | new |
| `edge.response-headers` | object: profile → header → value (schema above) | `api` and `identity` (Security headers) | P | new |
| `edge.pat.cache-ttl-seconds` | integer 1–3600 | 300 | P | new (PAT slice) |
| `edge.pat.last-used-window-seconds` | integer 10–86400 | 300 | P | 04 (P2) |
| `edge.pat.last-used-max-tokens` | integer 1–100000 | 10000 | P | 04 (P2) |

Spec 04 rows this slice drops (C3, C17, C25): `edge.tenant-slug.enabled`,
`edge.tenant-slug.require-prefix`, `edge.upstream.acquire-timeout-ms`, `edge.pat.grace-seconds`,
`edge.pat.grace-cache-max-entries`.

A settings change reaches the edge through kn-settings (spec 04). Timeouts and limits apply to
requests that start after the change; a listener-level value (`max-connections`, keep-alive,
PROXY senders) applies to connections accepted after it.

## Bootstrap config (spec 01's `kn-config` schema)

| Variable | Required | Rule |
|---|---|---|
| `SERVER_PORT` | no, `8080` | the public listener (spec 01) |
| `KN_EDGE_HEALTH_PORT` | no | a health-only listener without PROXY (spec 01 Q9) |
| `KN_EDGE_PROXY_PROTOCOL` | no, `off` | `off` or `required` |
| `KN_EDGE_THREADS` | no | integer 1–256; default the CPUs the cgroup allows |
| `KN_EDGE_UPSTREAM_POOL_MAX` | no, `2000` | spec 04 |
| `KN_EDGE_ASSERTION_SIGNING_KEY` | yes | PEM PKCS#8 P-256 private key. Secret. |
| `KN_CORE_URL` | yes in split | core's address: its routes and its internal API (spec 04) |
| `KN_IDENTITY_URL` | yes in split | kn-identity's public listener |
| `KN_IDENTITY_INTERNAL_URL` | yes in split | kn-identity's internal listener (`GET /internal/jwks`, spec 09a X12) |
| `KELTA_AUTH_ISSUER_URI` | yes | the issuer base, same value and rules as kn-identity's (spec 09a) |
| `KN_INTERNAL_TOKEN` | yes | the internal secret (spec 04 Q6). Secret. |
| `NATS_URL`, `NATS_CREDS_FILE` | as spec 05 | — |

In `kn serve` (all-in-one), `main()` hands the in-process services' loopback addresses to the
edge (spec 01 Q10), and `KN_CORE_URL`, `KN_IDENTITY_URL`, `KN_IDENTITY_INTERNAL_URL` are not
read. The upstream names of the route registry (`kn-core`, `kn-identity`) map to these addresses
in `main()`; a route naming any other service is refused (Validation).

## Internal calls

| From → to | Call | For | Timeout |
|---|---|---|---|
| kn-edge → core | `GET /internal/settings/layers?prefix=edge.` | settings (spec 04) | kn-settings client |
| kn-edge → core | `GET /internal/tenants`, `GET /internal/tenants/{id}` | tenant registry (spec 06) | `edge.internal-call.timeout-ms` |
| kn-edge → core | `GET /internal/edge-routes` | route table (X1) | same |
| kn-edge → core | `GET /internal/principals/{tenantId}/{userId}` | principal (spec 06) | same |
| kn-edge → core | `GET /internal/pats/{sha256}`, `POST /internal/pats/last-used` | PATs (PAT slice) | same |
| kn-edge → kn-identity | `GET /internal/jwks` | access-token keys (spec 09a) | same |

Every call sends `KN_INTERNAL_TOKEN`. NATS subscriptions: `kn.config.tenants.>`,
`kn.config.edge-routes.>`, `kn.config.profile-system-permissions.>`,
`kn.config.platform-admins.>` (stream `KN_CONFIG`); `kn.inval.principal.>` (stream `KN_INVAL`);
the KV watch on `KN_REVOCATIONS`.

## Observability

- One span per request (route id, status, tenant id, upstream, duration); no tenant slug or user
  id as a metric label.
- `security` log events: `auth.refused` (reason, route id, tenant id), `authz.denied` (route id,
  permission), `cors.refused`, `proxy.refused` (peer). They replace today's audit filter
  (`G/filter/SecurityAuditFilter.java`).
- Metrics: `kn_edge_requests_total{route,status}`, `kn_edge_auth_refused_total{reason}`,
  `kn_edge_route_table_rejected_total`, `kn_edge_jwks_refresh_failed_total`,
  `kn_edge_downstream_closed_total`, `kn_edge_revocation_markers`, cache hit and miss counters.
- No request or response body is recorded (C27).

## What other slices get from this one

- **Slice 06 / kn-core:**
  - The `routes` section of core's package and the platform table `edge_route` with
    `GET /internal/edge-routes` and the platform event `kn.config.edge-routes.changed` (X1). This
    slice builds them in kn-core.
  - The reserved segment set (Route registry contract) for spec 06 C6; Q7 for the issuer path.
  - Every forwarded path keeps `/{slug}` (C24). kn-core verifies the assertion, checks `tid`
    against the slug and strips it before its router (spec 08 Request contract step 2), so
    `meta.path` is `/api/…`, as in the edge's errors.
- **Slice 08:** every `/api/**` path reaches core unless a more specific route claims it; the
  edge sets `X-Request-Id` (UUIDv7) and overwrites the client's; `API_ACCESS` at the edge.
- **Slice 09a / kn-identity:** its two routes as data (`kn-identity.routes.json`); the bearer
  header rules R5; `Authorization` and `Cookie` forwarded on its routes; CORS and CSP left to it;
  the issuer path removed before forwarding; assumption A1.
- **Slice 09b:** the revocation view reads `KN_REVOCATIONS` keys `j.<jti>` and
  `user.<tenantId>.<userId>`; 09b decides which kn-identity writes and how (Q5).
- **The PAT slice:** the edge's PAT path is specified (Credentials → PATs). It adds
  `GET /internal/pats/{sha256}`, `POST /internal/pats/last-used`, and the `pat.<sha256>`
  markers written through core's outbox.
- **Slice 11 (shell):**
  - The tenant comes only from the URL's `/{slug}`; no header selects a tenant.
  - Before sign-in the shell may call only `public` or `optional` routes (the anonymous tenant
    view, kn-identity's discovery). An authenticated call during bootstrap answers `401` and
    must not trigger sign-in in a loop (agent guide pitfall).
  - An unknown or suspended slug answers `404` `TENANT_NOT_FOUND`, never `401`.
  - A `503` from the edge means retry, not sign in again.
  - `X-Request-Id` and `ETag` are readable cross-origin; `If-Match` may be sent.
  - The shell's own origin goes into `edge.cors.allowed-origin-patterns`.
  - Serving the shell: if the edge serves it, slice 11 declares its route(s) as data with a
    `shell` response-header profile; the strict CSP (`script-src 'self'`, import-map
    `integrity`) is that profile's value.
- **Phase 2:** rate limits, IP allowlist, realtime (the first `ws` route: M2), guest access and
  tenant-compiled Cedar sets plug into pipeline steps 4, 10 and 12.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | The tenant comes from the first path segment, `/{slug}/…`, matching `^[a-z][a-z0-9-]{1,61}[a-z0-9]$`. A request under a known, routable slug reaches that tenant. | `G/filter/TenantSlugExtractionFilter.java:48`, `:113-141`; spec 06 R2; `KA/api/tests/harness` tenant-isolation scenarios |
| R2 | A credential is valid only for the tenant of the URL: another tenant's access token or PAT answers `401`. | `G/auth/JwtAuthenticationFilter.java:158-170`; `G/auth/PatAuthenticationFilter.java:242-251`; `KA/api/tests/errors/auth.spec.ts` "another tenant's access token answers 401" |
| R3 | No `Authorization` header on an authenticated route answers `401` `UNAUTHORIZED` `Missing Authorization header` with `meta.path` the path after the slug. | `G/auth/JwtAuthenticationFilter.java:117-118`, `:252-275`; `KA/api/tests/errors/auth.spec.ts` |
| R4 | A scheme other than `Bearer` answers `401` `Invalid Authorization header format. Expected 'Bearer <token>'`. | `G/auth/JwtAuthenticationFilter.java:121-125` |
| R5 | An access token passes only with a signature by a published key, an accepted issuer, `exp`/`nbf` within 30 s of skew, and not a refresh token. (spec 09a review decision 1) The header must say `typ` `at+jwt` and `alg` `RS256` with a known `kid`; an ID token, a missing `typ`, `alg` `none` or `HS256`, or an unknown `kid` answers `401`. | `G/auth/DynamicReactiveJwtDecoder.java:104-115`, `:161-171`; `GY:201`; RFC 9068 §2.1 |
| R6 | A PAT is a `klt_` bearer token, looked up by its SHA-256. Revocation is checked first. Unknown, revoked, expired and other-tenant PATs answer `401` with today's details. | `G/auth/PatAuthenticationFilter.java:131`, `:138-148`, `:158-172`, `:216-229`, `:242-251`, `:327-335` |
| R7 | A PAT's `lastUsedAt` is stamped at most once per window. | `G/auth/PatAuthenticationFilter.java:285-299`; `GY:135-136` |
| R8 | A signed-in caller without `API_ACCESS` gets `403` `FORBIDDEN` on every core API route. | `G/authz/RouteAuthorizationFilter.java:173-175`, `:188-195`; `G/service/RouteConfigService.java:185`, `:283-286`; spec 06 R26 |
| R9 | A portal user gets `403` on `/api/admin/**`. | `G/authz/RouteAuthorizationFilter.java:286-292` |
| R10 | Client-supplied identity, tenant, client-IP and geo headers are removed before anything reads them. | `G/filter/IdentityHeaderStripFilter.java:39-56`, `:73` |
| R11 | `X-Forwarded-For` is believed only from a trusted proxy, walked right to left; otherwise the peer is the client. | `G/geo/ClientIpResolver.java:26-36` |
| R12 | API responses carry `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Strict-Transport-Security: max-age=31536000; includeSubDomains`, `Referrer-Policy: strict-origin-when-cross-origin`, `Permissions-Policy: camera=(), microphone=(), geolocation=()`, `Cache-Control: no-store`, `Pragma: no-cache`. | `G/filter/SecurityHeadersFilter.java:40-46` |
| R13 | CORS: a list of origin patterns, credentials allowed, today's methods and allowed headers, `ETag` and the rate-limit headers exposed, max age 3600 s; a disallowed origin answers `403`; error responses carry CORS headers. | `G/config/SecurityConfig.java:47-97` |
| R14 | A CORS preflight is answered without a credential. | `G/auth/JwtAuthenticationFilter.java:99-103`; `G/config/SecurityConfig.java:128` |
| R15 | `GET /` answers `{"service","docs"}` JSON; `GET /robots.txt` answers `User-agent: *` / `Disallow: /`. | `G/config/RootEndpointsFilter.java:34-66`; `GY:89-91` |
| R16 | A request body over 10 MiB answers `413`. | `GY:46-48` |
| R17 | Upstream connect timeout 5 s, response timeout 120 s, idle pooled connections closed after 30 s, up to 2000 pooled connections. | `GY:50-56` |
| R18 | Health and info are public on the edge; other actuator paths are not. | `G/config/SecurityConfig.java:130-131`; spec 01 R7, R9 |
| R19 | A public route under an unknown tenant answers `404`. | `G/authz/RouteAuthorizationFilter.java:131-143` |
| R20 | Readiness includes the route load. | `GY:255-256`; spec 01 R2 |
| R21 | Routes are matched on the decoded path the upstream will see, so an encoded segment cannot slip past a prefix rule. | `G/authz/RouteAuthorizationFilter.java:306-309` |
| R22 | A principal that is missing or not `ACTIVE` is refused with `401`. | spec 06 R17; `G/auth/RevokedUserFilter.java` |
| R23 | Security refusals (`401`, `403`) are logged as structured security events. | `G/filter/SecurityAuditFilter.java` |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | **Routes are registry data** declared by each package, stored in core (`edge_route`), loaded by the edge, and replaced on `kn.config.edge-routes.changed` (rule 3). No `STATIC_ROUTES` (59 + 2 hand-kept entries, `G/service/RouteConfigService.java:182-269`), no route per collection, no `/internal/bootstrap` poll. | no | Rule 7. Inventory `edge.routing`: a hand-kept list left real controllers unreachable. |
| C2 | **The URL is the only tenant source.** `X-Tenant-ID` and `X-Tenant-Slug` select nothing and are stripped. Today a request without a slug can name its tenant by header (`G/filter/TenantResolutionFilter.java:21-38`). | yes: a client that sends only the header gets `404` | One tenant source (spec 09a C2 makes the same choice); tenant resolution by slug is the contract item. Callers that rely on the header move to the slug at migration. |
| C3 | **Unknown or non-routable slug: always `404` `TENANT_NOT_FOUND`**, before any credential is read. Today, with `require-prefix` off (production and the acceptance stack), an authenticated request answers `401` `Tenant context required for authentication` and a public one `404` `NOT_FOUND` (`G/filter/TenantSlugExtractionFilter.java:159-167`; `G/auth/JwtAuthenticationFilter.java:137-142`; `KA/api/tests/errors/not-found.spec.ts`). `edge.tenant-slug.enabled` and `edge.tenant-slug.require-prefix` are dropped. | yes | Spec 06 R6. A `401` makes a browser sign in again for a tenant that does not exist. |
| C4 | **A first segment that is neither an edge segment nor a slug answers `404` `NOT_FOUND`.** Today such a request passes through without a tenant (`G/filter/TenantSlugExtractionFilter.java:113-128`). | yes (slug-less API calls) | Every API route is a tenant route. |
| C5 | **One error envelope** for every edge error: spec 08's shape with `title` = reason phrase and `meta {requestId, path}`. Today: the envelope for most `401`s, an empty body for a malformed bearer token, `{"error": {…}}` for PAT refusals, no `title` on `403`, `title` `Tenant Not Found` (`G/auth/PatAuthenticationFilter.java:301-325`; `G/authz/RouteAuthorizationFilter.java:611-637`; `KA/api/tests/errors/auth.spec.ts`). | yes | One shape for clients to parse; spec 08 C5. |
| C6 | **`WWW-Authenticate: Bearer`** on every `401`, with `error="invalid_token"` when a token was sent. | yes (a header) | RFC 6750 §3. |
| C7 | **The assertion replaces identity headers** (spec 06 C22). The edge no longer stamps `X-User-*`, `X-Forwarded-User`, `X-Forwarded-Groups`, `X-Cerbos-Scope` (`G/filter/HeaderTransformationFilter.java:46-53`, `G/authz/RouteAuthorizationFilter.java:470-481`), and forwards `Authorization` and `Cookie` only to routes with `forwardCredentials` (kn-identity). Today the bearer token reaches every upstream (`HeaderTransformationFilter.java:22`). (spec 09a review decision 2) A kn-edge test proves the real signer's assertion passes kn-core's verifier. | no | A service that never sees a token cannot leak or replay it. |
| C8 | **Access tokens only.** `typ` `at+jwt` and `alg` `RS256` are required; an ID token, or any JWT without that `typ`, answers `401`. Today any JWT signed by the issuer authenticates except a refresh token (`G/auth/DynamicReactiveJwtDecoder.java:161-171`). | yes, for a client that sent an ID token | Spec 09a review decision 1; RFC 9068. |
| C9 | **Issuer per tenant**: `iss` must equal `{issuer base}/{slug}`. Today the primary issuer or a custom-domain issuer (`G/auth/DynamicReactiveJwtDecoder.java:132-139`). | yes (with spec 09a C1) | Spec 09a C1. |
| C10 | **The principal comes from core by user id**, cached with spec 06's invalidations. Today the gateway resolves the user by email (`G/auth/UserIdentityResolutionFilter.java`) and checks a Redis revocation marker that fails open (`G/auth/RevokedUserFilter.java`); `CALLER_UNRESOLVED` is gone. | yes: `CALLER_UNRESOLVED` | Spec 06 C16; spike h §1 row 10. |
| C11 | **In-process Cedar route check** from data. The 403 detail is `Insufficient permissions: <permission> required`; today `API access not permitted` (`G/authz/RouteAuthorizationFilter.java:188-195`). Cerbos is removed. | yes: the detail | Spike b; the portal rule becomes a policy, not code. |
| C12 | **One request id**: the edge sets `X-Request-Id` (UUIDv7), overwrites the client's, returns it on every response, and exposes it through CORS. Today `X-Correlation-ID` or a fresh UUID per error (`G/error/ResponseHelpers.java:40-49`). | yes | Spec 08 C4, Q15. |
| C13 | **Security headers and CSP are setting data** (`edge.response-headers` profiles), set on every edge response, its errors included. The `api` CSP becomes `default-src 'none'; frame-ancestors 'none'`. Today one fixed set with a page CSP on JSON responses, missing on responses an earlier filter wrote (the filter runs after the chain, `G/filter/SecurityHeadersFilter.java:36`). | yes: the CSP value; headers on errors | Rule 1; the OWASP REST policy for JSON; inventory `edge.security-headers`. |
| C14 | **CORS from settings**, per platform and tenant; `X-Request-Id` exposed; a lone `*` refused by the schema (today it only warns, `G/config/SecurityConfig.java:73-76`). Required environment variable `CORS_ALLOWED_ORIGIN_PATTERN` replaced by a setting seeded `[]`. | yes: the exposed header | Spec 04; rule 1. |
| C15 | **Body limit per route and per tenant, `413` with the envelope.** Today a fixed 10 MB filter with an empty body. | yes: the body | Spec 04 row `edge.request.max-body-bytes`. |
| C16 | **Per-route timeouts** with kind defaults, a write timeout, `502` `UPSTREAM_UNAVAILABLE` and `504` `UPSTREAM_TIMEOUT`. Today one client config and `GlobalErrorHandler` codes. | yes: codes | Rule 8; spike i decision 9. |
| C17 | **PATs: no grace cache**; a positive cache plus the revocation view; last-used stamps batched. Today a grace cache serves a PAT while the worker is down (`G/auth/PatAuthenticationFilter.java:185-205`), a Redis marker, one call per token per window. | no | Core is the upstream of every PAT-authenticated route, so serving the PAT while core is down helps nothing; spike h decisions 6 and 16. |
| C18 | **Access-token revocation at the edge** through the KV watch (`j.<jti>`, `user.…`). Today user markers in Redis fail open (`spike h` §1 row 10) and no single access token can be revoked. | yes, once 09b writes markers | Spike h §3; spec 09a C13. |
| C19 | **Readiness waits for every load** and never turns ready on a failed one. Today the gateway becomes ready when its route fetch failed (`G/config/RouteInitializer.java:113-133`). | yes | Spec 01 C9; agent guide pitfall. |
| C20 | **PROXY protocol** on the public listener with an untrusted peer refused; a separate health listener. | operators | Spike i decisions 2 and 4. |
| C21 | **Path hygiene**: dot segments answer `400` `INVALID_PATH`; `TRACE` and `CONNECT` answer `405`. | rarely | Defense in depth for prefix matching. |
| C22 | **Root endpoints are kn-edge routes** in the registry, configured by `edge.root.*` settings (today properties, `GY:89-91`). | no | Rule 1, rule 7. |
| C23 | **Internal paths are never routed**: `/internal/**`, `/{slug}/internal/**` and any upstream actuator answer `404`. | no | Spec 06 finding 13. |
| C24 | **The slug stays in the forwarded path**; today the gateway strips it (`G/filter/TenantSlugExtractionFilter.java:138-141`). | no (internal hop) | Spec 06 and spec 09a: services check `tid` against the URL (X2). |
| C25 | **No pool acquire timeout.** Pingora opens a new connection when no pooled one is free; `edge.upstream.acquire-timeout-ms` is dropped. | no | The connect timeout bounds it. |
| C26 | **CORS on kn-identity routes is kn-identity's**; the edge adds none there. | no | Spec 09a R24. |
| C27 | **No body capture** in traces. Today the gateway records redacted JSON bodies as span attributes (`G/filter/HttpBodyCaptureFilter.java`). | operators | A proxy that records bodies is a data-leak risk; services trace their own domain events. |

## 4. Not ported

| Item | Why | Reference |
|---|---|---|
| Guest admission of anonymous callers | Phase 2 (`core.authz.guest-access`); Phase 1 answers `401`. | `G/auth/JwtAuthenticationFilter.java:207-243` |
| The three public-path lists, the telehealth paths in them | Route data (`auth` per route); a module declares its own public routes (inventory `edge.jwt-auth` finding). | `GY:214`, `:220`, `:236` |
| Static collection checks and the AI and tenant write rules | Core's object permissions (Phase 2) and the AI module; core checks the platform grant itself (spec 06). | `G/service/RouteConfigService.java:347-369`; `G/authz/RouteAuthorizationFilter.java:294-366` |
| The own-tenant and anonymous rewrites of `/api/tenants` | Core does it (spec 06 R7, R8). | `G/authz/RouteAuthorizationFilter.java:483-555` |
| Child-resource authorization | Sub-resources are Phase 2 (spec 08 C2). | `G/authz/RouteAuthorizationFilter.java:255-272` |
| System collection response cache filters | Core serves its own reads. | `G/filter/SystemCollectionResponseCacheFilter.java` |
| Query bracket encoding | The raw target is forwarded unchanged. | `G/filter/QueryBracketEncodingFilter.java` |
| Rate limits, IP allowlist, geo, realtime, presence, custom domains | Phase 2 or later (§1). | `G/ratelimit/`, `G/filter/TenantIpAllowlistFilter.java`, `G/geo/`, `G/websocket/`, `G/filter/CustomDomainFilter.java` |
| Redis and its health indicator | Spike h. | `G/config/RedisConfig.java` |
| `/internal/tenants/slug-map` and `/internal/bootstrap` polls | The tenant registry and the route feed. | inventory `edge.tenant-resolution`, `edge.routing` |
| `X-Correlation-ID` | `X-Request-Id` (C12). | `G/error/ResponseHelpers.java:40-49` |

## 5. Open questions

### Product decisions for Craig

- **Q1. PATs: Phase 1 or Phase 2?** The ROADMAP's Phase 1 gate lists "the `@contract` rows for …
  PAT", and this slice's title says "JWT + PAT". The ROADMAP's Phase 2 list, the inventory
  (`edge.pat-auth`, `core.identity-data.pats`: phase 2) and spec 06 put PATs in Phase 2. A PAT
  `@contract` test cannot pass without minting (`POST /api/me/tokens`), which no Phase 1 slice
  builds. *Recommendation:* keep PATs in Phase 2 and move the PAT row of the gate to Phase 2.
  This spec specifies the edge's PAT path in full, so the PAT slice adds only core's store, API
  and internal routes. The PAT `@contract` drafts run on today's Kelta now and skip on Kelta
  Next until PATs land. In Phase 1 a `klt_` token answers `401` `Invalid or expired token`.
- **Q2. Are security headers external contract?** The orchestrator's brief names "security
  headers clients see" as contract; the agent guide's rule 2 list does not include them.
  *Recommendation:* add the five baseline headers on API responses (`nosniff`, `DENY`, HSTS,
  `Referrer-Policy`, `Cache-Control: no-store`) to the contract list, because scanners and
  browsers read them and a regression is a security regression; leave the CSP out, since it
  differs by route. Until Craig decides, `api/security-headers.spec.ts` carries `@contract` and
  checks only those five on a `200`.
- **Q3. Client-supplied tenant headers (C2).** Dropping `X-Tenant-ID` / `X-Tenant-Slug` breaks
  any API client that calls without a slug. *Recommendation:* drop them; the inventory shows no
  usage split, so measure header-only calls in today's gateway logs before cutover and tell
  those callers to use the slug.

### Design calls (recommended; the reviewer may overturn)

- **Q4. Where the route registry lives (X1).** Options: (a) a core platform table written by
  `migrate` from package data, broadcast with `ConfigChanged`; (b) each service puts its own
  routes into a KV bucket at startup; (c) route data compiled into the edge until modules
  arrive. *Recommendation:* (a). It has one writer per deploy, so a rolling update never flips
  routes between versions (b would), core can read the reserved segments from the same table
  (spec 06 C6), and the module host reuses it (ROADMAP: "route/module registry feed"). (c)
  would need a second design in Phase 3.
- **Q5. Revocation bucket and writers (slice 09b, not merged).** *Recommendation:* one bucket
  `KN_REVOCATIONS` (`max_age` 2 h, R3 in production, NATS ≥ 2.11), keys `j.<jti>`,
  `pat.<sha256>`, `user.<tenantId>.<userId>`, value `{revokedAtMs, expiresAtMs?}`. kn-identity
  writes `j.<jti>` there (code reuse, refresh-family revocation, sign-out) in addition to its
  own `KN_IDENTITY_FLOW` marker, through its outbox, so a revocation is never lost (spec 05
  C21). Whether `user.…` markers are written at all is 09b's decision (spec 06 C16 replaced them
  with principal refusal; they matter only if a reactivated user's old tokens must stay dead).
  If 09b picks another bucket, only the view's bucket name changes.
- **Q6. The Phase 1 Cedar check.** A plain set lookup of the route's permission in the
  principal's grants would do the same job in Phase 1. *Recommendation:* use Cedar now, with the
  two platform policies above, because the portal rule is then data, the request shape is the
  one Phase 2 extends, and spike b measured the cost (20–53 µs p50 with request slices).
- **Q7. Reserving the issuer path segment.** When the issuer base has a path (`/auth`), its
  first segment is an edge segment, but core does not read `KELTA_AUTH_ISSUER_URI`.
  *Recommendation:* core reads it as an optional bootstrap value for spec 06 C6 only; until then
  an operator adds the segment to `tenancy.reserved-slugs`. The edge logs an error at startup
  when a routable tenant's slug equals one of its segments.
- **Q8. No total request timeout on `http` routes.** *Recommendation:* none: the read and write
  timeouts bound a stalled upstream, and a total cap would break large downloads. A route may set
  its own `timeouts`.
- **Q9. TLS in the edge.** *Recommendation:* no, Traefik terminates TLS (spike i decision 1). If
  that changes, the edge uses Pingora's TLS PROXY hook instead of the wrapper.
- **Q10. Assertion per request or cached.** The assertion binds no method or path, so it could be
  reused for a few seconds per `(aud, tid, sub, amr)`. *Recommendation:* sign per request in
  Phase 1 (one ES256 signature with `aws-lc-rs`); add a cache only if the bench shows a need.
- **Q11. One error renderer.** Spec 08 puts `ApiError` in `core-api`. *Recommendation:* move the
  envelope type, the reason-phrase titles and the `Accept` rule to kn-sdk-rust (`kn-service`), so
  edge and core render one shape. Slice 08's implementer and this slice's agree on it.
- **Q12. Audience check.** *Recommendation:* none in Phase 1, as today: every client of the
  tenant issuer (the SPA, the CLI) may call the API. When connected apps arrive (Phase 5), `aud`
  or `scope` gates them.
- **Q13. Allocator.** *Recommendation:* `tikv-jemallocator`, for the static musl image (M8).

### Contradictions with other specs

- **X1. Spec 06 and core.** This slice adds the platform table `edge_route`, the package section
  `routes`, `GET /internal/edge-routes` and `kn.config.edge-routes.changed` to kn-core. Spec 06
  says only that the edge's segments come "from its router and the route registry".
  *Recommendation:* slice 10 builds them in kn-core under CODEOWNERS review; spec 03's package
  format gains the `routes` section.
- **X2. Spec 08 on the forwarded path: resolved.** The draft of spec 08 defined `meta.path` as
  the path core received (`/api/…`), while spec 06 and spec 09a have services check `tid`
  against the URL's slug. Spec 08's review (finding 15, merged 2026-11-01) settles it the way
  this spec forwards (C24): the edge forwards `/<slug>/api/…`, kn-core verifies the assertion,
  checks `tid` against the slug, then strips `/<slug>`, so `meta.path` is `/api/…` on core's
  errors and on the edge's. No change left.
- **X3. Spec 09a as merged: tokens have no `typ`** ("header `{"kid","alg"}` with no `typ`").
  The 09a review requires `typ` `at+jwt` (R5, C8). *Recommendation:* spec 09a's Tokens section
  follows its review: access tokens get `typ` `at+jwt`; ID tokens keep no `typ` or `JWT`. Until
  then the edge refuses every 09a token.
- **X4. Spec 04 vs spec 06: setting name.** Spec 04 has `edge.identity-cache.ttl-seconds`; spec
  06 has `edge.principal-cache.ttl-seconds`. *Recommendation:* spec 06's name; spec 04's row
  follows.
- **X5. Spec 04 rows this slice drops or adds** (Settings). *Recommendation:* spec 04's appendix
  follows this spec when slice 10 is built.
- **X6. Spec 06 R6 vs today.** Spec 06 cites `TenantSlugExtractionFilter.java:122-162` for the
  `404`, which holds only with `require-prefix` on (the harness). Production answers `401` for
  an authenticated request. C3 records the change; the `@contract` test accepts either status.
- **X7. Spec 06 "/api/admin/tenants and /api/admin/platform-admins need a signed-in user".** The
  edge also requires `API_ACCESS` there, as today. A platform admin whose profile lacks
  `API_ACCESS` is refused. *Recommendation:* keep today's rule; spec 06 adds "and `API_ACCESS`".
- **X8. Spec 09a "`GET /internal/jwks` … if slice 10 reads keys this way".** It does, at
  `KN_IDENTITY_INTERNAL_URL`. Spec 09a's bootstrap table has no variable for that listener's
  port. *Recommendation:* 09a adds `KN_IDENTITY_INTERNAL_PORT`.
- **X9. The tokio pin reaches every crate in `kn`.** The all-in-one binary has one tokio, so
  kn-core, kn-identity and kn-sdk-rust build against `=1.53.0` while the pin holds. Renovate
  holds tokio in every `kn-*` workspace that `kn` links.
- **X10. `specs/p1/README.md` row 10** lists 06 and 09a. It also needs 01, 04 and 05.
  *Recommendation:* add them.
- **X11. Spec 08 (reviewed) calls the anonymous `GET /api/tenants` view "a public route in the
  registry (an assertion with `tid` only)".** A `public` route never reads a credential, so a
  signed-in caller would get the anonymous view and lose spec 06 R7's own-tenant view. This spec
  makes it `optional` (Sources): without a credential the assertion has `tid` only, as spec 08
  says; with one it carries the user. *Recommendation:* spec 08's sentence reads "an `optional`
  route".

## 6. Test map

Kelta Next suites are in kn-acceptance `kn/edge/` (drafts in `acceptance-drafts/p1-10/kn/`);
`@contract` drafts are in `acceptance-drafts/p1-10/api/`. Unit tests are in `kn-edge-core`
unless noted; integration tests run the real Pingora server against stub upstreams on loopback.

| Rule | Test | Where |
|---|---|---|
| R1 | `api/tenant-resolution.spec.ts › a request under the slug reaches that tenant @contract`; `kn/edge/tenant-resolution.spec.ts › a new tenant becomes reachable within SETTLE_MS`; `tenant::tests::slug_pattern_matches_spec_06` | `@contract`; Kelta Next; unit |
| R2 | `api/tenant-resolution.spec.ts › another tenant's token is refused @contract`; `api/pat.spec.ts › a PAT is refused on another tenant's slug @contract` | `@contract` |
| R3 | `api/jwt.spec.ts › no Authorization header is 401 UNAUTHORIZED @contract`; `kn/edge/errors.spec.ts › 401 envelope has the path after the slug` | `@contract`; Kelta Next |
| R4 | `api/jwt.spec.ts › a non-Bearer scheme is 401 UNAUTHORIZED @contract` | `@contract` |
| R5 | `api/jwt.spec.ts › a token with a broken signature is 401 @contract`; `kn/edge/jwt.spec.ts › an ID token is refused`, `› a token without typ is refused`, `› alg none is refused`, `› alg HS256 signed with a public key is refused`, `› an unknown kid is refused`, `› another tenant's issuer is refused`, `› an expired token is refused`, `› the real access token has typ at+jwt, alg RS256 and a kid`; `jwt::tests::requires_typ_at_jwt`, `::refuses_alg_none`, `::refuses_hs256`, `::refuses_es256_and_ps256`, `::unknown_kid_refreshes_once_then_401`, `::iss_must_be_the_tenant_issuer`, `::tenant_id_must_match`, `::exp_and_nbf_with_skew`, `::iat_in_the_future_is_refused`, `::refresh_token_is_refused`, `::sub_must_be_a_uuid`, `::missing_auth_method_is_refused`, `::one_detail_for_every_failure` | `@contract`; Kelta Next; unit |
| R6 | `api/pat.spec.ts › a PAT authenticates as its owner @contract`, `› an unknown PAT is 401 @contract`, `› a revoked PAT is 401 @contract`; `pat::tests::revocation_is_checked_first`, `::expired_is_401`, `::other_tenant_is_401`, `::core_unreachable_is_503_never_admitted`, `::concurrent_misses_make_one_call`, `::reconnect_flushes_the_cache` | `@contract` (Kelta Next: PAT slice, Q1); unit |
| R7 | `pat::tests::last_used_is_sent_once_per_window`, `::batch_is_capped`, `::failed_send_is_dropped` | unit |
| R8 | `kn/edge/route-check.spec.ts › a user without API_ACCESS gets 403 on every core route`, `› the anonymous tenant view has no route check`; spec 06's `me.spec.ts › a caller without API_ACCESS gets 403 @contract`; `authz::tests::permission_granted_allows`, `::permission_missing_is_403_naming_it`, `::route_without_permission_allows`, `::anonymous_on_optional_route_has_no_check` | Kelta Next; `@contract` (spec 06); unit |
| R9 | `authz::tests::portal_user_on_admin_route_is_403`, `::portal_user_elsewhere_allowed`; `authz::tests::policies_validate_strictly_against_the_schema` | unit |
| R10 | `strip::tests::every_listed_header_is_removed`, `::prefix_rules_cover_unlisted_names`, `::kn_prefix_is_always_removed`; `kn/edge/caller-identity.spec.ts › forged identity headers do not change the caller` (with spec 06's `caller-identity.spec.ts`) | unit; Kelta Next |
| R11 | `client_ip::tests::untrusted_peer_ignores_xff`, `::walks_right_to_left_skipping_trusted`, `::non_literal_hop_stops_the_walk`, `::proxy_source_is_the_peer` | unit |
| R12 | `api/security-headers.spec.ts › API responses carry the baseline security headers @contract` (Q2); `kn/edge/headers.spec.ts › edge errors carry the api profile`, `› the api CSP is the API policy`, `› identity routes keep their own CSP and Referrer-Policy`; `headers::tests::profile_replaces_upstream_value`, `::unlisted_header_passes_through`, `::forbidden_header_names_are_refused_by_schema` | `@contract` (pending Q2); Kelta Next; unit |
| R13 | `kn/edge/cors.spec.ts › an allowed origin gets credentials and exposed headers`, `› a disallowed origin is 403`, `› errors carry CORS headers`, `› X-Request-Id and ETag are exposed`; `cors::tests::pattern_matches_whole_origin`, `::lone_star_is_refused_by_schema`, `::same_origin_is_not_checked`, `::tenant_value_replaces_platform_value` | Kelta Next; unit |
| R14 | `kn/edge/cors.spec.ts › a preflight needs no credential and is not forwarded` | Kelta Next |
| R15 | `kn/edge/routing.spec.ts › root and robots.txt answer as today` | Kelta Next |
| R16 | `kn/edge/limits.spec.ts › a body over the limit is 413 with the envelope`, `› a chunked body over the limit is 413`, `› headers over the limit are 431`; `limits::tests::route_override_wins`, `::tenant_value_applies` | Kelta Next; unit |
| R17 | `proxy_it::connect_timeout_is_504`, `::read_timeout_is_504`, `::write_timeout_is_504`, `::refused_connection_is_502`, `::route_timeout_overrides_default`, `::sse_streams_without_buffering`, `::idempotent_retry_on_stale_pooled_connection`, `::post_is_never_retried` | kn-edge integration |
| R18 | spec 01's `health.spec.ts` against the edge; `kn/edge/routing.spec.ts › only health and info are public under /actuator` | `kn-acceptance` `platform/`; Kelta Next |
| R19 | `api/tenant-resolution.spec.ts › an unknown slug never reaches a tenant @contract` (anonymous: `404` on both stacks) | `@contract` |
| R20 | `kn/platform/edge-lifecycle.sh › readiness stays 503 while core is down at start` | Kelta Next platform |
| R21 | `routing::tests::encoded_literal_matches_decoded`, `::encoded_slash_is_one_segment`, `::raw_target_is_forwarded_unchanged`; `proxy_it::raw_path_reaches_upstream_byte_for_byte` (spike i's five cases) | unit; integration |
| R22 | `principal::tests::not_active_is_401`, `::missing_is_401_and_cached`, `::core_down_is_503`; spec 06's `users.spec.ts › a deactivated user's token stops working` | unit; Kelta Next |
| R23 | `audit::tests::refusals_emit_security_events` | unit |
| C1 | `registry::tests::table_from_feed_compiles`, `::invalid_table_is_refused_whole_and_old_kept`, `::older_version_is_ignored`, `::swap_is_atomic_for_in_flight_requests`, `::conflict_is_refused`, `::unknown_upstream_is_refused`, `::internal_or_actuator_after_slug_is_refused`, `::api_prefix_not_in_the_contract_list_is_refused`, `::public_with_permission_is_refused`, `::ws_is_refused_in_phase_1`, `::specificity_not_order_decides`; `registry::tests::reloaded_refetches`; kn-core `core_api::internal::tests::edge_routes_need_the_internal_token`, `core_packages::tests::migrate_replaces_an_owners_routes_and_emits_one_event`, `::bad_route_fails_the_migration`; `route_table_snapshot` (every top-level segment the edge serves is in the registry set: spec 06's request) | unit; kn-core integration; snapshot |
| C2 | `kn/edge/tenant-resolution.spec.ts › X-Tenant-ID selects nothing` | Kelta Next |
| C3 | `kn/edge/tenant-resolution.spec.ts › an unknown slug is 404 TENANT_NOT_FOUND with or without a token`, `› a suspended tenant is 404 within SETTLE_MS`, `› a decommissioned tenant is 404` | Kelta Next |
| C4 | `kn/edge/routing.spec.ts › a slug-less /api path is 404 NOT_FOUND`, `› a first segment that is not slug-shaped is 404` | Kelta Next |
| C5 | `kn/edge/errors.spec.ts › every edge error is the envelope with requestId` (one case per row of the Edge errors table that a client can reach) | Kelta Next |
| C6 | `kn/edge/errors.spec.ts › 401 carries WWW-Authenticate` | Kelta Next |
| C7 | `proxy_it::authorization_and_cookie_removed_unless_forward_credentials` (a stub upstream records the headers it got), `assertion::tests::claims_and_lifetime`, `::kid_is_rfc7638_thumbprint`, `::tid_only_on_public_routes`, `::aud_is_the_route_service`; (spec 09a review decision 2) `assertion_e2e::real_signer_passes_kn_service_verifier` (kn-edge's signer, `kn_service::assertion` verifier with the derived public key) and `kn/tests/edge.rs › a_request_through_the_edge_reaches_core_as_the_user` (all-in-one, real edge, real core, real database); `kn/edge/caller-identity.spec.ts › a token's user is the caller core sees` | kn-edge integration; unit; `kn` integration; Kelta Next |
| C8 | see R5 (`kn/edge/jwt.spec.ts › an ID token is refused`) | Kelta Next |
| C9 | see R5 (`› another tenant's issuer is refused`) | Kelta Next |
| C10 | `principal::tests::inval_principal_drops_the_user`, `::profile_permissions_change_drops_the_tenant`, `::platform_admins_change_drops_everything`, `::reloaded_drops_everything`, `::reconnect_drops_everything`, `::entries_expire_after_the_ttl` (spec 06 Q4 names) | unit |
| C11 | see R8 and R9 | — |
| C12 | `kn/edge/errors.spec.ts › X-Request-Id is a UUIDv7 and replaces the client's`, `› meta.requestId equals the header` | Kelta Next |
| C13 | see R12 | — |
| C14 | see R13 | — |
| C15 | see R16 | — |
| C16 | see R17 | — |
| C17 | see R6 | — |
| C18 | `revocation::tests::replay_then_live`, `::recreates_watch_on_reconnect`, `::entries_expire_locally`, `::jti_marker_refuses_token`, `::user_marker_refuses_tokens_issued_before`; `kn/edge/jwt.spec.ts › a revoked access token is refused` (runs when 09b writes markers) | unit; Kelta Next |
| C19 | `startup::tests::each_task_keeps_the_edge_not_ready`, `::tasks_register_before_listeners_serve`; `kn/platform/edge-lifecycle.sh › readiness stays 503 while core is down at start`, `› ready once core is up`, `› readiness stays 200 when NATS goes down after start` | unit; Kelta Next platform |
| C20 | `proxy_protocol::tests::*` (spike i's wrapper tests); `kn/platform/edge-lifecycle.sh › a direct connection is refused when PROXY is required`, `› the health listener answers without PROXY` | unit; Kelta Next platform (`KN_EDGE_PROXY_PROTOCOL=required` stack) |
| C21 | `kn/edge/routing.spec.ts › a dot segment is 400 INVALID_PATH`, `› TRACE is 405` | Kelta Next |
| C22 | see R15 | — |
| C23 | spec 06's `caller-identity.spec.ts › the edge never routes the internal API`; `kn/edge/routing.spec.ts › a service's actuator is not reachable under the slug` | Kelta Next |
| C24 | `proxy_it::slug_stays_in_the_forwarded_path`, `::issuer_path_is_removed_for_identity` | integration |
| C25 | — (a dropped setting) | — |
| C26 | `kn/edge/cors.spec.ts › identity routes get kn-identity's CORS, not the edge's` | Kelta Next |
| C27 | `audit::tests::no_body_attribute_on_spans` | unit |
| A1 | — (an assumption; `public` routes run no credential, principal or Cedar step: `pipeline::tests::public_route_skips_auth_steps`) | unit |
| M1 | `smoke::proxies_one_request` (the release binary, one request through a stub upstream, every CI run) | kn-edge integration |
| M3 | `proxy_protocol::tests::silent_untrusted_client_is_closed_without_peek`, `::header_timeout_closes` | unit |
| M5 | `proxy_it::client_disconnect_logs_no_error` | integration |
| M6 | `shutdown_it::sigterm_drains_then_exits_0_inside_the_deadline`, `::connection_close_during_drain`; spec 01's `shutdown-drain.sh` against the edge | integration; `kn-acceptance` `platform/` |
| M10 | `kn-edge-core` has no `pingora` dependency (`cargo tree` check in CI) | CI |
| Pipeline | `pipeline::tests::order_is_fixed` (a request that fails two steps answers the earlier one) | unit |

## 7. Contracts touched

- `kn-protocol/schemas/internal/edge-route.v1.json` (new): one route entry (Route registry
  contract → Entry) and the table `{version, routes}`.
- `kn-protocol/openapi/core/internal.yaml`: `GET /internal/edge-routes` (caller kn-edge);
  with the PAT slice, `GET /internal/pats/{sha256}` and `POST /internal/pats/last-used`.
- `kn-protocol/schemas/internal/kn-assertion.v1.json` (spec 06): reused unchanged; the edge is
  its signer.
- `kn-protocol/openapi/identity/internal.yaml` (spec 09a): `GET /internal/jwks` reused.
- `kn-protocol/cedar/edge-route.cedarschema` (new) and
  `kn-protocol/packages/system-modules/kn-edge.route-policies.cedar` (new).
- `kn-protocol/packages/system-modules/kn-edge.routes.json`, `kn-identity.routes.json` (new),
  and core's package `routes` section; the package schema gains `routes`.
- `kn-protocol/packages/system-modules/kn-edge.settings.json` (spec 04 Q5): the Settings table.
- The NATS subject `kn.config.edge-routes.changed` (platform event, spec 05 C27) and the KV
  bucket `KN_REVOCATIONS` key families (Q5), in kn-protocol's subject catalog.
- `kn-protocol/public-api/api-prefixes.yaml` (spec 08, new there): read, not changed. Phase 1's
  edge routes under `/api/` all target kn-core, so the list needs no entry from this slice.
- Spec 08's error envelope schema: the edge's codes `INVALID_PATH`, `TENANT_NOT_FOUND`,
  `METHOD_NOT_ALLOWED`, `PAYLOAD_TOO_LARGE`, `REQUEST_HEADERS_TOO_LARGE`, `UPSTREAM_UNAVAILABLE`,
  `SERVICE_UNAVAILABLE`, `UPSTREAM_TIMEOUT`.
- External contract: none added. Q1 and Q2 may add the PAT row timing and the security headers.

## 8. Docs to update

- kn-edge `CLAUDE.md`: the crate map (`kn-edge-core`, the Pingora adapter), the pipeline order,
  the test commands, the tokio pin.
- kn-edge `docs/pingora.md`: M1–M10, the patch policy, the fallback trigger and its record.
- kn-edge `docs/routes.md`: the entry fields, matching, validation, how a package declares a
  route.
- kn-edge `docs/operations.md`: bootstrap values, PROXY and trust lists, key rotation for the
  assertion, readiness tasks, shutdown timing.
- kn-core `docs/schema.md`: `edge_route`; kn-core `CLAUDE.md`: the internal route feed.
- kn-dev `compose.yaml` and `kn/`: the edge as the public listener of `kn serve`, the signing
  key as a dev value, `KN_ASSERTION_PUBLIC_KEYS` derived in all-in-one.
- kn-dev `renovate.json` (or each `kn-*` repo's): the tokio hold (M1, X9).
- `specs/p1/README.md`: row 10 status; X10's dependencies.
- `inventory/features.yaml` when the slice is built: the five rows' tests and status;
  `edge.pat-auth` per Q1; `edge.security-headers` note corrected (today does send a CSP,
  `G/filter/SecurityHeadersFilter.java:47-49`).
- Spec 04's appendix rows (X4, X5), spec 06's text (X7), spec 08's route wording (X11), and
  spec 09a's Tokens and bootstrap sections (X3, X8): in their own PRs, by their owners.
