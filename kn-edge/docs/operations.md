# Operating kn-edge

Spec p1/10 → Bootstrap config, Listeners and trust, Startup, readiness and shutdown, Credentials,
Assertion. The values below are defaults; every `edge.*` and `service.*` setting is a platform
setting served by core (spec p1/04), never an environment variable.

## Bootstrap values

| Variable | Default | Notes |
|---|---|---|
| `SERVER_PORT` | `8080` | the public listener |
| `KN_EDGE_HEALTH_PORT` | unset | a health-only listener (below) |
| `KN_EDGE_TLS_PORT` | unset | the custom hosts' TLS listener (kn-dev spec p9/10 R22; below); differs from `SERVER_PORT` and `KN_EDGE_HEALTH_PORT` |
| `KN_EDGE_PROXY_PROTOCOL` | `off` | `off` (compose) or `required` (behind Traefik) |
| `KN_EDGE_PUBLIC_SCHEME` | `http` | the scheme clients use: `X-Forwarded-Proto` and the CORS same-origin scheme. Must be `https` when PROXY is `required` |
| `KN_EDGE_THREADS` | the cgroup's CPUs | tokio worker threads (1–256) |
| `KN_EDGE_UPSTREAM_POOL_MAX` | `2000` | pooled upstream connections kept |
| `KN_EDGE_ASSERTION_SIGNING_KEY_FILE` | — | a mounted file holding the PEM PKCS#8 P-256 key (preferred) |
| `KN_EDGE_ASSERTION_SIGNING_KEY` | — | the PEM itself; exactly one of the two |
| `KN_CORE_URL`, `KN_NOTIFY_URL`, `KN_IDENTITY_URL`, `KN_IDENTITY_INTERNAL_URL` | — | required by `kn-edge serve`; `kn serve` sets them in `main()` |
| `KN_SHELL_URL` | unset | optional in both topologies: unset, the `kn-shell` routes answer `503` and the edge is ready without it |
| `KN_CLI_URL` | unset | kn-cli's static server (kn-dev spec p5/19 C25), optional in both topologies like `KN_SHELL_URL`: unset, `/cli/**` answers `503 SERVICE_UNAVAILABLE`; down, `502 UPSTREAM_UNAVAILABLE` |
| `KELTA_AUTH_ISSUER_URI` | — | the issuer base, the same value as kn-identity's |
| `KN_INTERNAL_TOKEN`, `NATS_URL`, `NATS_CREDS_FILE` | — | spec p1/04, p1/05 |

A problem exits `78` with one `config error:` line per variable and never prints a value. An
unknown `KN_*` variable is a problem in `kn-edge serve`.

The Notify public upstream is distinct from its internal send listener. The edge forwards only protocol-owned Notify public routes with audience `kn-notify`; a missing Notify address refuses the route table rather than sending mail requests to Core. In the combined topology `kn` supplies the shared loopback address.

## Listeners

- **Public listener** (`SERVER_PORT`): HTTP/1.1 only, no h2c. The edge accepts on its own tokio
  listener; Pingora runs no `Server`, installs no signal handler and reads no YAML file.
- **Health and info** (`/actuator/health`, `…/liveness`, `…/readiness`, `/actuator/info`) answer
  on the public listener ahead of the route table, before and after readiness.
- **Health listener** (`KN_EDGE_HEALTH_PORT`, when set): only the health and info routes, no
  PROXY. Point the kubelet probes at it when the public listener requires PROXY.
- **TLS listener** (`KN_EDGE_TLS_PORT`, when set; kn-dev spec p9/10 R22): the tenants' custom
  hosts, below.

### Custom hosts

A tenant's verified domain (kn-dev spec p9/10) is a **custom host** of the edge. The edge keeps
core's table in its host registry (`hosts.rs`): one paged load of `GET /internal/custom-hosts`
(startup task 9, `custom hosts`; the edge is not ready before it), then only the `custom-hosts`
handler changes it (rule 3): a delivery re-reads its domain (`filter[domain]`), `reloaded` re-reads
everything. Every read is bounded by `edge.custom-hosts.read-timeout-ms` (default 5000).

- **Routing.** A request whose `Host` is a custom host takes its tenant from the registry, never
  from a path; a holder that is not routable is `404 TENANT_NOT_FOUND`. Matching is R21's
  (routes.md → Custom hosts). `X-Forwarded-Host` is the custom host, the public scheme and
  `X-Forwarded-Proto` are `https`, and `https://<host>` is the request's own origin (CORS, the
  realtime socket). The assertion carries `hnid`, the host's org node. `GET /ui/shell/host.json`
  answers `{"slug"}` with `Cache-Control: no-store` there, `404` elsewhere.
- **Where.** Without `KN_EDGE_TLS_PORT`, custom hosts are served on the public listener (a proxy in
  front terminates TLS). With it, the TLS listener serves them and the public listener answers a
  custom host `421 MISDIRECTED_REQUEST`.
- **The TLS listener.** Traefik passes TLS through by SNI (a TCP router with `HostSNIRegexp` and
  `tls.passthrough: true`, sending PROXY v2 when `KN_EDGE_PROXY_PROTOCOL` is `required`). The edge
  reads PROXY, then the ClientHello: TLS 1.2 and 1.3 (aws-lc-rs), ALPN `http/1.1`, the SNI
  normalized as `Host` is. The SNI must be a custom host; any other SNI, no SNI or a failed read
  ends the handshake with the alert `unrecognized_name` (there is no default certificate).
  - The host's certificate is read from core (`GET /internal/custom-hosts/{host}/certificate`,
    with an edge call in `Kn-System-Call`: ES256 with the assertion key, `typ`
    `kn-edge-call+jwt`, `htu` the exact path, 30 s) on first use, one read per host in flight. It is
    cached only when its generation is still the registry's, up to
    `edge.tls.certificate-cache-entries` hosts (the least recently used goes first), and the
    host's next delivery drops it. A host's key is read at most once per
    `edge.tls.key-read-min-interval-seconds` (default 60): a handshake that needs a read inside
    the interval fails. A certificate past its `notAfter` is never presented.
  - A ClientHello offering `acme-tls/1` gets RFC 8737's challenge certificate, built from core's
    digest (`GET /internal/custom-hosts/{host}/acme-challenge`) on every such handshake, never
    cached.
  - The handshake must finish within `edge.downstream.header-read-timeout-ms`. On every request
    `Host` must equal the SNI, and the host must still be in the registry: otherwise `421`
    (a host that leaves the registry is `421` on connections that stay open).

### Settings applied per connection

The listener reads these when it accepts a connection; a change applies to the next connection:

| Setting | Default | Effect |
|---|---|---|
| `edge.downstream.max-connections` | 10000 | open connections; past it a new connection is closed at accept (about 58 KiB each, plus at most a 64 KiB head) |
| `edge.proxy-protocol.trusted-senders` | `[]` | who may send PROXY |
| `edge.proxy-protocol.header-timeout-ms` | 3000 | how long a trusted sender has for its PROXY header |
| `edge.downstream.header-read-timeout-ms` | 10000 | the whole request head, from accept (or from the next request's first byte); past it the connection closes without an answer |
| `edge.downstream.keepalive-timeout-ms` | 120000 | idle time between requests (longer than Traefik's 90 s backend idle, so Traefik closes first) |
| `edge.downstream.body-read-idle-timeout-ms` | 30000 | one body read; past it the connection closes and the upstream connection is discarded |
| `edge.downstream.write-idle-timeout-ms` | 30000 | one response write; past it the connection closes and the upstream connection is discarded |
| `edge.downstream.linger-ms` | 2000 | after an answer to a request whose body was not read (a `413` on its declared length), how long the edge reads and drops the rest before it closes (lingering close, RFC 9112 §9.6), so the client reads the answer instead of a reset; `0` closes at once |
| `edge.upstream.idle-timeout-ms` | 30000 | a pooled upstream connection's idle time |

Per request, the route's `timeouts` or the `edge.upstream.*` defaults bound connect (`504`),
the response (`504` before it starts) and the request write (`504`). The read timeout bounds
each upstream read, not the whole response, and the edge never buffers or caps a response body:
it passes each chunk on as it arrives, under the downstream write timeout. An `http` route that
sets `timeouts.idleMs` (a module route with `responseMode: stream`, kn-dev spec p4/16, such as a
kn-files download of several GiB) uses it as that per-read bound in place of `readMs`, so a slow
but live download is never cut; core enforces the module's own idle and size limits. A shutdown's
drain (below) can still end a long transfer.

### PROXY and the trust lists

With `KN_EDGE_PROXY_PROTOCOL=required`:

1. A peer outside `edge.proxy-protocol.trusted-senders` is closed at once, before any byte is
   read (`proxy.refused`, reason `untrusted-sender`).
2. A trusted sender must send one PROXY v1 or v2 header within the header timeout, else the
   connection is closed (`missing-header`, `malformed-header`, `header-timeout`).
3. The header's source address is the connection's client; v2 `LOCAL` keeps the socket peer.

`required` with an empty sender list keeps the edge not ready and logs why.

Two lists, both protected platform settings: `edge.proxy-protocol.trusted-senders` (who may send
PROXY) and `edge.trusted-proxies` (whose `X-Forwarded-For` hops are believed, and whose
`traceparent` the edge's span joins). The scheme is never taken from `X-Forwarded-Proto` behind
PROXY: it is `KN_EDGE_PUBLIC_SCHEME`.

### The issuer host

When `KELTA_AUTH_ISSUER_URI` has an empty path (`https://auth.example.test`), its host belongs
to kn-identity: on that host only kn-identity's routes and the tenantless `root` routes (health,
`robots.txt`) answer, and no core route is reachable. Give that host nothing else. With a path
(`https://app.example.test/auth`), requests under the path go to kn-identity on any host, the
path is removed, and the slug stays. RFC 8414's path-inserted metadata URL
(`/.well-known/oauth-authorization-server{issuer path}/{slug}`) reaches kn-identity's
appended form.

## Response headers

The setting `edge.response-headers` maps a profile name to the headers the edge sets on every
response of a route with that profile, replacing the upstream's. A value may hold four
placeholders and no other brace. (kn-dev spec p4/16 C13 retired p4/14's `{isolatedUiOrigin}`
and its `isolated-ui` profile: a stored value that still holds the placeholder breaks this rule,
so the edge logs it and keeps the compiled default until core's migration rewrites it.)

- `{issuerOrigin}`: the issuer base's origin, filled when the settings load.
- `{imageOrigins}` (kn-dev spec p2/05 D11): the origins of the setting `edge.image-origins`
  (`https://host[:port]`, at most 50, default `[]`), space-separated, filled when the settings
  load. With none, the placeholder and the space before it go: the seeded `shell` CSP's
  `img-src 'self' data: {imageOrigins};` becomes `img-src 'self' data:;`. An entry outside the
  setting's schema is left out and logged. An operator who sets `ui.map.image-url` adds its
  origin here; a tenant can never widen the CSP. **Map tiles** (`kn.map`, kn-dev spec p2/45
  R24) are the same: no tile provider is seeded, so maps show their points as a list until an
  operator sets `ui.map.attribution` (the provider's required credit, shown on every map) and then
  `ui.map.tile-url`, an `https://` template with `{z}`, `{x}`, `{y}` and optionally `{style}`,
  `{token}` and `{scale}` (`@2x` on high-density screens), and adds the template's origin here.
  Two examples: MapTiler, `https://api.maptiler.com/maps/{style}/{z}/{x}/{y}{scale}.png?key={token}`
  with `ui.map.style` `streets-v2` and `ui.map.access-token` its browser key; or a self-hosted
  OpenStreetMap tile server, `https://tiles.example.org/{z}/{x}/{y}.png` with
  `© OpenStreetMap contributors`. The public `tile.openstreetmap.org` forbids heavy use by apps.
  `ui.map.max-zoom` (default 19) is the provider's deepest level. `kn.image` attachments load
  from kn-files' presigned download links: add the file store's public origin here too.
- `{connectOrigins}` (kn-dev spec p6/04 C16): the origins of the setting `edge.connect-origins`,
  checked and filled exactly as `{imageOrigins}` (`https://host[:port]`, no wildcard, at most 50,
  default `[]`; an entry outside the schema is left out and logged). The seeded `shell` CSP has
  `connect-src 'self' {issuerOrigin} {connectOrigins};`, which becomes `connect-src 'self'
  <issuer>;` with none. An operator whose file store hands the browser presigned upload URLs
  (kn-files) adds the store's public origin here, since the browser's `PUT` is a `connect-src`
  fetch; downloads are navigations and need nothing. **An install that customized its `shell`
  profile keeps its value**: add `{connectOrigins}` to its `connect-src`, or the setting has no
  effect (`kn migrate` warns while `edge.connect-origins` lists an origin and a stored `shell`
  profile has no `{connectOrigins}`).
- `{scriptHashes}` (kn-dev spec p2/09a → The CSP hash): filled per response from the upstream's
  `Kn-Script-Hashes` header, when it holds 1 to 8 tokens `'sha256-<43 base64 characters>='`
  separated by single spaces. An absent or broken header (a 9th token, another algorithm, a
  directive, a stray quote, the header repeated) fills it with nothing, and the space before
  it goes: `script-src 'self' {scriptHashes};` becomes `script-src 'self';`. A broken header logs a
  `warn` naming the profile, never the value. The edge's own replies (errors, preflights) always
  fill it with nothing.

The seeded `shell` profile's CSP has `frame-src 'none'` (kn-dev spec p4/16 C13): the shell frames
nothing, since a module's UI is catalog views rendered by the shell itself.

The seeded `shell` profile's CSP has `script-src 'self' 'wasm-unsafe-eval' {scriptHashes}`: kn-shell's nginx sends
the hash of the inline import map with each `index.html`. **An install that customized its
`shell` profile keeps its value**: add `{scriptHashes}` to its `script-src`, or the browser blocks
the import map and the shell cannot load its bundles. The edge logs a `warn`, once per profile
and process, when an upstream sends `Kn-Script-Hashes` on a route whose profile has no
`{scriptHashes}`.

P2.16 uses the narrow `'wasm-unsafe-eval'` token for the same-origin formula WASM engine.
It permits WebAssembly compilation while JavaScript `eval`, inline scripts without the
upstream hash, and external script origins remain blocked; Trusted Types remains required.
See the [W3C CSP3 processing rule](https://www.w3.org/TR/2026/WD-CSP3-20261027/).
An installation that customized its shell response-header profile must add
`'wasm-unsafe-eval'` to that profile to use formula previews. Custom profiles are preserved.
Exact packaged-WASM browser/CSP evidence is required separately from Edge header tests.

**The `module` profile** (kn-dev spec p4/06 C11) is the one every module route answers under:
`Content-Security-Policy: sandbox; default-src 'none'; frame-ancestors 'none'`, `nosniff`,
`X-Frame-Options: DENY`, `Cross-Origin-Resource-Policy: same-origin`, `Referrer-Policy:
no-referrer`, `Cache-Control: no-store`, `Pragma: no-cache`, and the `api` profile's
`Strict-Transport-Security` and `Permissions-Policy`. A module answers on the platform's origin,
beside the user's session in the shell, so whatever it sends cannot run script as that origin, be
framed, be read from another site or be cached. **An install with a stored
`edge.response-headers` value keeps its own profiles**, and an unknown profile falls back to
`api`, whose policy has no `sandbox`: add the `module` profile above to the stored value before
any tenant installs a module with routes. `kn migrate` warns while a stored value has none.

**The `static` profile** (kn-dev spec p5/19 C25) is the one the CLI's files (`/cli/**`, route
`cli.files`) answer under: `X-Content-Type-Options: nosniff` and `Referrer-Policy: no-referrer`,
nothing else. No `Content-Security-Policy` and no caching header, so kn-cli's own
`Cache-Control` (`no-cache` on `manifest.json` and `config.json`, `immutable` on release files)
and content type stand. **A stored `edge.response-headers` value without it** falls back to
`api`, whose `Cache-Control: no-store` replaces kn-cli's: add the profile above to the stored
value.

**CORS headers from an upstream.** A profile may not name `Access-Control-*`. On a `cors: edge`
route CORS is the edge's own, and an upstream's `Access-Control-Allow-Origin` is removed. On a
`cors: upstream` route it passes through: kn-identity's routes.

The edge removes every `Kn-*` header (any case) from every upstream response, on every route:
`Kn-` is the edge's namespace in both directions, and a request's `Kn-*` headers are stripped
too (step 3), with one end-to-end exception (`strip::END_TO_END`): a request's
`Kn-Operation-Plan` passes to the upstream unchanged (kn-dev spec p8/06 R12; the upstream reserves
the named plan with core, so the header grants nothing on its own). A `Connection` nomination still
removes it.

## Readiness

Ready once every startup task finished: the `edge.*` settings, the NATS subscriptions, the
tenant registry, the route table (every upstream addressed; `kn-shell` optional), the JWKS (at
least one key), the revocation view (bucket `KN_REVOCATIONS`, created by `kn migrate`), the route
policies, and the PROXY sender list when PROXY is `required`. Before that, every public request
but health and info answers `503`. After ready, a failed reload keeps the current state.

## Shutdown

kn-service owns the timing (`service.shutdown.drain-delay-ms`, default 5000;
`service.shutdown.deadline-ms`, default 30000):

1. SIGTERM: readiness answers `503`; for the drain delay the listener keeps serving and every
   response carries `Connection: close`.
2. The listener stops accepting; idle keep-alive connections close; in-flight requests finish.
3. The audit reporter flushes (Audit reports), then NATS drains; the process exits `0`, or `1` when
   the deadline passes or a second signal comes.

Pingora's own grace settings are inert: no Pingora `Server` runs. A long-lived `sse` stream holds
the shutdown until the deadline; the slice that adds the first `sse` route raises the deadline
and the pod's grace period together. A WebSocket tunnel (a `ws` route, kn-dev spec p2/02) is
in flight too: it holds the shutdown until the deadline, then ends, and the client sees `1006`
and reconnects to another replica. Core closes its sockets with `1012` within its own deadline
first, which ends their tunnels before the edge's. Between those, a tunnel ends after
`edge.upstream.ws-idle-timeout-ms` (default 1 h) without a byte in one direction.

## The assertion signing key

A PEM PKCS#8 P-256 private key; prefer `KN_EDGE_ASSERTION_SIGNING_KEY_FILE` (a mounted secret
stays out of `/proc/<pid>/environ`). Every service verifies with the public keys in
`KN_ASSERTION_PUBLIC_KEYS`. Rotation, in this order:

1. Add the new public key to every service's `KN_ASSERTION_PUBLIC_KEYS`; roll them out.
2. Restart the edge with the new private key.
3. After 30 s (the assertion's lifetime), remove the old public key everywhere.

In `kn serve` (all-in-one) `KN_ASSERTION_PUBLIC_KEYS` may be unset: `main()` hands the signing
key's public key to every in-process verifier.

## kn-identity's keys (JWKS)

The edge refreshes kn-identity's JWKS every `edge.jwks.refresh-interval-seconds` (300) and on an
unknown `kid` (at most every `edge.jwks.min-refresh-interval-seconds`). A failed refresh keeps
the old keys. So a key removed from the set (a compromised key) stays trusted until the next
successful refresh: at most the refresh interval while fetches succeed, and indefinitely while
they fail. **Emergency step:** restart the edge pods; their first JWKS load is a startup task
and must succeed before they are ready.

## Personal access tokens

kn-dev spec p2/01 → Edge; code in `kn-edge-core` `pat`. A `klt_` bearer token on a tenant route
is checked in this order:

1. Shape (`klt_` and 40 letters or digits), else `401 Invalid or expired token`.
2. The `pat.<sha256>` marker in `KN_REVOCATIONS`: `401 Token has been revoked`.
3. The cache: the key is `(tenantId, sha256)`, it holds `edge.pat.cache-max-entries` entries,
   and entries live `edge.pat.cache-ttl-seconds`. A miss calls core's
   `GET /internal/pats/{tenantId}/{sha256}`.
   - A `404` is cached for `edge.pat.negative-ttl-seconds`.
   - A failed call is `503` and is not cached.
4. The cached `expiresAt`: `401 Token has expired`.
5. The owner's principal and the route check, with the Cedar context `amr` = `pat`. The
   platform policy `pat-no-credential-issuance` refuses every route tagged
   `credential-issuance`.

A token of another tenant is not found in the URL's tenant. A `ws` route refuses every PAT.

## Service principal tokens

kn-dev spec p4/02 C23. A module's service principal holds kn-identity's ordinary access token
with `auth_method` `service` (`client_id` `kn-module-host`). The edge verifies it like any access
token (step 10) and then:

- takes `amr` `service` from it, for the route check and the signed `Kn-Assertion`;
- requires the principal's `userType` to be `SERVICE` (and a sign-in token's to be `INTERNAL` or
  `PORTAL`): a mismatch is `401` (`auth.refused` reason `auth-method`);
- refuses it on a `ws` route with `403` (reason `service-ws`);
- refuses it on routes tagged `session-only` or `credential-issuance`, by the seeded policies
  (`amr != "oidc"`).

Disable and uninstall end its tokens through kn-identity's revocation markers and the
principal's `statusChangedAt`, as for any user. `access.denied` labels it `service`.

## Delegated tokens

kn-dev spec p5/01 C11–C14, C18, C19. kn-identity mints a delegated token for a module's install
acting for the signed-in caller: `auth_method` `delegated`, `sub` the caller, `act {sub}` the
install's service principal, `source` the caller's credential it was minted from
(`{type: "access-token", jti}` or `{type: "pat", id}`). Step 10 verifies it like any access token,
then (JWT check 12, `jwt::Delegation`):

- `act` is exactly `{sub}`, a UUID other than `sub` (so no nested `act`); `source` is exactly one
  of the two shapes, each id a UUID. Any other token carrying `act` or `source` is refused too.
- Besides the token's own `j.<jti>`, the source's marker refuses it: `j.<source.jti>` or
  `pid.<source.id>` (written beside every `pat.<sha256>`, kn-dev spec p5/01 C15). A sign-out, a
  PAT revoke or a grant revoke so ends every token minted from it within the view's bound.
- The caller (`sub`) is an `ACTIVE` `INTERNAL` or `PORTAL` principal and the acting principal
  (`act.sub`) an `ACTIVE`, unretired (`retiredAt` null) `SERVICE` principal, with `iat` not
  before either's `statusChangedAt`. Both come from the principal cache under their own
  invalidation epochs (`Principals::authorize_pair`): `kn.inval.principal.<id>` of either drops
  its own binding.
- The route check decides both sides (`TenantPolicies::check_delegated`,
  `authz::delegated_sides`): the caller as themself, and the actor's `delegationProfileId` from
  core's principal answer (never the token, never the actor's own `profileId`) as a grant set
  that always holds `API_ACCESS`. Both policy sets run for each side in the context
  `{amr: "delegated"}`, so `session-only` and `credential-issuance` refuse it. Neither side is a
  platform admin. An actor without a delegation profile is `403`.
- `403` on the realtime socket and on every `sse` route (a stream ends with its credential, and
  kn-service's step 14 names no delegated one), and on every module path but one: the `GET` of a
  module route that declares `delegatedCallers` (kn-dev spec p8/06 R7, p8/05 C9; Craig,
  2026-12-08). Core then checks the calling install's `permissions.delegated.moduleRoutes` consent
  and never forwards the token. Test: `pipeline::tests::delegated_callers_admit_a_delegated_get_only`.

Each check-12 or principal failure is the one `401` with `WWW-Authenticate`
(`auth.refused` reasons `delegated-malformed`, `delegated-source-revoked`,
`delegated-actor-inactive`, `user-not-active`, `revoked`, `auth-method`) and counts
`kn_edge_delegated_refused_total{reason}`: `malformed`, `source-revoked`, `actor-inactive` or
`subject-inactive`; no label names a tenant, a user or a module. The assertion carries `amr`
`delegated` and `act` (the actor), never `cexp`. `access.denied` labels it `delegated` and keys
its window by the actor too; the request span records `amr` and `actor`.

Revocation:

- A revoke reaches every edge through its marker. The marker check runs before the cache and
  evicts each tenant's entry of that hash.
- A `reloaded` config delivery (so every NATS reconnect) drops the whole cache.
- The cache's longest lifetime plus the longest internal call stays below the bucket's
  `max_age` (`pat::tests::cache_ttl_bound_is_below_the_bucket_age`).

Last use: the background task `pat last-used` sends the window's admitted `(tenantId, sha256)`
pairs to `POST /internal/pats/last-used`.

- It sends every `edge.pat.last-used-window-seconds`, and once more at shutdown.
- Each batch holds at most `edge.pat.last-used-max-tokens` pairs.
- A failed batch logs a `warn`, is dropped, and counts in `kn_edge_pat_last_used_dropped_total`.

Metrics:

- `kn_edge_pat_lookups_total{result=hit|miss|not_found|error}`
- `kn_edge_pat_refused_total{reason=shape|revoked|unknown|expired}`

## Quota usage

The edge counts the API calls of each tenant (kn-dev spec p2/06 → Usage): every request it
forwards on an API path (`/{slug}/api/**`) with a resolved tenant adds one to that tenant's
count for the current UTC day. A refused request does not count.

- The background task `quota usage` sends the counts to `POST /internal/quota-usage` as entries
  of the `period` quota `quota.api-calls-per-day`, every `edge.quota.usage-window-seconds` and
  once more at shutdown.
- The count is per tenant, org node and UTC day (kn-dev spec p9/11 R26): the node is the verified
  credential's `nid`, the tenant's root for a call with no binding. Each entry carries it as
  `orgNodeId`; core records the tenant's total and, beside it, the node's row.
- Each call holds at most 1000 entries (the contract's limit).
- A report is a delta, so a batch is sent once. A failed batch logs a `warn`, is dropped, and
  counts its calls in `kn_edge_quota_usage_dropped_total`. The number is advisory: it feeds the
  usage the settings API shows.

## Guest admission

A request with no `Authorization` header on a `guest` route (kn-dev spec p2/25). A request with the header is
checked as on a `required` route; a bad credential is `401`, never a guest.

In this order, the first that answers ends the request:

| Step | Check | Answer |
|---|---|---|
| 1 | The tenant's snapshot or the platform set is closed for any reason, a lost transport included | last known `guest.enabled` true: `503 SERVICE_UNAVAILABLE`, `Retry-After: 1`, at once. Otherwise `401` |
| 2 | The document's `guest.enabled` is false or absent | `401` |
| 3 | The route check as `User::"guest"`, `userType` `GUEST`, `amr` `none`, the `Guest` profile's permissions; platform and tenant sets both allow | a deny or a Cedar error is `401` |
| 4 | `quota.guest-api-calls-per-day`, `quota.guest-records-per-day` | either `null`: `401`. Either unknown (a key not in the registry, a value outside its schema): `503 RATE_LIMIT_UNAVAILABLE`, `Retry-After: 1` |
| 5 | `quota.guest-max-concurrent` (default 4), in flight per tenant in this process | at the cap: `429 RATE_LIMIT_EXCEEDED`, `Retry-After: 1` |
| 6 | One ledger debit | spent: `429`; unavailable: `503 RATE_LIMIT_UNAVAILABLE` |
| 7 | Forward with the `tid`-only assertion. Core decides | |

Every `401` is the edge's `Missing Authorization header`. Steps 1–3 read memory only: no refresh
wait and no `authz-head` call, so a guest grant can take the settle budget to appear, and `401` is
the safe direction. A tenant whose settings layer cannot be read answers `503` before any of
this, as on every route.

Budgets debit through the rate admission ledger (below): a finite budget needs the clock provider.
The edge reads the `quota.` prefix from core's layers for these keys; kn-core owns the
definitions, and all three are protected. A guest request does not count toward
`quota.api-calls-per-day`.

The route policy `guest-not-admin` forbids `admin`-tagged routes to a guest, a second line behind
the route validator. The refusals count under `kn_edge_auth_refused_total{reason=missing}`, as a
missing header does on a `required` route.

## Audit reports

The edge records a signed-in caller its route check denies as `access.denied` in the tenant's
audit log (kn-dev spec p2/11 → Edge reports, Coalescing). It has no database, so the report is
best-effort: a denial answers the same whatever happens to its report, and its loss is counted.

- **What counts.** Only the check's final decision, after confirm-before-deny: the route's
  permission missing (`InsufficientPermissions`) or a policy deciding against the caller
  (`PolicyDenied`). A check that could not decide (`AccessDenied`: a Cedar error;
  `PolicyUnavailable`, answered `503` with `Retry-After: 1`: a closed snapshot, a refresh that
  failed, a lost transport), a refused credential and an upstream's own `403` report nothing.
- **Windows.** One window per tenant, user, client address, route, method, authentication method
  and permission or policy set, for `edge.audit.coalesce-seconds`: a first event at once, a closed
  event with `repeats` after the deadline. `User-Agent` is no dimension. A process holds at most
  `edge.audit.max-open-windows`; opening one past that closes the oldest
  (`kn_edge_audit_windows_evicted_total`). This bounds memory: flood protection is core's `intake`
  lane.
- **Buffer.** At most `edge.audit.buffer-max` items wait. A denial that needs a slot and finds
  none is dropped and opens no window, so the next denial reports it. A repeat needs no slot, and a
  closed event with no slot waits, its window still counting.
- **Flush.** The background task `audit reports` sends `POST /internal/audit-events` every
  `edge.audit.flush-ms`, or at once at `edge.audit.batch-max` items, in batches of at most that
  size, under `edge.internal-call.timeout-ms`. A failed call is retried once with the same body;
  a `400` is not retried.
- **Shutdown.** After intake stopped and the task ended, a step closes every window and flushes
  within the process's shutdown deadline. Under `kn serve` core's loopback listener has stopped by
  then, so this last flush fails and counts as `core-unavailable`; a split install reaches core.
- **Loss.** `kn_edge_audit_dropped_total{reason}` counts items: `buffer-full`, `core-unavailable`
  (two failures, or the shutdown deadline), `malformed` (core's `400`: a bug, so alert on it),
  `invalid` (the catalog refused the event). `kn_edge_audit_reported_total` counts what core took. A
  crash loses what is in memory uncounted. When a batch with a first event is lost, its window's
  closed event says `incomplete` and `lostRepeats`. A closed event dropped with its batch is gone:
  the first event stands alone, and `repeats` is a per-process lower bound in any case.

## Logs and metrics

- Never a token, an assertion, a key, a header value or a query string. Pingora's own error
  lines carry only the method and the path.
- A client that goes away is counted in `kn_edge_downstream_closed_total`, a downstream deadline
  in `kn_edge_downstream_timeout_total{kind=header|body|write}` (with a `request.refused`
  event), not logged as an error. A client that closes in the middle of its request head is
  still logged by Pingora at `ERROR` (docs/pingora.md → Residuals).
- Upstream failures log one `warn` with the route id and the failure kind.
- Every derived module route is the one route `module` in `kn_edge_requests_total`, spans and
  logs (kn-dev spec p4/06 C21): no label carries a tenant, a module id or a route key.
  `kn_edge_module_routes_refused_total` counts tenant documents whose `moduleRoutes` member this
  edge refused (docs/routes.md → Module routes); it should stay at zero.
- **The entry span** (kn-dev spec p5/17 C2): one `edge.request` span per request, the request
  log's row. Attributes: `kn.entry = true`, `kn.request.id` (the `X-Request-Id` the edge set),
  `url.path` (the path only, never the query, at most 2048 bytes), `kn.route`,
  `http.request.method` (kn-dev spec p5/18 C1: a standard method or `_OTHER`, never the raw
  method, `kn_edge_core::metrics::span_method`; it is a span metrics dimension),
  `http.response.status_code`, `upstream`, `amr`, `actor`, and the tenant
  the edge's own route plan resolved, through `kn_telemetry::tenant::record` (never a header):
  every answer after the tenant resolved carries it, the edge's own `401`, `403`, `404`, `413` and
  `429` too. `kn.user.id` is the user of a token the edge verified for that tenant. The pipeline
  hands these over as `Reply.stamp` / `ForwardPlan.stamp` (`kn_edge_core::Stamp`); the adapter
  records them after `trace::join`, since a started span takes no parent.
- **Where a request waits.** The entry span opens before the decision (`Edge::client_trace`
  gives its parent or link first), so its children cover the time before the upstream's own
  span: `edge.decide`, with a child for each step that can wait (`edge.rate.preauth`,
  `edge.tenant.learn`, `edge.module-route`, `edge.tenant.settings`, `edge.authenticate`,
  `edge.rate.postauth`, `edge.guest`), then `edge.upstream.connect` until Pingora holds an
  upstream connection (`reused = true` for a pooled one), with `edge.upstream.resolve` inside it.
  A gap after `edge.upstream.connect` and before the upstream's span is the upstream's own: on
  2026-12-02 it was kn-core's accept queue (kn-dev spec p1/01 C21), not the edge.
- `kn_edge_protected_resource_metadata_total{outcome}` (kn-dev spec p8/07 C16): answers of the
  RFC 9728 metadata route, `ok` or `not-found` (docs/routes.md → OAuth protected resources). No
  label holds a URL, a host, a tenant or a user.
- **Request latency** (kn-dev spec p5/17 C2): `kn_edge_request_duration_seconds{route,method,status}`,
  a histogram in seconds (buckets 1 ms to 30 s), one sample per answer, forwarded or the edge's
  own, from the request head to the response status. `route` is the metrics route label (`module`
  for every derived module route), `method` a standard method or `other`. No tenant label (C8):
  per-tenant latency comes from the entry spans.


P2/13: `edge.robots-txt` changes the next robots response; `edge.upstream.dns-ttl-seconds`
controls reuse of resolved upstream addresses (zero resolves each new connection). Settings
HTTP requests use `edge.internal-call.timeout-ms`, including after a live change. Shutdown's
NATS drain is bounded by the process's remaining deadline. `bootstrap::VARS` is the source of
edge-specific environment declarations for both split edge and kn; unknown KN_* names fail.
API-prefix ownership validation uses kn-routes' embedded contract in both topologies.

P2/14 principal invalidation also protects an RPC reply already in flight: a pre-invalidation
binding cannot authorize merely because its stale answer was refused insertion into the cache.
JWT/PAT route admission and status freshness hold the current cache epoch through the
synchronous policy decision. One bounded refresh may obtain the current profile; failure or
another raced invalidation refuses the request. Authenticated `profileId` comes only from
Core's principal feed. Tenant policy installation/current-grant enforcement remains a separate
pending increment; object grants do not bypass existing platform or PAT route checks.

## Rate admission

Spec: kn-dev `specs/p2/18-rate-limits.md`. Every budget defaults to unlimited but the URL-client
authorize rule (below), and an unlimited path never calls core.

- **Module routes** (kn-dev spec p4/06 C10). A tenant's module routes, its `public` webhook
  routes included, have no address budget by default, as every budget here. One rule of
  `edge.rate-limit.ip-path-budgets` limits every tenant's module routes per client address (the
  path is slug-relative), for example:

  ```json
  [{"surface": "app", "pathPrefix": "/modules", "requestsPerMinute": 600, "burst": 100}]
  ```

  Without it, core's `modules.routes.max-in-flight-public-per-tenant` alone keeps anonymous
  traffic from taking a tenant's other route calls on each core replica. A `klt_` token on a
  module path spends `pat-ip` like on any route that authenticates one.

- **URL clients' authorization requests** (kn-dev spec p8/07 C8, C17). Optional: no rule is
  seeded (amendment 2026-12-02), so a URL client's authorize is unlimited until an operator who
  has installed rate admission (below) adds the rule to `edge.rate-limit.ip-path-budgets`; the
  recommended one is
  `{"surface": "issuer", "pathPrefix": "/oauth2/authorize", "urlClient": true, "requestsPerMinute": 30, "burst": 30}`
  (kn-core `docs/runbooks/rate-admission.md`). Keyed by client address, it matches only a `GET`
  or `HEAD` whose decoded `client_id` starts with `https://`, and every `POST` (the edge reads no
  body; `kn_rate::url_client_request`). The preauth body says so (`urlClient`), so core
  recomputes the same key. A registered client's authorize and the sign-in page spend nothing.
  Without the authority the rule makes every URL client's authorize answer
  `503 RATE_LIMIT_UNAVAILABLE`, so never add it first.

- A finite policy needs the clock provider and `kn rate-admission install`; until then that path
  answers `503 RATE_LIMIT_UNAVAILABLE` with `Retry-After: 1`. Readiness and unlimited paths are not
  affected. `kn rate-admission check` shows the state, and `kn rate-admission clear` writes `null`
  over a finite value with only the database.
- **Node shares** (kn-dev spec p9/11 R17–R22). The postauth body carries the credential's `nid`
  (`orgNodeId`). Core adds a third key when the nearest org node at or above it holds a value of
  `rate.node-share` (an `org-node` setting; a `null` there is no cap for the subtree):
  `node:<that node>`, at the tenant's rate and burst times the share. The edge never computes it
  and the share is not in the edge's revision, so a share change needs no edge reload. A denial
  on it is an ordinary `429` whose `X-RateLimit-Limit` is the node key's burst; the edge holds no
  memo for it, so the next request asks core again. An exempt address omits the bundle, the node
  key with it.
- A denial is `429 RATE_LIMIT_EXCEEDED` with `X-RateLimit-Limit`, `X-RateLimit-Remaining` and, when
  the wait is finite, `Retry-After` and `X-RateLimit-Reset`. A budget of zero has no retry header.
- The guest in-flight cap answers `429` with `Retry-After: 1` and no rate headers.
- `edge.rate-limit.admission-timeout-ms` bounds each call. A timed-out call is `503`; what it
  committed stays spent.
