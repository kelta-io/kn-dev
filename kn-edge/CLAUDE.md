# kn-edge — agent guide

`kn-edge/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). The platform guide is
the root [`CLAUDE.md`](../CLAUDE.md): read it first. Git, CI and releases follow the root guide and
[`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to kn-edge. Paths
below are relative to `kn-edge/` unless they start at the kn-dev root. The slice spec is
[`specs/p1/10-edge.md`](../specs/p1/10-edge.md).

**Security path** (rule 10). All of `kn-edge/` is listed in the root
`.github/security-paths.yaml`, so every PR that touches it gets Craig's review and never
auto-merges.

## Package map

| Crate / path | Owns | Spec |
|---|---|---|
| `crates/kn-edge-core` | the whole request pipeline, the registries, their config handlers and the startup tasks. **No Pingora type, no Pingora dependency** (M10, checked in CI) | p1/10 |
| `pipeline` | **the seam** (below): `RequestHead`, `Edge::decide` → `Decision`, `ForwardPlan`, `Reply`, `ResponseEdits`, `Edge::on_upstream_response`, `Edge::failure_reply`, `ListenerSettings`, `Edge::dispatcher` | Request pipeline |
| `startup` | `register(service, &edge, &nats)`: startup tasks 1–9 (9: the custom-host registry, kn-dev p9/10), the background tasks, the `nats` health check, the NATS drain | Startup, readiness and shutdown |
| `bootstrap` | `EdgeConfig` (`NAMES`, `VARS`, `Topology`): exit `78`, one line per variable, never a value; `IssuerBase`, `UpstreamUrl`, `Upstreams` | Bootstrap config |
| `framing`, `health` | step 1's HTTP/1.1 framing check; which requests go to kn-service's health router | Limits → Framing; Listeners and trust |
| `strip`, `client_ip`, `trace` | steps 3–4: the stripped headers (every `Kn-*` but `END_TO_END`'s `Kn-Operation-Plan`, kn-dev p8/06 R12), the client address and public scheme, a client `traceparent` as a link only | Forwarding → Stripped headers; Listeners and trust |
| `routing`, `tenant`, `registry` | steps 5–7: path hygiene, `Host` normalization, the base, the slug; the tenant registry; the route table (`kn_routes` validator + the address check); a tenant's module routes are matched from its document (kn-dev p4/06, below) | Route registry contract; Tenant resolution |
| `cors`, `limits` | steps 8–9 (the seeded `edge.cors.allowed-headers` covers every header the edge-CORS contracts take, checked by kn-protocol's `scripts/cors-contract.test.mjs`; `cors: public` for the protected-resource metadata, kn-dev spec p8/07 C3); the upstream timeouts and the retry rule | CORS; Limits |
| `resource` | OAuth protected resources (kn-dev spec p8/07 C2–C5): a resource route's URI, its RFC 9728 metadata URL, what a metadata path names (below) | kn-dev p8/07 |
| `jwks`, `jwt`, `revocation` | step 10: kn-identity's JWKS (`/internal/jwks`), access-token checks (`auth_method` `internal`, `service`, `delegated` or `app`, `jwt::AuthMethod`: the token's `amr` is taken from it, never assumed; `service` needs a `SERVICE` principal and `internal`, `delegated` or `app` an `INTERNAL` or `PORTAL` one, else `401`; a `ws` route refuses `service` with `403`, kn-dev spec p4/02 C18, C23; `app`, a connected app's user token, is refused `403` on a `ws` or `sse` route and on an acting module route, kn-dev spec p5/08 C17, except a resource token on its own resource route, kn-dev spec p8/07 C5; check 12, a delegated token's `act` and `source` and the source's `j.`/`pid.` marker, kn-dev spec p5/01 C14, below), the `KN_REVOCATIONS` view (`kn_revocation::RevocationView`; `Revocations::is_revoked(key)`) | Credentials |
| `tree_guard` | the org-tree guard (kn-dev spec p9/04 R11–R13): kn-protocol's `generated/tree-operations.json`, embedded through the crate's link `tree-operations.json` (`kn_routes::tree::TreeTable`); a non-root binding passes only an operation tagged `reach`, `self` or `subtree-admin` of the matched route's owner; `403 ORG_NODE_NOT_ENFORCED` elsewhere (below) | kn-dev p9/02, p9/04 |
| `upgrade`, `credential`, `forward` | `ws` routes: step 7a's WebSocket upgrade check (`400` before the credential); the credential from `Authorization` or one `kn.bearer.` entry of `Sec-WebSocket-Protocol` (`Offered`, never in `Debug`); the forwarded handshake (`Upgrade`/`Connection` set again, the protocols without the bearer entry, no `Sec-WebSocket-Extensions`) | kn-dev p2/02 E2–E10; [`docs/routes.md`](docs/routes.md) → `ws` routes |
| `usage` | API-call usage (kn-dev spec p2/06): each forwarded `/{slug}/api/**` request counts for its tenant, org node (the credential's `nid`, the root with no binding; entries carry `orgNodeId`, kn-dev spec p9/11 R26) and UTC day; the `quota usage` task reports the counts in batches to `POST /internal/quota-usage`; [`docs/operations.md`](docs/operations.md) → Quota usage | kn-dev p2/06 → Usage |
| `pat` | step 10 for a personal access token (kn-dev spec p2/01): shape, the `pat.<sha256>` marker first, the `(tenantId, sha256)` cache over `GET /internal/pats/{tenantId}/{sha256}` (`404` cached briefly, a failed call `503` and never cached), expiry, the batched last-used reports (`POST /internal/pats/last-used`); [`docs/operations.md`](docs/operations.md) → Personal access tokens | kn-dev p2/01 → Edge |
| `admission` | rate admission (kn-dev spec p2/18): the context supervisor, sequences, the deny memo, the five-echo reply check and the rate headers; [`docs/operations.md`](docs/operations.md) → Rate admission | kn-dev p2/18 |
| `guest` | guest admission's budgets (kn-dev spec p2/25): the strict `quota.guest-*` reads, the per-tenant in-flight slots, and `GuestLedger`, implemented by `admission::LedgerGuests`; [`docs/operations.md`](docs/operations.md) → Guest admission | kn-dev p2/25 → Budget |
| `principal`, `authz` | steps 11–12: the principal cache, keyed `(tenant, user, assignment)` and read with the credential's assignment (kn-dev spec p9/02, below), and its invalidations; the Cedar route check (`kn_routes::policies`) in the context `{amr}` (`oidc`, `pat`, `service` for a module's service principal, `delegated` for a delegated token, `app` for a connected app's user token (kn-dev spec p5/08 C17), or `none` for a guest; `Policies::check_as`; a delegated token's two-sided check is `TenantPolicies::check_delegated`, below); a route tagged `session-only` (kn-dev spec p3/05 C11: the platform credentials) answers only `oidc`, by the seeded policy `pat-no-session-only`, and a route tagged `credential-issuance` only `oidc` too, by `pat-no-credential-issuance` (`amr != "oidc"`, kn-dev spec p4/02 C18) | Principal; Route check |
| `assertion`, `headers`, `errors` | step 13's `Kn-Assertion` (ES256, kid = RFC 7638 thumbprint; `amr` `oidc`, `pat`, `service`, `delegated` or `app`, from the credential, and `act` with `delegated`; `nid` and `aid` exactly with `sub`, kn-dev p9/02 R26; `cip` the resolved client address, canonical, on every assertion, kn-dev p2/11 C16; on a `ws` or `sse` route also `cexp`/`cjti`, the token's `exp`/`jti`, kn-dev p2/02 E10, p4/06 C10; on an acting module route the source credential, `cexp` with `cjti` or, for a PAT, `cpid`, kn-dev p5/01 C13; on a route tagged `credential-source` a PAT's `cexp`/`cpid` or an app token's `capp` (its client id), kn-dev p6/09 C2, `pipeline::names_credential`); step 14's response-header profiles, their placeholders `{issuerOrigin}`, `{imageOrigins}`, `{connectOrigins}` (kn-dev p6/04 C16, `edge.connect-origins`) and `{scriptHashes}` (p4/16 C13 retired `{isolatedUiOrigin}`; the shell profile has `frame-src 'none'`), the response's `Kn-*` strip and, off `cors: upstream` routes, the upstream's `Access-Control-Allow-Origin`; the error document (kn-sdk-rust `kn-jsonapi`) and its media type | Forwarding; Responses; kn-dev p2/09a |
| `settings`, `clients`, `cache`, `audit`, `metrics` | the `edge.*` definitions and typed readers; core's and kn-identity's internal clients; the TTL cache; security events; meters (`kn_edge_request_duration_seconds`, kn-dev spec p5/17 C2: `Edge::record_duration`, called by the adapter for every answer) | Settings; Internal calls; Observability |
| `audit::coalesce`, `audit::reporter` | `access.denied` (kn-dev spec p2/11): the volatile windows (first and closed events, a window opens only with a buffer slot; `authMethod` `jwt`, `pat`, `service`, `delegated` or `app`, a delegated denial keyed by its actor too); the buffer, the `audit reports` task and the shutdown flush to `POST /internal/audit-events` (retry once, drop new); [`docs/operations.md`](docs/operations.md) → Audit reports | kn-dev p2/11 → Edge reports, Coalescing |
| `crates/kn-edge-core/package/` | the kn-edge system package: `routes.json`, `route-policies.cedar`, `platform/setting-definitions.json` (compiled in as the settings fallback). A link to kn-protocol `modules/kn-edge/package/` (kn-dev spec ops/monorepo D6): one file each | Route registry contract; Settings |
| `crates/kn-edge` | the Pingora adapter and the split binary `kn-edge [serve]` (below) | Pingora |
| `listener` | the public listener as a kn-service `Intake`: its own accept loop, the connection cap, PROXY, Pingora's HTTP/1 session loop, the head deadline and keep-alive wait, the drain; `ServerConf` built in code | Listeners and trust; Limits → Downstream deadlines |
| `proxy` | `EdgeProxy`, the `ProxyHttp` impl: every hook calls the seam; the upstream peer and pool; `failure_reply` for every transport failure; `early_reply` for every refusal Pingora makes before a filter (fork patch (e)); M5's error-log suppression | the seam |
| `proxy_protocol` | PROXY v1/v2 (`ppp`): trust before any read, the header timeout, exact reads | M3 |
| `trace`, `cli` | the request's entry span (kn-dev spec p5/17 C2: `kn.entry`, `kn.request.id`, `url.path`, `kn.route`, the tenant and `kn.user.id` from `Stamp`, after `join`), opened before `Edge::decide` (`Edge::client_trace` gives its parent or link first) so its children show where a request waits: `edge.decide` and, inside it, `edge.rate.preauth`, `edge.tenant.learn`, `edge.module-route`, `edge.tenant.settings`, `edge.authenticate`, `edge.rate.postauth`, `edge.guest`; then `edge.upstream.connect` (`reused`: a pooled connection) with `edge.upstream.resolve`; the upstream `traceparent`; `kn-edge [serve]` | Observability; Bootstrap config |

Deep dives: [`docs/routes.md`](docs/routes.md) (the route table), [`docs/pingora.md`](docs/pingora.md)
(the fork, its patches, the residuals and the fallback), [`docs/operations.md`](docs/operations.md)
(bootstrap values, listeners, PROXY, readiness, shutdown, key rotation).

## The seam (kn-edge-core ↔ adapter)

The adapter turns each request head into a `RequestHead` and acts on what `Edge::decide` says.
It decides nothing itself.

- `RequestHead { method: String, target: Vec<u8>, version, headers: HeaderMap, peer, proxy_source,
  chunked, content_length, tls_sni }`: the method token and the raw target as received; `proxy_source` is
  the PROXY header's source when there is one; `tls_sni` the normalized SNI of a connection on the
  custom hosts' TLS listener (kn-dev spec p9/10 R22), else `None`.
- `Edge::client_trace(&head) -> Option<ClientTrace>`: step 4's trace decision before `decide`, so the
  adapter's entry span covers the decision (`None` for a health or info request, not traced).
- `Edge::decide(&head, Phase) -> Decision` (async). `Phase` is `Starting`, `Ready` or
  `Draining`, read from `kn_service::Readiness` per request.
  - `Decision::Health`: serve the request with kn-service's health router
    (`IntakeContext::health`). Only `GET`/`HEAD` on `/actuator/health`, `…/liveness`,
    `…/readiness` and `/actuator/info`, before the route table and before readiness.
  - `Decision::Reply(Reply { status, headers, body, close, stamp })`: write it; close the
    connection when `close`. `stamp` (and `ForwardPlan.stamp`) is what the entry span records:
    the route, the resolved tenant, the verified user, the request id and the metrics label
    (kn-dev spec p5/17 C2).
  - `Decision::Forward(Box<ForwardPlan>)`: forward the request as follows.
    - Connect to `plan.upstream` (`host:port`).
    - Send `plan.method` and `plan.target` byte for byte.
    - Call `plan.apply_request_headers(&mut headers)`. It removes `plan.remove` (the stripped
      headers, the client's `traceparent`/`tracestate`, and `Authorization`/`Cookie` unless the
      route forwards credentials). Then it sets `X-Request-Id`, `X-Forwarded-For`,
      `X-Forwarded-Proto`, `X-Forwarded-Host` and, on tenant routes, `Kn-Assertion`. `Host` is
      kept.
    - Send the edge span's own `traceparent`. `plan.trace` says whether the client's context is
      the parent (trusted proxy) or only a link.
    - Stream the body, at most `plan.max_body_bytes`, and use `plan.timeouts`.
    - Retry only when `plan.retry_idempotent`, and only on a stale pooled connection.
    - Refuse an upgrade when `plan.deny_upgrades` (every route but a `ws` one). On a `ws` route
      allow it, bound each direction of the tunnel by `plan.timeouts.idle`, and tunnel after the
      upstream's `101`; any other status is a normal response (kn-dev spec p2/02 E8).
- When the upstream answers: `Edge::on_upstream_response(&plan, status, &headers)`. On `Pass`, take
  `plan.response.for_upstream(&headers)` (`ResponseEdits`) and apply it: remove its `remove` (every
  `Kn-*` header of the upstream response, on every route) and the names it sets, then `set`, then
  `append`. `for_upstream` fills the profile's `{scriptHashes}` from the upstream's
  `Kn-Script-Hashes` (`headers::script_hashes`: 1 to 8 `'sha256-…='` tokens, else nothing; a
  broken header logs a warning without its value) and warns once per profile when a profile
  without `{scriptHashes}` gets the header (kn-dev spec p2/09a C5, X5, X6; docs/operations.md →
  Response headers). `ResponseEdits::apply(&mut HeaderMap)` does the same on a `HeaderMap`. On
  `Refuse(reply)` (a `101` on a route that denies upgrades), drop the upstream connection and
  write `reply`. A `101` on a `ws` route passes with its own headers: only its `Kn-*` headers go
  and `X-Request-Id` is added (no profile, so a draining `Connection: close` never breaks it).
- When the transport fails before the response: `Edge::failure_reply(&plan, Failure)`.
  - `ConnectRefused` and `Reset` answer `502 UPSTREAM_UNAVAILABLE`.
  - `ConnectTimeout`, `ReadTimeout` and `WriteTimeout` answer `504 UPSTREAM_TIMEOUT`.
  - `BodyTooLarge` answers `413` and closes both connections.
- After every forwarded request, call `Edge::record_response(&plan, status)` with the status the
  client got. The edge's own replies are counted inside `decide`.
- When Pingora refuses a request before any filter (the fork's `early_error_response`: a head it
  cannot parse or validate, one over its 64 KiB cap, `CONNECT`): write
  `Edge::early_reply(EarlyRefusal, Option<EarlyHead>, client)`. It answers the envelope with the
  `api` profile and `Connection: close` (`400` `BAD_REQUEST` or `INVALID_PATH`, `431`, `405`), so
  no answer is Pingora's bare one.
- Per accepted connection: `Edge::listener_settings()`. It holds the PROXY mode and trusted
  senders, the header timeout, the connection cap, keep-alive, the header-read, body-idle and
  write-idle deadlines, the upstream idle timeout and the header byte limit.
- Wiring in `main()`:
  - `Edge::from_config(&EdgeConfig)`.
  - `startup::register(Service::new(..), &edge, &nats)` before any listener serves.
  - The adapter's listeners run under `kn_service::Process`.

## The adapter (`crates/kn-edge`)

- `kn_edge::service(&edge, &nats, listener, &AdapterOptions)` is the whole edge as a kn-service
  `Service`: no axum route, the public listener as an `Intake` (`kn_edge::intake`), then
  `startup::register`. `kn_edge::bind(addr)` binds the public socket inside the runtime. The
  split binary (`cli.rs`) and kn-dev's `kn` both build it; `kn` also hands
  `edge.signer().public_key_pem()` to its in-process verifiers.
- `kn-edge serve` (the default): `read_split()` (exit `78`), then `kn_service::serve_with`:
  telemetry, the health listener on `KN_EDGE_HEALTH_PORT`, `KN_EDGE_THREADS` workers, SIGTERM.
- The listener owns the accept loop (`listener.rs`). Per connection it reads
  `Edge::listener_settings()`, applies the cap, PROXY, and builds a Pingora `ServerSession` per
  request: header reads unbounded inside Pingora (`set_keepalive(Some(0))`) and bounded by the
  head deadline outside it; body reads and writes by Pingora's per-I/O timeouts. On
  `IntakeContext::stop` it stops accepting, closes idle connections and waits for in-flight
  requests (`TaskTracker`).
- `ws` routes (kn-dev spec p2/02): the peer allows the upgrade only there; Pingora tunnels after
  core's `101`, with fork patch (f) ending the tunnel only on an upgraded body's end (M2:
  `proxy_it::ws_burst_2000_no_resets`, zero resets in 2,000 sockets). The tunnel keeps its
  connection slot and ends at `edge.upstream.ws-idle-timeout-ms` without a byte, or at the
  shutdown deadline.
- `EdgeProxy` (`proxy.rs`) maps Pingora's hooks to the seam. The connection's peer and PROXY
  source reach each request through Pingora's connection user context. `fail_to_proxy` writes
  only edge replies (`Edge::failure_reply` or the refusal), never Pingora's;
  `early_error_response` (fork patch (e)) writes `Edge::early_reply` for what Pingora refuses
  before any other hook; a downstream error is counted, not answered; `suppress_error_log` keeps
  both out of Pingora's `ERROR` log; `request_summary` prints the method and path only.
- Pingora's `ServerConf` is built in code: `threads = 1` (the pool is
  `upstream_keepalive_pool_size × threads`), `max_retries = 2` (one retry), the grace fields
  inert.

## Rules of kn-edge

- **Pingora only in `crates/kn-edge`.** No Pingora type in kn-edge-core's API or dependencies:
  the root test `kn_edge_core_has_no_pingora_dependency` (`kn/tests/monorepo.rs`) fails otherwise. A Pingora upgrade replaces the adapter, nothing else.
- **Every Pingora crate comes from the fork** `kelta-io/pingora`, through `[patch.crates-io]` in
  the kn-dev root `Cargo.toml`, the one workspace (`kn/tests/pingora_fork.rs` reads the lock
  file). Never add a Pingora crate without its patch line. A Pingora bump needs the fork rebased and `proxy_it::smuggling_corpus` green
  ([`docs/pingora.md`](docs/pingora.md)). There is no tokio cap.
- **Build Pingora's `ServerConf` in code.** Never load a Pingora YAML file:
  `deny.toml` ignores the `unsafe-libyaml` advisory on that ground.
- **Edge errors are JSON:API documents, rendered by `kn-jsonapi`** (spec p2/40 A24):
  `errors::render` builds `ErrorObject`s and calls `kn_jsonapi::errors`, never its own JSON.
  Every refusal on an API path (`/api/**`, `/{slug}/api/**`, absolute-form targets by their
  path) or with no parsed head answers `application/vnd.api+json`, whatever `Accept` says
  (`errors::answers_json_api`); other paths (shell pages) answer the same document as
  `application/json` unless `Accept` names JSON:API. `errors::tests::always_json_api` covers
  each refusal.
- **Registries change only in `ConfigChanged` handlers** (rule 3; `Edge::dispatcher`). The
  startup loads run once, after the subscriptions exist; afterwards only the handlers swap the
  tenant registry, the route table, the policies, the settings and the principal cache. A
  handler error returns `Err`, so the dispatcher redelivers `reloaded`. A lower `version` (route
  table, policies) is ignored.
- **Never log a token, an assertion, a key or a header value.** `RequestHead`, `ForwardPlan` and
  `Signer` print no header value, no query and no assertion in `Debug`. Audit events name the
  reason, never the credential.
- **`PolicyDenied` and `InsufficientPermissions` are decisions; `AccessDenied` and
  `PolicyUnavailable` are not.** The first three answer `403`, but only a decision is an
  `access.denied` audit event (kn-dev spec p2/11). A Cedar error on a usable snapshot stays
  `AccessDenied`. A snapshot that cannot decide now (transport disconnected, follower
  resynchronizing, tenant entry or document not loaded, closed or below its minimum, platform set
  closed) is `PolicyUnavailable`: `503 SERVICE_UNAVAILABLE` with `Retry-After: 1`, never `403`
  (kn-dev spec p2/14 → Convergence window). `Edge::authorize_confirmed` waits on a pending refresh
  and checks again when the snapshot published during the check, so a convergence never stands as
  a deny. `Edge::report_denial` runs on the check's final answer, after confirm-before-deny. The
  report never changes or delays an answer: `Reporter::record` takes a short lock and makes no call.
- **Fail closed.** A refused first route table, policy set or a missing bucket keeps the edge
  not ready. A slug the registry does not hold is asked of core once (`Tenants::learn` →
  `tenant::Learned`): only core's confirmed not-found is `404 TENANT_NOT_FOUND`; a failed or
  timed-out call (or a registry not loaded) is `503 SERVICE_UNAVAILABLE` with `Retry-After: 1`
  and is not remembered as unknown (`tenant::tests::a_core_failure_during_learn_is_unavailable_and_not_remembered`,
  `pipeline::tests::a_core_failure_while_learning_a_slug_is_503_never_404`). Any Cedar construction or evaluation error is `403 Access denied`; a snapshot that
  is not usable is `503`, and neither is ever an allow. A setting outside its schema reads as the
  compiled default.
- **Tests use fake names only** (`acme`, `app.example.test`, `auth.example.test`); keys are
  generated at test time (`testing.rs`).

## Test commands

From the kn-dev root, one crate at a time (never the whole workspace locally;
`python3 scripts/affected.py --base origin/main` prints what a change affects):

```bash
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -p kn-edge-core -p kn-edge -- -D warnings
cargo nextest run --locked --all-features -p kn-edge-core -p kn-edge
cargo test --locked --doc -p kn-edge-core -p kn-edge
cargo deny check
cargo nextest run --locked -p kn --test pingora_fork --test monorepo   # the fork and the seam
```

The NATS tests (`revocation::tests::*`, `startup::tests::*`, kn-edge's `smoke` and
`shutdown_it`) start their own NATS 2.11 container through `kn_nats::testing::NatsServer`
(Docker). Stub upstreams run on loopback. CI runs these crates as the `edge` shard of the root
`.github/workflows/ci.yml`, with NATS; the fork and seam tests run in the `kn` shard.

kn-edge's integration tests (`crates/kn-edge/tests/`, harness in `tests/common/mod.rs`):

- `proxy_it`: the public listener in process (a loaded `EdgeBuilder` edge under
  `kn_service::Process`), a raw HTTP/1.1 client and a raw upstream that records every request
  byte for byte. Each test sets its own settings and upstream behaviour. `Action::Upgrade`
  answers a `101` (`common::switching_protocols`) and echoes every byte after it: the `ws`
  tests (`ws_*`, `non_101_from_core_passes_through`) use it with `common::ws_handshake`.
- `assertion_e2e`: an upstream with kn-service's `Verifier` accepts the edge's assertion.
- `smoke`, `shutdown_it`: the built binary (`CARGO_BIN_EXE_kn-edge`) over NATS, a stub core
  (internal API and forwarded requests) and a stub kn-identity; SIGTERM through `kill`.
  `Binary::start_with` changes the fakes before the binary loads from them.
- `kn-edge-core`'s `testing` feature exposes the fakes, the stub routers
  (`EdgeBuilder::core_router`, `identity_router`) and the log capture to these tests.

```bash
cargo nextest run -p kn-edge --test proxy_it          # the adapter, in process
cargo nextest run -p kn-edge --test smoke --test shutdown_it   # the binary (Docker for NATS)
```

## Image

The image build holds an exclusive target-cache mount through source-input refresh, Cargo
build and binary copy. All context files except cached target artifacts get fresh mtimes, so
another branch's newer fingerprints cannot select stale local code (kn-dev p2/39).

`Dockerfile` builds the `kn-edge` image (kn-dev spec p1/12, D4): the split binary `kn-edge` (`serve`
by default) as a static musl binary on distroless, plus busybox's `wget` for a compose healthcheck;
it exposes 8080. A split install and kn-dev's split and gate stacks run it; `distribution.yaml` pins
it by digest.

- **CI:** the root `ci.yml`'s `Images` job builds it with the kn-dev root as the context and, on a
  push to `main` that changed its inputs, pushes `ghcr.io/kelta-io/kn-edge:<commit sha>`. The
  service has no version or tag of its own: a platform release (`release.yml`, kn-dev spec
  ops/monorepo D8) is one kn-dev commit plus its image digests.
- **No private dependencies:** every input is in the tree or on crates.io (the Pingora fork is
  public), so the build needs no SSH key and no token.
- **Locally**, from the kn-dev root:

```bash
docker build -f kn-edge/Dockerfile -t kn-edge .
```

## Phase 2 edge knobs

The edge declares its bootstrap names in `kn_edge_core::bootstrap::VARS`; shared SCHEMA
variables are not redeclared. The database-free split binary uses NatsBootstrap's declared-name
validation and the same edge parser, without requiring DB/encryption credentials. kn's
commands pass this declaration next to identity's. There is no split_vars/unknown-name copy.

robots.txt reads `edge.robots-txt` on every request (HEAD retains the stored byte length).
`/.well-known/apple-app-site-association` (handler `apple-app-site-association`, spec p8/02 R51)
reads `native.apple.app-ids` the same way (the `native.apple.` prefix is in `settings::PREFIXES`):
`404` while it is empty, else the ids as `applinks` on `/*` and as `webcredentials`, cached for
an hour.
Upstream resolution reads `edge.upstream.dns-ttl-seconds` per connection; zero bypasses cached
answers. The settings client's timeout follows `edge.internal-call.timeout-ms` through a weak
live platform view. NATS drain receives only the remaining process shutdown budget. Route
validation reads `kn_routes::ApiPrefixes::contract()`, shared with migrate and reserved names.
The SDK crates are path dependencies of the one workspace.

## P2/14 principal binding prerequisite

Edge Principal consumes authenticated Core `profileId`. JWT and PAT route decisions run
inside the existing principal-cache invalidation epoch, covering policy evaluation and JWT
status freshness rather than cache insertion alone. A raced RPC reply is discarded and one
bounded refresh obtains the current binding; another race or refresh failure denies. Tenant
policy/current-grant compilation remains pending; this increment does not claim P2/14 or
acceptance completion. No Phase2 tags/releases.

## P2/14 closed admission and startup order

P2/14 closed tenant admission emits the existing bounded internal `authz.error` audit event
with a static stage. Snapshot unavailability records only ready/usable, installed/minimum
revision and local/follower epoch integers; it excludes principal IDs, grants, policy text and
credentials. It distinguishes observed invalidation from an actual Cedar policy denial during
real-process integration diagnosis; publicly, the first answers `503` with `Retry-After: 1`
(`PolicyUnavailable`) and only the second `403`.

P2/14 startup ordering: before Edge creates its config consumer, its supervised startup task
checks Core's existing usable tenant-policy exports. Production Core makes those usable only
after draining its captured historical outbox prefix. The preflight closes admission, validates
and discards documents, retains only their maximum revision watermark, and never installs
or reopens a snapshot. Edge then subscribes and
performs the existing authoritative ALL load before Ready. Historical bootstrap messages
therefore precede this subscription instead of replaying behind Ready; live changes after
subscription still invalidate and reload through the existing handlers. No request fetch,
notification suppression, new endpoint, grace period or last-good fallback exists.

P2/14 tenant-policy catch-up: only actual HTTP503 policy responses retry inside one
`edge.internal-call.timeout-ms` budget, separated by `edge.tenant-policies.retry-delay-ms`.
The target remains invalidated; ordinary requests never fetch policies. Other statuses, parse
errors, timeout exhaustion and genuine follower loss retain fail-closed recovery.

Keep one SDK SourceID throughout Edge and its composed consumers (kn-sdk-rust v0.19.0 at P2/25).
This source update does not establish Identity/Core17 runtime acceptance; the earlier
SDK486678 Edge68a1088 artifact remains a distinct qualified source for the repair cohort.

## P4/06 module routes

kn-dev spec p4/06 C8–C12; [`docs/routes.md`](docs/routes.md) → Module routes.

- `TenantPolicyDoc.module_routes` is the tenant document's `moduleRoutes`: optional (the edge
  deploys first), kept raw, then checked with `kn_routes::module::check_document` and compiled
  last in `Compiled::compile` (`tenant_policies::ModuleRoutes`). A refused member is `Refused` on
  its own: the document still loads, module paths answer `503`, and
  `kn_edge_module_routes_refused_total` counts it. `tenant-modules` is in `INPUT_NAMES`.
- Step 7: `Edge::module_route` runs when the table's match is the `module-routes` handler
  (`core.modules.routes`). Keep its order: preflight to step 8, anonymous `401` unless a `public`
  route matches, `404` for any miss, and the one refresh only after the credential verifies.
  `TenantPolicies::module_routes` never waits and never calls core: do not route an anonymous
  request through `settled` or `confirm_behind`.
- The derived route is then the route of every later step. `is_module_route` (owner
  `module:<id>`) refuses a module's principal token (`AccessToken::is_module_principal`: `amr`
  `service` with `client_id` `kn-module-host`, reason `service-module-route`); a connected app's
  machine token (`service`, its own `client_id`) passes like any caller (kn-dev spec p6/02 C6,
  `pipeline::tests::a_machine_token_reaches_a_module_route`). `Kind::Sse` refuses a PAT and signs `cexp`/`cjti`, as
  `Kind::Ws` does. `pat_claim` treats the handler's match as a route that authenticates a PAT.
  `errors::is_api_target` takes a second segment `modules`; `ApiCalls` skips `public` derived
  routes; `ForwardPlan.route_id` and the metrics label are `metrics::MODULE_ROUTE_LABEL`.
- The `module` response-header profile is in the package seed. There is no module upstream:
  `kn_routes::Service` stays closed, and a derived route targets `kn-core`.
- Tests: `testing::module_routes()` and `FakeCore::set_module_routes`;
  `routing::tests` (the match), `pipeline::tests` (each step), `tenant_policies::tests` (the
  member), `proxy_it::module_sse_route_streams_under_the_module_profile`,
  `module_route_metrics` (the metric values through an in-memory exporter: a derived route under
  `module`, a miss under `core.modules.routes`, one `kn_edge_module_routes_refused_total` per
  refused member; a test binary of its own because it installs the global meter provider).

## P4/16 no module code UI

kn-dev spec p4/16 C13 retired p4/14's isolated host: there is no `isolated-ui` base, no
`edge.isolated-ui.origin` setting, no `{isolatedUiOrigin}` placeholder and no `isolated-ui`
profile, and `/{slug}/module-ui` is an ordinary tenant path (the shell's catch-all). The seeded
`shell` profile has `frame-src 'none'`; `kn.html-document`'s frame is a `srcdoc` document, which
`frame-src` does not govern. A stored `edge.response-headers` value that still holds
`{isolatedUiOrigin}` breaks the brace rule, so the edge logs it and keeps the compiled default
until kn-core's migration rewrites it.

- `Profiles::upstream_templates` holds the values that hold `{scriptHashes}` (filled per upstream
  answer); `has_script_hashes` drives the unused-hash warning. `ResponseEdits.upstream_allow_origin`
  (`route.cors == Cors::Upstream`, kn-identity's routes) keeps an upstream's
  `Access-Control-Allow-Origin`; every other route removes it.
- A module route whose `responseMode` is `stream` (a download) derives `timeouts.idleMs`
  (`kn_routes::module::STREAM_IDLE_MS`) on a `kind: http` route: `limits::timeouts` makes it the
  per-read upstream timeout instead of `readMs`, so core's stream limits (the idle and total
  timeouts, the size cap) decide, never the edge's read timeout. The proxy never collects,
  compresses or caps a response body: Pingora passes it through, bounded per read upstream and per
  write downstream.
- Tests: `headers::tests::shell_frame_src_is_none`, `routing::tests::no_isolated_base`,
  `routing::tests::upstream_allow_origin_passes_only_on_cors_upstream_routes`,
  `limits::tests::http_routes_with_an_idle_timeout_read_by_it`.

## P2/25 guest admission

`Auth::Guest` with an `Authorization` header is `required`, whatever the header holds. With none,
`Edge::admit_guest` runs after step 12: `TenantPolicies::guest_gate` (the closed-snapshot answer,
`guest.enabled`, the route check as the fixed `User` `guest`), then the budgets, then the forward
with today's `tid`-only assertion. `guest_gate` never waits and never calls core: do not route it
through `settled` or `confirm_behind`, since anonymous callers could then hold connections open
and drive `authz-head`. `Entry::guest_last_known` survives closures, so `503` and `401` stay
apart. The document's `guest` is optional until a later release; core sends it only after this
edge is deployed. `core.api` stays `required` until spec 18's ledger exists, so this branch is
dormant. Spec 18's `admission::LedgerGuests` implements `guest::GuestLedger`. `RATE_LIMIT_EXCEEDED`
and `RATE_LIMIT_UNAVAILABLE` are spec 18's codes.

## P2/11 security audit log

The edge's
part is the `cip` claim and the `access.denied` reporter; core's `POST /internal/audit-events`
stores what it sends (kn-core reads this package's `edge.audit.*` settings in place, through its
`modules` link). kn-audit's builder
validates each event, and `audit::tests::details_schema_matches_catalog` holds the edge to the
catalog. The `authz.denied` line stays, one per denial: it is telemetry beside the coalesced event.

## P2/18 rate admission

The durable ledger is in kn-core; the edge only asks it. `Edge::preauth` runs before `learn`, and
`Edge::postauth` after the credential on an API target; a guest route debits through
`admission::LedgerGuests` after taking its slot. An unlimited policy makes no call, holds no
context and reads no clock. Strict readers answer `503 RATE_LIMIT_UNAVAILABLE` for a value they
cannot read: core must ship its definitions before an edge that reads them. There are no retries:
a reply that misses any of the five echoes is `503`. The context supervisor is a background task,
so readiness does not wait for a context and a finite path answers `503` until it holds one.
`testing::FakeCore::rate_reply` scripts the ledger; `admission/it.rs` is the pipeline's test map.
Kn-dev spec p9/11 R21: the postauth body carries the verified `nid` (`orgNodeId`), and core adds
the node key of the nearest `rate.node-share` (`LimitingKey::Node`); the edge never
computes it, so `hold` keeps no memo for it. Tests `admission::it::{postauth_body_carries_the_node,
node_share_denial_headers, exempt_drops_node_key}`, `usage::tests::calls_are_reported_per_node`.
Kn-dev spec p10/15 R16-R18: the postauth body carries `appId` (the verified client id) for an
`amr app` token, only when the setting `edge.rate-limit.app-per-minute` is a number (it is the switch;
`null` means no per-app budget). Core adds the `app` key (`LimitingKey::App`), so an app token on a
tenant with no daily budget still makes the one call; a denial of it renders `meta.budget: app`
(`errors::tests::an_app_denial_names_its_budget`). A deprecated route's answer (`Deprecation`
header from the service) sets the entry span field `kn.api.deprecated` (R28).

## P5/19 the CLI's files

kn-dev spec p5/19 C25. The package seed's `edge.response-headers` has the `static` profile
(`nosniff` and `no-referrer` only: kn-cli's own `Cache-Control` stands;
`headers::tests::static_profile_leaves_caching_and_policy_to_the_upstream`), the profile of
kn-core's route `cli.files` (`/cli/**`). The service `kn-cli` (`kn_routes::Service::Cli`,
kn-sdk-rust v0.39.0) has the optional upstream `KN_CLI_URL`, read in both topologies like
`KN_SHELL_URL`: a route table naming `kn-cli` compiles without it, and its routes answer `503`
(`pipeline::tests::an_unset_kn_cli_url_answers_unavailable`, `bootstrap::tests::cli_url_is_optional`).

## P5/01 delegated tokens

kn-dev spec p5/01 C11–C14, C18, C19; [`docs/operations.md`](docs/operations.md) → Delegated tokens.

- `jwt::verify` check 12: `AuthMethod::Delegated` needs `act` (exactly `{sub}`, a UUID other than
  `sub`) and `source` (`{type: "access-token", jti}` or `{type: "pat", id}`, UUIDs; closed), else
  `Refusal::Delegation`; any other method carrying either is refused too. The `revoked` closure
  takes a marker key: the token's `j.<jti>`, then the source's `j.<jti>` or `pid.<id>`
  (`Refusal::SourceRevoked`).
- `Edge::authenticate`: a delegated token is `403` on `ws` and `sse` routes and on every module
  path (`is_module_route` or the `module-routes` handler's miss). Then
  `Principals::authorize_pair` reads the caller and `act.sub` under their own epochs
  (`TtlCache::with_epochs`): the actor must be `ACTIVE`, `SERVICE`, `retiredAt` null, `iat` not
  before its `statusChangedAt`, else `401`. `Principal` reads `retiredAt`, `tenantModuleId` and
  `delegationProfileId` (`principal.v1`).
- `TenantPolicies::check_delegated`: `authz::delegated_sides` gives the caller (platform admin
  off) and the delegation side (the actor's `delegationProfileId`, the caller's `userType`,
  platform admin off); each side runs both policy sets with `amr` `delegated`; the delegation
  side's `Profile` entity always holds `API_ACCESS`. No delegation profile is `403`.
- `assertion::Credential` (`AccessToken`/`Pat`) and `Claims.actor`; `Verified::credential` signs
  the source on an acting route (`Route.acts_for`), `cjti` on other streams, nothing for a
  delegated token. An acting `sse` route admits a PAT.
- `kn_edge_delegated_refused_total{reason}`: `malformed`, `source-revoked`, `actor-inactive`,
  `subject-inactive`. `ForwardPlan.amr`/`actor` reach the adapter's request span.
- Tests: `jwt::tests::delegated_*`, `authz::tests::{route_check_decides_both_sides,
  route_check_uses_the_delegation_profile_not_the_principals, never_platform_admin}`,
  `audit::coalesce::tests::delegated_is_labelled_delegated`, `assertion::tests::{an_acting_route_signs_the_source,
  no_other_route_signs_cpid, only_acting_sse_routes_admit_a_pat}`,
  `pipeline::tests::a_delegated_token_is_refused_on_session_only_module_and_realtime_routes`;
  fixtures `testing::acting_module_routes`, `FakeCore::add_service_principal`,
  `EdgeBuilder::delegated_token_with`, `testing::revoke`.

## P8/07 OAuth protected resources

kn-dev spec p8/07 C2–C5, C8, C16, C22; [`docs/routes.md`](docs/routes.md) → OAuth protected
resources; [`docs/operations.md`](docs/operations.md) → Rate admission.

- `resource` (new module): the resource URI of a derived route with `oauthResource`
  (`resource::of_route`, kn-routes' one builder over `platform.public-base-url`, which is in
  `settings::PREFIXES` as `settings::PUBLIC_BASE_URL`), its RFC 9728 metadata URL
  (`metadata_url`) and what a metadata path names (`metadata_target`, one trailing `/` removed).
  A blank base makes no route a resource.
- The package route `edge.oauth-protected-resource` (handler `protected-resource-metadata`,
  `cors: public`): `Edge::protected_resource_metadata` answers from `Tenants::routable` and
  `TenantPolicies::module_routes` only, so it never learns a slug, waits, refreshes or calls
  `authz-head`; keep it that way. `200` with `Cache-Control: public, max-age=300` (set after the
  `module` profile), else `404`; `kn_edge_protected_resource_metadata_total{outcome}`.
- `cors: public` (step 8): never refused, `Access-Control-Allow-Origin: *`, no credentials; a
  preflight is matched on the route's `GET` (step 7's method miss) and answered `204`
  (`cors::public_response_headers`, `public_preflight_headers`).
- The challenge: `Answer.challenge` holds the metadata URL of the resource route the request
  matches (`Edge::module_challenge` before the match's anonymous `401`, then the derived route);
  `Edge::refuse` adds it to every `401` (`errors::name_resource_metadata`).
- Check 6a: `jwt::Expected.resource` (this route's URI) and `resource_prefix`
  (`{base}/{slug}/modules/`); an `aud` under the prefix passes only as exactly `[resource]` with
  `auth_method` `app` (`AccessToken.resource`). Such a token skips the `app-stream` refusal on its
  route, is held as `Held::AccessToken`, and the assertion signs `rsrc` with `cexp`/`cjti`
  (`assertion::Claims.resource`). Any other `app` token stays `403` on acting routes.
- Preauth sends `urlClient` (`kn_rate::url_client_request` over the raw query) for an
  `ip-path-budgets` rule `urlClient: true` on `/oauth2/authorize`. No such rule is seeded
  (amendment 2026-12-02: a finite default answered `503` on a stack with no rate admission
  authority); an operator adds it (kn-core `docs/runbooks/rate-admission.md`).
- Tests: `routing::tests::{protected_resource_metadata_from_the_document, unflagged_and_disabled_are_404,
  anonymous_prm_never_calls_authz_head, prm_trailing_slash_is_one_document, cors_public_is_never_refused}`,
  `metrics::tests::prm_metric_is_registered`, `errors::tests::resource_route_challenge_names_metadata`,
  `jwt::tests::{resource_audience_passes_only_on_its_route, resource_audience_needs_app_and_exact_aud,
  app_token_with_api_audience_is_403_on_resource_routes_only}`, `assertion::tests::a_resource_token_signs_rsrc`,
  `resource::tests::resource_uri_vectors` (kn-protocol `schemas/module/resource-uri-vectors.json`, read in
  place), `admission::it::authorize_url_client_budget_keys_by_address`; fixtures
  `testing::{resource_module_routes, resource_edge, resource_token_with, PUBLIC_BASE, MCP_RESOURCE}`.

## P9/02 assignments and tokens

kn-dev spec p9/02 R24–R26, R28, R34, C12–C14. Every user credential is bound to one org
assignment; the edge checks the binding on every route it verifies and signs it.

- **The binding.** `jwt::verify` check 9a: an access token (every `auth_method`) without both
  `org_node` and `org_assignment` (UUIDs) is `401` (`Refusal::Binding`, reason `binding`), before
  any principal read; `AccessToken.binding`. A delegated token's are its source's. A PAT's is the
  lookup's `orgAssignmentId`/`orgNodeId` (`PatDoc::binding`, with `createdAt`; all required).
- **The principal.** `GET /internal/principals/{t}/{u}?orgAssignment=<aid>`: profile,
  permissions and platform-admin flag are the assignment's, and `Principal.assignment` describes
  it. A delegated token's acting principal is read without `orgAssignment` (status fields and
  `delegationProfileId` only). The cache key is `(tenant, user, Option<assignment>)`;
  `kn.inval.principal.<userId>` drops every entry of the user, `kn.inval.org-node.<nodeId>` every
  entry of the event's tenant (a platform-owned one drops everything); one broadcast consumer
  (`principal::subscribe`) takes both subjects (`KN_INVAL` already holds `kn.inval.>`).
- **The checks** (`pipeline::bound`, inside the principal's decision epoch, after the status and
  `auth_method` checks, before the route check): `Principal::check_binding` refuses an assignment
  that is null or another id, at another node than `nid`, not `ACTIVE`, effectively suspended,
  or a credential issued at or before `accessCutoffAt` (whole seconds, equal refused: a token's
  `iat`, a PAT's `createdAt`). A token answers `401 Invalid or expired JWT token` (reason
  `revoked`), a PAT `401 Token has been revoked`.
- **The guard** (kn-dev spec p9/04 R11–R13; it replaced p9/02 R28's and p9/03 R34's list). Then
  `tree_guard::admits(binding, tenant, &route.owner, route.base, verb, rest)`: a binding whose
  `nid` is the tenant's id passes; any other passes only where `TreeTable::scope_of` answers
  `reach`, `self` or `subtree-admin` (`Scope::admits_non_root`). The table is kn-protocol's
  `generated/tree-operations.json` (every operation's `x-kn-tree` tag), embedded through
  `crates/kn-edge-core/tree-operations.json`, a link (monorepo/symlinks.txt), so the edge and
  core read one file at one commit. The entry must be of the matched route's owner (the
  registry's `owner` field: `core`, `kn-identity`, `kn-notify`, `module:<id>`), so kn-notify's
  `/api/notify/x` never takes core's `/api/{collection}/{id}`. The most specific entry wins (a
  literal beats a parameter at the first differing segment); `HEAD` takes its `GET`'s entry
  unless the table has its own; `OPTIONS` has none; a `{name}` segment never matches one that
  starts with `_`, so a sub-resource is admitted only by its own entry (`_aggregate` and `_search`
  are `reach` since kn-dev spec p9/05; a collection's `_history` stays `root-only`). A module
  with no operations in kn-protocol has no entry, so its routes are refused below the root (R12).
  Anything else is `403 ORG_NODE_NOT_ENFORCED` (`EdgeError::OrgNodeNotEnforced`, reason
  `org-node-not-enforced`; not a route-check decision, so no `access.denied` and no
  confirm-before-deny). `Edge::new` asks `tree_guard::table()`, so an edge whose table does not
  load refuses to start. A slice opens a surface by changing its operations' tags in kn-protocol.
- **The assertion.** `Claims.binding` signs `nid`/`aid` beside `sub`; `Signer::sign` refuses a
  subject without a binding (and the reverse), which the pipeline answers `503`.
- Tests: `pipeline::tests::{a_token_without_binding_is_refused, a_suspended_assignment_is_revoked,
  another_users_assignment_is_revoked, a_token_on_another_node_is_revoked,
  cache_is_keyed_by_assignment, a_credential_at_the_cutoff_is_refused}`,
  `pat::tests::lookup_carries_the_binding`, `tree_guard::tests::{admits_by_the_contract_tag,
  unmatched_is_refused, owner_limits_a_match, realtime_and_module_routes_follow_their_entries,
  core_routes_use_the_owner_core, a_module_without_entries_is_refused,
  every_former_entry_is_admitted, every_root_only_entry_is_refused,
  the_pipeline_refuses_a_non_root_binding_by_tag}`,
  `jwt::tests::a_token_without_both_binding_claims_is_refused`. Fixtures: every
  `FakeCore::add_principal` user holds a root assignment (`root_assignment`); `add_assignment`,
  `change_assignment`, `principal_assignments`, `add_pat_doc`; `EdgeBuilder::token_at(binding)`;
  `EdgeBuilder::token_with` rebinds a token whose `sub` or `tenant_id` it changed to that user's
  root assignment.

## P9/10 custom hosts

kn-dev spec p9/10 R19–R25, C7, C9, C14, C15, C19; [`docs/operations.md`](docs/operations.md) →
Custom hosts; [`docs/routes.md`](docs/routes.md) → Custom hosts.

- `hosts` (new): `HostRegistry` over `GET /internal/custom-hosts` (paged, `PAGE_SIZE` 500). The
  startup task `custom hosts` loads it once (the edge answers `503` until then); afterwards only
  the dispatcher's `custom-hosts` handler changes it (`apply` → `Touched`), and the same handler
  drops the touched hosts' cached certificates (`Certificates::drop_touched`). Reads are bounded by
  `edge.custom-hosts.read-timeout-ms`.
- `Edge::decide` step 6: `Edge::custom_host` finds the host (port stripped) in the registry; on
  the TLS listener `Host` must be the SNI and still registered, and with `KN_EDGE_TLS_PORT` set the
  public listener refuses a custom host: all `421 MISDIRECTED_REQUEST` (`EdgeError::MisdirectedRequest`).
  The tenant is `Tenants::routable_by_id` (else `404 TENANT_NOT_FOUND`); `routing::locate_custom`
  applies R21 and `Location.custom` limits `CompiledTable::find_kind` to one `customHosts` group.
  The scheme is `https` (`X-Forwarded-Proto`, CORS's same origin); `Claims.host_node` signs `hnid`.
  `Handler::CustomHost` answers `{"slug"}` with `no-store`, `404` off a custom host.
- `tls` (new; rustls and tokio-rustls on aws-lc-rs, rcgen for RFC 8737): `Certificates::accept`
  reads the ClientHello (rustls `Acceptor`), picks the host's certificate or the `acme-tls/1`
  challenge certificate, else writes the alert `unrecognized_name` (`UNRECOGNIZED_NAME_ALERT`).
  Certificate reads: single flight per host, spaced by `edge.tls.key-read-min-interval-seconds`,
  cached (LRU, `edge.tls.certificate-cache-entries`) only at the registry's generation, never past
  `notAfter`; the challenge is never cached and served through a fixed resolver (rustls's own check
  refuses its critical extension). `Signer::sign_edge_call` signs the read's `Kn-System-Call`.
- The adapter: `kn_edge::tls_intake` and `service(…, tls: Option<TcpListener>, …)`; the listener
  loop takes `Option<Certificates>` and wraps the stream in `tls::TlsIo` (Pingora's IO traits;
  `Peek` reads ahead into a buffer the next read serves). `Connection.tls_sni` reaches
  `RequestHead.tls_sni`. `kn-edge serve` and `kn serve` bind `KN_EDGE_TLS_PORT` when set.
- Tests: `hosts::tests::{changes_only_in_the_handler, not_ready_before_the_first_load, reads_are_bounded}`,
  `pipeline::tests::{a_custom_host_takes_its_tenant_from_the_registry, an_unknown_host_resolves_as_today,
  misdirected_requests_are_421, host_json_names_the_slug, the_custom_host_is_its_own_origin}`,
  `routing::tests::{custom_host_matching_steps, the_slug_is_inserted_into_the_target}`,
  `assertion::tests::hnid_on_custom_host_routes_only`, `tls::tests::{alpn_challenge_certificate_matches_rfc_8737,
  challenge_digest_is_never_cached, sni_is_normalized, the_certificate_read_carries_an_edge_call}`,
  `tree_guard::tests::domains_are_not_on_the_allow_list`, `jwt::tests::a_custom_host_issuer_is_refused`,
  `proxy_it::tls::*`. Fixtures: `testing::CUSTOM_HOST`, `custom_host_edge`, `FakeCore::{add_custom_host,
  add_custom_host_at, remove_custom_host, move_custom_host, bump_custom_host, set_certificate,
  set_challenge, delay_custom_hosts, delay_certificates}`, `EdgeBuilder::{tls_listener,
  build_loaded_without_hosts}`, `testing::{tls_client, server_name, is_unrecognized_name}`, and the
  harness's `Running::start_tls`/`TlsClient`.

- Impersonation tokens (kn-dev spec p10/14 R44 to R51): `jwt.rs` reads the `kn-impersonation` token's `act` claim into `Verified.impersonation`; the pipeline attributes the request to the staff user (`actor.via`), refuses a write of a read-only token (`ro`), and counts a malformed one in `impersonation_refused`. kn-identity mints and ends them (`kn-identity/.claude/docs/impersonation.md`).
