# P2.13 — Edge and identity knobs (security): settings, declared variables, API prefixes, identity's `413`, tokio

> **Status:** Implementation and development integration merged green: kn-protocol#52/#55/#59, kn-sdk-rust#31, kn-edge#17, kn-core#65, kn-identity#28 and kn-dev#183. Candidate alignment to successful main-push sources and runtime slice acceptance on both topologies remain pending slice39. No tags/releases until Phase 2completion.
> Security slice (README → Security slices; agent guide rule 10). The security paths are kn-edge
> (its settings reads, bootstrap and route-table validation), kn-identity (its settings reads, body
> limit and pages), kn-sdk-rust `kn-routes` (the validator both the edge and `migrate` run), and
> kn-dev `kn/src/identity_commands.rs` and `kn/src/serve.rs` (declared variables). During Phase 2
> their PRs may merge once green (rule 10's Phase 2 exception); preserve exact source commits
> used by candidate consumers with a merge commit. Each PR body
> names the paths it touches. This spec gets the reviewer bot.
> **Repos:** kn-edge, kn-identity, kn-sdk-rust, kn-core, kn-protocol, kn-dev (`kn`, `scripts/`,
> `acceptance/`) · **Extractor session:** subagent of the kn-dev orchestrator session, 2026-11-02 ·
> **Implementer session:** parallel edge_identity_knobs agent, 2026-11-02
> **Reference:** none: today's Kelta is not a reference here (compatibility dropped, Craig
> 2026-11-02). The code read is Kelta Next at kn-edge `cd1be4e` (`v0.1.5`), kn-identity `4f1a515`,
> kn-sdk-rust `b5d4fb2` (`v0.11.5`), kn-core `e3d25b9`, kn-protocol `8cc130f`.

"Spec p1/NN" is a Phase 1 spec in `specs/p1/`; "README" is `specs/p2/README.md`; "p1/04 A" is spec
p1/04's Appendix A. Paths are relative to each repo's root: `ec/` = kn-edge
`crates/kn-edge-core/src/`, `e/` = kn-edge `crates/kn-edge/src/`, `ki/` = kn-identity
`crates/kn-identity/src/`, `ka/` = kn-identity `crates/kn-identity-admin/src/`.

## 1. Scope

Inventory rows: none (README → Carried from Phase 1: spec p1/10 §9 follow-ups 3, 4, 5, 12, 15;
spec p1/09a follow-ups).

Phase 1 left knobs in kn-edge and kn-identity that agent guide rule 1's test flags ("could two
tenants want this different, or an operator want it changed without a deploy?"), and five
follow-ups. This slice:

1. reviews every hardcoded value and every bootstrap variable of kn-edge and kn-identity against
   rule 1 and rule 6, and makes each flagged one a setting, or points it at an existing setting
   (→ The knob review);
2. adds `platform.public-base-url` (p1/04 A), uses the tenant display name on identity pages
   (Craig, 2026-11-02), and narrows
   `identity.authorize.max-request-bytes` (spec p1/10 §9 follow-up 3);
3. lets each service declare its own variables (spec p1/10 follow-up 4): kn-edge publishes its
   `ServiceVars`, `kn` drops `EDGE_VARS`, the split edge drops `split_vars`, and
   kn-identity-admin takes the caller's declarations, so `kn bootstrap` runs in the `kn`
   container;
4. makes the edge and `migrate` validate routes against kn-protocol's `public-api/api-prefixes.yaml`
   (follow-up 5), from one copy in `kn-routes`;
5. gives kn-identity its own body limit and `413` envelope (follow-up 15);
6. drops kn-identity's `tokio <1.54` hold (follow-up 12).

No gate suite moves; the slice's black-box cases are tagged `@p2-13` in `acceptance/edge`,
`acceptance/identity` and `acceptance/platform`.

### The knob review

The extractor read every non-test source file of kn-edge and kn-identity. Each value is one of:
**setting** (new key), **existing setting** (an existing key now also governs it), **bootstrap**
(stays an environment variable: needed before the settings service is reachable, cannot change
while the process runs, or a secret: rule 6), or **fixed** (not a knob: fixed by a standard, a
contract or a security invariant, or derived from another value). Settings already built in
Phase 1 (spec p1/10 → Settings; spec p1/09a, p1/09b) are not repeated.

#### New settings

All platform scope (`allowedScopes: ["platform"]`), not protected. A change applies without a
restart, through the settings layers each service already reads (spec p1/04 → Cache and
invalidation; the `ConfigChanged` handler, rule 3).

| Key | Owner (package) | Schema | Default | Exposure | Replaces | Applies to |
|---|---|---|---|---|---|---|
| `edge.robots-txt` | kn-edge | string, `maxLength` 4096 | `User-agent: *` LF `Disallow: /` | platform | `ec/pipeline.rs` `ROBOTS` | the next `/robots.txt` answer (body as stored, `text/plain; charset=utf-8`) |
| `edge.upstream.dns-ttl-seconds` | kn-edge | integer 0–300 | 10 | platform | `e/proxy.rs` `RESOLVE_TTL` | addresses resolved after the change; 0 resolves on every new upstream connection |
| `identity.password.hash-workers` | kn-identity | integer 0–256 | 0 | platform | `ki/lib.rs` `password::default_workers()` | 0 = half the CPUs the process may use, at least 1 (today's rule). A change resizes the pool's permits: running hashes finish, new ones wait for a permit of the new size |
| `identity.sweep.principal-reads-in-flight` | kn-identity | integer 1–64 | 8 | platform | `ki/sweeps.rs` `PRINCIPAL_READS_IN_FLIGHT` | the next gap sweep |
| `identity.sweep.retry-delay-ms` | kn-identity | integer 100–60000 | 1000 | platform | `ki/sweeps.rs` `NAK_DELAY` | the next failed tenant or principal event (its JetStream `NAK` delay) |
| `platform.public-base-url` | core | string, `maxLength` 2048, the pattern of `platform.ui-base-url` (`^$` or an `http`/`https` URL without userinfo, query or fragment; a trailing slash is ignored) | blank | platform | p1/04 A (`kelta.external-base-url`, core · P2) | readers below |

- **`platform.public-base-url`** is the platform's public origin and base path for links a
  service builds (p1/04 A names its later readers: campaigns, SCIM, OAuth redirects, the module
  issuer). In this slice its one reader is kn-identity's claim page: the "Continue to sign in"
  link goes to `<platform.ui-base-url>/<slug>`, or, when that is blank, to
  `<platform.public-base-url>/<slug>`, or is left out when both are blank (spec p1/09a X4e).
  Its default is blank, not today's `http://localhost:8080` (design call D3).
  `scripts/stack-origin.sh` sets it to the stack's origin, as it already adds that origin to the
  SPA client and `identity.cors.allowed-origins`.
- **Identity page titles:** use the tenant display name only (Craig, 2026-11-02), HTML-escaped,
  on sign-in, claim, forced-change and sign-out pages. A tenantless page keeps its generic page
  title without a tenant suffix. No `platform.product-name` setting is added: there is no reader
  for it. Tenant logo/theme controls remain slice 23.

#### Changed setting

| Key | Was | Now | Why |
|---|---|---|---|
| `identity.authorize.max-request-bytes` | integer 2048–32768, default 8192 | integer 2048–4096, default 4096 | spec p1/10 §9 difference 5: the edge refuses a target over `edge.request.max-target-bytes` (at most 4096), so a `GET` authorization request above 4096 never arrives; a `POST` form above the `GET` bound would accept what the `GET` refuses |

The definition changes in all three copies: kn-protocol's `kn-identity` package, kn-identity's
compiled copy, kn-core's vendored copy. A stored platform value outside the new bounds is read as
the default, and kn-identity logs it once per load, as the edge already does for an
out-of-schema integer (spec p1/10 §9 → Settings design calls). The settings API refuses such a
value on its next write (`maxValue`).

#### Knobs that follow an existing setting (no new key)

| Value | Where | Now governed by |
|---|---|---|
| The settings client's timeout, 2 s | `ec/pipeline.rs` `SETTINGS_CALL_TIMEOUT` | `edge.internal-call.timeout-ms` (the edge's timeout for every other internal call). The first load, before any setting is known, uses that setting's default |
| The settings client's timeout, 5 s | `ki/wiring.rs` `SETTINGS_CALL_TIMEOUT` | `identity.core-call.timeout-ms` (kn-identity's timeout for every other call to core); the first load uses its default (2000 ms instead of 5000: a slow first load is retried by the startup task's backoff, spec p1/01) |
| The NATS drain at shutdown, 10 s | `ec/startup.rs` `NATS_DRAIN_TIMEOUT`; `ki/wiring.rs` `NATS_DRAIN_TIMEOUT` | `service.shutdown.deadline-ms`: the drain gets what is left of the process's shutdown deadline, instead of its own bound inside it |
| kn-identity's request body limit, kn-service's fixed 10 MiB | `ki/lib.rs` (no `body_limit`) | `edge.request.max-body-bytes`, read as core reads it (→ kn-identity's `413`) |

`edge.request.max-body-bytes` is the edge's setting; kn-identity, like core (spec p1/10 §9 →
Fixes 1), reads that key rather than a second one, so the edge and the service always agree.

#### Fixed (not knobs)

| Value | Where | Why fixed |
|---|---|---|
| Code lifetime 300 s | `ki/oidc/mod.rs` `CODE_TTL` | spec p1/09a Q11 (reviewed): a protocol constant; a longer code only weakens it |
| `Kn-Assertion` lifetime 30 s; longest access token 86400 s; access TTL caps 86400 / 3600 s; TTL floor 60 s | `ec/assertion.rs`, `ec/jwt.rs`, `ki/clients.rs` | the edge–service and identity–edge contracts (spec p1/10 check 8a; spec p1/09b) |
| Token size cap 16 KiB; RSA modulus 2048–8192 bits; HMAC key ≥ 32 bytes; bcrypt cost 10 and 72 bytes; PKCE verifier 43–128 | `ec/jwt.rs`, `ec/jwks.rs`, `ki/keys.rs`, `ki/config.rs`, `ki/password/verify.rs`, `ki/oidc/token.rs` | security floors and algorithm or RFC limits |
| Sign-in failure jitter 50 ms | `ki/password/mod.rs` `FAILURE_JITTER_MS` | part of the timing equalization whose knob is `identity.sign-in.min-failure-ms`; tuned with it, never alone |
| `Retry-After: 1` on a `503` | `ec/pipeline.rs` (stale revocation view); `ki/web.rs`, `ki/pages.rs`, `ki/password/change.rs` | a hint, the same on every `503` of the platform (core's `SCHEMA_BUSY` and `DATABASE_BUSY` too) |
| Retry once on a stale pooled connection | `e/listener.rs` `max_retries` | correctness, not tuning (spec p1/10 → Limits: only an idempotent request whose reused connection failed before any byte was sent) |
| CORS allowed methods | `ec/cors.rs` `ALLOWED_METHODS` | the platform's method set (spec p1/10 → Pipeline); the origins, headers and max age are settings already |
| Stripped and forbidden header lists | `ec/strip.rs`, `ec/headers.rs` | security invariants: an operator must not be able to let a client spoof an edge header |
| Listen backlog 1024, accept backoff 50 ms, health body cap 64 KiB, PROXY header sizes | `e/lib.rs`, `e/listener.rs`, `e/proxy.rs`, `e/proxy_protocol.rs` | bind-time or protocol bounds; the kernel's `somaxconn` caps the backlog |
| NATS connect wait at startup 5 s | `ec/startup.rs` `NATS_CONNECT_WAIT`; `ki/migrate.rs` | a startup task retried with backoff until ready (spec p1/01); the orchestrator's probes bound it |
| KV bucket ceilings (`max_age` 3600 / 86400 / 2592000 s), value caps, ticket and pending overheads, the purge marker 60 s | `ki/store/kv.rs`, `ki/oidc/mod.rs`, `ki/session.rs`, `ki/password/forced.rs` | derived from settings' maxima (`identity.authorize.pending-ttl-seconds`, `identity.session.max-age-seconds`, `identity.authorize.max-request-bytes`); a test keeps each ceiling ≥ its setting's maximum |
| Revocation marker margin 120 s | `ki/store/revoke.rs` (an SQL literal) | `kn_nats::buckets::REVOCATION_MARGIN`'s value: the SQL takes it as a bound parameter from that constant instead of repeating it |
| Tenant listing bound 20 s, consumers' `ack_wait` 30 s | `ki/store/kv.rs`, `ki/claim.rs`, `ki/sweeps.rs` | tied to each other (a listing must end before its delivery is redelivered) |
| Discovery's `scopes_supported`, `acr_values_supported`, algorithms and auth methods | `ki/oidc/mod.rs` | what kn-identity implements; scopes follow the `identity.clients` scope enum |
| Refresh cookie name `__Secure-kn_rt` / `kn_rt` | `ki/oidc/refresh.rs` | an `HttpOnly` cookie between kn-identity and itself, path-scoped to the issuer; the session cookie's name is a setting already for the shell's sake |

#### Bootstrap variables (reviewed; all stay)

| Variables | Why bootstrap (rule 6) |
|---|---|
| kn-edge `SERVER_PORT`, `KN_EDGE_HEALTH_PORT`, `KN_EDGE_THREADS`, `KN_EDGE_UPSTREAM_POOL_MAX` | the listeners and the runtime are built at start and cannot change while running |
| kn-edge `KN_EDGE_PROXY_PROTOCOL`, `KN_EDGE_PUBLIC_SCHEME` | the deployment's network shape: they change only with the load balancer, and a settings write must not be able to turn the PROXY requirement off (D4) |
| kn-edge `KN_CORE_URL`, `KN_IDENTITY_URL`, `KN_IDENTITY_INTERNAL_URL`, `KN_SHELL_URL`; kn-identity `KN_CORE_URL`, `KN_IDENTITY_INTERNAL_PORT`; both `KELTA_AUTH_ISSUER_URI`, `NATS_*` | needed before the settings service is reachable |
| kn-edge `KN_EDGE_ASSERTION_SIGNING_KEY(_FILE)`, `KN_INTERNAL_TOKEN`; kn-identity `JWK_SET`, `KN_IDENTITY_HASH_KEY`, `KELTA_BOOTSTRAP_ADMIN_PASSWORD` | secrets (until the vault, Phase 3) |
| kn-identity `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` | a deliberate per-deployment opt-in that no settings write may grant (spec p1/09a Q8) |
| kn-identity-admin `KN_BOOTSTRAP_TENANT_SLUG`, `_TENANT_NAME`, `_ADMIN_EMAIL` | one-shot command input |
| `OTEL_*`, `KN_LOG` | telemetry before anything else starts (spec p1/01) |

### Declared variables (spec p1/10 §9 follow-up 4)

kn-sdk-rust's `kn-config` refuses an unknown `KN_*` variable unless a `ServiceVars` declares it
(`Bootstrap::from_env_with`, `check_declared`).

- **kn-edge declares its own.** `kn_edge_core::bootstrap::VARS: ServiceVars` (service `kn-edge`)
  lists every edge-specific name of `bootstrap::NAMES` with its real rule:
  `KELTA_AUTH_ISSUER_URI` required; `KN_EDGE_PROXY_PROTOCOL` `off|required` (default `off`);
  `KN_EDGE_PUBLIC_SCHEME` `http|https` (default `http`);
  `KN_EDGE_UPSTREAM_POOL_MAX` default `2000`; the two signing-key variables "one of the two"
  (each `required: false`, the format says so); the key value is `secret`.
  Shared `SERVER_PORT` (default8080) and required secret `KN_INTERNAL_TOKEN` remain in SDK SCHEMA,
  which rejects duplicate declarations.
  (Today `kn::EDGE_VARS` marks every name optional and documents `off|optional|required`.)
- **The split edge reads through it.** `kn-edge serve` calls `NatsBootstrap::from_env_with(&[VARS])`
  and parses its own variables from the same environment; `bootstrap::split_vars` and
  `unknown_kn_variables` go, since `kn-config` now refuses an unknown `KN_*` name itself. Exit
  `78` with one line per problem, never a value, as today.
- **`kn` uses the services' declarations.** `kn::DECLARED_VARS` is
  `[kn_identity::config::VARS, kn_edge_core::bootstrap::VARS]`; `kn::EDGE_VARS` goes.
- **kn-identity-admin takes the caller's declarations.** `kn_identity_admin::bootstrap::main_with` and
  `clients::main_with` take `declared: &[ServiceVars]` at the environment boundary and read with
  `from_vars_with(…, declared)` (they pass `&[identity::config::VARS]` today). `kn bootstrap` and
  `kn identity-client-secret` (`kn/src/identity_commands.rs`) pass `kn::DECLARED_VARS`, so both
  run in the `kn` container, whose environment holds the edge's variables:
  `docker compose exec kn /usr/local/bin/kn bootstrap …`. They still read only kn-identity's
  values, and still refuse an undeclared `KN_*` name (`78`). The dev stack's one-shot
  `kn-bootstrap` service stays (it orders first start); the agent guide's "run them without the
  edge's values" goes.

### API prefixes (spec p1/10 §9 follow-up 5)

kn-protocol publishes `public-api/api-prefixes.yaml` (schema `api-prefixes.v1`): each `/api/`
first segment owned by the external contract or by a service other than kn-core, with its
`owner`. Today the edge and `migrate` validate routes against an empty list (fail closed), and
kn-core keeps its own copy for reserved collection names.

- **One copy, in `kn-routes`.** kn-sdk-rust vendors the file as
  `crates/kn-routes/public-api/api-prefixes.yaml` (byte-identical to kn-protocol's, by
  `scripts/vendor-api-prefixes.sh <kn-protocol tag>`, like kn-core's system-module packages) and
  `ApiPrefixes::contract()` parses it once (a test parses it; a malformed copy cannot be
  released). `ApiPrefixes` maps a segment to its owner's name (a string: owners such as
  `kn-files` are not `Service` values yet).
- **The rule** (spec p1/10 → Validation, unchanged in meaning): a route that targets a service
  other than kn-core, on base `root`, tenant-scoped, under `/{slug}/api/<segment>`, is accepted
  only when the list names `<segment>` with that service as `owner`. A handler target is not
  checked.
- **Both validators read it.** kn-edge's registry (`ec/registry.rs`) and kn-core's route step in
  `migrate` (`kn-core/src/edge.rs`) call `kn_routes::validate(&routes, ApiPrefixes::contract())`.
  kn-core's reserved collection names read the segments from `ApiPrefixes::contract()`, and
  kn-core's own copy (`schemas/public-api/api-prefixes.yaml`) is deleted.
- Phase 2's routes are unchanged by this: no Phase 2 route targets a listed segment's owner other
  than through a handler, so every table that passes today passes. A route to an unlisted segment
  stays refused, by `migrate` and by the edge alike.

### kn-identity's `413` (spec p1/10 §9 follow-up 15)

- **Limit.** kn-identity's `Service` gets `body_limit(BodyLimit::per_request(…))` reading
  `edge.request.max-body-bytes` as core does: the URL tenant's effective value (tenant, tier,
  platform, default) on a tenant path, else the platform value, and the platform value when the
  tenant's settings cannot be read. kn-identity reads the key through its settings layers (the
  prefix `edge.request.` joins the ones it reads).
- **Answer.** `Service::payload_too_large` answers kn-identity's JSON:API error document on every
  path (OAuth endpoints and pages included: the limit answers before any route runs): status
  `413`, `Content-Type: application/vnd.api+json`, `Cache-Control: no-store`,
  `Connection: close`, `X-Request-Id`, one error `{"status": "413", "code": "PAYLOAD_TOO_LARGE",
  "title": "Payload Too Large", "detail": "The request body is larger than <n> bytes", "meta":
  {"requestId", "path"}}`, the same code and detail as the edge's and core's (kn-protocol
  `errors.yaml`). It is rendered by kn-identity's one JSON:API error renderer (`ki/web.rs`
  `api_errors`, or `kn-jsonapi`'s renderer once slice 40 lands: spec p2/40 → `Rendered`).
- **Reachability.** The edge enforces the same effective value first, so a client sees this
  answer only when it reaches kn-identity directly or in the instant after a settings change
  reaches one service before the other. `identity.authorize.max-request-bytes` stays the
  authorization request's own, smaller rule (the sign-in error page), checked inside the route.

### tokio (spec p1/10 §9 follow-up 12)

kn-identity's workspace `Cargo.toml` drops `<1.54` (`tokio = { version = "1.48", … }`, as
kn-edge); its `Cargo.lock` and `kn/Cargo.lock` move to the current tokio (`cargo update -p
tokio`), so spec p1/10 M1's `kn` guard runs the edge on the tokio the Pingora fork was patched for.
A `kn` test fails when `kn/Cargo.lock` holds a tokio below 1.54.

### Build order

1. kn-sdk-rust: `kn-routes` (`ApiPrefixes` by owner name, the vendored list,
   `ApiPrefixes::contract()`); merge the source candidate.
2. kn-protocol: the `kn-edge` and `kn-identity` packages' new and changed definitions (→ §7).
3. kn-core: the `platform.public-base-url` definition, the vendored packages, `migrate`'s prefixes and
   reserved names from `kn-routes`; merge the source candidate.
4. kn-edge and kn-identity (in either order): their settings, `VARS`, body limit and `413`, tokio;
   merge source candidates.
5. kn-dev: `kn` on exact source commits, `DECLARED_VARS`, `identity_commands.rs`, the tokio check,
   `scripts/stack-origin.sh` setting `platform.public-base-url`, `CLAUDE.md`.

## 2. Behavior to keep

| # | Rule | Source |
|---|---|---|
| R1 | Each new setting of the table exists with its schema, default, owner and platform scope, and its value takes effect without a restart. | The knob review → New settings |
| R2 | `GET /robots.txt` answers `edge.robots-txt` as stored (`text/plain`); the default is today's body. | New settings |
| R3 | The edge resolves an upstream host again after `edge.upstream.dns-ttl-seconds`; 0 resolves on every new connection. | New settings |
| R4 | `identity.password.hash-workers` bounds the hashes running at once (0 = half the CPUs, at least 1); a lower value lets running hashes finish. | New settings |
| R5 | The gap sweep keeps at most `identity.sweep.principal-reads-in-flight` principal reads in flight; a failed event is redelivered after `identity.sweep.retry-delay-ms`. | New settings |
| R6 | The claim page's sign-in link is `platform.ui-base-url/<slug>`, else `platform.public-base-url/<slug>`, else absent. `platform.public-base-url` refuses userinfo, a query or a fragment. | New settings; spec p1/09a X4e |
| R7 | Tenant identity page titles use the tenant display name only, HTML-escaped; tenantless pages use a generic page title without a fabricated tenant. | New settings |
| R8 | `identity.authorize.max-request-bytes` is 2048–4096, default 4096; a write above 4096 answers `400` `maxValue`; a stored value outside the bounds reads as the default. | Changed setting |
| R9 | The edge's and kn-identity's settings clients time out after `edge.internal-call.timeout-ms` and `identity.core-call.timeout-ms`; their NATS drain at shutdown ends by `service.shutdown.deadline-ms`. | Knobs that follow an existing setting |
| R10 | kn-edge declares its variables (`VARS`) with their real rules; the split edge and `kn` refuse an undeclared `KN_*` name (`78`) and accept every declared one. | Declared variables |
| R11 | `kn bootstrap` and `kn identity-client-secret` run with the `kn` container's environment (kn-edge's variables included) and still refuse an undeclared `KN_*` name. | Declared variables |
| R12 | The edge and `migrate` accept a route under `/{slug}/api/<segment>` to a non-core service only when kn-protocol's list names that service as the segment's owner; both read one copy; kn-core's reserved collection names come from the same copy. | API prefixes |
| R13 | A body over `edge.request.max-body-bytes` sent to kn-identity answers `413` `PAYLOAD_TOO_LARGE` as a JSON:API error document (`application/vnd.api+json`), on every kn-identity path, with the tenant's effective limit. | kn-identity's `413` |
| R14 | `kn/Cargo.lock` holds tokio ≥ 1.54; kn-identity has no upper bound on tokio. | tokio |
| R15 | Every value in "Fixed" stays fixed; the KV bucket ceilings stay at least their settings' maxima; the revocation margin has one definition. | Fixed |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Six new settings (New settings). | Operators: yes (settings API) | rule 1 |
| C2 | `identity.authorize.max-request-bytes` narrows to 2048–4096, default 4096 (was 8192). | Yes: a `POST` authorization request of 4097–8192 bytes now gets the sign-in error page | spec p1/10 §9 difference 5 |
| C3 | kn-identity's body limit follows `edge.request.max-body-bytes` (was a fixed 10 MiB) and its `413` is a JSON:API error document (was kn-service's bare `413`). | Yes, only when kn-identity is reached directly | follow-up 15; spec p2/40 |
| C4 | kn-identity's first settings load times out after 2 s (was 5 s). | No | one timeout per service for calls to core |
| C5 | `kn bootstrap` and `kn identity-client-secret` run in the `kn` container. | Operators: yes | follow-up 4 |
| C6 | Route validation reads kn-protocol's prefix list instead of an empty one. | No (Phase 2 routes are unchanged) | follow-up 5 |
| C7 | `platform.public-base-url` defaults to blank, not today's `http://localhost:8080`. | Operators: yes | D3 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| p1/04 A's kn-edge geo items (`edge.geo.*`, credential `maxmind`, `KN_EDGE_GEO_DB_PATH`) | `edge.geo` is `later` (no Phase 2 slice builds geo) | `inventory/features.yaml` `edge.geo` |
| p1/04 A's `edge.pat.*` and `edge.rate-limit.*`, `identity.rate-limit.login-page-per-minute` | slices 01 and 18 own them | README rows 01, 18 |
| A Retry-After setting, a CORS-methods setting, a backlog variable | not knobs (Fixed) | — |

## 5. Open questions

### Questions for Craig

- **Q1 resolved (Craig, 2026-11-02): tenant display name only.** Identity pages use the tenant's
  display name, HTML-escaped. Do not add the recommended platform.product-name setting;
  tenantless pages keep a generic page title. This explicit user decision overrides the original
  platform product-name recommendation.

### Design calls (recommended; the reviewer may overturn)

- **D1. No second knob for a value an existing setting already governs.** The settings clients,
  the NATS drain and kn-identity's body limit follow existing keys (Knobs that follow an existing
  setting). Fewer keys, and the edge and kn-identity cannot disagree on a body limit.
- **D2. Code lifetime stays fixed** (spec p1/09a Q11, reviewed). The review flags it, but the
  reviewed decision stands; this spec does not reopen it.
- **D3. `platform.public-base-url` defaults to blank.** A wrong default link (`localhost`) in a
  production mail or page is worse than no link; every reader treats blank as "no link" or
  falls back as the reader's spec says. The stacks set it (`scripts/stack-origin.sh`).
- **D4. `KN_EDGE_PROXY_PROTOCOL` and `KN_EDGE_PUBLIC_SCHEME` stay bootstrap.** They describe the
  load balancer in front of the edge, which changes only with a deployment; as settings, a
  platform-admin write could turn the PROXY requirement off and let clients spoof their address.
- **D5. One prefix list, in `kn-routes`.** The edge and `migrate` already share `kn-routes`'
  validator (spec p1/10 finding 9); the list joins it, and kn-core's copy goes, so three readers
  cannot drift. A CI check that the copy equals kn-protocol's is the same open item as spec p1/10
  §9 follow-up 8 (package copies) and is not added here.
- **D6. kn-identity's `413` is JSON:API on every path**, pages included: the limit answers
  before the route, so the service cannot pick an HTML page per route without parsing the route
  first, and the edge's answer for the same request is the same document.
- **D7. Hash workers resize live** through the pool's permits rather than at the next start, so
  the setting obeys rule 3 like every other.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R6 (schema), R8 | `acceptance/platform/tests/settings-api.spec.ts › P2.13 edge and identity settings › each new setting has its definition and default`, `› max-request-bytes is 2048–4096, default 4096`, `› the new settings refuse values outside their schema` | Kelta Next suite (black-box) |
| R2 | `acceptance/edge/tests/routing.spec.ts › P2.13 robots.txt › robots.txt answers edge.robots-txt` | Kelta Next suite (black-box) |
| R3 | kn-edge `proxy::tests::upstream_is_resolved_again_after_the_ttl`, `::ttl_zero_resolves_every_connection` | kn-edge unit |
| R4 | kn-identity `password::tests::lowering_workers_retires_running_permits_before_queued_work`, `::increasing_workers_cancels_retirement_debt`, `::zero_workers_uses_half_the_cpus` | kn-identity unit |
| R5 | kn-identity `it::sweeps::principal_reads_follow_the_setting`, `::failed_event_is_redelivered_after_the_setting` | kn-identity integration |
| R6 | kn-identity `settings::tests::public_base_url_is_used_only_when_ui_base_url_is_blank` | kn-identity unit |
| R7 | `acceptance/identity/tests/sign-in.spec.ts › P2.13 tenant display name › the sign-in page title is the tenant display name`; kn-identity `pages::tests::tenant_titles_are_escaped_and_request_local` | Kelta Next suite; kn-identity unit |
| R8 | kn-identity `settings::tests::live_knobs_use_defaults_and_clamp_legacy_out_of_bounds_values`; platform acceptance above checks the installed contract bounds | unit |
| R9 | kn-edge `pipeline::tests::settings_client_follows_internal_call_timeout`; shared kn-settings `tests/client.rs › http_timeout_is_read_live_for_each_request`, `› live_platform_follows_reload_without_keeping_source_alive`; kn-identity `core_client::tests::every_call_has_a_timeout`; kn-service `shutdown::tests::deadline_aware_steps_share_the_process_deadline` | shared SDK and service tests |
| R10 | kn-edge `bootstrap::tests::vars_declare_every_name_with_its_rule`, `::split_refuses_unknown_kn_variables_and_all_in_one_leaves_that_to_bootstrap`; kn-dev `kn` `tests::the_edge_declaration_lists_every_edge_variable` (`check_declared` clean, no `EDGE_VARS`) | unit |
| R11 | kn-dev `kn/tests/process.rs › bootstrap_provisions_once_and_prints_no_password` (edge variables accepted, unknown variable exits78 without leaking its value) | kn-dev integration |
| R12 | kn-sdk-rust `kn_routes::tests::contract_prefixes_parse`, `::route_to_the_listed_owner_passes`, `::route_to_another_owner_is_refused`, `::handler_target_is_not_checked`; kn-edge `registry::tests::api_prefix_not_in_the_contract_list_is_refused` (now against the real list); kn-core `edge::it::unlisted_api_prefix_fails_the_migration`, `wiring::tests::reserved_names_come_from_the_contract_list` | kn-sdk-rust unit; kn-edge unit; kn-core integration |
| R13 | `acceptance/edge/tests/limits.spec.ts › P2.13 identity body limit › a body over the limit to the token endpoint is 413 as a JSON:API error`; kn-identity `web::tests::oauth_and_page_bodies_use_the_live_limit_and_jsonapi_413` (direct served routes, tenant isolation); Core `settings::it::body_limit_follows_the_edge_setting` and `core_api::routes::tests::composed_payload_too_large_closes_the_connection` | Kelta Next suite; service integration/unit |
| R14 | kn-dev `kn/tests/pingora_fork.rs › tokio_is_current` | kn-dev unit |
| R15 | kn-identity `store::kv::tests::bucket_ceilings_cover_setting_maxima`, `it::revoke::markers_cover_every_live_access_token` (boundaries and TTL derive from the shared margin) | kn-identity unit |
| C1–C7 | as the rules they change: C1 R1–R7, C2 R8, C3 R13, C4 R9, C5 R11, C6 R12, C7 R6 | — |

## 7. Contracts touched

kn-protocol, in the build's first kn-protocol PR (step 2): package data travels with the code
that reads it, and the services compile byte-identical copies.

- `packages/system-modules/kn-edge/platform/setting-definitions.json`: `edge.robots-txt`,
  `edge.upstream.dns-ttl-seconds`.
- `packages/system-modules/kn-identity/platform/setting-definitions.json`:
  `identity.password.hash-workers`, `identity.sweep.principal-reads-in-flight`,
  `identity.sweep.retry-delay-ms`; `identity.authorize.max-request-bytes` 2048–4096, default 4096.
- `openapi/identity/oidc.yaml` and `account.yaml`: a `413` response (the JSON:API error document,
  `errors.yaml` `PAYLOAD_TOO_LARGE`) on every operation with a request body.
- `public-api/api-prefixes.yaml`: read, not changed.

kn-core's own package (`metadata/system/platform/setting-definitions.json`):
`platform.public-base-url`.

## 8. Docs to update

- kn-edge `CLAUDE.md` and `docs/operations.md` (the new settings, `VARS`, the prefix list);
  kn-identity `CLAUDE.md` (settings, body limit, `413`, tokio); kn-sdk-rust `CLAUDE.md`
  (`kn-routes`' list); kn-core `CLAUDE.md`, `docs/errors.md` (the reserved names' source).
- kn-dev `CLAUDE.md`: All-in-one binary (`DECLARED_VARS` from the services, `kn bootstrap` in the
  `kn` container), Dev stack (`stack-origin.sh` sets `platform.public-base-url`).
- `specs/p1/10-edge.md` §9 follow-ups 3, 4, 5, 12, 15 marked done (pointing here);
  `specs/p1/09a-identity-core.md` (`identity.authorize.max-request-bytes`, the claim link's
  fallback); `specs/p1/04-settings.md` Appendix A (`kelta.external-base-url` row: default blank).
- The suites' READMEs (done with this spec); this status line; README's slice row.

### Implementation clarifications

The split edge uses the additive DB-free `NatsBootstrap` declared readers; the full Bootstrap
requires database/encryption configuration and is unsuitable for the edge. Shared SCHEMA names
remain declared once in the SDK. Admin `run` functions already consume parsed Config; declarations
are accepted by `main_with` and Config readers at the environment boundary instead.
The all-in-one Core body policy recognizes every known tenant path, including composed Identity
routes after edge issuer-prefix removal, so tenant body limits agree in both topologies.

## 9. Merged implementation and validation

| Increment | Preserved source / merge | Validation |
|---|---|---|
| [Protocol52](https://github.com/kelta-io/kn-protocol/pull/52), [55](https://github.com/kelta-io/kn-protocol/pull/55), [59](https://github.com/kelta-io/kn-protocol/pull/59) | settings/bounds and413 contracts; required tenant name; generated settings examples | schema/example/type/lint checks green |
| [SDK31](https://github.com/kelta-io/kn-sdk-rust/pull/31) | source `59fd74ab1779a0910c0e5a6a0f92eaee3a0457f9`; merge `7cf0897` | [CI41561498237](https://github.com/kelta-io/kn-sdk-rust/actions/runs/41561498237):300 tests passed,6 existing skips; doc/Clippy/deny/semver/wiring/gate green |
| [Edge17](https://github.com/kelta-io/kn-edge/pull/17) | source `094f190d275d028a8c19e331115a6e8d66626df0`; merge `c35c7c7` | [CI41562115809](https://github.com/kelta-io/kn-edge/actions/runs/41562115809):302 tests passed,0 skips; docs/Clippy/deny/wiring/fork/image/gate green |
| [Core65](https://github.com/kelta-io/kn-core/pull/65) | source `6aa82e07bb30dd0516db09c2ec819536dc4e1856`; merge `27ef1be9734fa89ecc2ce732fa02961b61f294c5` | [CI41568763718](https://github.com/kelta-io/kn-core/actions/runs/41568763718):626 tests passed,1 existing skip; docs/Clippy/deny/semver/image/wiring/gate green |
| [Identity28](https://github.com/kelta-io/kn-identity/pull/28) | source `e1b0e9f67e244cc4bc6a3a31e87ab80eb1b6227f`; merge `81a9ee0e229e98c95bb0950e531931a1e567ae95` | [CI41573254764](https://github.com/kelta-io/kn-identity/actions/runs/41573254764):369 tests passed,1 existing child-process harness skip; docs/Clippy/deny/semver/image/wiring/gate green |
| [Dev183](https://github.com/kelta-io/kn-dev/pull/183) | source `da63b0b11bf2e0057ed41c64bf932de7c63ed9a7`; merge `9f7c3f9c0661117ad4fba2597b2fd16a6bfdf336` | [Rust/image41573411620](https://github.com/kelta-io/kn-dev/actions/runs/41573411620):43 tests passed,0 skips; [acceptance static41573411474](https://github.com/kelta-io/kn-dev/actions/runs/41573411474) tooling/counts/all 7 suite types and [distribution41573411376](https://github.com/kelta-io/kn-dev/actions/runs/41573411376) green |

OpenID conformance [41570054734](https://github.com/kelta-io/kn-identity/actions/runs/41570054734)
passed in 6m58s on Identity `7df234e3faafe74a316fc4aa4eeaeeb7b41d3448`.
The later Identity commits only add/correct tests and fixtures; production code is identical.
Native local linking remains blocked by the unaccepted Xcode license. Local format, locked
metadata, package byte comparisons, Bash syntax and Identity/Platform TypeScript checks passed.
The all-in-one metadata graph had 10 SDK, 14 Core, 2 Edge and 2 Identity packages with one SourceID
per repository. These are temporary development source pins, not final candidate provenance.

### Remaining acceptance and rollout

Slice39 must align the final SDK/Core/service graph to exact main-merge sources with actual
checkout CI proof, build/verify candidate images and run slice13 runtime acceptance on both
topologies. The acceptance workflow above validates test tooling/types/counts; it does not run
the application acceptance suites. The full Phase 2 gate remains open. No tag or release was
created by this slice. After Phase 2completion, coordinated rollout follows Protocol → shared
SDK → Core → Edge/Identity → all-in-one integration, with the web/shell dependency order in the
Phase 2plan and fresh validation for changed release-image digests.
