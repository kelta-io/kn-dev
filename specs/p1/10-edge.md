# P1.10 — Edge (security): Pingora; tenant resolution, JWT auth (the PAT path for Phase 2), routing from the registry, Cedar route check, security headers

> **Status:** ✅ Built (2026-11-02): the Phase 1 gate passed (spec p1/12: `gate.yml` workflow run 41391314036, both topologies twice in a row; report `reports/p1-parity.md`, tag `phase-1`) with the edge in front of every case, kn-edge `v0.1.5` in `kn serve` on all-in-one and as its own service on split; the `kn/edge` suite and the edge's `@contract` cases passed, and the five slice-10 rows are green on both topologies. Merged after Craig's review: kelta-io/kn-edge#1 (`kn-edge-core`, the pipeline) and #2 (the Pingora adapter, the binary, the integration tests; tagged `v0.1.0`). Merged: kelta-io/kn-sdk-rust#12 (`v0.9.0`: `kn-routes`, `kn-revocation`'s view, `KN_REVOCATIONS`, kn-service intakes, no tokio cap), kelta-io/kn-core#15 (`v0.12.0`: the registry tables, feeds and migrate steps) and #27 (`v0.18.0`: the issuer segment reserved, the kn-edge package re-vendored), kelta-io/kn-protocol#9, #11, #17 (contracts), kelta-io/kn-acceptance#17 (suites). Merged as pin-only: kelta-io/kn-edge#3 (kn-sdk-rust `v0.11.3`, tagged `v0.1.1`) and #4 (kn-sdk-rust `v0.11.4`, tagged `v0.1.2`). Merged: kelta-io/pingora#1 (the fork's patches (a)–(d)); (build 2026-11-01, §9 difference 13) kelta-io/pingora#2 (patch (e), tag `0.9.0-kn.3`) and kelta-io/kn-edge#5 (Pingora's early refusals answer the edge's envelope, tagged `v0.1.3`) under rule 10's Phase 1 exception, kelta-io/kn-acceptance#26 (their cases). Merged under rule 10's Phase 1 exception: the `kn` wiring kelta-io/kn-dev#81 (§9 → Follow-ups 1) and kelta-io/kn-edge#7 (the image, tagged `v0.1.5`; spec p1/12 P3). Merged as pin-only: kelta-io/kn-edge#6 (kn-sdk-rust `v0.11.5`, tagged `v0.1.4`). §9 "As built" lists every deviation and design call; §9 → Follow-ups 2 to 15 stay open for later slices. Security slice: Craig reviews this spec. kn-edge code PRs needed his review until rule 10's Phase 1 exception (kn-dev#83), under which they auto-merged once green; the exception ended with the gate pass (kn-dev#112), so they need his review again and never auto-merge.
> Security slice: the implementation PRs get CODEOWNERS review and are never auto-merged; this
> spec gets the reviewer bot and Craig's review. It carries three decisions of the spec 09a
> review that bind the edge (relayed by the orchestrator, 2026-11-01): the bearer-token header
> rules (R5), the end-to-end assertion smoke test (§6, C7) and the sign-in timing assumption
> (§1 Assumptions). Where they differ from spec 09a as merged, this spec says so (X3). Checked
> against spec 08 as reviewed (#40): X2 resolved, X11 new. (review 2026-11-01) Checked against
> spec 09a as reviewed (#42) and spec 09b as drafted (#43): 09b's X12 and X18 are applied here
> (Revocation view, Settings).
> **Repos:** kn-edge; kn-core (the route registry resource and its internal feed, X1; (review
> 2026-11-01) the route policy feed); kn-protocol; kn-sdk-rust (the shared error renderer, Q11;
> (review 2026-11-01) `kn-routes`, the verifier's `htm`/`htu`, the `KN_REVOCATIONS`
> declaration); the Pingora fork `kelta-io/pingora` (review 2026-11-01, finding 28); kn-dev
> (the all-in-one wiring, the dev stack) ·
> **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** subagent of kn-dev orchestrator session, 2026-11-01 (with its own subagents for kn-core, kn-edge-core, the adapter and kn-acceptance)
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.
> **Amended by p8/07** ([kn-dev spec p8/07](../p8/07-mcp-oauth-discovery.md)): Check 6a: on a route that carries `oauthResource`, a token with `auth_method` `app` and `aud` exactly that route's resource URI passes. The assertion then carries `rsrc` and `cjti`.
> - A `401` there names `resource_metadata`.
> - kn-edge's package adds the tenantless public route `edge.oauth-protected-resource` (handler `protected-resource-metadata`, the new `cors: public`).
> - The seeded `edge.rate-limit.ip-path-budgets` gains a `urlClient` rule on the issuer's authorize path (C3–C5, C17).

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`GY` = `kelta-gateway/src/main/resources/application.yml`,
`KA/` = the `kn-acceptance` repository (reference suites, read at its `main`).
"Spec 01" to "spec 09a" are the other Phase 1 specs in this folder; their terms (`TenantTx`,
`PlatformTx`, `ConfigChanged`, `ConfigRegistry`, platform event, `reloaded`, routable, principal,
assertion, `Secret<T>`, startup task, drain delay, shutdown deadline) are used as defined there.
"Spike b", "spike h" and "spike i" are `spikes/b-cedar/`, `spikes/h-no-redis/` and
`spikes/i-pingora-edge/` (their `RESULT.md`). "Finding N" next to "review 2026-11-01" is item N
of this spec's reviewer-bot comment (kn-dev#41, comment 6556648216); every item it changed
carries that mark. "Q1"–"Q13" next to it are this spec's open questions as decided.

## 1. Scope

Inventory rows: `edge.tenant-resolution`, `edge.jwt-auth`, `edge.routing`, `edge.route-authz`,
`edge.security-headers`. The edge side of `edge.pat-auth` is specified here and built with the
PAT slice in Phase 2 (Q1, decided).

This slice puts one process in front of every Kelta Next service. It delivers:

- **The proxy** (kn-edge): Pingora 0.9 with the patches and wrappers of spike i, one
  public listener that speaks HTTP/1.1 only (review 2026-11-01, finding 1), an optional health
  listener, per-route upstream timeouts, downstream deadlines, and graceful shutdown inside
  spec 01's lifecycle.
- **The route registry**: routes are data that each package declares. kn-core stores them as a
  platform resource and broadcasts every change; the edge loads them and swaps its table
  atomically (rule 7, rule 3).
- **Tenant resolution** by the URL's slug, from spec 06's tenant registry. The URL is the only
  tenant source.
- **Credentials**: kn-identity's access tokens (RS256 JWT, per-tenant issuer, spec 09a) and,
  with the PAT slice (Phase 2), personal access tokens (`klt_…`), with a revocation view fed by
  a NATS KV watch (spike h).
- **The principal**: spec 06's principal, read from core and cached with spec 06's
  invalidation rules.
- **The route check**: an in-process Cedar decision (spike b) over the route's required
  permission and the principal. (review 2026-11-01, finding 29) The policies are data: a
  platform table seeded by the core package and reloaded on `ConfigChanged`.
- **The assertion**: the edge signs spec 06's `Kn-Assertion` for every forwarded request and
  strips every client-supplied identity header.
- **Responses**: one error envelope for every answer the edge gives itself, security headers
  and CSP from setting profiles, CORS from settings.

Gate suites moved: the `@contract` row "tenant resolution" of the Phase 1 gate; every
black-box Phase 1 suite, because they all reach services through the edge. (review 2026-11-01,
Q1) The gate's "PAT" row moves to Phase 2 with the PAT slice.

Out of scope, owned elsewhere:

- **The PAT store and its API** (`core.identity-data.pats`: minting, listing, revoking under
  `/api/me/tokens`): the PAT slice (Phase 2 in the inventory; Q1).
- **Phase 2 edge rows:** rate limits and the daily API quota (`edge.rate-limiting`), the tenant
  IP allowlist (`edge.ip-allowlist`), realtime and presence (`edge.realtime`, `edge.presence`),
  guest access (`core.authz.guest-access`), the tenant-compiled Cedar policy sets (the policy
  compiler).
- **Later:** custom domains (`edge.custom-domain-routing`), geo enrichment (`edge.geo`), module
  routes (Phase 4: spec [p4/06](../p4/06-module-routes.md), per tenant in the tenant document, routed to core), TLS termination in the edge (Q9).
- **Slice 09b:** the markers kn-identity writes (`j.<jti>` in `KN_REVOCATIONS`, through the
  outbox; Q5 as decided). (review 2026-11-01, finding 26) This slice declares the bucket.
- **Slice 11:** the shell's own routes and its CSP profile values (What other slices get).

Dependencies: slice 01 (lifecycle, health, bootstrap config), slice 04 (settings and their
delivery), slice 05 (NATS, `ConfigChanged`, `KN_INVAL`, KV writes through the outbox), slice 06
(tenant registry, principal, assertion verifier, internal token), slice 09a (issuer, keys,
`GET /internal/jwks`, the routes kn-identity declares). (review 2026-11-01, X10)
`specs/p1/README.md` lists 01, 04, 05, 06 and 09a.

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
  Traefik and no PROXY. (review 2026-11-01, findings 1 and 5) Traefik forwards TCP and parses
  no HTTP, so the edge is the first HTTP parser and must bound slow clients itself (Limits).
  Traefik also terminates h2; the edge's public listener speaks HTTP/1.1 only, with no h2c.
  Traefik adds no HTTP header in this mode, so the edge takes the public scheme from the
  bootstrap value `KN_EDGE_PUBLIC_SCHEME`, never from the connection.

### Terms

| Term | Meaning |
|---|---|
| route | One entry of the route registry: what requests it matches, where they go, and what they need (Route registry contract). |
| route table | The edge's compiled, validated, immutable view of every route. It is swapped as a whole. |
| base | Where a route's path starts: `root` (the origin's root, any host) or `issuer` (the issuer base of spec 09a: its host when it has its own origin, plus its path). |
| tenant route | A route whose first segment after the base is the tenant slug. |
| upstream | A service a route forwards to (`kn-core`, `kn-identity`; later a module). Its address is a deployment fact (bootstrap), never route data. |
| edge-local route | A route the edge answers itself with a named handler (`root`, `robots`, `not-found`). (review 2026-11-01, finding 6) Health and info are not registry handlers: they are built in (Listeners and trust). |
| credential | The bearer token of a request: an access token (JWT) or a PAT. |
| access token | A JWT that kn-identity issued for API calls: header `typ` `at+jwt` (R5). An ID token is not one. |
| revocation view | The edge's in-memory set of revocation markers, built from a NATS KV watch (spike h §3). |
| response-header profile | A named set of response headers the edge sets (Security headers). |
| edge error | A response the edge writes itself, never an upstream's answer. |

### Request pipeline

For every request on the public listener, in this order. The first step that answers ends the
request. Every answer, edge errors included, gets step 14. (review 2026-11-01, findings 6 and
15) Two kinds of answer skip the pipeline: spec 01's health and info routes, which are built in
ahead of it (Listeners and trust), and (build 2026-11-01, §9 difference 13) the requests Pingora
refuses before any filter runs, which still get the edge's envelope and step 14's headers
(Responses → Edge errors, Pingora's early refusals).

1. **Connection.** PROXY header handling and the connection cap (Listeners and trust). (review
   2026-11-01, findings 1 and 4) HTTP/1.1 framing and the downstream deadlines (Limits).
2. **Request id.** A new UUIDv7. Any client `X-Request-Id` is replaced (spec 08 Q15).
3. **Strip.** Remove every client header the edge owns, and (review 2026-11-01, findings 2 and
   13) the hop-by-hop headers, the headers `Connection` nominates, and every header whose name
   contains `_` (Forwarding → Stripped headers).
4. **Client address.** Resolve the client IP (Listeners and trust).
5. **Method and path hygiene.** `TRACE` answers `405`. (review 2026-11-01, findings 3 and 15) A
   request target that is not origin-form, or a path that fails path hygiene (Matching 6),
   answers `400` `INVALID_PATH`. `CONNECT` never reaches this step: Pingora refuses it before any
   filter, and the edge answers `405` (Edge errors). The header bytes over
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
| kn-edge | `kn-protocol/packages/system-modules/kn-edge.routes.json` | `/robots.txt` (handler `robots`), `/internal/**` (handler `not-found`); (review 2026-11-01, finding 6) `/actuator/**` (handler `not-found`); (finding 20) `/api/**` (handler `not-found`). (spec 11 review 2026-11-01, X20; was also `GET`/`HEAD` `/` (handler `root`)) `/` is the shell's. |
| kn-core | the `routes` section of core's package | `/{slug}/api/**` → `kn-core`, `auth` `required`, permission `API_ACCESS`; `/{slug}/api/admin/**` the same plus tag `admin`; the anonymous tenant view `GET /{slug}/api/tenants` and `GET /{slug}/api/tenants/*` with `auth` `optional` and permission `API_ACCESS`, which applies when a credential is sent (spec 06 R7, R8) |
| kn-identity | `kn-protocol/packages/system-modules/kn-identity.routes.json` | base `issuer`: `/{slug}/**` → `kn-identity`, `auth` `public`, `forwardCredentials` true, CORS `upstream`, profile `identity`; `POST /{slug}/claim-links` → `kn-identity`, `auth` `required`, no permission (spec 09a Topology 4); (spec 11 review 2026-11-01, X20) the mint route also lists `OPTIONS` and has CORS `upstream`, so the shell can call it from the app origin (CORS → Preflights on `upstream` routes) |
| kn-shell | (spec 11 review 2026-11-01, X20) `kn-protocol/packages/system-modules/kn-shell.routes.json` (spec 11 Serving) | base `root`, `GET`/`HEAD`, `auth` `public`, profile `shell`, target `kn-shell`: `shell.root` `/` (tenantless), `shell.assets` `/ui/shell/**` (tenantless), `shell.pages` `/{slug}/**` |
| modules | module manifests (Phase 3) | — |

(review 2026-11-01, finding 6) Spec 01's health and info routes are built into kn-edge, ahead
of the route table, on every listener, before and after readiness (Listeners and trust). The
registry entry `/actuator/**` exists only to reserve the segment and to answer `404` for every
other actuator path. (finding 20) The entry `/api/**` reserves `api` (spec 06 C6 then refuses
it as a slug) and makes a slug-less API call `404` `NOT_FOUND` (C4).

`kn migrate` applies each system package's `routes` like its settings (spec 04 Q5): it
replaces the owner's set in the platform table `edge_route` (X1) and emits one platform event,
`kn.config.edge-routes.changed` (spec 05 C27). `migrate` is the only writer: module routes are not `edge_route` rows. They are
per install, in the edge's tenant document, and target `kn-core` (spec [p4/06](../p4/06-module-routes.md) C8, C12). (review 2026-11-01, finding 9) After it
replaces the owner's set, and in the same transaction, `migrate` runs the table validator
(Validation) on the whole resulting table and bumps the table's `version` (Feed). A refused
table fails the migration and commits nothing, so no edge pod can meet a table it would
refuse.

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
| `target` | `{service}` or `{handler}` | `service`: an upstream name; (review 2026-11-01, finding 9) an enum of the schema (Phase 1: `kn-core`, `kn-identity`, (spec 11 review 2026-11-01, X20) `kn-shell`; closed: module routes target `kn-core`, which calls the module (spec [p4/06](../p4/06-module-routes.md))). `handler`: an edge-local handler, also an enum (`robots`, `not-found`; (spec 11 review 2026-11-01) `root` is gone with `/`). |
| `auth` | `public` \| `optional` \| `required` \| `guest` (spec p2/25) | Credentials. |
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
   issuer's host, so health and `robots.txt` answer on every host. (review 2026-11-01,
   finding 3) `Host` is compared lowercased, without a trailing dot and without the scheme's
   default port. (finding 27) An issuer base with an empty path must have a host that serves
   nothing else: on that host only tenantless `root` routes and kn-identity answer, so no core
   route is reachable there. kn-edge `docs/operations.md` says the same.

   1a. (spec 11 review 2026-11-01, X20; spec 09a C29 and its handoff) **RFC 8414's
   path-inserted metadata URL.** A `GET` or `HEAD` whose path is exactly
   `/.well-known/oauth-authorization-server{issuer path}/{slug}` (on the issuer's host when the
   issuer base has its own origin; on any host when it has a path) is handled as the appended
   form `{issuer base}/{slug}/.well-known/oauth-authorization-server`: base `issuer`, Tenant
   resolution, then kn-identity's `/{slug}/**` route, which receives
   `/{slug}/.well-known/oauth-authorization-server`. Only that exact shape is rewritten; any
   other path under `/.well-known/` follows the rules below (`404` `NOT_FOUND`).
2. **Tenantless routes first.** If the next segment equals the first literal segment of a
   tenantless route of the base, only tenantless routes are matched.
3. **Tenant.** Else, if the next segment matches the slug pattern, it is the slug: Tenant
   resolution runs, and the rest of the path is matched against the base's tenant routes.

   3a. (review 2026-11-01, finding 14) On every base, a first segment after the slug equal to
   `internal` or `actuator` answers `404` `NOT_FOUND`, whatever route would match. So
   kn-identity's `/{slug}/**` never reaches an upstream's internal API or actuator.
4. **Otherwise** `404` `NOT_FOUND`.
5. **Specificity.** Among matching routes, the one with more literal segments wins; then a route
   without `**` over one with it; then a route that lists methods over one that does not.
   Matching never depends on table order. Two routes with the same base, tenant flag, pattern
   and methods are a conflict, and the table is refused.
6. **Path hygiene.** (review 2026-11-01, finding 3; replaces the draft's "Decoding", whose
   rationale was wrong: axum's router matches literals against the raw, percent-encoded path)
   Path hygiene makes every encoding question moot, for upstreams on any stack:
   - A path holding a percent-encoded unreserved character (`ALPHA` `DIGIT` `-` `.` `_` `~`)
     answers `400` `INVALID_PATH`. This subsumes encoded dot segments (`%2e`), and `%61pi` is
     refused rather than read as `api`.
   - So do a raw dot segment (`.` or `..`), an empty segment (`//`; a single trailing `/` is
     not one), `;` (matrix parameters, which Tomcat and Spring drop), a raw `\`, and a raw or
     percent-encoded control character (`%00`–`%1F`, `%7F`).
   - The request target must be origin-form. Absolute-form, authority-form and asterisk-form
     answer `400` `INVALID_PATH`, so an authority in the target can never differ from `Host`.
   - (build 2026-11-01, §9) A raw `"` or `\` anywhere in the target, the query included,
     answers `400` `INVALID_PATH`, so JSON escaping never makes the assertion's `htu` longer
     than the target. A target longer than `edge.request.max-target-bytes` answers `414`
     `URI_TOO_LONG` before any hygiene check (Limits).
   - Literal segments are then compared byte for byte. `%2F` stays inside one segment, so
     `api%2Fadmin` is one segment that equals no literal.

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

- it fails the JSON Schema (an unknown `target.service` or `target.handler` included), or two
  entries share an `id`;
- (edge only) a `target.service` has no address (Bootstrap config), (spec 11 review 2026-11-01, X20)
  except `kn-shell`, whose address is optional: without one, its routes answer `503`
  `SERVICE_UNAVAILABLE`;
- two entries conflict (Matching 5);
- a pattern after a slug starts with `internal` or `actuator` (a service's internal API or its
  actuator would be exposed);
- a `public` route names a `permission`, or a `forwardCredentials` route is not `public`;
- a route has `kind` `ws` (Phase 1);
- a route under `/{slug}/api/<segment>` targets a service other than kn-core, and `<segment>` is
  not listed for that service in kn-protocol's `public-api/api-prefixes.yaml` (spec 08 finding
  22: kn-core reserves exactly those names as collection names, so an unlisted prefix could
  shadow a tenant's collection).

(review 2026-11-01, finding 9) The validator is one function in a shared crate,
`kn-routes` in kn-sdk-rust: the route types generated from `edge-route.v1.json` plus every rule
above except the address check, which needs the edge's bootstrap values. `migrate` runs it on
the whole resulting table inside its transaction (Sources), and the edge runs it on every
fetched table. The address check stays at the edge: an upstream name in the schema's enum with
no address is a deployment fault, and it keeps the edge not ready (startup task 4).

### Feed

- `GET /internal/edge-routes` on core (`KN_INTERNAL_TOKEN`, spec 04 Q6) answers
  `{"version": <int>, "routes": [ … ]}`. `version` grows with every change to `edge_route`.
  (review 2026-11-01, finding 9) It is a counter in the one-row platform table
  `edge_route_version`, bumped in `migrate`'s transaction
  together with the change it counts.
- The edge loads it at startup (a startup task). On every `kn.config.edge-routes.>` delivery
  and on `reloaded` it loads the whole table again. The handler is the only place the route
  table changes (rule 3). A fetched `version` lower than the one held is ignored, so deliveries
  out of order cannot roll back.
- (review 2026-11-01, finding 19) A handler whose fetch fails, or whose table is refused,
  returns the error to the dispatcher (spec 05), which delivers `reloaded` after
  `events.subscribe.retry-ms`. The edge keeps its current table until a reload succeeds. The
  same rule holds for every config handler of the edge (tenants, route policies, principal
  invalidations).
- The swap is atomic (`ArcSwap`, spike i decision 10): a request runs entirely on the table it
  started with.

### Reserved top-level segments (for spec 06 C6)

The edge's top-level segments are the first literal segments of the tenantless `root` routes
(Phase 1: `actuator`, `api` (review 2026-11-01, finding 20), `internal`, `robots.txt`) plus the
first segment of the issuer base's path, if it has one. Core reads the same set from `edge_route` to refuse a slug (spec 06 C6).
(build 2026-11-01, §9) Core reads `KELTA_AUTH_ISSUER_URI` as an optional bootstrap value and reserves the first segment of its path (kn-core#27), so no deployment lists it in `tenancy.reserved-slugs`; this replaces Q7's "core does not know the issuer base". A route-table snapshot test asserts that the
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
| `guest` | Guest admission (spec p2/25 → Edge admission). | As `required`. A bad credential is `401`, never guest. |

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
2. Header `typ` equals `at+jwt` (RFC 9068 §2.1; spec 09a review decision 1). (review
   2026-11-01, finding 10) `application/at+jwt` is the same value, and both are compared
   case-insensitively (RFC 9068 §4). A missing or other `typ` fails. This refuses ID tokens and
   any other token kn-identity signs.
3. Header `alg` equals `RS256`. `none`, `HS*`, `ES*` and `PS*` fail before any key is looked up.

   3a. (review 2026-11-01, finding 10) A header with `crit` fails. `jku`, `jwk`, `x5u` and
   `x5c` are ignored and never used to find a key.
4. Header `kid` names a key of the JWKS cache (Keys). An unknown `kid` triggers one refresh
   (Keys); still unknown fails.
5. The RS256 signature verifies with that key.
6. `iss` equals `{issuer base}/{slug}` for the request's tenant (spec 09a C1). Another tenant's
   token fails here.

   6a. (review 2026-11-01, finding 12; Q12 as amended) `aud` (a string or an array) contains
   `{issuer base}/{slug}/api`, the tenant API's resource identifier (RFC 9068 §3 and §4; spec
   09a as amended, X14). A token kn-identity issued to a client that was not granted the API
   audience fails.
7. `tenant_id` equals the resolved tenant id.
8. `exp` is after now and `nbf` (when present) is not after now, each with
   `edge.jwt.clock-skew-seconds` of skew (`GY:201`). `iat` is required; `iat` more than the
   skew in the future fails.

   8a. (review 2026-11-01, finding 8) `exp` − `iat` is at most 86400 s, the longest access-token
   lifetime spec 09a allows (`accessTokenTtlSeconds` ≤ 86400). A longer-lived token fails, so
   no token the edge admits can outlive its revocation marker (Revocation view).
9. `sub` is a UUID: the user id.
10. `token_type` is not `refresh` (`G/auth/DynamicReactiveJwtDecoder.java:161-171`).
11. `jti` is present and not in the revocation view (Revocation view).

`auth_method` `internal` (spec 09a) becomes the assertion's `amr` `oidc`; a missing or unknown
`auth_method` fails. `auth_method` `service` (spec p4/02 C23) becomes `amr` `service` and is
accepted only for a service principal (`user_type` `SERVICE`); `internal` is refused for one. Amended by spec
[p5/01](../p5/01-delegated-tokens.md) C14: `auth_method` `delegated` becomes `amr` `delegated` with the
assertion claim `act`; the edge also checks `act` and `source`, both principals' status and
`statusChangedAt`, and the source's revocation marker (`j.` or `pid.`), each failure `401`. (review 2026-11-01, finding 12) The draft's "the edge does not check
`aud`" is gone: check 6a makes API access client data in kn-identity (Q12).

**Cost.** RS256 verification with `aws-lc-rs` replaces the ES256 `rust_crypto` cost spike i
measured (300 µs). A criterion bench in kn-edge records verify and sign costs; it is not a gate
(spike i decision 12). There is no verified-token cache.

### Keys

- **Source.** kn-identity's `GET /internal/jwks` on its internal listener, with
  `KN_INTERNAL_TOKEN`, at `KN_IDENTITY_INTERNAL_URL` (or the address `main()` hands over in
  the all-in-one binary). All tenants share the set in Phase 1; the cache is one set. (review
  2026-11-01, X8 settled) Slice 09a's build adds that route, its contract
  (`kn-protocol/openapi/identity/internal.yaml`) and the internal listener on
  `KN_IDENTITY_INTERNAL_PORT` (spec 09a §8 as amended). The edge reads no tenant's public
  `I/oauth2/jwks`: that would route the edge through itself.
- **Usable key.** (review 2026-11-01, finding 10) `kty` `RSA` with a modulus of at least 2048
  bits, `use` absent or `sig`, and `alg` absent or `RS256` (spec 09a Keys). Other keys in the
  set are ignored.
- **Startup.** The first load is a startup task. A set with no usable key fails the task.
- **Refresh.** Every `edge.jwks.refresh-interval-seconds` (default 300). An unknown `kid` starts
  one refresh at most every `edge.jwks.min-refresh-interval-seconds` (default 10); concurrent
  requests wait for the same refresh (single flight), whatever `kid` each asked for.
- **Failure.** A failed or invalid fetch keeps the old set (log, `kn_edge_jwks_refresh_failed_total`).
  Keys are never dropped because a fetch failed. (review 2026-11-01, finding 10) A request
  whose `kid` is unknown answers `503` `SERVICE_UNAVAILABLE` while the last refresh attempt
  failed, whether or not this request triggered it (inside the min-refresh interval no new
  attempt starts), and `401` while the last attempt succeeded. A `503` lets the client retry; a
  `401` would push a browser into a sign-in loop while kn-identity is down (agent guide
  pitfall).
- **Key removal.** (review 2026-11-01, finding 10) A key removed from the set (a compromised
  key) stays trusted until the next successful refresh: at most
  `edge.jwks.refresh-interval-seconds` while fetches succeed, and indefinitely while they fail.
  kn-edge `docs/operations.md` states that latency and the emergency step: restart the edge
  pods, whose first load (a startup task) must then succeed.
- **Rotation (spec 09a Keys).** kn-identity's rule "wait at least the JWKS cache age plus the
  edge's key refresh" means `edge.jwks.refresh-interval-seconds`. The unknown-`kid` refresh makes
  a new key usable at once in practice.
- **Not `ConfigChanged`.** The key set is not configuration in a table: it changes only when
  kn-identity restarts with new keys, and every edge pod refreshes on its own timer. Rule 3 is
  about configuration rows; this is a pull of another service's state, like the JWKS of an
  external issuer.

### PATs (built with the PAT slice in Phase 2, Q1)

(review 2026-11-01, Q1 and finding 21) In Phase 1 a `klt_` token answers `401` `Invalid or
expired token`. Until the PAT slice lands, the Phase 7 per-tenant migration check refuses to
move a tenant with an unrevoked, unexpired PAT, or with a PAT used in the last 90 days: its
integrations would otherwise get `401` on every call. (finding 18) The PAT slice ships with or
after `edge.rate-limiting`, because every well-formed `klt_` guess costs a core call.

1. The token is `klt_` plus 40 characters (`core.identity-data.pats`). Another shape answers
   `401` `Invalid or expired token`. The key is the lowercase hex SHA-256 of the whole token
   (`G/auth/PatAuthenticationFilter.java:327-335`).
2. A `pat.<sha256>` marker in the revocation view answers `401` `Token has been revoked`
   (`:138-148`). This check comes first.
3. The PAT cache (moka) maps the hash to `{tenantId, userId, expiresAt}`, TTL
   `edge.pat.cache-ttl-seconds` (default 300). A miss calls core
   `GET /internal/pats/{sha256}` (§7); concurrent misses for one hash make one call.
   `404` answers `401` `Invalid or expired token` (`:158-172`). A failed or timed-out call
   answers `503`: the edge never admits a PAT it could not check. (review 2026-11-01,
   finding 18) A `404` is cached for `edge.pat.negative-ttl-seconds` (default 30), and the
   cache holds at most `edge.pat.cache-max-entries` entries (default 100000).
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
(`:185-205`), is not ported (C17: a visible change, `503` while core is down).

### Revocation view

- One `RevocationView` (spike h §3; `kn_revocation::RevocationView` in kn-sdk-rust, spec 09b)
  watches the KV bucket `KN_REVOCATIONS` (Q5) with `watch_with_history(">")`. It replays the
  last value of each key, then applies live changes, and recreates the watch from the last
  revision on any error **and on every reconnect** (spike h run 1: without this, markers
  arrived about 9 s late).
- Keys: `j.<jti>` (an access token, written by kn-identity, spec 09b) and `pat.<sha256>` (a
  PAT, written by core with the PAT slice). (review 2026-11-01; spec 09b X12) The draft's
  `user.<tenantId>.<userId>` family is dropped: nobody writes it (a deactivation marks the
  user's live access tokens, spec 09b C12), and a family nobody writes is dead code on the
  authorization path. Value `{"revokedAtMs": <int>, "expiresAtMs": <int>}`, both required. An
  entry expires locally at `expiresAtMs`, or at `revokedAtMs` plus the bucket's `max_age` if
  that is earlier (NATS sends no event on `max_age` expiry, spike h §3).
- **Lifetimes** (review 2026-11-01, finding 8; spec 09b Q16, X12). Each marker has a per-key
  TTL (`Nats-TTL`) of its token's `exp` + 120 s − now, and `expiresAtMs` = `exp` + 120 s. The
  bucket's `max_age` is 86520 s: the longest access-token lifetime (86400 s, JWT check 8a) plus
  the 120 s margin, so the bucket never cuts a marker short. The edge's clock skew stays at most
  60 s (`edge.jwt.clock-skew-seconds` 0–60, X18 of spec 09b), inside the margin, so a marker
  outlives every moment the edge would still accept its token.
- **Declaration** (review 2026-11-01, finding 26). This slice declares `KN_REVOCATIONS` in
  `kn-nats`'s list (spec 05 Streams contract) with spec 09b's parameters: per-key TTL
  (`allow_msg_ttl`, NATS ≥ 2.11), delete markers on expiry, history 1, file storage, replicas 3
  in production, duplicate window 2 min, `max_age` 86520 s. `kn migrate` provisions it. The edge
  never creates it, and startup task 6 waits for it. Spec 09b only writes to it.
- The writers are the outbox relay only: kn-identity's markers (spec 09b, enqueued on the
  shared outbox) and core's PAT markers (PAT slice), spec 05 C21. The edge only reads.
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
  call core. Concurrent misses for one key make one call. (review 2026-11-01, finding 18) It
  holds at most `edge.principal-cache.max-entries` entries (default 100000), and a `404` lives
  `edge.principal-cache.negative-ttl-seconds` (default 30), not the full TTL.
- Invalidation (spec 06 Q4): `kn.inval.principal.<userId>` drops that user's entries;
  `kn.config.profile-system-permissions.changed.<tenantId>` drops the tenant's entries;
  `kn.config.platform-admins.changed` drops everything; a `reloaded` delivery on any of these
  subscriptions drops everything; every NATS reconnect drops everything (spike h §5).
- (milestone p2-b8, 2026-11-05) An invalidation refuses only the bindings it covers. An answer
  fetched before an invalidation that covers its `(tenantId, userId)` is not cached and never
  reaches the route check, whether it came from a call in flight or from the cache; the request
  then fetches at most once more, and a second race answers `503`. An invalidation that does not
  cover the binding leaves it alone. Before this, every drop cancelled every decision in flight:
  a new tenant's bundle drops that tenant once per grant, and an unrelated tenant's request lost
  both attempts and answered `503`. The cache keeps the last 256 invalidations; an answer older
  than the oldest kept counts as covered (a retry, never a stale decision). The PAT cache shares
  this for insertion only: a covered answer is not cached, but a request already holding one
  still uses it; the PAT path has no decision guard. Test map: `cache::tests::invalidation_of_another_key_leaves_a_decision_current`,
  `::invalidation_during_a_fetch_blocks_only_its_own_key`,
  `::an_answer_older_than_the_record_is_refused`, `::clear_covers_every_key_and_forgets_the_record`,
  `principal::tests::another_bindings_invalidation_does_not_cancel_a_decision`.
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
- **Policies** (data; seeded from `kn-protocol/packages/system-modules/kn-edge.route-policies.cedar`):

  ```cedar
  // A route that names a permission needs it.
  permit (principal, action == Action::"route", resource)
  when { if resource has permission then principal.permissions.contains(resource.permission) else true };

  // Portal users never reach admin routes (G/authz/RouteAuthorizationFilter.java:286-292).
  forbid (principal, action == Action::"route", resource)
  when { resource.tags.contains("admin") && principal.userType == "PORTAL" };
  ```

  (review 2026-11-01, finding 29) **Where the set lives.** The platform set is a row of the
  platform table `edge_route_policy` in kn-core (X1), seeded by the core package (its
  `routePolicies` section, whose source file is the one above). `migrate` writes it, validates
  it strictly against the schema in its transaction with the shared validator (`kn-routes`), and
  emits the platform event `kn.config.edge-route-policies.changed`. The edge loads it from
  `GET /internal/edge-route-policies` (`{"version": <int>, "policies": "<cedar text>"}`) at
  startup (startup task 7) and again on every `kn.config.edge-route-policies.>` delivery and on
  `reloaded`, only in that handler (rule 3). It parses and strictly validates every fetched set.
  A set that fails to load, parse or validate keeps the edge not ready on the first load; after
  ready, the edge closes admission (spec p2/14 C5 and → Platform route-policy change: the last set
  is kept for diagnostics only), logs an `error` and counts
  `kn_edge_route_policy_rejected_total`, and the handler returns the error (Feed). Cedar denies
  by default.
- **Evaluation errors.** (review 2026-11-01, finding 7) Cedar skips a policy whose evaluation
  errors, so an erroring `forbid` would let a `permit` through. Entities are built with
  `Entities::from_entities(…, Some(&schema))` and the request with `Request::new(…,
  Some(&schema))`; a construction error answers `403` `FORBIDDEN` `Access denied`. A decision
  whose `diagnostics().errors()` is not empty answers `403` `FORBIDDEN` `Access denied` and
  logs `authz.error` (`security`), whatever the decision says.
- **Refusals.** A deny because of the permit's condition answers `403` `FORBIDDEN`,
  `Insufficient permissions: <permission> required`. A deny by a `forbid` answers `403`
  `FORBIDDEN`, `Access denied`. Both are logged (`security`, `authz.denied`) with the route id.
- **Phase 1 meaning.** Every core API route needs `API_ACCESS` (spec 06 R26, spec 08), the
  platform tenant API included; core then checks the platform-admin grant itself (spec 06).
  This is today's rule: every `/api/` path gets the `API_ACCESS` check
  (`G/authz/RouteAuthorizationFilter.java:173-175`, `:188-195`).
- **Phase 2.** The policy compiler adds each tenant's compiled set (spike b: request slices,
  rebuilt on `ConfigChanged`). The request shape above and the policy feed are the seam; Phase 2
  decides whether route checks move into the tenant set.

## Forwarding

### Assertion (spec 06 Caller identity contract)

- Every forwarded request carries a fresh `Kn-Assertion`: ES256, signed with `aws-lc-rs`;
  header `kid` = the RFC 7638 thumbprint of the signing key's public key; claims `iss`
  `kn-edge`, `aud` = the route's `target.service`, `iat` now, `exp` = `iat` + 30 s, `tid` = the
  resolved tenant id, and `sub` and `amr` when a credential was verified. The schema is spec
  06's `schemas/internal/kn-assertion.v1.json`. `cip` (spec p2/11, C16) carries the resolved client
  address, so a service records and keys on the signed address and never on a client's header.
- **Request binding.** (review 2026-11-01, finding 11) Two more claims: `htm`, the request's
  method, and `htu`, the path and query exactly as forwarded to the service (after the issuer
  base's path is removed, Path). kn-sdk-rust's `kn-service` verifier compares both with the
  request it serves, before the service strips any prefix, and refuses a mismatch with `401`.
  A captured assertion therefore replays only the same request to the same service within its
  30 s. Spec 06's Caller identity contract lists the claims; this is X12 for spec 06.
- 30 s is a protocol constant, not a setting: the verifier refuses more than 60 s and allows
  5 s of skew (spec 06), and the assertion is checked when the request arrives, so a longer
  lifetime buys nothing.
- **The key.** A PEM PKCS#8 P-256 private key, a `Secret<T>`. (review 2026-11-01, finding 11)
  It comes from the file named by `KN_EDGE_ASSERTION_SIGNING_KEY_FILE` (preferred: a mounted
  secret file stays out of `/proc/<pid>/environ` and crash reports) or from
  `KN_EDGE_ASSERTION_SIGNING_KEY`. Exactly one must be set. Neither, both, unreadable, or not
  P-256 refuses to start (exit `78`). Rotation follows spec 06: every service lists the new
  public key in `KN_ASSERTION_PUBLIC_KEYS`, then the edge restarts with the new private key,
  then the old public key is removed. Phase 3 moves the key to a vault credential, as spec
  09a's `JWK_SET` (rule 6: a bootstrap secret only until the vault is reachable).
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
| (review 2026-11-01, finding 13) `X-Original-URL`, `X-Rewrite-URL`, `X-Forwarded-Prefix`, `X-Forwarded-Port`, `X-Forwarded-Server`, `X-HTTP-Method-Override`, `X-HTTP-Method`, `X-Method-Override` | path and method overrides that common non-Rust frameworks act on (Phase 3 modules may use any stack) | — |
| (finding 13) `True-Client-IP`, `X-Client-IP`, `CF-Connecting-IP`, `Fastly-Client-IP`, `X-Cluster-Client-IP` | client-IP headers other stacks believe | — |
| (finding 13) every header whose name contains `_` | the CGI family (WSGI, Rack, PHP) maps `X_User_Id` to the same variable as `X-User-Id`, which would bypass the prefix rules | — |
| (finding 2) the hop-by-hop headers (`Connection`, `Keep-Alive`, `Proxy-Connection`, `TE`, `Trailer`, `Transfer-Encoding`, `Upgrade`) and every header that `Connection` nominates | removed before the edge sets its own; the edge frames the upstream request itself | RFC 9110 §7.6.1 |
| `Authorization`, `Cookie` | removed after the credential step unless the route has `forwardCredentials` | C7 |

Prefix rules cover headers a list would miss. The list is the test's input
(`strip::tests::every_listed_header_is_removed`), and a black-box case sends each one. (review
2026-11-01, finding 2) A `Connection` header that nominates a header the edge sets
(`Kn-Assertion`, `X-Request-Id`, `X-Forwarded-For`, `X-Forwarded-Proto`, `X-Forwarded-Host`,
`traceparent`, `tracestate`) answers `400` `BAD_REQUEST`.

### Upgrades (review 2026-11-01, finding 2)

Every route whose `kind` is not `ws` uses `HttpUpstreamRequestPolicy::deny_upgrades()`. The edge
strips `Upgrade` and never tunnels. A `101` from an upstream on such a route answers `502`
`UPSTREAM_UNAVAILABLE`, and that upstream connection is discarded. `preserve()` is never used.
Pingora's default policy (`H1UpgradePolicy::WebSocketOnly`) would forward `Upgrade: websocket`
on any route and tunnel raw bytes past every edge check once an upstream answered `101`.

### Headers the edge sets

`Kn-Assertion`; `X-Request-Id`; `X-Forwarded-For` = the resolved client address (one value);
`X-Forwarded-Proto` = the public scheme; `X-Forwarded-Host` = the client's `Host`. `Host` is
kept.

- **Public scheme.** (review 2026-11-01, finding 5) The bootstrap value `KN_EDGE_PUBLIC_SCHEME`
  (`http` or `https`). A client's `X-Forwarded-Proto` is believed only when PROXY is `off` and
  the socket peer is in `edge.trusted-proxies`. Behind PROXY the client address is the real
  client, never a proxy, and Traefik adds no header, so the draft's "from a trusted proxy's
  header" would always have forwarded `http`. Services and the CORS same-origin test use this
  scheme. (Spec 09a as reviewed takes the session cookie's `Secure` from the issuer base's
  scheme, not from this header.)
- **Trace context.** (review 2026-11-01, finding 13) When the client is in
  `edge.trusted-proxies`, the edge's span joins the client's `traceparent` and `tracestate`.
  Otherwise the edge starts a new trace and records a client `traceparent` as a span link, not
  a parent, so a client can neither force sampling nor join traces it chose. Upstreams get the
  edge's own `traceparent`.

### Path

The request target is forwarded byte for byte (spike i §2.4: no decode and re-encode). The
slug stays in the path, and each service checks the assertion's `tid` against it: kn-core then
strips `/{slug}` before its router (spec 06; spec 08 Request contract step 2), and kn-identity
routes under it (spec 09a Topology 1). For base `issuer`, the issuer base's path is removed
first (spec 09a Topology 1). A query string is never touched. The assertion's `htu` is this
forwarded target (Assertion).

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
| 400 | `INVALID_PATH` | (review 2026-11-01, finding 3) `The request path is not in canonical form` | pipeline step 5: a target that is not origin-form, or a path that fails path hygiene (Matching 6); (build 2026-11-01, §9) an absolute-form target whose authority differs from `Host`, which Pingora refuses before any filter |
| 400 | `BAD_REQUEST` | (review 2026-11-01, findings 1 and 2) `The request is malformed` | a framing rule (Limits → Framing), (build 2026-11-01, §9) whether the edge's code or the fork checks it; a `Connection` header that nominates an edge header; (§9) a head Pingora cannot parse or validate (a malformed line, several `Host` headers, userinfo in `Host`). The connection is closed after the answer. |
| 401 | `UNAUTHORIZED` | `Missing Authorization header` | `required` route, no header |
| 401 | `UNAUTHORIZED` | `Invalid Authorization header format. Expected 'Bearer <token>'` | other scheme |
| 401 | `UNAUTHORIZED` | `Invalid or expired JWT token` | any access-token check |
| 401 | `UNAUTHORIZED` | `Invalid or expired token` · `Token has been revoked` · `Token has expired` · `Token is not valid for this tenant` | PAT checks |
| 401 | `UNAUTHORIZED` | `User is not active` | principal `404` or not `ACTIVE` |
| 403 | `FORBIDDEN` | `Insufficient permissions: <permission> required` · `Access denied` | route check |
| 403 | `FORBIDDEN` | `Invalid CORS request` | CORS |
| 404 | `TENANT_NOT_FOUND` | `Tenant not found: <slug>` | Tenant resolution |
| 404 | `NOT_FOUND` | `No route for <METHOD> <path>` | Matching 4; the `not-found` handler |
| 405 | `METHOD_NOT_ALLOWED` | `Method <METHOD> is not allowed` | (review 2026-11-01, finding 15) `TRACE`, Matching 7; (build 2026-11-01, §9) `CONNECT`, without `Allow`, and the connection is closed |
| 413 | `PAYLOAD_TOO_LARGE` | `The request body is larger than <n> bytes` | Limits |
| (build 2026-11-01, §9) 414 | `URI_TOO_LONG` | `The request target is longer than <n> bytes` | pipeline step 5: the target passes `edge.request.max-target-bytes` |
| 431 | `REQUEST_HEADERS_TOO_LARGE` | `The request headers are larger than <n> bytes` | pipeline step 5; (build 2026-11-01, §9) a head that passes the fork's 64 KiB cap before it is complete, and the connection is closed |
| 502 | `UPSTREAM_UNAVAILABLE` | `The service is unavailable` | upstream refused or reset before a response; (review 2026-11-01, finding 2) a `101` on a route whose `kind` is not `ws` |
| 503 | `SERVICE_UNAVAILABLE` | `The service is unavailable` | not ready; a key refresh, principal or PAT call failed; (spec 11 review 2026-11-01, X20) a route whose target is `kn-shell` when `KN_SHELL_URL` is unset |
| 504 | `UPSTREAM_TIMEOUT` | `The service did not answer in time` | an upstream timeout |

Every `401` also carries `WWW-Authenticate: Bearer` (RFC 6750 §3), with `error="invalid_token"`
when a token was sent (C6). No edge error names an upstream, a host or an internal address.

(review 2026-11-01, finding 15) **Pingora's own answers.** The adapter overrides Pingora's
`fail_to_proxy` and `error_while_proxy` so that every answer they would write goes through the
edge's renderer: the envelope, the profile headers and `X-Request-Id`, never `Server: Pingora`
or Pingora's placeholder `Date`. (build 2026-11-01, §9 difference 13; replaces "two listed
exceptions") **Pingora's early refusals.** Pingora refuses some requests before any filter
runs: `CONNECT`, and a head it cannot parse or validate or that passes its 64 KiB cap. The
fork's `early_error_response` hook hands each to the edge, which answers with the same
renderer, the `api` profile and `X-Request-Id`, then closes the connection: `CONNECT` is `405`
`METHOD_NOT_ALLOWED`; a head over the cap is `431` `REQUEST_HEADERS_TOO_LARGE`; any other head is
`400`, in the pipeline's order (a framing rule `BAD_REQUEST`, then a target that is not
origin-form `INVALID_PATH`, else `BAD_REQUEST`). So no answer of the edge is Pingora's bare one.
A downstream that stalls or closes before its head is complete gets no answer at all (Limits →
Downstream deadlines).

### Security headers

The edge sets the headers of the route's response-header profile on every response it sends,
its own errors and preflights included. A header in the profile replaces the upstream's; a
header not in the profile passes through from the upstream unchanged. The profiles are the
platform setting `edge.response-headers` (rule 1), validated by a schema: each header name must
be a token, each value a valid field value, and `Set-Cookie`, `Content-Type`, `Content-Length`,
`Transfer-Encoding`, `Location`, `Kn-*` and `Access-Control-*` may not appear.

(spec 11 review 2026-11-01, X20; its X15) **One placeholder.** A value may contain `{issuerOrigin}`,
any number of times; the edge replaces every occurrence with the origin (`scheme://host[:port]`) of
its `KELTA_AUTH_ISSUER_URI` when it loads the setting, so the `shell` CSP can name the issuer origin
without a per-install value. The schema refuses any other `{` or `}` in a value, so a typo never
reaches a browser as a literal. In a same-origin install the placeholder becomes the app origin
itself.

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

Spec p4/02 C6 adds `cacheable`: the `api` headers without `Cache-Control` and `Pragma`, for a
public response that sets its own caching (the module JWKS).

The `api` values are today's (`G/filter/SecurityHeadersFilter.java:40-46`) except the CSP: today's
page CSP on a JSON API is replaced by the OWASP API policy (C13). Slice 11 adds a `shell` profile
with the shell's CSP (`script-src 'self'` and import-map `integrity`, ROADMAP UI §5). (spec 11
review 2026-11-01, X20) Its values are spec 11's (Security headers and CSP): `connect-src 'self'
{issuerOrigin}`, `form-action 'self' {issuerOrigin}`, Trusted Types, `Referrer-Policy: no-referrer`,
`Cross-Origin-Opener-Policy: same-origin`; slice 11's build adds it to the seed. (review 2026-11-01,
Q2 and finding 22) These headers are not external contract: they are seeded defaults, a later change
to them (dropping the obsolete `Pragma` or `X-Frame-Options`, say) is a settings change, and their
test is an untagged Kelta Next case (`acceptance/edge/headers.spec.ts`).

### CORS

For routes with `cors` `edge` (every core route):

- **Allowed origins.** `edge.cors.allowed-origin-patterns`: platform value, replaced by the
  tenant's value when the tenant has one (spec 04 scopes `P N`). (review 2026-11-01,
  finding 16) The tenant scope is writable by a tenant admin on purpose: a tenant names the
  origins of its own apps. A pattern is an origin (`scheme://host[:port]`) and the whole origin
  must match (Spring's `allowedOriginPatterns`, `G/config/SecurityConfig.java:69-78`). Its
  grammar, enforced by the setting's schema: the scheme is literal; `*` may appear only as the
  whole leftmost host label (`https://*.example.com`), matching one or more labels; a port is a
  number or absent. Every other `*` fails the schema, so `https://*`, `*://*`, a lone `*` and
  `https://app.example.com*` are refused. The seeded value is `[]`.
- **`Origin: null`** (review 2026-11-01, finding 16) is never allowed: it answers `403`
  `Invalid CORS request` like any other disallowed origin.
- **Allowed request.** Methods `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS` (`:79`);
  headers `edge.cors.allowed-headers` (seeded with today's list, `:83-87`, (review 2026-11-01,
  finding 16) less `X-Tenant-ID`, `X-Tenant-Slug` and `X-Correlation-ID`, which the edge strips
  or ignores, C2, C12; (amended 2026-12-27) plus every request header the platform's own
  contracts ask a browser client to send on an edge-CORS route: `Accept-Language`,
  `If-None-Match`, `Idempotency-Key`, `Last-Event-ID`, `MCP-Protocol-Version`, `Mcp-Method`,
  `Mcp-Name`. A new header parameter in those contracts joins the seed in the same PR:
  kn-protocol's `scripts/cors-contract.test.mjs` fails otherwise. Left out on purpose: the
  `webhook-*` headers and `Kn-Operation-Plan`, which no browser app sends (a server signs the
  first, `kelta approve` sends the second), and `DPoP`, whose routes are `cors: upstream`);
  `Access-Control-Max-Age` `edge.cors.max-age-seconds` (3600, `:89`);
  exposed headers `edge.cors.exposed-headers` (today's list `:90-92` plus `X-Request-Id`, C14).
- **No credentials header.** (review 2026-11-01, finding 16) The edge never sends
  `Access-Control-Allow-Credentials`. Every edge-CORS route authenticates by `Authorization`
  only (`Cookie` is removed from core routes, C7), so allowing credentials grants nothing. A
  browser client calls cross-origin without `credentials: 'include'` (slice 11).
- **A preflight** from an allowed origin answers `204` with the CORS headers, before any
  credential is read (`G/auth/JwtAuthenticationFilter.java:99-103`). It is never forwarded.
- **A request whose `Origin` is not allowed** answers `403` `Invalid CORS request`, preflight or
  not, as today (Spring's `DefaultCorsProcessor` behind `:94-96`). A request whose `Origin`
  equals its own scheme and host is not cross-origin and is not checked; (review 2026-11-01,
  finding 5) the scheme is the public scheme (Headers the edge sets).
- **Every response** to an allowed origin carries `Access-Control-Allow-Origin` (the origin),
  the exposed headers and `Vary: Origin`, edge errors included (`:53-56`).

Routes with `cors` `upstream` (kn-identity's) pass `OPTIONS` and `Origin` to the upstream and add
no CORS header. kn-identity answers CORS from `identity.cors.allowed-origins` (spec 09a R24).

(spec 11 review 2026-11-01, X20) **Preflights on `upstream` routes.** A CORS preflight (`OPTIONS`
with `Origin` and `Access-Control-Request-Method`) on a `cors` `upstream` route skips the
credential, principal and route-check steps, even on an `auth` `required` route (the mint route),
and is forwarded: a preflight never carries a credential. The upstream answers it. Any other
`OPTIONS` on such a route runs every step.

### Root endpoints

`/robots.txt` answers `200` `text/plain` `User-agent: *\nDisallow: /`
(`G/config/RootEndpointsFilter.java:34-66`). It is a kn-edge registry route (C22). (spec 11 review
2026-11-01, X20; replaces "`GET`/`HEAD` `/` answers `200` `application/json` `{"service", "docs"}`")
`GET`/`HEAD` `/` is the shell's route `shell.root` (spec 11 Q2: the workspace chooser); without
`KN_SHELL_URL` it answers `503` like every shell route. The settings `edge.root.service-name` and
`edge.root.docs-url` are dropped.

## Limits and upstream timeouts (rule 8)

| What | Default | Setting / route field | Answer |
|---|---|---|---|
| Request body | 10 MiB (`GY:46-48`) | `edge.request.max-body-bytes`; route `maxBodyBytes` | `413` at once when `Content-Length` is over; a chunked body is counted and the request ends with `413` when it passes the limit; (review 2026-11-01, finding 1) then both connections close (Framing) |
| (build 2026-11-01, §9) Request target bytes (path and query) | 4096 | `edge.request.max-target-bytes` | `414` `URI_TOO_LONG`: the assertion carries the target as `htu`, and its 8 KiB cap (kn-service) bounds the setting's maximum |
| Request header bytes | 16384 (`GY:52`) | `edge.request.max-header-bytes` | `431`; (review 2026-11-01, finding 4) Pingora's own head cap is patched to the setting's maximum, 65536 (Downstream deadlines); (build 2026-11-01, §9) a head over that cap is `431` too, with the setting's value |
| (review 2026-11-01, finding 4) Request head, total | 10000 ms | `edge.downstream.header-read-timeout-ms` | connection closed, no answer |
| (finding 4) Request body, idle between reads | 30000 ms | `edge.downstream.body-read-idle-timeout-ms` | connection closed; the upstream connection is discarded |
| (finding 4) Response write to the client, idle | 30000 ms | `edge.downstream.write-idle-timeout-ms` | connection closed; the upstream connection is discarded |
| (amendment 2026-12-13) Lingering close after an answer to an unread body | 2000 ms | `edge.downstream.linger-ms` | after the answer (a `413` on the declared length, any refusal before the body) the edge reads and drops what the client still sends, each read bounded by the body-read idle timeout, then closes; a socket closed with unread bytes resets, and the reset can discard the answer before the client reads it (RFC 9112 §9.6). Zero closes at once (`proxy_it::over_limit_declared_body_is_drained_before_the_close`) |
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

- `http` routes have no total-duration cap, so large downloads work. (review 2026-11-01,
  finding 4; Q8 as amended) The upstream read and write timeouts bound a stalled upstream, and
  the downstream deadlines below bound a slow client.
- **Framing** (review 2026-11-01, finding 1). The public listener speaks HTTP/1.1 only (and
  HTTP/1.0 without a body); there is no h2c, so the edge sets no HTTP/2 limit. These answer
  `400` and close the connection: `Content-Length` together with `Transfer-Encoding`; repeated
  or comma-listed `Content-Length` values that differ, or one that is not a decimal number;
  any `Transfer-Encoding` other than a single final `chunked`, and any `Transfer-Encoding` on
  HTTP/1.0; an obs-fold or a bare LF in the head. Where Pingora rewrites the head before a
  filter sees it (it drops `Content-Length` when `Transfer-Encoding` is present,
  `protocols/http/v1/server.rs:399-425`), the check lives in the Pingora fork (Pingora → M1).
  A rule that a library default enforces is still the edge's rule and has the edge's test:
  `proxy_it::smuggling_corpus` (CL.TE, TE.CL, TE.TE obfuscations, duplicate `Content-Length`,
  HTTP/1.0 with `Transfer-Encoding`) asserts, with a raw upstream recorder, that each case
  reaches the upstream as at most one request. It runs on every CI run and must pass before
  any Pingora version bump merges.
- **A body over the limit mid-stream** (review 2026-11-01, finding 1). When a chunked body passes
  the limit after forwarding started, the edge answers `413` if no response has started, then
  closes the downstream connection, and discards the upstream connection: it never returns to
  the pool.
- **Downstream deadlines** (review 2026-11-01, finding 4). The edge is the first HTTP parser
  (A2), so it bounds slow clients itself. Pingora's defaults (a 60 s timeout per read, no write
  timeout) let one header byte every 59 s hold a connection for hours, and let a client that
  stops reading hold its upstream connection for good. So: the whole request head must arrive
  within `edge.downstream.header-read-timeout-ms` (enforced in the M3 `ServerApp` wrapper),
  else the connection is closed without an answer; a body read that waits longer than
  `edge.downstream.body-read-idle-timeout-ms` closes the connection; a response write that makes
  no progress for `edge.downstream.write-idle-timeout-ms` closes the downstream connection and
  discards the upstream one. **Head memory:** the `431` check runs only after Pingora has
  buffered the head, and Pingora's own cap (`MAX_HEADER_SIZE`, 1,048,575 bytes, hardcoded in
  `protocols/http/v1/common.rs`) would let 10,000 connections hold about 10 GiB. The Pingora
  fork sets `MAX_HEADER_SIZE` to 65536, the maximum of `edge.request.max-header-bytes`, so the
  worst case is `edge.downstream.max-connections` × 64 KiB.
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
  `required` (Kubernetes behind Traefik). (review 2026-11-01, finding 1) HTTP/1.1 only (Limits
  → Framing). (finding 5) `KN_EDGE_PUBLIC_SCHEME` must be `https` when PROXY is `required`,
  else the edge refuses to start (exit `78`).
- **Health and info, built in** (review 2026-11-01, finding 6). Spec 01's health and info router
  is part of kn-edge, ahead of the route table, on every listener, before and after readiness.
  So liveness answers `200` while core is down and the route table has never loaded, as spec 01
  R1 requires, and a pod without a health listener (compose, PROXY `off`) is never restarted
  for a dependency outage.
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
  (review 2026-11-01, finding 5) The scheme is never resolved this way: it is
  `KN_EDGE_PUBLIC_SCHEME`, or a client's `X-Forwarded-Proto` only when PROXY is `off` and the
  socket peer is in `edge.trusted-proxies` (Headers the edge sets).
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
4. the route table: fetched, compiled, valid, every upstream addressed ((spec 11 review
   2026-11-01, X20) `kn-shell` is optional);
5. the JWKS cache: at least one usable key;
6. the revocation view: (review 2026-11-01, finding 26) the bucket `KN_REVOCATIONS` exists (this
   slice declares it, `kn migrate` provisions it), and the view is replayed up to the bucket's
   last revision at the time the watch started;
7. the Cedar schema and the platform policy set: (review 2026-11-01, finding 29) fetched from
   core (Route check), parsed and strictly validated;
8. the PROXY settings, when `KN_EDGE_PROXY_PROTOCOL` is `required`: a non-empty sender list.

Readiness answers `200` only when every task has finished (spec 01 R2, C9), and stays `UP`
afterwards (spec 01 R3): a later NATS or core outage does not make the edge unready. Requests on
the public listener before readiness answer `503`, (review 2026-11-01, finding 6) except spec
01's health and info routes, which are built in (Listeners and trust). The edge has no
database. A refused first route table or policy set logs one `error` naming the route ids (or
the policy diagnostics) and the reasons.

**After ready**, a failed reload keeps the current state: a refused route table or policy set,
a failed JWKS refresh or a failed tenant fetch is logged and counted, never applied half.
(review 2026-11-01, finding 19) A config handler whose fetch fails returns the error to the
dispatcher (spec 05), which redelivers `reloaded` after `events.subscribe.retry-ms`; the edge
keeps its current state until a reload succeeds. So a suspended tenant cannot stay routable on
one pod until an unrelated `reloaded`.

**Shutdown** (spec 01 lifecycle): SIGTERM flips readiness to `503`; for the drain delay (5 s)
the listeners still serve and every response carries `Connection: close`; then accepting stops,
in-flight requests finish until the shutdown deadline (30 s), the upstream pool and NATS close,
and the process exits `0` (or `1` when forced). Pingora installs no signal handler of its own:
kn-service's shutdown token drives Pingora's graceful shutdown, and Pingora's grace settings are
set inside the deadline (M6). Phase 1 has no long-lived streams; the slice that adds the first
`sse` route raises the edge's deadline and the pod grace period together (spec 01 Q12; spike i
decision 6).

## Pingora: the fork, patches and the fallback (spike i)

(review 2026-11-01, finding 28) **The fork.** Every Pingora patch lives in one fork,
`kelta-io/pingora`, tagged per patched release (`0.9.0-kn.<n>`). Both workspace roots that link
kn-edge, kn-edge's own workspace and `kn`, declare it under `[patch.crates-io]`, because
`[patch]` applies only in the workspace root. CI in both checks `cargo tree -i pingora-core`
for the fork's source. Each patch gets an upstream PR or issue, and the fork is dropped once
upstream releases every patch. Phase 1 patches: M1's one-line fix, the framing check that
Pingora's head rewrite hides (Limits → Framing), `MAX_HEADER_SIZE` (Limits → Downstream
deadlines), and (build 2026-11-01, §9) the `early_error_response` hook for the requests Pingora
refuses before any filter (Responses → Edge errors). kn-edge `docs/pingora.md` lists each patch,
its upstream link and its test.

| # | Risk (spike i) | Mitigation in this slice |
|---|---|---|
| M1 | tokio 1.54 panics on every accepted connection in `pingora-core` 0.9.0 (§5.1) | (review 2026-11-01, finding 28) The fork carries the one-line fix at `pingora-core` `protocols/l4/stream.rs:549`, and an upstream PR is opened. There is no tokio cap: libraries keep `tokio = "1"`, and `kn` builds with current tokio. The M1 guards run the real server on every CI run, because a compile-only CI misses the panic (decision 15): `smoke::proxies_one_request` in kn-edge, and `kn/tests/edge.rs › a_request_through_the_edge_reaches_core_as_the_user` (C7) in `kn`, which resolves its own lockfile. |
| M2 | WebSocket upgrade race: 0.05–0.45 % of WS connections reset (§5.2) | Phase 1 has no `ws` route, and the route table refuses `kind` `ws`; (review 2026-11-01, finding 2) every other route denies upgrades (Forwarding → Upgrades). The slice that adds the first `ws` route carries the fix in the same fork (after an upgrade, end the loop only on `UpgradedBody(_, true)`, `proxy_h1.rs:331`, `:611`), files the upstream issue, and adds a 2,000-connection burst test with zero resets. |
| M3 | No PROXY protocol on plaintext listeners (§5.3) | Spike i's `ServerApp` wrapper (`ppp`, 288 lines with tests), trust decision before the peek, header timeout (Listeners and trust). |
| M4 | Kubelet probes cannot send PROXY | The health listener (Listeners and trust). |
| M5 | Pingora logs client disconnects at ERROR (§5.4) | `suppress_error_log` for downstream-closed errors; they are counted in `kn_edge_downstream_closed_total` instead (decision 17). |
| M6 | Fixed shutdown timing: default 300 s grace, 5 s `CLOSE_TIMEOUT` (§5.5) | Pingora's `grace_period_seconds` = the drain delay and `graceful_shutdown_timeout_seconds` = the deadline minus the drain delay. No fd-transfer upgrade: Kubernetes replaces the edge with a rolling update (decision 5). |
| M7 | h2 upstream needs `Host` before `set_raw_path`; no RFC 8441 (§5.6) | `Host` is set before the path is rewritten; `ws` routes always use h1 upstream. |
| M8 | About 58 KiB per long-lived connection; glibc keeps freed pages (§4) | The connection cap. (review 2026-11-01, finding 30) The allocator is not M8's mitigation: glibc does not apply to the static musl image, and Phase 1 has no long-lived connections. It is a decision of each binary (Q13). |
| M9 | CPU grows with threads (§4) | `KN_EDGE_THREADS` (default: the CPUs the cgroup allows). |
| M10 | Pre-1.0 API churn (§5.8) | Pingora is an adapter only. Everything else (tenant resolution, matching, credentials, principal, Cedar, assertion, stripping, headers, CORS, errors) lives in `kn-edge-core`, a crate with no Pingora type in its API, tested without a socket. |

**Fallback trigger (axum + hyper, spike i §6, 1–2 weeks).** Switch the adapter when any of
these holds: the M2 burst test still shows resets with the patch, and the first `ws` route is
due; a Pingora release needed for a security fix breaks the smoke test and no pin or patch
restores it within one sprint; or Pingora cannot run under kn-service's shutdown token (M6).
(review 2026-11-01, finding 28) Also: a Pingora security advisory has no fixed release and the
fork cannot carry a fix within 14 days; or a tokio advisory is fixed only in a tokio release
that Pingora cannot run on, and the fork cannot restore it within 14 days. The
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
| ~~`edge.root.service-name`~~ | (spec 11 review 2026-11-01, X20) dropped: `/` is the shell's | — | — | 04 (drop) |
| ~~`edge.root.docs-url`~~ | (spec 11 review 2026-11-01, X20) dropped | — | — | 04 (drop) |
| `edge.principal-cache.ttl-seconds` | integer 1–3600 | 300 | P | 06 (spec 04 names it `edge.identity-cache.ttl-seconds`, X4) |
| `edge.principal-cache.max-entries` | (review 2026-11-01, finding 18) integer 1000–10000000 | 100000 | P | new |
| `edge.principal-cache.negative-ttl-seconds` | (finding 18) integer 1–3600 | 30 | P | new |
| `edge.jwt.clock-skew-seconds` | integer (review 2026-11-01; spec 09b X18) 0–60: inside the revocation markers' 120 s margin | 30 | P | 04 |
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
| `edge.downstream.header-read-timeout-ms` | (review 2026-11-01, finding 4) integer 1000–60000 | 10000 | P | new |
| `edge.downstream.body-read-idle-timeout-ms` | (finding 4) integer 1000–600000 | 30000 | P | new |
| `edge.downstream.write-idle-timeout-ms` | (finding 4) integer 1000–600000 | 30000 | P | new |
| `edge.downstream.linger-ms` | (amendment 2026-12-13) integer 0–60000 | 2000 | P | new |
| `edge.downstream.max-connections` | integer 100–1000000 | 10000 | P | new |
| `edge.request.max-body-bytes` | integer 1024–1073741824; (review 2026-11-01, finding 17) protected | 10485760 | P T N | 04 |
| `edge.request.max-target-bytes` | (build 2026-11-01, §9) integer 1024–4096 | 4096 | P | new |
| `edge.request.max-header-bytes` | integer 1024–(review 2026-11-01, finding 4) 65536 | 16384 | P | 04 |
| `edge.cors.allowed-origin-patterns` | array of origin patterns; (review 2026-11-01, finding 16) the grammar of CORS → Allowed origins | `[]` | P N | 04 |
| `edge.cors.allowed-headers` | array of header names | today's list (`G/config/SecurityConfig.java:83-87`) (review 2026-11-01, finding 16) less `X-Tenant-ID`, `X-Tenant-Slug`, `X-Correlation-ID`; (amended 2026-12-27) plus `Accept-Language`, `If-None-Match`, `Idempotency-Key`, `Last-Event-ID`, `MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name` (CORS → Allowed request) | P | new |
| `edge.cors.exposed-headers` | array of header names | `X-RateLimit-Limit`, `X-RateLimit-Remaining`, `X-RateLimit-Reset`, `Retry-After`, `ETag`, `X-Request-Id` | P | new |
| `edge.cors.max-age-seconds` | integer 0–86400 | 3600 | P | new |
| `edge.response-headers` | object: profile → header → value (schema above) | `api` and `identity` (Security headers) | P | new |
| `edge.pat.cache-ttl-seconds` | integer 1–3600 | 300 | P | new (PAT slice) |
| `edge.pat.negative-ttl-seconds` | (review 2026-11-01, finding 18) integer 1–3600 | 30 | P | new (PAT slice) |
| `edge.pat.cache-max-entries` | (finding 18) integer 1000–10000000 | 100000 | P | new (PAT slice) |
| `edge.pat.last-used-window-seconds` | integer 10–86400 | 300 | P | 04 (P2) |
| `edge.pat.last-used-max-tokens` | integer 1–100000 | 10000 | P | 04 (P2) |

Spec 04 rows this slice drops (C3, C17, C25): `edge.tenant-slug.enabled`,
`edge.tenant-slug.require-prefix`, `edge.upstream.acquire-timeout-ms`, `edge.pat.grace-seconds`,
`edge.pat.grace-cache-max-entries`.

A settings change reaches the edge through kn-settings (spec 04). Timeouts and limits apply to
requests that start after the change; a listener-level value (`max-connections`, keep-alive,
PROXY senders, the downstream deadlines) applies to connections accepted after it.

(review 2026-11-01, finding 17) `edge.request.max-body-bytes` is `protected` (spec 04): a tenant
value needs the platform-admin grant, because core buffers JSON bodies on shared pods and a
tenant admin must not raise a shared resource limit. Core's own body limit follows the same
setting (X13), so the edge's `413` is the one clients see.

## Bootstrap config (spec 01's `kn-config` schema)

(build 2026-11-01, §9) Read by kn-edge (`bootstrap::split_vars`), not by kn-sdk-rust's `kn-config`
`SCHEMA`; the variables and rules are as below.

| Variable | Required | Rule |
|---|---|---|
| `SERVER_PORT` | no, `8080` | the public listener (spec 01) |
| `KN_EDGE_HEALTH_PORT` | no | a health-only listener without PROXY (spec 01 Q9) |
| `KN_EDGE_PROXY_PROTOCOL` | no, `off` | `off` or `required` |
| `KN_EDGE_PUBLIC_SCHEME` | (review 2026-11-01, finding 5) no, `http` | `http` or `https`; must be `https` when `KN_EDGE_PROXY_PROTOCOL` is `required`. Sets `X-Forwarded-Proto` and the CORS same-origin scheme. |
| `KN_EDGE_THREADS` | no | integer 1–256; default the CPUs the cgroup allows |
| `KN_EDGE_UPSTREAM_POOL_MAX` | no, `2000` | spec 04 |
| `KN_EDGE_ASSERTION_SIGNING_KEY_FILE` | (review 2026-11-01, finding 11) one of the two, the file preferred | a path to a file holding the PEM PKCS#8 P-256 private key. Secret. |
| `KN_EDGE_ASSERTION_SIGNING_KEY` | one of the two | the PEM itself. Secret. Both set refuses to start. |
| `KN_CORE_URL` | yes in split | core's address: its routes and its internal API (spec 04) |
| `KN_IDENTITY_URL` | yes in split | kn-identity's public listener |
| `KN_IDENTITY_INTERNAL_URL` | yes in split | kn-identity's internal listener (`GET /internal/jwks`; (review 2026-11-01, X8) spec 09a's `KN_IDENTITY_INTERNAL_PORT`) |
| `KN_SHELL_URL` | (spec 11 review 2026-11-01, X20) no, in both topologies | the shell's static server (spec 11). The shell never runs in the `kn` process, so `kn serve` reads it too. Unset: the routes that target `kn-shell` answer `503` `SERVICE_UNAVAILABLE` and the edge is ready without it, so an API-only stack runs without the shell. |
| `KELTA_AUTH_ISSUER_URI` | yes | the issuer base, same value and rules as kn-identity's (spec 09a) |
| `KN_INTERNAL_TOKEN` | yes | the internal secret (spec 04 Q6). Secret. |
| `NATS_URL`, `NATS_CREDS_FILE` | as spec 05 | — |

In `kn serve` (all-in-one), `main()` hands the in-process services' loopback addresses to the edge
(spec 01 Q10), and `KN_CORE_URL`, `KN_IDENTITY_URL`, `KN_IDENTITY_INTERNAL_URL` are not read. The
upstream names of the route registry (`kn-core`, `kn-identity`) map to these addresses in `main()`;
(review 2026-11-01, finding 9) a route naming any other service fails the schema's enum, and a
listed name without an address keeps the edge not ready (Validation). (spec 11 review 2026-11-01,
X20) `kn-shell` maps to `KN_SHELL_URL` in both topologies and is the one optional upstream.

## Internal calls

| From → to | Call | For | Timeout |
|---|---|---|---|
| kn-edge → core | `GET /internal/settings/layers?prefix=edge.` | settings (spec 04) | kn-settings client |
| kn-edge → core | `GET /internal/tenants`, `GET /internal/tenants/{id}` | tenant registry (spec 06) | `edge.internal-call.timeout-ms` |
| kn-edge → core | `GET /internal/edge-routes` | route table (X1) | same |
| kn-edge → core | (review 2026-11-01, finding 29) `GET /internal/edge-route-policies` | the platform Cedar policy set (X1) | same |
| kn-edge → core | `GET /internal/principals/{tenantId}/{userId}` | principal (spec 06) | same |
| kn-edge → core | `GET /internal/pats/{sha256}`, `POST /internal/pats/last-used` | PATs (PAT slice) | same |
| kn-edge → kn-identity | `GET /internal/jwks` | access-token keys (spec 09a) | same |

Every call sends `KN_INTERNAL_TOKEN`. NATS subscriptions: `kn.config.tenants.>`,
`kn.config.edge-routes.>`, `kn.config.edge-route-policies.>` (review 2026-11-01, finding 29),
`kn.config.profile-system-permissions.>`,
`kn.config.platform-admins.>` (stream `KN_CONFIG`); `kn.inval.principal.>` (stream `KN_INVAL`);
the KV watch on `KN_REVOCATIONS`.

## Observability

- One span per request (route id, status, tenant id, upstream, duration); no tenant slug or user
  id as a metric label.
- `security` log events: `auth.refused` (reason, route id, tenant id), `authz.denied` (route id,
  permission), (review 2026-11-01, finding 7) `authz.error` (route id, the diagnostics),
  `cors.refused`, `proxy.refused` (peer), (findings 1, 2 and 4) `request.refused` (framing,
  upgrade, `Connection` nomination, a downstream deadline; peer). They replace today's audit
  filter (`G/filter/SecurityAuditFilter.java`).
- Metrics: `kn_edge_requests_total{route,status}`, `kn_edge_auth_refused_total{reason}`,
  `kn_edge_route_table_rejected_total`, (review 2026-11-01, finding 29)
  `kn_edge_route_policy_rejected_total`, `kn_edge_jwks_refresh_failed_total`,
  `kn_edge_downstream_closed_total`, (finding 4) `kn_edge_downstream_timeout_total{kind}`,
  `kn_edge_revocation_markers`, cache hit and miss counters.
- No request or response body is recorded (C27).

## What other slices get from this one

- **Slice 06 / kn-core:**
  - The `routes` section of core's package and the platform table `edge_route` with
    `GET /internal/edge-routes` and the platform event `kn.config.edge-routes.changed` (X1). This
    slice builds them in kn-core.
  - (review 2026-11-01, finding 9) `migrate` runs `kn-routes`' table validator on the whole
    resulting table in its transaction and bumps `edge_route_version` there; a refused table
    fails the migration.
  - (review 2026-11-01, finding 29) The platform table `edge_route_policy`, seeded by the core
    package's `routePolicies` section and validated in `migrate`, with
    `GET /internal/edge-route-policies` and the platform event
    `kn.config.edge-route-policies.changed`. This slice builds them in kn-core.
  - The reserved segment set (Route registry contract) for spec 06 C6, now with `api` (review
    2026-11-01, finding 20); Q7 for the issuer path.
  - Every forwarded path keeps `/{slug}` (C24). kn-core verifies the assertion, checks `tid`
    against the slug and strips it before its router (spec 08 Request contract step 2), so
    `meta.path` is `/api/…`, as in the edge's errors.
  - (review 2026-11-01, finding 11; X12) kn-sdk-rust's `kn-service` verifier checks the
    assertion's `htm` and `htu` against the request it serves.
  - (review 2026-11-01, finding 26) The `KN_REVOCATIONS` declaration in `kn-nats`'s list, which
    `kn migrate` provisions (Revocation view).
- **Slice 08:** every `/api/**` path reaches core unless a more specific route claims it; the
  edge sets `X-Request-Id` (UUIDv7) and overwrites the client's; `API_ACCESS` at the edge.
  (review 2026-11-01, finding 17; X13) Core's body limit (axum `DefaultBodyLimit`) follows
  `edge.request.max-body-bytes`, so the edge's `413` is the one clients see.
- **Slice 09a / kn-identity:** its two routes as data (`kn-identity.routes.json`); the bearer
  header rules R5; `Authorization` and `Cookie` forwarded on its routes; CORS and CSP left to it;
  the issuer path removed before forwarding; assumption A1. (review 2026-11-01) Also: X8
  settled (09a's build adds `GET /internal/jwks` and the internal listener
  `KN_IDENTITY_INTERNAL_PORT`); the access token's `aud` is the tenant API's resource
  identifier and it carries `client_id` (finding 12, X14); `accessTokenTtlSeconds` stays at
  most 86400, which JWT check 8a enforces (finding 8, X15); the stale reserved-segment sentence
  is corrected (finding 20, X16).
- **Slice 09b:** (review 2026-11-01; spec 09b X12 and X18) the revocation view reads
  `KN_REVOCATIONS` key `j.<jti>` with value `{revokedAtMs, expiresAtMs}`, per-key TTLs under a
  bucket `max_age` of 86520 s; no `user.…` family; clock skew at most 60 s. (finding 26) This
  slice declares the bucket; 09b only writes to it, through the outbox. Access tokens that 09b's
  refresh issues follow the same rules as 09a's (`typ`, `aud`, `client_id`, lifetime at most
  86400 s).
- **The PAT slice:** the edge's PAT path is specified (Credentials → PATs). It adds
  `GET /internal/pats/{sha256}`, `POST /internal/pats/last-used`, and the `pat.<sha256>`
  markers written through core's outbox, each with an `expiresAtMs` (spec 09b X12). (review
  2026-11-01, findings 18 and 21) It ships with or after `edge.rate-limiting`; until it lands,
  the Phase 7 migration refuses a tenant with live PATs.
- **Slice 11 (shell):**
  - The tenant comes only from the URL's `/{slug}`; no header selects a tenant.
  - Before sign-in the shell may call only `public` or `optional` routes (the anonymous tenant
    view, kn-identity's discovery). An authenticated call during bootstrap answers `401` and
    must not trigger sign-in in a loop (agent guide pitfall).
  - (review 2026-11-01, finding 25) The bootstrap call to the tenant view sends no
    `Authorization`: an `optional` route answers `401` to a stale token, never the anonymous
    view. The signed-in view is fetched only after a token is known to be fresh.
  - (review 2026-11-01, finding 16) API calls cross-origin go without `credentials: 'include'`:
    the edge sends no `Access-Control-Allow-Credentials`, and the bearer token is the only
    credential.
  - An unknown or suspended slug answers `404` `TENANT_NOT_FOUND`, never `401`.
  - A `503` from the edge means retry, not sign in again.
  - `X-Request-Id` and `ETag` are readable cross-origin; `If-Match` may be sent.
  - (spec 11 review 2026-11-01, its X3; replaces "The shell's own origin goes into
    `edge.cors.allowed-origin-patterns`") Not needed: the shell calls the API on its own
    origin, so `edge.cors.allowed-origin-patterns` stays `[]`. With the issuer on its own
    origin, the app origin goes into `identity.cors.allowed-origins` (spec 09a).
  - Serving the shell: (spec 11 review 2026-11-01, X20) the edge serves it. Slice 11 declares
    `kn-shell.routes.json` (Sources) with the `shell` response-header profile, whose values may
    use `{issuerOrigin}` (Security headers); the upstream `kn-shell` is optional
    (`KN_SHELL_URL`); `GET /` is the shell's.
- **Phase 2:** rate limits, IP allowlist, realtime (the first `ws` route: M2), guest access and
  tenant-compiled Cedar sets plug into pipeline steps 4, 10 and 12.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | The tenant comes from the first path segment, `/{slug}/…`, matching `^[a-z][a-z0-9-]{1,61}[a-z0-9]$`. A request under a known, routable slug reaches that tenant. | `G/filter/TenantSlugExtractionFilter.java:48`, `:113-141`; spec 06 R2; `KA/api/tests/harness` tenant-isolation scenarios |
| R2 | A credential is valid only for the tenant of the URL: another tenant's access token or PAT answers `401`. | `G/auth/JwtAuthenticationFilter.java:158-170`; `G/auth/PatAuthenticationFilter.java:242-251`; `KA/api/tests/errors/auth.spec.ts` "another tenant's access token answers 401" |
| R3 | No `Authorization` header on an authenticated route answers `401` `UNAUTHORIZED` `Missing Authorization header` with `meta.path` the path after the slug. | `G/auth/JwtAuthenticationFilter.java:117-118`, `:252-275`; `KA/api/tests/errors/auth.spec.ts` |
| R4 | A scheme other than `Bearer` answers `401` `Invalid Authorization header format. Expected 'Bearer <token>'`. | `G/auth/JwtAuthenticationFilter.java:121-125` |
| R5 | An access token passes only with a signature by a published key, an accepted issuer, `exp`/`nbf` within 30 s of skew, and not a refresh token. (spec 09a review decision 1) The header must say `typ` `at+jwt` and `alg` `RS256` with a known `kid`; an ID token, a missing `typ`, `alg` `none` or `HS256`, or an unknown `kid` answers `401`. (review 2026-11-01, findings 8, 10 and 12) `typ` may also be `application/at+jwt`, in any case; a `crit` header fails; `aud` must name the tenant API; `exp` − `iat` is at most 86400 s; the skew is at most 60 s. | `G/auth/DynamicReactiveJwtDecoder.java:104-115`, `:161-171`; `GY:201`; RFC 9068 §2.1, §3, §4 |
| R6 | A PAT is a `klt_` bearer token, looked up by its SHA-256. Revocation is checked first. Unknown, revoked, expired and other-tenant PATs answer `401` with today's details. | `G/auth/PatAuthenticationFilter.java:131`, `:138-148`, `:158-172`, `:216-229`, `:242-251`, `:327-335` |
| R7 | A PAT's `lastUsedAt` is stamped at most once per window. | `G/auth/PatAuthenticationFilter.java:285-299`; `GY:135-136` |
| R8 | A signed-in caller without `API_ACCESS` gets `403` `FORBIDDEN` on every core API route. | `G/authz/RouteAuthorizationFilter.java:173-175`, `:188-195`; `G/service/RouteConfigService.java:185`, `:283-286`; spec 06 R26 |
| R9 | A portal user gets `403` on `/api/admin/**`. | `G/authz/RouteAuthorizationFilter.java:286-292` |
| R10 | Client-supplied identity, tenant, client-IP and geo headers are removed before anything reads them. | `G/filter/IdentityHeaderStripFilter.java:39-56`, `:73` |
| R11 | `X-Forwarded-For` is believed only from a trusted proxy, walked right to left; otherwise the peer is the client. | `G/geo/ClientIpResolver.java:26-36` |
| R12 | API responses carry `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Strict-Transport-Security: max-age=31536000; includeSubDomains`, `Referrer-Policy: strict-origin-when-cross-origin`, `Permissions-Policy: camera=(), microphone=(), geolocation=()`, `Cache-Control: no-store`, `Pragma: no-cache`. (review 2026-11-01, Q2 and finding 22) Kept as seeded defaults, not as external contract; today's gateway sends them on proxied responses, not on the errors it short-circuits. | `G/filter/SecurityHeadersFilter.java:40-46` |
| R13 | CORS: a list of origin patterns, today's methods and allowed headers, `ETag` and the rate-limit headers exposed, max age 3600 s; a disallowed origin answers `403`; error responses carry CORS headers. (review 2026-11-01, finding 16) Not kept: "credentials allowed" (C14). | `G/config/SecurityConfig.java:47-97` |
| R14 | A CORS preflight is answered without a credential. | `G/auth/JwtAuthenticationFilter.java:99-103`; `G/config/SecurityConfig.java:128` |
| R15 | `GET /` answers `{"service","docs"}` JSON; `GET /robots.txt` answers `User-agent: *` / `Disallow: /`. (spec 11 review 2026-11-01, X20) Only `robots.txt` is kept: `GET /` is the shell's workspace chooser (spec 11 Q2), or `503` without a shell. | `G/config/RootEndpointsFilter.java:34-66`; `GY:89-91` |
| R16 | A request body over 10 MiB answers `413`. | `GY:46-48` |
| R17 | Upstream connect timeout 5 s, response timeout 120 s, idle pooled connections closed after 30 s, up to 2000 pooled connections. | `GY:50-56` |
| R18 | Health and info are public on the edge; other actuator paths are not. (review 2026-11-01, finding 6) Liveness answers whatever the route table, readiness or core's state. | `G/config/SecurityConfig.java:130-131`; spec 01 R1, R7, R9 |
| R19 | A public route under an unknown tenant answers `404`. | `G/authz/RouteAuthorizationFilter.java:131-143` |
| R20 | Readiness includes the route load. | `GY:255-256`; spec 01 R2 |
| R21 | An encoded segment cannot slip past a prefix rule. (review 2026-11-01, finding 3) Kept by refusing every ambiguous form (an encoded unreserved character, a dot or empty segment, `;`, `\`, a control character, a target that is not origin-form) and comparing literal segments byte for byte (Matching 6), not by decoding: today's gateway decodes, Kelta Next refuses. | `G/authz/RouteAuthorizationFilter.java:306-309` |
| R22 | A principal that is missing or not `ACTIVE` is refused with `401`. | spec 06 R17; `G/auth/RevokedUserFilter.java` |
| R23 | Security refusals (`401`, `403`) are logged as structured security events. | `G/filter/SecurityAuditFilter.java` |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | **Routes are registry data** declared by each package, stored in core (`edge_route`), loaded by the edge, and replaced on `kn.config.edge-routes.changed` (rule 3). No `STATIC_ROUTES` (59 + 2 hand-kept entries, `G/service/RouteConfigService.java:182-269`), no route per collection, no `/internal/bootstrap` poll. | no | Rule 7. Inventory `edge.routing`: a hand-kept list left real controllers unreachable. |
| C2 | **The URL is the only tenant source.** `X-Tenant-ID` and `X-Tenant-Slug` select nothing and are stripped. Today a request without a slug can name its tenant by header (`G/filter/TenantResolutionFilter.java:21-38`). | yes: a client that sends only the header gets `404` | One tenant source (spec 09a C2 makes the same choice); tenant resolution by slug is the contract item. Callers that rely on the header move to the slug at migration. |
| C3 | **Unknown or non-routable slug: always `404` `TENANT_NOT_FOUND`**, before any credential is read. Today, with `require-prefix` off (production and the acceptance stack), an authenticated request answers `401` `Tenant context required for authentication` and a public one `404` `NOT_FOUND` (`G/filter/TenantSlugExtractionFilter.java:159-167`; `G/auth/JwtAuthenticationFilter.java:137-142`; `KA/api/tests/errors/not-found.spec.ts`). `edge.tenant-slug.enabled` and `edge.tenant-slug.require-prefix` are dropped. | yes | Spec 06 R6. A `401` makes a browser sign in again for a tenant that does not exist. |
| C4 | **A first segment that is neither an edge segment nor a slug answers `404` `NOT_FOUND`.** Today such a request passes through without a tenant (`G/filter/TenantSlugExtractionFilter.java:113-128`). (review 2026-11-01, finding 20) A slug-less `/api/…` is `NOT_FOUND` too, not `TENANT_NOT_FOUND`: kn-edge's tenantless `/api/**` route (handler `not-found`) claims it, and `api` is a reserved segment. | yes (slug-less API calls) | Every API route is a tenant route. |
| C5 | **One error envelope** for every edge error: spec 08's shape with `title` = reason phrase and `meta {requestId, path}`. Today: the envelope for most `401`s, an empty body for a malformed bearer token, `{"error": {…}}` for PAT refusals, no `title` on `403`, `title` `Tenant Not Found` (`G/auth/PatAuthenticationFilter.java:301-325`; `G/authz/RouteAuthorizationFilter.java:611-637`; `KA/api/tests/errors/auth.spec.ts`). | yes | One shape for clients to parse; spec 08 C5. |
| C6 | **`WWW-Authenticate: Bearer`** on every `401`, with `error="invalid_token"` when a token was sent. | yes (a header) | RFC 6750 §3. |
| C7 | **The assertion replaces identity headers** (spec 06 C22). The edge no longer stamps `X-User-*`, `X-Forwarded-User`, `X-Forwarded-Groups`, `X-Cerbos-Scope` (`G/filter/HeaderTransformationFilter.java:46-53`, `G/authz/RouteAuthorizationFilter.java:470-481`), and forwards `Authorization` and `Cookie` only to routes with `forwardCredentials` (kn-identity). Today the bearer token reaches every upstream (`HeaderTransformationFilter.java:22`). (spec 09a review decision 2) A kn-edge test proves the real signer's assertion passes kn-core's verifier. | no | A service that never sees a token cannot leak or replay it. |
| C8 | **Access tokens only.** `typ` `at+jwt` and `alg` `RS256` are required; an ID token, or any JWT without that `typ`, answers `401`. Today any JWT signed by the issuer authenticates except a refresh token (`G/auth/DynamicReactiveJwtDecoder.java:161-171`). | yes, for a client that sent an ID token. (review 2026-11-01, finding 24) Also yes: every access token from today's kelta-auth has no `typ`, so every session of a migrated tenant signs in again once (access tokens live at most 1 h); the migration runbook (ROADMAP Phase 7) says so. | Spec 09a review decision 1; RFC 9068. |
| C9 | **Issuer per tenant**: `iss` must equal `{issuer base}/{slug}`. Today the primary issuer or a custom-domain issuer (`G/auth/DynamicReactiveJwtDecoder.java:132-139`). | yes (with spec 09a C1). (review 2026-11-01, finding 24) Every session of a migrated tenant signs in again once, as for C8. | Spec 09a C1. |
| C10 | **The principal comes from core by user id**, cached with spec 06's invalidations. Today the gateway resolves the user by email (`G/auth/UserIdentityResolutionFilter.java`) and checks a Redis revocation marker that fails open (`G/auth/RevokedUserFilter.java`); `CALLER_UNRESOLVED` is gone. | yes: `CALLER_UNRESOLVED` | Spec 06 C16; spike h §1 row 10. |
| C11 | **In-process Cedar route check** from data. The 403 detail is `Insufficient permissions: <permission> required`; today `API access not permitted` (`G/authz/RouteAuthorizationFilter.java:188-195`). Cerbos is removed. | yes: the detail | Spike b; the portal rule becomes a policy, not code. |
| C12 | **One request id**: the edge sets `X-Request-Id` (UUIDv7), overwrites the client's, returns it on every response, and exposes it through CORS. Today `X-Correlation-ID` or a fresh UUID per error (`G/error/ResponseHelpers.java:40-49`). | yes | Spec 08 C4, Q15. |
| C13 | **Security headers and CSP are setting data** (`edge.response-headers` profiles), set on every edge response, its errors included. The `api` CSP becomes `default-src 'none'; frame-ancestors 'none'`. Today one fixed set with a page CSP on JSON responses, missing on responses an earlier filter wrote (the filter runs after the chain, `G/filter/SecurityHeadersFilter.java:36`). | yes: the CSP value; headers on errors | Rule 1; the OWASP REST policy for JSON; inventory `edge.security-headers`. |
| C14 | **CORS from settings**, per platform and tenant; `X-Request-Id` exposed; a lone `*` refused by the schema (today it only warns, `G/config/SecurityConfig.java:73-76`). Required environment variable `CORS_ALLOWED_ORIGIN_PATTERN` replaced by a setting seeded `[]`. (review 2026-11-01, finding 16) `*` only as the whole leftmost host label; `Origin: null` refused; no `Access-Control-Allow-Credentials` (today `true`, `:60-76`); `X-Tenant-ID`, `X-Tenant-Slug` and `X-Correlation-ID` no longer allowed request headers. | yes: the exposed header; (finding 16) a browser call made with `credentials: 'include'` fails CORS; a pattern with a partial `*` is refused | Spec 04; rule 1; (finding 16) bearer-only routes, so credentials grant nothing. |
| C15 | **Body limit per route and per tenant, `413` with the envelope.** Today a fixed 10 MB filter with an empty body. (review 2026-11-01, finding 17) A tenant value needs the platform-admin grant (`protected`), and core's own limit follows the setting (X13). | yes: the body | Spec 04 row `edge.request.max-body-bytes`. |
| C16 | **Per-route timeouts** with kind defaults, a write timeout, `502` `UPSTREAM_UNAVAILABLE` and `504` `UPSTREAM_TIMEOUT`. Today one client config and `GlobalErrorHandler` codes. | yes: codes | Rule 8; spike i decision 9. |
| C17 | **PATs: no grace cache**; a positive cache plus the revocation view; last-used stamps batched. Today a grace cache serves a PAT while the worker is down (`G/auth/PatAuthenticationFilter.java:185-205`), a Redis marker, one call per token per window. | (review 2026-11-01, finding 21) yes: `503` while core is down, where today's grace cache kept the PAT working | Core is the upstream of every PAT-authenticated route, so serving the PAT while core is down helps nothing; spike h decisions 6 and 16. |
| C18 | **Access-token revocation at the edge** through the KV watch (`j.<jti>`; (review 2026-11-01, spec 09b X12) no `user.…` family: a deactivation marks each live access token). Today user markers in Redis fail open (`spike h` §1 row 10) and no single access token can be revoked. | yes, once 09b writes markers | Spike h §3; spec 09a C13; spec 09b C10. |
| C19 | **Readiness waits for every load** and never turns ready on a failed one. Today the gateway becomes ready when its route fetch failed (`G/config/RouteInitializer.java:113-133`). | yes | Spec 01 C9; agent guide pitfall. |
| C20 | **PROXY protocol** on the public listener with an untrusted peer refused; a separate health listener. | operators | Spike i decisions 2 and 4. |
| C21 | **Path hygiene**: dot segments answer `400` `INVALID_PATH`; `TRACE` and `CONNECT` answer `405`. (review 2026-11-01, findings 3 and 15) Also `400` `INVALID_PATH`: an encoded unreserved character, an empty segment, `;`, `\`, a control character, a target that is not origin-form. `CONNECT`'s `405` is Pingora's bare answer. | rarely: (finding 3) a client that percent-encodes letters or sends matrix parameters | Defense in depth for prefix matching, for upstreams on any stack. |
| C22 | **Root endpoints are kn-edge routes** in the registry, configured by `edge.root.*` settings (today properties, `GY:89-91`). (spec 11 review 2026-11-01, X20) `robots.txt` stays kn-edge's; `/` becomes the shell's route and the `edge.root.*` settings are dropped. | yes: `GET /` serves the shell | Rule 1, rule 7; spec 11 Q2. |
| C23 | **Internal paths are never routed**: `/internal/**`, `/{slug}/internal/**` and any upstream actuator answer `404`. (review 2026-11-01, finding 14) On every base, including under kn-identity's `/{slug}/**` (Matching 3a). | no | Spec 06 finding 13. |
| C24 | **The slug stays in the forwarded path**; today the gateway strips it (`G/filter/TenantSlugExtractionFilter.java:138-141`). | no (internal hop) | Spec 06 and spec 09a: services check `tid` against the URL (X2). |
| C25 | **No pool acquire timeout.** Pingora opens a new connection when no pooled one is free; `edge.upstream.acquire-timeout-ms` is dropped. | no | The connect timeout bounds it. |
| C26 | **CORS on kn-identity routes is kn-identity's**; the edge adds none there. | no | Spec 09a R24. |
| C27 | **No body capture** in traces. Today the gateway records redacted JSON bodies as span attributes (`G/filter/HttpBodyCaptureFilter.java`). | operators | A proxy that records bodies is a data-leak risk; services trace their own domain events. |
| C28 | (review 2026-11-01, findings 1, 2 and 4) **Strict HTTP/1.1 at the edge**: HTTP/1.1 only (no h2c), the framing rules of Limits, no upgrade on a route whose `kind` is not `ws`, the stripped hop-by-hop and override headers, and downstream deadlines on the head, the body and the response. Today Spring Cloud Gateway (Netty) applies its own defaults. | rarely: a malformed or very slow client | Request smuggling, WebSocket smuggling and slow-client exhaustion are the edge's to stop: it is the first HTTP parser. |
| C29 | (review 2026-11-01, finding 12) **Access-token audience**: `aud` must contain `{issuer base}/{slug}/api`, so only a client that kn-identity grants the API audience reaches the API. Today every client of the issuer does. | no for today's clients (the SPA and the CLI are granted it); yes for a client added later without it | RFC 9068 §3, §4; API access becomes client data. |
| C30 | (review 2026-11-01, finding 11) **The assertion binds the request** (`htm`, `htu`). | no (internal hop) | A captured assertion replays only the same request to the same service within 30 s. |

## 4. Not ported

| Item | Why | Reference |
|---|---|---|
| Guest admission of anonymous callers | Built in kn-edge by spec p2/25; `core.api` stays `required` until spec p2/18's ledger exists, so no route admits a guest yet. | `G/auth/JwtAuthenticationFilter.java:207-243` |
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
  **Decided (review 2026-11-01): accepted.** PATs move to Phase 2, and the gate's PAT row moves
  with them; the ROADMAP's Phase 1 gate line is Craig's to edit. (finding 21) Cutover is per
  tenant, so the move is safe only with a migration gate: until the PAT slice lands, the
  Phase 7 per-tenant migration check refuses to move a tenant with an unrevoked, unexpired PAT,
  or with a PAT used in the last 90 days. C17 is a visible change (`503` while core is down).
- **Q2. Are security headers external contract?** The orchestrator's brief names "security
  headers clients see" as contract; the agent guide's rule 2 list does not include them.
  *Recommendation:* add the five baseline headers on API responses (`nosniff`, `DENY`, HSTS,
  `Referrer-Policy`, `Cache-Control: no-store`) to the contract list, because scanners and
  browsers read them and a regression is a security regression; leave the CSP out, since it
  differs by route. Until Craig decides, `api/security-headers.spec.ts` carries `@contract` and
  checks only those five on a `200`.
  **Decided (review 2026-11-01, finding 22): not contract.** Rule 2's contract exists so that
  outside callers keep working, and no caller depends on `Pragma` or `X-Frame-Options`; freezing
  the values would block dropping the obsolete ones. An untagged Kelta Next test catches a
  regression as well. The case moves, untagged, into `acceptance/edge/headers.spec.ts`
  (`› API responses carry the baseline security headers`); the values stay seeded defaults.
- **Q3. Client-supplied tenant headers (C2).** Dropping `X-Tenant-ID` / `X-Tenant-Slug` breaks
  any API client that calls without a slug. *Recommendation:* drop them; the inventory shows no
  usage split, so measure header-only calls in today's gateway logs before cutover and tell
  those callers to use the slug.
  **Decided (review 2026-11-01): accepted**, with finding 23's caveat: today's
  `TenantResolutionFilter` is not shown to log which tenant source it used. If today's gateway
  does not log it, the per-tenant migration checklist adds that log line or counter before the
  first cutover.

### Design calls (recommended; the reviewer may overturn)

(review 2026-11-01) Q4–Q13 are accepted, except where a finding amends them (marked below).

- **Q4. Where the route registry lives (X1).** Options: (a) a core platform table written by
  `migrate` from package data, broadcast with `ConfigChanged`; (b) each service puts its own
  routes into a KV bucket at startup; (c) route data compiled into the edge until modules
  arrive. *Recommendation:* (a). It has one writer per deploy, so a rolling update never flips
  routes between versions (b would), core can read the reserved segments from the same table
  (spec 06 C6), and the module host reuses it (ROADMAP: "route/module registry feed"). (c)
  would need a second design in Phase 3. (review 2026-11-01, finding 9: amended) `migrate` runs
  the shared validator on the whole table in its transaction, so a table every edge would
  refuse never commits.
- **Q5. Revocation bucket and writers (slice 09b, not merged).** *Recommendation:* one bucket
  `KN_REVOCATIONS` (`max_age` 2 h, R3 in production, NATS ≥ 2.11), keys `j.<jti>`,
  `pat.<sha256>`, `user.<tenantId>.<userId>`, value `{revokedAtMs, expiresAtMs?}`. kn-identity
  writes `j.<jti>` there (code reuse, refresh-family revocation, sign-out) in addition to its
  own `KN_IDENTITY_FLOW` marker, through its outbox, so a revocation is never lost (spec 05
  C21). Whether `user.…` markers are written at all is 09b's decision (spec 06 C16 replaced them
  with principal refusal; they matter only if a reactivated user's old tokens must stay dead).
  If 09b picks another bucket, only the view's bucket name changes.
  (review 2026-11-01, finding 8 and spec 09b X12: amended) One bucket `KN_REVOCATIONS`, keys
  `j.<jti>` and (Phase 2) `pat.<sha256>`; no `user.…` family. Each marker has a per-key TTL of
  its token's `exp` + 120 s (value `{revokedAtMs, expiresAtMs}`, both required) under a bucket
  `max_age` of 86520 s (24 h + 120 s); the edge refuses any access token whose `exp` − `iat`
  exceeds 86400 s (check 8a), and its clock skew is at most 60 s. kn-identity enqueues its
  markers on the shared outbox (spec 09b Q4). (finding 26) This slice declares the bucket for
  `kn migrate` to provision; the edge never creates it.
- **Q6. The Phase 1 Cedar check.** A plain set lookup of the route's permission in the
  principal's grants would do the same job in Phase 1. *Recommendation:* use Cedar now, with the
  two platform policies above, because the portal rule is then data, the request shape is the
  one Phase 2 extends, and spike b measured the cost (20–53 µs p50 with request slices).
  (review 2026-11-01, finding 29: amended) Keep Cedar; the ROADMAP's Phase 1 edge scope names
  it. The draft's "the portal rule is then data" was not true of a set compiled into the
  edge, so the policies are now data in fact: the platform table `edge_route_policy`, seeded
  by the core package and reloaded on `ConfigChanged` (Route check). A set that fails to load
  or validate keeps the edge not ready on the first load and closes admission afterwards
  (spec p2/14 C5); any evaluation diagnostic answers `403` (finding 7).
- **Q7. Reserving the issuer path segment.** When the issuer base has a path (`/auth`), its
  first segment is an edge segment, but core does not read `KELTA_AUTH_ISSUER_URI`.
  *Recommendation:* core reads it as an optional bootstrap value for spec 06 C6 only; until then
  an operator adds the segment to `tenancy.reserved-slugs`. The edge logs an error at startup
  when a routable tenant's slug equals one of its segments.
- **Q8. No total request timeout on `http` routes.** *Recommendation:* none: the read and write
  timeouts bound a stalled upstream, and a total cap would break large downloads. A route may set
  its own `timeouts`. (review 2026-11-01, finding 4: amended) No total cap; the upstream
  timeouts bound a stalled upstream, and the downstream deadlines (header read, body read idle,
  write idle) bound a slow client.
- **Q9. TLS in the edge.** *Recommendation:* no, Traefik terminates TLS (spike i decision 1). If
  that changes, the edge uses Pingora's TLS PROXY hook instead of the wrapper. (review
  2026-11-01, finding 1) Traefik also terminates h2; the public listener speaks HTTP/1.1 only.
- **Q10. Assertion per request or cached.** The assertion binds no method or path, so it could be
  reused for a few seconds per `(aud, tid, sub, amr)`. *Recommendation:* sign per request in
  Phase 1 (one ES256 signature with `aws-lc-rs`); add a cache only if the bench shows a need.
  (review 2026-11-01, finding 11: amended) The assertion now binds the method and the target
  (`htm`, `htu`), so it is signed per request and never cached.
- **Q11. One error renderer.** Spec 08 puts `ApiError` in `core-api`. *Recommendation:* move the
  envelope type, the reason-phrase titles and the `Accept` rule to kn-sdk-rust (`kn-service`), so
  edge and core render one shape. Slice 08's implementer and this slice's agree on it.
- **Q12. Audience check.** *Recommendation:* none in Phase 1, as today: every client of the
  tenant issuer (the SPA, the CLI) may call the API. When connected apps arrive (Phase 5), `aud`
  or `scope` gates them. (review 2026-11-01, finding 12: amended) Two audiences were conflated.
  The assertion's `aud` (the target service) is checked by every service's verifier, and that
  stays. The access token's `aud` is now checked too: spec 09a's access tokens carry `aud` =
  `{issuer base}/{slug}/api`, the tenant API's resource identifier, and a `client_id` claim
  (RFC 9068 §2.2, §3), and the edge requires that audience (check 6a). A client reaches the API
  only when kn-identity grants it that audience, so API access is client data, not something
  every client added to `identity.clients` gets (X14).
- **Q13. Allocator.** *Recommendation:* `tikv-jemallocator`, for the static musl image (M8).
  (review 2026-11-01, finding 30: amended) `#[global_allocator]` belongs to a binary, so in
  `kn` it governs every service. `kn` and the split `kn-edge` binary set the global allocator
  in `main`. The choice (musl's default, jemalloc or mimalloc) is made by a bench of all three
  under the spike i load, recorded in kn-dev. The reason is musl malloc's throughput under many
  threads, not M8's glibc page retention, which does not apply to the static musl image.

### Contradictions with other specs

- **X1. Spec 06 and core.** This slice adds the platform table `edge_route`, the package section
  `routes`, `GET /internal/edge-routes` and `kn.config.edge-routes.changed` to kn-core. Spec 06
  says only that the edge's segments come "from its router and the route registry".
  *Recommendation:* slice 10 builds them in kn-core under CODEOWNERS review; spec 03's package
  format gains the `routes` section. (review 2026-11-01, findings 9 and 29) Also the one-row
  table `edge_route_version`, the table `edge_route_policy` with the package section
  `routePolicies`, `GET /internal/edge-route-policies`, `kn.config.edge-route-policies.changed`,
  and `migrate`'s run of `kn-routes`' validators.
- **X2. Spec 08 on the forwarded path: resolved.** The draft of spec 08 defined `meta.path` as
  the path core received (`/api/…`), while spec 06 and spec 09a have services check `tid`
  against the URL's slug. Spec 08's review (finding 15, merged 2026-11-01) settles it the way
  this spec forwards (C24): the edge forwards `/<slug>/api/…`, kn-core verifies the assertion,
  checks `tid` against the slug, then strips `/<slug>`, so `meta.path` is `/api/…` on core's
  errors and on the edge's. No change left.
- **X3. Spec 09a as merged: tokens have no `typ`** ("header `{"kid","alg"}` with no `typ`").
  The 09a review requires `typ` `at+jwt` (R5, C8). *Recommendation:* spec 09a's Tokens section
  follows its review: access tokens get `typ` `at+jwt`; ID tokens keep no `typ` or `JWT`. Until
  then the edge refuses every 09a token. (review 2026-11-01) Resolved: spec 09a as reviewed
  (#42) gives access tokens `typ` `at+jwt` (its C28).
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
  port. *Recommendation:* 09a adds `KN_IDENTITY_INTERNAL_PORT`. (review 2026-11-01: settled)
  The edge reads keys from `GET /internal/jwks` on kn-identity's internal listener. Spec 09a
  as reviewed (#42) removed that route ("slice 10 decides"); this review decides, and spec 09a's
  §8 now records that slice 09a's build adds the route, its contract and the internal listener
  on `KN_IDENTITY_INTERNAL_PORT`.
- **X9. The tokio pin reaches every crate in `kn`.** The all-in-one binary has one tokio, so
  kn-core, kn-identity and kn-sdk-rust build against `=1.53.0` while the pin holds. Renovate
  holds tokio in every `kn-*` workspace that `kn` links. (review 2026-11-01, finding 28)
  Resolved: there is no pin. The Pingora fork carries M1's fix, and libraries keep
  `tokio = "1"`.
- **X10. `specs/p1/README.md` row 10** lists 06 and 09a. It also needs 01, 04 and 05.
  *Recommendation:* add them. (review 2026-11-01) Done in this review's PR.
- **X11. Spec 08 (reviewed) calls the anonymous `GET /api/tenants` view "a public route in the
  registry (an assertion with `tid` only)".** A `public` route never reads a credential, so a
  signed-in caller would get the anonymous view and lose spec 06 R7's own-tenant view. This spec
  makes it `optional` (Sources): without a credential the assertion has `tid` only, as spec 08
  says; with one it carries the user. *Recommendation:* spec 08's sentence reads "an `optional`
  route".
- **X12. Spec 06 Caller identity contract** (review 2026-11-01, finding 11). Its claim list
  (`iss`, `aud`, `iat`, `exp`, `tid`, `sub`, `amr`) gains `htm` (the method) and `htu` (the path
  and query as forwarded), and its verifier (`kn_service::assertion`) compares both with the
  request it serves, before the service strips any prefix; a mismatch answers `401`. So does
  `schemas/internal/kn-assertion.v1.json`. *Recommendation:* spec 06 and the schema follow this
  spec; the verifier change lands in kn-sdk-rust with or before slice 10, and the test signer
  (`TestSigner`) sets both claims.
- **X13. Spec 08 body limit** (review 2026-11-01, finding 17). Spec 08 states no core body limit,
  and axum's `DefaultBodyLimit` is 2 MB unless changed, so a 3 MB body passes the edge (10 MiB)
  and gets core's bare `413`. *Recommendation:* core sets `DefaultBodyLimit` from
  `edge.request.max-body-bytes` (the tenant's effective value, read per request), so the edge's
  `413` is the one clients see.
- **X14. Spec 09a access-token audience** (review 2026-11-01, finding 12). Spec 09a gives the
  access token `aud` = `[client_id]`. *Recommendation:* RFC 9068 §2.2, §3: the access token's
  `aud` is the API resource, `{issuer base}/{slug}/api`, and it carries a `client_id` claim; a
  client field grants the API audience (seeded on for the SPA and the CLI). Applied to spec
  09a in this review's PR, marked "(spec 10 review 2026-11-01)".
- **X15. Spec 09a access-token lifetime** (review 2026-11-01, finding 8). The finding asked 09a
  to bound `accessTokenTtlSeconds` to at most 3600. Spec 09a as reviewed already bounds it to
  60–86400, and spec 09b sizes `KN_REVOCATIONS` on that bound. *Recommendation:* keep 86400 as
  the upper bound; the edge enforces it per token (check 8a). Marked in 09a in this review's PR.
- **X16. Spec 09a Topology 2** (review 2026-11-01, finding 20). It says the issuer base's first
  path segment is an edge segment, "so spec 06 C6 refuses it as a slug; `tenancy.reserved-slugs`
  stays `[]`". That holds only once core reads the issuer base (Q7); until then an operator adds
  the segment to `tenancy.reserved-slugs`. Corrected in 09a in this review's PR.
- **X17. Spec 09b** (review 2026-11-01). Its X12 (per-key marker TTLs under a bucket `max_age`
  of 86520 s; no `user.…` family) and X18 (`edge.jwt.clock-skew-seconds` 0–60) are applied here.
  Its X4 has 09b declare `KN_REVOCATIONS`. *Recommendation:* (finding 26) slice 10 declares it,
  with 09b's parameters, and 09b only writes to it. If 09b is built first, its build adds the
  same declaration and slice 10 keeps it.
- **X18. Spec 05 Streams contract** (review 2026-11-01, finding 26). The row "KV bucket streams,
  owner slice 09b" becomes `KN_REVOCATIONS` (`$KV.KN_REVOCATIONS.>`, `max_age` 86520 s, duplicate
  window 2 min), owner slice 10. *Recommendation:* spec 05's table follows when slice 10 is
  built.
- **X19. Spec 09b as reviewed** (spec 09b review 2026-11-01, kn-dev#43 comment 6556827919; its
  findings 2, 3, 4, 5 and 17, recorded there as X20). Slice 10's part of that review, for
  slice 10's build:
  - **The `iat` rule** (its finding 2). An access token whose `iat` is earlier than its
    principal's or its tenant's `statusChangedAt`, truncated to whole seconds, answers `401`
    like a revoked token (`auth.refused`, reason `revoked`). Both values come in answers the
    edge already caches: the principal, and the tenant registry's `/internal/tenants` (spec 06
    adds the field, stamped by a database trigger whenever `status` changes; spec 09b X17). A
    token issued in the same second as the change is left to its markers. It is today's rule
    (`G/auth/RevokedUserFilter.java:108-116`) without a marker, and it does what the dropped
    `user.` family did. Test `::token_issued_before_status_change_is_401`.
  - **The view keeps entries until `expiresAtMs`** (its finding 3). When the server's delete
    marker for a `j.` key arrives before the entry's `expiresAtMs` on the edge's clock (the
    writer's clock ahead of the edge's), the view keeps the entry until `expiresAtMs`. So the
    120 s margin covers only the edge's skew (spec 09b X18). Test
    `kn_revocation::it::early_delete_keeps_the_entry_until_expires_at` (kn-sdk-rust).
  - **Staleness** (its finding 5). A gauge `edge_revocation_view_staleness_seconds` (spec 09b's
    name; with this spec's prefix, `kn_edge_revocation_view_staleness_seconds`): the seconds
    since the view last confirmed it is current with the bucket (a delivered change or the
    watch's idle heartbeat). An alert rule in the edge's alert rules fires when it stays above
    a threshold (recommended: 30 s for 2 min).
  - **`edge.revocation.max-stale-seconds`** (its finding 5): integer 0–3600, platform scope,
    seeded `0` = disabled. Above 0, while the view is staler than that, the edge answers `503`
    (`Retry-After: 1`) on every authenticated route; public routes keep working. It is an
    operator's opt-in to fail closed during a NATS or relay outage. Without it, a token revoked
    during an outage passes the edge for the outage plus 1 s, at most its own lifetime (3600 s
    for a client that can refresh, 86400 s otherwise; spec 09a Clients as amended).
  - **Writers** (its finding 4). kn-identity's markers come from kn-identity's own outbox and
    relay (spec 09b O2), not from the shared outbox that "Revocation view" names; core's PAT
    markers stay on core's outbox. The edge only reads, so the view does not change.
  - **No query string in logs** (its finding 17). Neither the access log nor a span records the
    query string of a route owned by kn-identity: end-session's `GET` carries `id_token_hint`.
    A test in the observability suite.

  *Recommendation:* slice 10's build applies these items, adds the setting to Settings and the
  gauge to Observability, and lists the tests in §6.
- **X20. Spec 11 as reviewed** (spec 11 review 2026-11-01; its X1, X2, X3, X15, X19 and X20).
  Applied above, each marked:
  - the upstream `kn-shell`, optional in both topologies (`KN_SHELL_URL`): without it, shell
    routes answer `503` and the edge is still ready (Sources, Entry, Validation, startup task 4,
    Edge errors, Bootstrap config);
  - `GET /` moves to the shell; the `root` handler and the `edge.root.*` settings are dropped,
    and spec 04's appendix drops their rows with X5 (Root endpoints, R15, C22);
  - the single placeholder `{issuerOrigin}` in `edge.response-headers` values (Security
    headers);
  - RFC 8414's path-inserted metadata URL reaches kn-identity (Matching 1a);
  - the claim-link mint route gets CORS `upstream` and `OPTIONS`, and a preflight on an
    `upstream` CORS route skips the credential steps (Sources, CORS);
  - the handoff line "the shell's own origin goes into `edge.cors.allowed-origin-patterns`" is
    corrected (What other slices get).

## 6. Test map

Kelta Next suites are in `acceptance/edge/` (drafts in `acceptance-drafts/p1-10/kn/`);
`@contract` drafts are in `acceptance-drafts/p1-10/api/`. Unit tests are in `kn-edge-core`
unless noted; integration tests run the real Pingora server against stub upstreams on loopback.

| Rule | Test | Where |
|---|---|---|
| R1 | `api/tenant-resolution.spec.ts › a request under the slug reaches that tenant @contract`; `acceptance/edge/tenant-resolution.spec.ts › a new tenant becomes reachable within SETTLE_MS`; `tenant::tests::slug_pattern_matches_spec_06` | `@contract`; Kelta Next; unit |
| R2 | `api/tenant-resolution.spec.ts › another tenant's token is refused @contract`; `api/pat.spec.ts › a PAT is refused on another tenant's slug @contract` | `@contract` |
| R3 | `api/jwt.spec.ts › no Authorization header is 401 UNAUTHORIZED @contract`; `acceptance/edge/errors.spec.ts › 401 envelope has the path after the slug` | `@contract`; Kelta Next |
| R4 | `api/jwt.spec.ts › a non-Bearer scheme is 401 UNAUTHORIZED @contract` | `@contract` |
| R5 | `api/jwt.spec.ts › a token with a broken signature is 401 @contract`, (review 2026-11-01, finding 31) `› an expired token is 401 @contract` (passes on today's Kelta); `acceptance/edge/jwt.spec.ts › an ID token is refused`, `› a token without typ is refused`, `› alg none is refused`, `› alg HS256 signed with a public key is refused`, `› an unknown kid is refused`, `› another tenant's issuer is refused`, `› an expired token is refused`, `› the real access token has typ at+jwt, alg RS256 and a kid`, (finding 12) `› the real access token names the tenant API audience and its client`, (finding 31) `› an optional route with an invalid token is 401, not anonymous`; `jwt::tests::requires_typ_at_jwt`, (finding 31) `::missing_typ_is_refused`, (finding 10) `::typ_media_type_form_is_accepted`, `::crit_is_refused`, `::jku_jwk_x5u_x5c_are_ignored`, `::refuses_alg_none`, `::refuses_hs256`, `::refuses_es256_and_ps256`, `::unknown_kid_refreshes_once_then_401`, (finding 10) `::unknown_kid_after_failed_refresh_is_503`, `::failed_fetch_keeps_keys`, `::concurrent_unknown_kids_one_fetch`, `::unusable_keys_are_ignored`, `::iss_must_be_the_tenant_issuer`, (finding 12) `::aud_must_name_the_tenant_api`, `::tenant_id_must_match`, `::exp_and_nbf_with_skew`, `::iat_in_the_future_is_refused`, (finding 8) `::lifetime_over_one_day_is_refused`, `::missing_iat_is_refused`, `::refresh_token_is_refused`, `::sub_must_be_a_uuid`, `::missing_auth_method_is_refused`, `::one_detail_for_every_failure`; (spec 09b X18) `settings::tests::clock_skew_above_60_is_refused_by_schema` | `@contract`; Kelta Next; unit |
| R6 | `api/pat.spec.ts › a PAT authenticates as its owner @contract`, `› an unknown PAT is 401 @contract`, `› a revoked PAT is 401 @contract`; `pat::tests::revocation_is_checked_first`, `::expired_is_401`, `::other_tenant_is_401`, `::core_unreachable_is_503_never_admitted`, `::concurrent_misses_make_one_call`, `::reconnect_flushes_the_cache`, (review 2026-11-01, finding 18) `::unknown_hash_is_negatively_cached`, `::capacity_is_bounded` | `@contract` (Kelta Next: PAT slice, Phase 2, Q1); unit |
| R7 | `pat::tests::last_used_is_sent_once_per_window`, `::batch_is_capped`, `::failed_send_is_dropped` | unit |
| R8 | `acceptance/edge/route-check.spec.ts › a user without API_ACCESS gets 403 on every core route`, `› the anonymous tenant view has no route check`; spec 06's `me.spec.ts › a caller without API_ACCESS gets 403 @contract`; `authz::tests::permission_granted_allows`, `::permission_missing_is_403_naming_it`, `::route_without_permission_allows`, `::anonymous_on_optional_route_has_no_check` | Kelta Next; `@contract` (spec 06); unit |
| R9 | `authz::tests::portal_user_on_admin_route_is_403`, `::portal_user_elsewhere_allowed`; `authz::tests::policies_validate_strictly_against_the_schema`; (review 2026-11-01, finding 7) `::evaluation_error_denies`, `::entity_missing_attribute_denies`, `::request_construction_error_denies` | unit |
| R10 | `strip::tests::every_listed_header_is_removed`, `::prefix_rules_cover_unlisted_names`, `::kn_prefix_is_always_removed`, (review 2026-11-01, finding 13) `::underscore_names_are_removed`, `::override_and_client_ip_headers_are_removed`, (finding 2) `::hop_by_hop_and_nominated_headers_are_removed`; `proxy_it::connection_nominating_an_edge_header_is_refused`; `acceptance/edge/caller-identity.spec.ts › forged identity headers do not change the caller` (with spec 06's `caller-identity.spec.ts`) | unit; integration; Kelta Next |
| R11 | `client_ip::tests::untrusted_peer_ignores_xff`, `::walks_right_to_left_skipping_trusted`, `::non_literal_hop_stops_the_walk`, `::proxy_source_is_the_peer`; (review 2026-11-01, finding 5) `::forwarded_proto_believed_only_without_proxy_from_a_trusted_peer`; `proxy_it::proxy_listener_forwards_the_public_scheme`; `bootstrap::tests::proxy_required_needs_https_public_scheme`; (finding 13) `trace::tests::untrusted_traceparent_is_a_link_not_a_parent` | unit; integration |
| R12 | (review 2026-11-01, Q2 and finding 22: moved, untagged) `acceptance/edge/headers.spec.ts › API responses carry the baseline security headers`, `› edge errors carry the api profile`, `› the api CSP is the API policy`, `› identity routes keep their own CSP and Referrer-Policy`; `headers::tests::profile_replaces_upstream_value`, `::unlisted_header_passes_through`, `::forbidden_header_names_are_refused_by_schema`; (spec 11 review 2026-11-01, X20) `::issuer_origin_placeholder_is_filled_from_the_issuer_uri`, `::other_braces_are_refused_by_schema`; spec 11's `shell/security.spec.ts › the shell carries the shell profile` | Kelta Next; unit |
| R13 | `acceptance/edge/cors.spec.ts › an allowed origin gets the origin and exposed headers, no credentials header`, `› a disallowed origin is 403`, (review 2026-11-01, findings 16 and 31) `› Origin null is 403`, `› errors carry CORS headers`, `› X-Request-Id and ETag are exposed`; `cors::tests::pattern_matches_whole_origin`, `::lone_star_is_refused_by_schema`, (finding 16) `::partial_wildcards_are_refused_by_schema`, `::null_origin_is_refused`, `::no_allow_credentials_header`, `::seeded_allowed_headers_omit_tenant_and_correlation_headers`, `::same_origin_is_not_checked`, (finding 5) `::same_origin_uses_the_public_scheme`, `::tenant_value_replaces_platform_value` | Kelta Next; unit |
| R14 | `acceptance/edge/cors.spec.ts › a preflight needs no credential` (amended 2026-12-27: it asks for every contract header); `pipeline::tests::preflight_admits_every_contract_header`; kn-protocol `cors-contract.test.mjs`; (review 2026-11-01, finding 31) `proxy_it::preflight_is_not_forwarded` (a black-box client cannot observe it) | Kelta Next; unit; kn-protocol CI; integration |
| R15 | (spec 11 review 2026-11-01, X20; was `› root and robots.txt answer as today`) `acceptance/edge/routing.spec.ts › robots.txt answers as today`, `› / is the shell, or 503 without one`; `registry::tests::shell_routes_without_an_address_answer_503`, `startup::tests::ready_without_kn_shell_url` | Kelta Next; unit |
| R16 | `acceptance/edge/limits.spec.ts › a body over the limit is 413 with the envelope`, `› a chunked body over the limit is 413`, `› headers over the limit are 431`; `limits::tests::route_override_wins`, `::tenant_value_applies`; (review 2026-11-01, findings 1 and 31) `proxy_it::over_limit_chunked_body_closes_both_connections`; (finding 17) `settings::tests::max_body_bytes_is_protected` | Kelta Next; unit; integration |
| R17 | `proxy_it::connect_timeout_is_504`, `::read_timeout_is_504`, `::write_timeout_is_504`, `::refused_connection_is_502`, `::route_timeout_overrides_default`, `::sse_streams_without_buffering`, `::idempotent_retry_on_stale_pooled_connection`, `::post_is_never_retried`; (review 2026-11-01, finding 4) `::slow_header_is_closed_at_the_deadline`, `::stalled_reader_releases_the_upstream`, `::trickled_body_is_closed`, `::head_over_64_kib_is_refused_before_buffering` | kn-edge integration |
| R18 | spec 01's `health.spec.ts` against the edge; `acceptance/edge/routing.spec.ts › only health and info are public under /actuator`; (review 2026-11-01, finding 6) `health::tests::health_answers_before_the_route_table_loads`, `::health_answers_on_every_listener`; `acceptance/platform/edge-lifecycle.sh › readiness stays 503 while core is down at start` (liveness `200` on the public listener meanwhile) | `kn-acceptance` `platform/`; Kelta Next; unit |
| R19 | `api/tenant-resolution.spec.ts › an unknown slug never reaches a tenant @contract` (anonymous: `404` on both stacks) | `@contract` |
| R20 | `acceptance/platform/edge-lifecycle.sh › readiness stays 503 while core is down at start` | Kelta Next platform |
| R21 | (review 2026-11-01, finding 3; replaces `routing::tests::encoded_literal_matches_decoded`) `routing::tests::encoded_unreserved_is_400`, `::empty_segment_is_400`, `::semicolon_is_400`, `::backslash_and_control_characters_are_400`, `::absolute_form_is_400`, `::host_is_normalized`, `::encoded_slash_is_one_segment`, `::raw_target_is_forwarded_unchanged`; `proxy_it::raw_path_reaches_upstream_byte_for_byte` (spike i's five cases); `acceptance/edge/routing.spec.ts › an ambiguous path is 400 INVALID_PATH`, `› an absolute-form target is 400` | unit; integration; Kelta Next |
| R22 | `principal::tests::not_active_is_401`, `::missing_is_401_and_cached`, `::core_down_is_503`, (review 2026-11-01, findings 18 and 31) `::capacity_is_bounded`, `::negative_entries_use_the_negative_ttl`; spec 06's `users.spec.ts › a deactivated user's token stops working` | unit; Kelta Next |
| R23 | `audit::tests::refusals_emit_security_events` | unit |
| C1 | `registry::tests::table_from_feed_compiles`, `::invalid_table_is_refused_whole_and_old_kept`, `::older_version_is_ignored`, `::swap_is_atomic_for_in_flight_requests`, `::conflict_is_refused`, `::unknown_upstream_is_refused`, `::internal_or_actuator_after_slug_is_refused`, `::api_prefix_not_in_the_contract_list_is_refused`, `::public_with_permission_is_refused`, `::ws_is_refused_in_phase_1`, `::specificity_not_order_decides`; `registry::tests::reloaded_refetches`, (review 2026-11-01, finding 19) `::failed_fetch_in_handler_is_retried_via_reloaded`; (finding 31) `startup::tests::refused_first_table_keeps_not_ready_and_logs_route_ids`; (finding 9) `kn_routes::tests::validator_is_the_same_for_migrate_and_edge`, `::unknown_service_fails_the_schema_enum`; kn-core `core_api::internal::tests::edge_routes_need_the_internal_token`, `core_packages::tests::migrate_replaces_an_owners_routes_and_emits_one_event`, `::bad_route_fails_the_migration`, (finding 9) `::cross_owner_conflict_fails_the_migration`, `::unlisted_api_prefix_fails_the_migration`, `::version_bumps_in_the_migration_transaction`; `route_table_snapshot` (every top-level segment the edge serves is in the registry set: spec 06's request) | unit; kn-sdk-rust unit; kn-core integration; snapshot |
| C2 | `acceptance/edge/tenant-resolution.spec.ts › X-Tenant-ID selects nothing` | Kelta Next |
| C3 | `acceptance/edge/tenant-resolution.spec.ts › an unknown slug is 404 TENANT_NOT_FOUND with or without a token`, `› a suspended tenant is 404 within SETTLE_MS`, `› a decommissioned tenant is 404` | Kelta Next |
| C4 | `acceptance/edge/routing.spec.ts › a slug-less /api path is 404 NOT_FOUND`, `› a first segment that is not slug-shaped is 404`; (review 2026-11-01, finding 20) `routing::tests::api_is_a_tenantless_segment` | Kelta Next; unit |
| C5 | `acceptance/edge/errors.spec.ts › every edge error is the envelope with requestId` (one case per row of the Edge errors table that a client can reach); (review 2026-11-01, finding 15) `proxy_it::no_response_carries_server_pingora`, `::connect_is_405_with_the_envelope_and_closes`; (build 2026-11-01, §9) `proxy_it::early_refusals_are_edge_errors`, `::head_over_64_kib_is_refused_before_buffering`, `::smuggling_corpus` (every `400` the envelope), `acceptance/edge/routing.spec.ts › an absolute-form target is 400`, `› a head the edge cannot parse or validate is 400 BAD_REQUEST`, `› CONNECT is 405 METHOD_NOT_ALLOWED`, `limits.spec.ts › a head over 64 KiB is 431 before the edge reads the rest`; `expectEdgeError` asserts no `Server` header | Kelta Next; integration |
| C6 | `acceptance/edge/errors.spec.ts › 401 carries WWW-Authenticate` | Kelta Next |
| C7 | `proxy_it::authorization_and_cookie_removed_unless_forward_credentials` (a stub upstream records the headers it got), `assertion::tests::claims_and_lifetime`, `::kid_is_rfc7638_thumbprint`, `::tid_only_on_public_routes`, `::aud_is_the_route_service`; (review 2026-11-01, finding 11) `::htm_and_htu_match_the_forwarded_request`, `bootstrap::tests::signing_key_file_or_value_exactly_one`, kn-sdk-rust `kn_service::assertion::tests::htm_or_htu_mismatch_is_401` (spec 06 X12); (spec 09a review decision 2) `assertion_e2e::real_signer_passes_kn_service_verifier` (kn-edge's signer, `kn_service::assertion` verifier with the derived public key) and `kn/tests/edge.rs › a_request_through_the_edge_reaches_core_as_the_user` (all-in-one, real edge, real core, real database); `acceptance/edge/caller-identity.spec.ts › a token's user is the caller core sees` | kn-edge integration; unit; `kn` integration; Kelta Next |
| C8 | see R5 (`acceptance/edge/jwt.spec.ts › an ID token is refused`) | Kelta Next |
| C9 | see R5 (`› another tenant's issuer is refused`) | Kelta Next |
| C10 | `principal::tests::inval_principal_drops_the_user`, `::profile_permissions_change_drops_the_tenant`, `::platform_admins_change_drops_everything`, `::reloaded_drops_everything`, `::reconnect_drops_everything`, `::entries_expire_after_the_ttl` (spec 06 Q4 names) | unit |
| C11 | see R8 and R9; (review 2026-11-01, finding 29) `authz::tests::policy_set_from_feed_replaces_on_config_changed`, `::invalid_policy_set_keeps_the_last_good_set`; `startup::tests::invalid_first_policy_set_keeps_not_ready`; kn-core `core_packages::tests::invalid_route_policies_fail_the_migration`, `core_api::internal::tests::edge_route_policies_need_the_internal_token` | unit; kn-core integration |
| C12 | `acceptance/edge/errors.spec.ts › X-Request-Id is a UUIDv7 and replaces the client's`, `› meta.requestId equals the header` | Kelta Next |
| C13 | see R12 | — |
| C14 | see R13 | — |
| C15 | see R16 | — |
| C16 | see R17 | — |
| C17 | see R6 | — |
| C18 | `revocation::tests::replay_then_live`, `::recreates_watch_on_reconnect`, `::entries_expire_locally`, `::jti_marker_refuses_token`, (review 2026-11-01; spec 09b X12: `::user_marker_refuses_tokens_issued_before` dropped with the `user.` family) `::unknown_key_family_is_ignored`; (finding 26) `startup::tests::missing_revocations_bucket_keeps_not_ready`, kn-sdk-rust `kn_nats::streams::tests::kn_revocations_is_declared_with_per_key_ttl`; `acceptance/edge/jwt.spec.ts › a revoked access token is refused` (runs when 09b writes markers) | unit; kn-sdk-rust unit; Kelta Next |
| C19 | `startup::tests::each_task_keeps_the_edge_not_ready`, `::tasks_register_before_listeners_serve`; `acceptance/platform/edge-lifecycle.sh › readiness stays 503 while core is down at start`, `› ready once core is up`, `› readiness stays 200 when NATS goes down after start` | unit; Kelta Next platform |
| C20 | `proxy_protocol::tests::*` (spike i's wrapper tests); `acceptance/platform/edge-lifecycle.sh › a direct connection is refused when PROXY is required`, `› the health listener answers without PROXY` | unit; Kelta Next platform (`KN_EDGE_PROXY_PROTOCOL=required` stack) |
| C21 | `acceptance/edge/routing.spec.ts › a dot segment is 400 INVALID_PATH`, `› TRACE is 405`; see R21 | Kelta Next |
| C22 | see R15 | — |
| C23 | spec 06's `caller-identity.spec.ts › the edge never routes the internal API`; `acceptance/edge/routing.spec.ts › a service's actuator is not reachable under the slug`, (review 2026-11-01, finding 14) `› internal and actuator under the issuer are 404`; `routing::tests::internal_after_slug_is_404_on_the_issuer_base` | Kelta Next; unit |
| C24 | `proxy_it::slug_stays_in_the_forwarded_path`, `::issuer_path_is_removed_for_identity`; (spec 11 review 2026-11-01, X20) `routing::tests::rfc8414_path_inserted_metadata_reaches_identity`, `::other_well_known_paths_are_404` | integration; unit |
| C25 | — (a dropped setting) | — |
| C26 | `acceptance/edge/cors.spec.ts › identity routes get kn-identity's CORS, not the edge's`; (spec 11 review 2026-11-01, X20) `proxy_it::preflight_on_an_upstream_cors_route_skips_credentials`, `::other_options_on_a_required_route_needs_a_credential` | Kelta Next; integration |
| C27 | `audit::tests::no_body_attribute_on_spans` | unit |
| C28 | (review 2026-11-01, finding 1) `proxy_it::smuggling_corpus` (raw sockets: CL.TE, TE.CL, TE.TE obfuscations, duplicate `Content-Length`, HTTP/1.0 with `Transfer-Encoding`; a raw upstream recorder sees at most one request per case; every CI run, required before any Pingora bump merges), `::h2c_is_not_spoken`, `framing::tests::*`; (finding 2) `proxy_it::upgrade_on_http_route_is_not_forwarded`, `::upstream_101_on_http_route_is_502`; (finding 4) see R17 | integration; unit |
| C29 | (review 2026-11-01, finding 12) see R5 (`jwt::tests::aud_must_name_the_tenant_api`) | unit |
| C30 | (review 2026-11-01, finding 11) see C7 | — |
| A1 | — (an assumption; `public` routes run no credential, principal or Cedar step: `pipeline::tests::public_route_skips_auth_steps`) | unit |
| M1 | `smoke::proxies_one_request` (the release binary, one request through a stub upstream, every CI run); (review 2026-11-01, finding 28) in `kn`'s CI, `kn/tests/edge.rs › a_request_through_the_edge_reaches_core_as_the_user`; in both, a CI step that fails unless `cargo tree -i pingora-core` shows the fork's source ((build 2026-11-01) in `kn`, the test `kn/tests/pingora_fork.rs › every_pingora_crate_comes_from_the_fork` on `Cargo.lock`) | kn-edge integration; `kn` integration; CI |
| M2 | (review 2026-11-01, findings 2 and 31) In Phase 1: `proxy_it::upgrade_on_http_route_is_not_forwarded`, `::upstream_101_on_http_route_is_502`, `registry::tests::ws_is_refused_in_phase_1`. The 2,000-connection burst test comes with the first `ws` route. | integration; unit |
| M3 | `proxy_protocol::tests::silent_untrusted_client_is_closed_without_peek`, `::header_timeout_closes`; (review 2026-11-01, finding 4) `proxy_it::slow_header_is_closed_at_the_deadline` | unit; integration |
| M5 | `proxy_it::client_disconnect_logs_no_error` | integration |
| M6 | `shutdown_it::sigterm_drains_then_exits_0_inside_the_deadline`, `::connection_close_during_drain`; spec 01's `shutdown-drain.sh` against the edge | integration; `kn-acceptance` `platform/` |
| M8, Q13 | (review 2026-11-01, finding 30) the allocator bench (musl's default, jemalloc, mimalloc under spike i's load), its result recorded in kn-dev before the choice lands in `kn` and `kn-edge` `main` | bench (not a gate) |
| M10 | `kn-edge-core` has no `pingora` dependency (`cargo tree` check in CI) | CI |
| Pipeline | `pipeline::tests::order_is_fixed` (a request that fails two steps answers the earlier one) | unit |

## 7. Contracts touched

- `kn-protocol/schemas/internal/edge-route.v1.json` (new): one route entry (Route registry
  contract → Entry) and the table `{version, routes}`. (review 2026-11-01, finding 9)
  `target.service` and `target.handler` are enums; kn-sdk-rust's `kn-routes` generates its
  types from it and holds the shared validators.
- `kn-protocol/openapi/core/internal.yaml`: `GET /internal/edge-routes` (caller kn-edge);
  (review 2026-11-01, finding 29) `GET /internal/edge-route-policies` (caller kn-edge); with the
  PAT slice, `GET /internal/pats/{sha256}` and `POST /internal/pats/last-used`.
- `kn-protocol/schemas/internal/kn-assertion.v1.json` (spec 06): the edge is its signer.
  (review 2026-11-01, finding 11) It gains `htm` and `htu` (X12).
- `kn-protocol/openapi/identity/internal.yaml`: `GET /internal/jwks`. (review 2026-11-01, X8)
  Slice 09a's build adds it (spec 09a §8 as amended).
- `kn-protocol/cedar/edge-route.cedarschema` (new) and
  `kn-protocol/packages/system-modules/kn-edge.route-policies.cedar` (new; (review 2026-11-01,
  finding 29) the source of the core package's `routePolicies` section).
- `kn-protocol/packages/system-modules/kn-edge.routes.json`, `kn-identity.routes.json` (new),
  and core's package `routes` and (finding 29) `routePolicies` sections; the package schema
  gains both. (spec 11 review 2026-11-01, X20) `kn-edge.routes.json` without `/`; the mint route in
  `kn-identity.routes.json` with `OPTIONS` and CORS `upstream`; `kn-shell.routes.json` is spec
  11's; `edge-route.v1.json`'s `target.service` enum gains `kn-shell` and `target.handler` loses
  `root`; the `edge.response-headers` schema allows the one placeholder `{issuerOrigin}`.
- `kn-protocol/packages/system-modules/kn-edge.settings.json` (spec 04 Q5): the Settings table.
- The NATS subjects `kn.config.edge-routes.changed` and (review 2026-11-01, finding 29)
  `kn.config.edge-route-policies.changed` (platform events, spec 05 C27), and the KV bucket
  `KN_REVOCATIONS` key families (Q5: `j.`, and `pat.` in Phase 2), in kn-protocol's subject
  catalog. (finding 26) The bucket's declaration is in kn-sdk-rust `kn-nats` (spec 05 Streams
  contract, X18).
- `kn-protocol/public-api/api-prefixes.yaml` (spec 08, new there): read, not changed. Phase 1's
  edge routes under `/api/` all target kn-core, so the list needs no entry from this slice.
- Spec 08's error envelope schema: the edge's codes `INVALID_PATH`, (review 2026-11-01,
  findings 1 and 2) `BAD_REQUEST`, `TENANT_NOT_FOUND`, `METHOD_NOT_ALLOWED`,
  `PAYLOAD_TOO_LARGE`, `REQUEST_HEADERS_TOO_LARGE`, `UPSTREAM_UNAVAILABLE`,
  `SERVICE_UNAVAILABLE`, `UPSTREAM_TIMEOUT`.
- External contract: none added. (review 2026-11-01) Q1 moved the PAT row to Phase 2; Q2 kept
  the security headers out of the contract.

## 8. Docs to update

- kn-edge `CLAUDE.md`: the crate map (`kn-edge-core`, the Pingora adapter), the pipeline order,
  the test commands, (review 2026-11-01, finding 28) the Pingora fork (no tokio pin).
- kn-edge `docs/pingora.md`: M1–M10, the patch policy, the fallback trigger and its record;
  (review 2026-11-01, finding 28) the fork, each patch with its upstream link and its test, and
  the rule that `proxy_it::smuggling_corpus` passes before any Pingora bump merges.
- kn-edge `docs/routes.md`: the entry fields, matching, path hygiene, validation (the shared
  `kn-routes` validator), how a package declares a route.
- kn-edge `docs/operations.md`: bootstrap values (`KN_EDGE_PUBLIC_SCHEME`, the signing key's
  `_FILE` form), PROXY and trust lists, key rotation for the assertion, readiness tasks,
  shutdown timing; (review 2026-11-01, finding 10) the JWKS key-removal latency and the
  emergency step (restart the edge pods); (finding 27) an issuer base with an empty path takes
  its whole host.
- kn-core `docs/schema.md`: `edge_route`, (review 2026-11-01) `edge_route_version`,
  `edge_route_policy`; kn-core `CLAUDE.md`: the internal route and policy feeds.
- kn-dev `compose.yaml` and `kn/`: the edge as the public listener of `kn serve`, the signing
  key as a dev value (a file), `KN_ASSERTION_PUBLIC_KEYS` derived in all-in-one; (review
  2026-11-01, finding 28) `[patch.crates-io]` to the Pingora fork in `kn`'s workspace, and the
  CI step that checks it; (finding 30) the allocator bench's result.
- kn-dev `renovate.json` (or each `kn-*` repo's): (review 2026-11-01, finding 28) no tokio hold;
  a Pingora bump PR needs the fork rebased and `proxy_it::smuggling_corpus` green.
- `specs/p1/README.md`: row 10 status; X10's dependencies (done in the review PR).
- `inventory/features.yaml` when the slice is built: the five rows' tests and status;
  `edge.pat-auth` per Q1; `edge.security-headers` note corrected (today does send a CSP,
  `G/filter/SecurityHeadersFilter.java:47-49`).
- Spec 04's appendix rows (X4, X5), spec 06's text (X7, (review 2026-11-01) X12), spec 05's
  Streams table (X18), spec 08's route wording (X11) and body limit (X13): in their own PRs, by
  their owners. Spec 09a's items (X3, X8, X14–X16) are applied in the review PR, marked
  "(spec 10 review 2026-11-01)".
- (review 2026-11-01, Q1) `ROADMAP.md` Phase 1 gate: the PAT row moves to Phase 2. Craig edits
  it. (spec 11 review 2026-11-01, its X21) Applied under Craig's delegation in spec 11's review PR.
- (spec 11 review 2026-11-01, X20) kn-edge `docs/routes.md` and `docs/operations.md`: the optional
  `kn-shell` upstream, the `{issuerOrigin}` placeholder, Matching 1a.

## 9. As built (build 2026-11-01)

What was built:

- kelta-io/pingora (new fork of Pingora): tag `0.9.0-kn.1` carries patches (a)–(c) of kn-edge
  `docs/pingora.md` (BufStream read capacity 1 for tokio 1.54, a 64 KiB head cap, strict
  framing); tag `0.9.0-kn.2` adds (d), `flate2` on its pure-Rust backend (no cmake, no C build),
  and fixes two fork tests that asserted read capacity 0. Fork PR kelta-io/pingora#1 is merged.
  kelta-io/pingora#2 (tag `0.9.0-kn.3`) adds (e), the `early_error_response` hook (difference
  13).
- kelta-io/kn-edge (new repo: private, `.github/CODEOWNERS` `* @cklinker`, ruleset requiring
  `ci / Quality Gate`, `Pingora fork` and a code-owner review, auto-merge disallowed; secret
  `KN_DEPLOY_KEYS` with a read-only deploy key on kn-sdk-rust):
  - #1 (merged after Craig's review): `kn-edge-core`, the whole pipeline with no Pingora
    dependency (M10), the registries and their `ConfigChanged` handlers, startup tasks 1–8.
  - #2 (merged after Craig's review, tagged `v0.1.0`): the Pingora adapter (`crates/kn-edge`:
    the public listener as a kn-service `Intake`, PROXY v1/v2, the upstream pool, M5), the split
    binary `kn-edge [serve]`, `kn_edge::{service, intake, bind, AdapterOptions}` for `kn`, the
    integration tests (`proxy_it`, `assertion_e2e`, `smoke`, `shutdown_it`), `docs/routes.md`,
    `docs/pingora.md`, `docs/operations.md`.
  - #3 (merged as pin-only, tagged `v0.1.1`): kn-sdk-rust `v0.11.3`, the release kn-core and
    kn-identity build on, so `kn` links one kn-sdk-rust. #4 (pin-only, tagged `v0.1.2`):
    kn-sdk-rust `v0.11.4`.
  - #5 (tagged `v0.1.3`; merged under rule 10's Phase 1 exception, which turned
    `allow_auto_merge` on): Pingora's early refusals answer the edge's envelope (difference 13),
    on the fork's `0.9.0-kn.3`.
- kelta-io/kn-sdk-rust#12 (tagged `v0.9.0`): `kn-routes` (the route types, `Pattern`,
  `validate`, `top_level_segments`, the Cedar schema and policy loading), `kn-revocation` (keys,
  `Marker`, `RevocationView`; kn-sdk-rust#15 of slice 09b later added the writer),
  `kn-nats::buckets` (`KvDecl`, `KN_REVOCATIONS`, `provision`, `check`), kn-service's
  `Intake`/`IntakeContext`, `serve_with` and `Readiness::is_draining`; the tokio `<1.54` cap is
  gone (patch (a)).
- kelta-io/kn-protocol#9 (the contracts of §7 and the `kn-edge` package), #11 (the route policy
  in a form strict Cedar validation accepts), #17 (`URI_TOO_LONG`,
  `edge.request.max-target-bytes`).
- kelta-io/kn-core#15 (tagged `v0.12.0`): tables `edge_route`, `edge_route_version`,
  `edge_route_policy`; the feeds `GET /internal/edge-routes` and
  `GET /internal/edge-route-policies`; the migrate steps that validate and write the table and
  the policies, and `load-system-module-packages` (kn-edge's settings, owner `module:kn-edge`);
  `KN_REVOCATIONS` provisioned right after the streams; the `response-header-profiles` check.
  kelta-io/kn-core#27 (tagged `v0.18.0`): Q7 and the 09a findings below.
- kelta-io/kn-acceptance#17: the `@contract` tests `api/tests/edge/tenant-resolution.spec.ts`,
  `jwt.spec.ts`, `pat.spec.ts` (PAT cases skip below `KN_PHASE` 2) and the Kelta Next suite
  `kn/edge` (caller identity, CORS, errors, headers, JWT, limits, route check, routing, tenant
  resolution).

The `kn` wiring (Follow-ups 1; kelta-io/kn-dev#81, a security PR, merged under rule 10's Phase 1
exception): kn-edge `v0.1.3` joins `kn` beside kn-core `v0.19.0` and kn-identity `v0.4.0`, all on
kn-sdk-rust `v0.11.4` (one copy of each crate in `kn/Cargo.lock`).

- `kn/src/serve.rs` (a security path, `.github/CODEOWNERS`): `kn serve` binds the loopback
  listener `127.0.0.1:0` for core and identity (kn-service's `serve_with`), then, inside the
  runtime, the edge's public listener on `SERVER_PORT` (and `KN_EDGE_HEALTH_PORT`). The edge's
  `EdgeConfig` (`Topology::AllInOne`) gets the loopback listener's bound address as its `core`,
  `identity` and `identity_internal` upstreams; identity gets it as core's address unless
  `KN_CORE_URL` is set. `kn_edge::service` joins `kn::services()` after core and identity, and
  `kn-edge` joins `kn::SPLIT_BINARIES`.
- Trust: `kn::config_from` reads kn-edge's config first. When `KN_ASSERTION_PUBLIC_KEYS` is unset
  it becomes the public half of the edge's signing key (`Signer::public_key_pem`), so core's and
  identity's verifiers trust the edge alone; when set, it must list that key, else exit `78`.
  `kn::services()` checks again that the edge's `kid` is trusted before anything serves.
- Design calls: `KN_IDENTITY_URL` and `KN_IDENTITY_INTERNAL_URL` are refused in `kn serve` (`78`):
  they would be silently ignored. `KN_EDGE_HEALTH_PORT` is an intake that serves kn-service's
  health router alone, because every axum listener of a process serves every service's routes.
  `KN_EDGE_THREADS` sets the whole process's worker threads. The edge has no migrate step (core's
  steps write its routes, policies and settings and provision `KN_REVOCATIONS`).
- Declared variables (kn-config `ServiceVars`, spec 04 Q14): kn-edge `v0.1.3` declares none, so
  `kn::EDGE_VARS` declares its twelve `kn_edge_core::bootstrap::NAMES` (the signing key value as
  a secret), and `kn::DECLARED_VARS` is kn-identity's `VARS` plus `EDGE_VARS`. `kn serve`'s
  `Bootstrap::from_vars_with`, `kn migrate` (`run_with`), `kn outbox` (`outbox_with`) and
  `kn streams` (`streams_with`) take it, so they run in the `kn` container and still refuse any
  undeclared `KN_*` name; `kn` does not use kn-edge's `bootstrap::split_vars`. A unit test checks
  `EDGE_VARS` lists exactly `NAMES` and `kn_config::check_declared` finds no clash.
  kn-identity-admin's `kn bootstrap` and `kn identity-client-secret` declare only kn-identity's
  names: they refuse the edge's (`78`), so they run without them (the `kn-bootstrap` service;
  Follow-ups 4).
- Fork check: `kn/tests/pingora_fork.rs` reads `kn/Cargo.lock` and fails unless every Pingora
  crate comes from `kelta-io/pingora` (`[patch.crates-io]` as in kn-edge). It is a test, not a
  separate CI job, so the one required check `ci / Quality Gate` enforces it.
- tokio: `kn` drops its own `<1.54` hold, but kn-identity (`v0.2.0` to `v0.4.0`) still holds
  `tokio <1.54`, so `kn`'s lockfile stays on tokio 1.53 and M1's `kn` guard runs the edge on 1.53
  until kn-identity drops the hold (Follow-ups 12).
- Stacks: the dev stack's issuer base moves to `http://localhost:${KN_DEV_HTTP_PORT}/auth` (an
  issuer base without a path takes its whole host, Matching 1). The edge's dev signing key is the
  file `compose/kn/edge-assertion-signing-key.test-only.pem`, a compose secret behind
  `KN_EDGE_ASSERTION_SIGNING_KEY_FILE`; no stack file sets `KN_ASSERTION_PUBLIC_KEYS`.
  `compose/overlays/test.yaml` is the dev stack plus `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` and the claim link;
  spec 09a's test edge (`tools/test-edge`, its workflow) is retired, and `KN_TEST_EDGE_PORT` is
  dropped: clients use the one published port, `KN_DEV_HTTP_PORT`.
- The shell (spec 11, X1, X20): `kn-shell` leaves the compose profile `shell` and joins the
  default stack, unpublished; the edge routes `/`, `/ui/shell/**` and every tenant `GET` page to
  `KN_SHELL_URL` with the `shell` header profile (kn-core `v0.17.0`'s `kn-shell` routes). Spec 11
  X4's setup step is `scripts/stack-origin.sh`: signed in as the platform admin with the CLI
  client, it adds the stack origin to the SPA client's redirect URIs and to
  `identity.cors.allowed-origins` through core's settings API (`NEW_PASSWORD` answers the dev
  password's forced change); a rerun changes nothing. `kn/tests/compose.rs` checks the shell is
  in the default stack, unpublished, on `kn`'s issuer base.
- Tests: `kn/tests/edge.rs › a_request_through_the_edge_reaches_core_as_the_user` (C7, M1: the
  claim link, the code flow, then `GET /{slug}/api/me/identity` with the access token; a client's
  `Kn-Assertion` is stripped); `kn/tests/process.rs › identity_markers_are_relayed` now also sees
  the edge refuse the revoked token; `missing_revocations_bucket_is_not_ready` counts the edge's
  revocation view with identity's check; `kn/tests/listeners.rs` checks the loopback, public and
  health listeners. No `kn` test signs a `Kn-Assertion`.
- kn-core `v0.19.0` vendors kn-edge's setting definitions with `edge.request.max-target-bytes`,
  reserves the issuer base's first segment (`kn serve` and `kn migrate` pass
  `CoreSegments::new(Some(issuer.path()))`, difference 6; kelta-io/kn-dev#82), and answers the
  internal settings layers from the database, so a setting written once applies on every
  service (the first test-stack run on kn-core `v0.17.0` needed a second write).

- Test-stack run (2026-11-01, kn-edge `v0.1.3`, a fresh `compose/overlays/test.yaml` stack, real tokens
  from kn-acceptance's `identity-first-access.sh` and `identity-token.sh`): `acceptance/edge` 51 passed, 1 failed, 1 skipped of 53. The failure is `limits.spec.ts › a chunked
  body over the limit is 413`: core's own body limit (axum's 2 MiB default) answers first, with a
  plain-text `413`; the fix is in kn-core and kn-sdk-rust. The skip is the revoked-token
  placeholder (kn/identity's `edgeChecks()` cases cover it). `edge.cors.allowed-origin-patterns`,
  `identity.clients` and `identity.cors.allowed-origins` each applied on their first write.

Spec 10 is not ✅ Built until the wiring merges and the `kn/edge` suites pass on it.

Where the build differs from the text above:

1. **Package layout.** The files of §7 live in spec 04 Q5's package directory:
   `packages/system-modules/<id>/routes.json`, `route-policies.cedar` and
   `platform/setting-definitions.json`, not `<id>.routes.json`, `<id>.route-policies.cedar` and
   `<id>.settings.json`. kn-edge compiles a byte-identical copy (`crates/kn-edge-core/package/`);
   kn-core vendors them under `metadata/system-modules/<id>/`
   (`scripts/vendor-system-modules.sh`).
2. **Route policy text.** Strict Cedar validation refuses `!(resource has permission) || …` on
   an optional attribute, so the policy reads `if resource has permission then … else true`
   (kn-protocol#11). Same meaning; Route check now shows it.
3. **Bootstrap values outside `kn-config`.** kn-sdk-rust's `kn-config/src/lib.rs` is a security
   path, so the edge variables are not in its `SCHEMA`: kn-edge's `bootstrap::split_vars` takes
   them out before `kn_config` reads the rest, as kn-identity does (spec 09a §9, 1). Exit `78`
   with one line per variable, never a value.
4. **Upstream addresses** are `http://host[:port]` only: no `https`, path, userinfo, query or
   fragment (Phase 1 upstreams are cluster-internal plaintext). `KN_EDGE_UPSTREAM_POOL_MAX` is
   an integer 0–100000.
5. **Request target length** (spec 09a build finding). The assertion carries the target as
   `htu`, and kn-service caps an assertion at 8 KiB, so a long target would pass the edge and
   fail at the upstream. New platform setting `edge.request.max-target-bytes` (integer
   1024–4096, default 4096): a longer target answers `414` `URI_TOO_LONG` (Limits, Settings,
   Edge errors). A raw `"` or `\` anywhere in the target answers `400` `INVALID_PATH`, so
   escaping never grows `htu` (Matching 6). Consequence for spec 09a:
   `identity.authorize.max-request-bytes` (integer 2048–32768, default 8192) can no longer be
   reached by a `GET` above 4096; its upper bound and default drop to 4096 (Follow-ups 3).
6. **Reserved names** (spec 09a build finding; Q7). kn-core#27, outside the security paths:
   core reads `KELTA_AUTH_ISSUER_URI` as an optional bootstrap value (09a's rules; malformed
   exits `78`) in `serve` and `migrate`, and `CoreSegments::new(issuer_path)` adds the first
   segment of its path to the slugs it refuses, with `kn-routes`' `top_level_segments`; no
   deployment lists it in `tenancy.reserved-slugs`. Collection names reserve every `/api/<segment>`
   of a tenant `root` route whose target is not kn-core (`edge::module_api_prefixes()`), so a
   module route can never shadow a collection. `migrate` now reads one optional value besides
   `DATABASE_*` (spec 02 C15).
7. **Matching 5 and 7, as built.** Only routes whose methods include the request's method take
   part in specificity; `405` (with `Allow` = the union of the matching patterns' methods) only
   when patterns match and none allows the method. Equal routes on different bases prefer
   `issuer`, then the lower `id`.
8. **Validation extras** (`kn-routes`). Besides the listed rules, a table is refused when two
   different patterns overlap with equal specificity (`/a/*` and `/*/b`), a tenantless pattern
   does not start with a literal segment (or is not `/` alone), a pattern holds a dot segment,
   `methods` is empty or repeats, a timeout is outside 1 ms–24 h, or `maxBodyBytes` exceeds
   1 GiB.
9. **`ApiPrefixes` is empty** until spec 08 publishes `public-api/api-prefixes.yaml` in a form
   the validator reads: every non-core route under `/{slug}/api/` is refused (fail closed).
   Phase 1 has none.
10. **`KN_REVOCATIONS`** sets no replica count, like spec 05's streams (server default 1);
    replicas 3 in production is a deployment follow-up with the streams. Delete markers live
    120 s (`REVOCATION_MARGIN`). Staleness (`kn_edge_revocation_view_staleness_seconds`) is
    confirmed by a delivered change or a probe of the bucket's last revision every 2 s.
11. **Pingora residuals** (kn-edge `docs/pingora.md` → Residuals): R1 a client closing mid-head
    is logged at `ERROR`; R2 a write timeout answers `504` only after the response timeout too;
    R3 is closed by the fork's patch (e) (difference 13); R4 a raw control byte arrives
    percent-encoded (still `400` `INVALID_PATH`, `meta.path` shows the encoded form). M6: no
    Pingora `Server` runs; kn-service's drain delay and deadline drive the intake, and
    `ServerConf`'s grace fields are `0`.
12. **`deny.toml`** ignores five advisories in the fork's tree, each with its reason: three zstd
    ones (`pingora-cache`, never enabled), `derivative` (build time only), `unsafe-libyaml`
    (kn-edge never loads a Pingora YAML file; `ServerConf` is built in code).
13. **Pingora's early refusals** (the slice 10 acceptance run, 2026-11-01). Pingora refuses some
    requests before any `ProxyHttp` filter. It used to answer them with a bare `400` or `405`,
    with `Server: Pingora` and no envelope. `acceptance/edge` absolute-form case got
    this answer for an authority that differs from `Host`. The fork's patch (e)
    (kelta-io/pingora#2, tag `0.9.0-kn.3`) adds `ProxyHttp::early_error_response` and
    `ServerSession::req_header_opt`. kn-edge (#5, `v0.1.3`) answers each refusal with
    `Edge::early_reply`: the envelope, the `api` profile, `X-Request-Id` and `Connection: close`,
    with no `Server` header. The answers, using codes the spec already has (no new `errors.yaml`
    code):
    - an absolute-form target whose authority differs from `Host` (or an ambiguous or userinfo
      one): `400` `INVALID_PATH`, as step 5 answers any non-origin-form target;
    - a framing rule the fork checks, a head httparse cannot parse, several `Host` headers,
      userinfo in `Host`: `400` `BAD_REQUEST`. A parsed head is checked in the pipeline's order:
      framing first, then the target's form;
    - a head over the fork's 64 KiB cap: `431` `REQUEST_HEADERS_TOO_LARGE` with
      `edge.request.max-header-bytes`, not `400`, because such a head is over every value the
      setting allows. Pingora reports it as one more `InvalidHTTPHeader`, so the adapter
      recognises it by Pingora's message. A test fails if a Pingora bump changes the message;
    - `CONNECT`: `405` `METHOD_NOT_ALLOWED` without `Allow`, at every phase. Readiness is not
      consulted, as for the framing step.

    `Content-Type` follows the parsed head's `Accept`. `meta.path` is the target without its
    query, or empty when no head was parsed. A malformed or oversized head is a
    `request.refused` security event. C5 now has no listed exceptions. A client that closes
    mid-head still gets no answer (R1).

Design calls where the spec is silent (recorded; none changes a job):

- Pipeline: framing (step 1) runs before the health hand-off. Methods outside the seven
  (`TRACE` included) answer `405` with no `Allow`. Errors before the route match use the `api`
  profile; CORS headers go on errors only after step 8. An unknown profile name falls back to
  `api` with a warning. `HEAD` on `robots.txt` gets an empty body with `GET`'s `Content-Length`.
  While draining, every answer carries `Connection: close`.
- Path hygiene also refuses a malformed `%`, a raw byte ≥ `0x80`, a space and `#`.
- Credentials: several `Authorization` headers or an empty Bearer token are `401`; a credential
  on a tenantless route is `401`. `edge.revocation.max-stale-seconds` applies only to requests
  that present a credential. A `jti` must be key-id shaped; NumericDate floats are floored.
- Tenantless forwarded routes (`shell.root`, `shell.assets`) carry no assertion.
- CORS: a preflight also checks the requested method and headers; an upstream-CORS preflight
  skips the credential steps and is forwarded.
- Forwarding: the client's `traceparent` and `tracestate` are removed; the edge's own
  `traceparent` reaches upstreams only when tracing is on (an OTLP endpoint). Non-ASCII query
  bytes are forwarded raw; their `htu` is a lossy UTF-8 string. An early edge reply to a request
  whose body is unread closes the connection. `sse` routes use the idle timeout for every read,
  the first byte included. Upstream DNS answers are cached 10 s. The head deadline starts after
  the PROXY header.
- `413` and `400` close the connection.
- Settings: tenant settings load on every tenant request after the route match (a failure is
  `503`); an integer outside its schema reads as the compiled default; an unparsable CIDR or
  CORS entry is left out and logged; the settings client has a fixed 2 s timeout.
- Registries: loaded once, after both subscriptions exist (a latch opened by startup task 2;
  tasks 5 and 6 do not wait); afterwards only the handlers change them. A handler error makes
  the dispatcher redeliver `reloaded`; a lower route-table or policy `version` is ignored.
  Principals drop on `PROFILE_SYSTEM_PERMISSIONS`, `PLATFORM_ADMINS` and `reloaded`; an
  invalidation subject without a UUID drops all. The principal cache is a small TTL cache in
  kn-edge (no `moka`).
- JWKS: a refresh with no usable key counts as failed and keeps the old set; RSA moduli over
  8192 bits are unusable; the unknown-`kid` minimum interval applies only to unknown-`kid`
  refreshes.
- Startup task 8 fails while `KN_EDGE_PROXY_PROTOCOL` is `required` and the trusted-sender list
  is empty. A missing `KN_CONFIG` stream makes task 2 wait, not fail.
- kn-core: the feeds answer `503` until `migrate` first writes their table; a route row stores
  the whole route as JSON beside its id and owner; the policy set is the modules'
  `route-policies.cedar` texts joined (Phase 1: kn-edge's only); `CoreSegments` comes from the
  vendored route files plus the issuer segment, with no database read.

### Fixes after the build (2026-11-01)

1. **Core's body limit (X13), as built.** The slice 10/11 acceptance run found core answering a
   body over 2 MiB with axum's plain-text `413` (`acceptance/edge/tests/limits.spec.ts › a chunked body
   over the limit is 413`): neither kn-service nor kn-core set `DefaultBodyLimit`. Fixed in
   kelta-io/kn-sdk-rust#19 (`v0.11.5`) and kelta-io/kn-core#31 (`v0.19.2`):
   - **kn-service**: every service route drops axum's fixed default; one body-limit layer
     bounds the body at a limit read for each request (`Service::body_limit`: a fixed value, a
     `Live<u64>`, or `BodyLimit::per_request`; 10 MiB when a process sets none). A
     `Content-Length` over it is answered before the route runs; a chunked body as soon as it
     passes the limit, whatever the route answered.
   - **The answer is the service's** (`Service::payload_too_large`, an axum handler taking
     `PayloadTooLarge`), else a bare `413`. Each service renders its own envelope today (core
     strips the tenant prefix from `meta.path`, kn-identity keeps it, the edge has its own
     renderer; Q11's shared renderer is Follow-up 6), so kn-service renders none.
   - **Core** reads `edge.request.max-body-bytes` itself, the edge's setting, so there is no
     second knob: on a `/{slug}/api` path of a known tenant, that tenant's effective value
     (tenant and tier values, as the edge reads it); on any other path, or when the tenant's
     settings cannot be read, the platform value. Core already holds kn-edge's definitions
     (`load-system-module-packages`). Over it, core answers its envelope `413
     PAYLOAD_TOO_LARGE` `The request body is larger than <n> bytes` (kn-core `docs/errors.md`).
     A route's `maxBodyBytes` is not read by core; no Phase 1 route sets one, and the first
     route that raises it must raise core's limit too (Follow-ups 14).
   - kn-identity and kn-edge get the 10 MiB default and a bare `413` when they move to
     kn-sdk-rust `v0.11.5`, with no code change; kn-identity's own envelope is Follow-ups 15.

2. **C18's black-box case.** `acceptance/edge/tests/jwt.spec.ts › a revoked access token is refused`
   was a placeholder until 09b named its revocation API. It revokes `REVOCABLE_TOKEN` (an access
   token from its own sign-in with a public client) at the issuer's `revocation_endpoint` and
   expects the edge's `401` within `REVOCATION_BOUND_MS` (default 1500: 09b's 1 s plus a margin)
   (kelta-io/kn-acceptance#34). Its CORS cases need the platform value of
   `edge.cors.allowed-origin-patterns` to allow `CORS_ORIGIN` (the seeded value is `[]`).

### Follow-ups (build 2026-11-01)

**Code follow-ups 3, 4, 5, 12 and 15 are implemented and merged green by
[P2.13](../p2/13-edge-identity-knobs.md#9-merged-implementation-and-validation).** The split
edge uses DB-free `NatsBootstrap` declared readers; the full `Bootstrap` requires database
configuration. Core's process-wide body policy now covers every known tenant path, including
composed Identity, and413 sends JSON:API/no-store/Connection: close. Historical build notes
below remain the Phase1 record; final source-candidate runtime acceptance is still pending.

1. (done 2026-11-02: kelta-io/kn-dev#81 merged, and the `kn/edge` suite passed at the Phase 1 gate) **`kn` wiring** (kelta-io/kn-dev#81; as built above): kn-edge `v0.1.3` (fork tag `0.9.0-kn.3`:
   `kn`'s `[patch.crates-io]` table moves with it) joins `kn` beside the kn-core and
   kn-identity tags `kn` pins (all on kn-sdk-rust `v0.11.4`; kn-edge depends on no kn-core
   crate); kn-edge's `[patch.crates-io]` table (the Pingora fork) and the fork check in `kn`'s
   CI; `EdgeConfig` with `Topology::AllInOne` and the loopback upstreams;
   `edge.signer().public_key_pem()` handed to the in-process verifiers; a dev signing key in
   compose. kn-dev's `KN_DEPLOY_KEYS` needs a read-only deploy key of kn-edge. Then the `kn/edge`
   suites run, and spec 10 becomes ✅ Built.
2. ~~**kn-core `v0.18.0` in `kn`** (difference 6) needs kn-identity on the same kn-core tag, and
   kn-identity-admin's `bootstrap.rs` then passes `CoreSegments::new(Some(issuer.path()))` (a
   code change in a security repo). `kn` then passes the same segments, gives `kn-migrate`
   `KELTA_AUTH_ISSUER_URI`, and the test stack drops its hand-listed reserved slug.~~ Done:
   kn-core `v0.19.0` and kn-identity `v0.4.0` in `kn` (kelta-io/kn-dev#82).
3. **Spec 09a** `identity.authorize.max-request-bytes`: integer 2048–4096, default 4096, in the
   spec, kn-protocol's `kn-identity` package and kn-identity's compiled copy (difference 5).
4. **Edge variables into `kn-config`**: kn-sdk-rust `v0.11.4` has the mechanism (`ServiceVars`),
   and `kn` declares kn-edge's names itself (`kn::EDGE_VARS`). kn-edge publishes its own
   `ServiceVars` (a kn-edge security PR), `kn` uses it and drops `EDGE_VARS`, and the split
   binary reads `Bootstrap::from_vars_with` too, so `split_vars` goes. kn-identity-admin's
   commands take the caller's declarations, so `kn bootstrap` runs in the `kn` container.
5. **API prefixes**: the edge and `migrate` read spec 08's `public-api/api-prefixes.yaml`
   (difference 9).
6. **Q11's shared error renderer** does not exist in kn-sdk-rust; the edge renders its own
   envelope (`errors::render`).
7. **The `shell` response-header profile** is seeded by slice 11.
8. **A CI check** that kn-edge's package copy equals kn-protocol's `packages/system-modules/kn-edge/`
   (byte-identical today).
9. **The fork**: candidate patches for R1, R2 and R4 (R3 is closed by patch (e)); an upstream PR
   or issue for patch (e); a fork bump that clears the zstd advisories.
10. **Replicas** for `KN_REVOCATIONS` and the streams in production (difference 10).
11. kn-sdk-rust: `kn_service`'s `TestProcess` is `pub(crate)` (the edge's startup tests drive
    `Process` directly); `kn_telemetry` has no `check_log_filter`.
12. **tokio in `kn`** (build 2026-11-01, the `kn` wiring): kn-identity holds `tokio <1.54` in its
    workspace (`v0.2.0` to `v0.4.0`); drop the hold there, then `cargo update -p tokio` in `kn`, so
    M1's `kn` guard runs on current tokio.
13. **The allocator** (Q13, finding 30): `kn` keeps musl's default until the bench's result is
    recorded in kn-dev. *Done 2026-12-02:* the bench is in spec ops/request-latency Part I;
    `kn` and `kn-core` use mimalloc, and each other split binary follows in its own PR.
14. (fix 2026-11-01) **A route `maxBodyBytes` above the setting** passes the edge but not the
    upstream's kn-service limit. The slice that adds the first such route gives that service a
    `BodyLimit::per_request` that reads the route's value.
15. (fix 2026-11-01) **kn-identity's `413`** is kn-service's bare one until kn-identity passes
    its own envelope to `Service::payload_too_large` (a security-path change).
