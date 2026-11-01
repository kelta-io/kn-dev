# kn-edge — agent guide

Shared rules for every `kn-*` repo: [`kn-dev/CLAUDE.md`](https://github.com/kelta-io/kn-dev/blob/main/CLAUDE.md).
Read it first. This file adds what is specific to this repo. The slice spec is
[`kn-dev/specs/p1/10-edge.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/10-edge.md).

**Security repo** (rule 10). Every path needs Craig's review (`.github/CODEOWNERS`) and no PR is
ever auto-merged. Every PR body starts with
`**Security path (rule 10): needs Craig's review; do not auto-merge.**` Check each PR ~10
minutes after creating it that auto-merge is still off.

## Package map

| Crate / path | Owns | Spec |
|---|---|---|
| `crates/kn-edge-core` | the whole request pipeline, the registries, their config handlers and the startup tasks. **No Pingora type, no Pingora dependency** (M10, checked in CI) | p1/10 |
| `pipeline` | **the seam** (below): `RequestHead`, `Edge::decide` → `Decision`, `ForwardPlan`, `Reply`, `ResponseEdits`, `Edge::on_upstream_response`, `Edge::failure_reply`, `ListenerSettings`, `Edge::dispatcher` | Request pipeline |
| `startup` | `register(service, &edge, &nats)`: startup tasks 1–8, the background tasks, the `nats` health check, the NATS drain | Startup, readiness and shutdown |
| `bootstrap` | `EdgeConfig` (`NAMES`, `split_vars`, `Topology`): exit `78`, one line per variable, never a value; `IssuerBase`, `UpstreamUrl`, `Upstreams` | Bootstrap config |
| `framing`, `health` | step 1's HTTP/1.1 framing check; which requests go to kn-service's health router | Limits → Framing; Listeners and trust |
| `strip`, `client_ip`, `trace` | steps 3–4: the stripped headers, the client address and public scheme, a client `traceparent` as a link only | Forwarding → Stripped headers; Listeners and trust |
| `routing`, `tenant`, `registry` | steps 5–7: path hygiene, `Host` normalization, the base, the slug; the tenant registry; the route table (`kn_routes` validator + the address check) | Route registry contract; Tenant resolution |
| `cors`, `limits` | steps 8–9; the upstream timeouts and the retry rule | CORS; Limits |
| `jwks`, `jwt`, `revocation` | step 10: kn-identity's JWKS (`/internal/jwks`), access-token checks, the `KN_REVOCATIONS` view (`kn_revocation::RevocationView`) | Credentials |
| `principal`, `authz` | steps 11–12: the principal cache and its invalidations; the Cedar route check (`kn_routes::policies`) | Principal; Route check |
| `assertion`, `headers`, `errors` | step 13's `Kn-Assertion` (ES256, kid = RFC 7638 thumbprint); step 14's response-header profiles; the error envelope | Forwarding; Responses |
| `settings`, `clients`, `cache`, `audit`, `metrics` | the `edge.*` definitions and typed readers; core's and kn-identity's internal clients; the TTL cache; security events; meters | Settings; Internal calls; Observability |
| `crates/kn-edge-core/package/` | the kn-edge system package: `routes.json`, `route-policies.cedar`, `platform/setting-definitions.json` (compiled in as the settings fallback). The protocol copy is kn-protocol `packages/system-modules/kn-edge/`; change both together | Route registry contract; Settings |
| `crates/kn-edge` | the Pingora adapter and the split binary: listeners, PROXY, downstream deadlines, the upstream pool. Today a compiling skeleton | Pingora |

Deep dives: [`docs/routes.md`](docs/routes.md) (the route table), [`docs/pingora.md`](docs/pingora.md)
(the fork and its patches).

## The seam (kn-edge-core ↔ adapter)

The adapter turns each request head into a `RequestHead` and acts on what `Edge::decide` says.
It decides nothing itself.

- `RequestHead { method: String, target: Vec<u8>, version, headers: HeaderMap, peer, proxy_source,
  chunked, content_length }`: the method token and the raw target as received; `proxy_source` is
  the PROXY header's source when there is one.
- `Edge::decide(&head, Phase) -> Decision` (async). `Phase` is `Starting`, `Ready` or
  `Draining`, read from `kn_service::Readiness` per request.
  - `Decision::Health`: serve the request with kn-service's health router
    (`IntakeContext::health`). Only `GET`/`HEAD` on `/actuator/health`, `…/liveness`,
    `…/readiness` and `/actuator/info`, before the route table and before readiness.
  - `Decision::Reply(Reply { status, headers, body, close })`: write it; close the connection
    when `close`.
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
    - Refuse an upgrade when `plan.deny_upgrades`.
- When the upstream answers: `Edge::on_upstream_response(&plan, status, &headers)`. On `Pass`, apply
  `plan.response` (`ResponseEdits::apply`). On `Refuse(reply)` (a `101` on a route that denies
  upgrades), drop the upstream connection and write `reply`.
- When the transport fails before the response: `Edge::failure_reply(&plan, Failure)`.
  - `ConnectRefused` and `Reset` answer `502 UPSTREAM_UNAVAILABLE`.
  - `ConnectTimeout`, `ReadTimeout` and `WriteTimeout` answer `504 UPSTREAM_TIMEOUT`.
  - `BodyTooLarge` answers `413` and closes both connections.
- After every forwarded request, call `Edge::record_response(&plan, status)` with the status the
  client got. The edge's own replies are counted inside `decide`.
- Per accepted connection: `Edge::listener_settings()`. It holds the PROXY mode and trusted
  senders, the header timeout, the connection cap, keep-alive, the header-read, body-idle and
  write-idle deadlines, the upstream idle timeout and the header byte limit.
- Wiring in `main()`:
  - `Edge::from_config(&EdgeConfig)`.
  - `startup::register(Service::new(..), &edge, &nats)` before any listener serves.
  - The adapter's listeners run under `kn_service::Process`.

## Rules of this repo

- **Pingora only in `crates/kn-edge`.** No Pingora type in kn-edge-core's API or dependencies:
  CI's `Pingora fork` job fails otherwise. A Pingora upgrade replaces the adapter, nothing else.
- **Every Pingora crate comes from the fork** `kelta-io/pingora`, through `[patch.crates-io]` in
  the workspace root (kn-dev's `kn` carries the same table). Never add a Pingora crate without
  its patch line. A Pingora bump needs the fork rebased and `proxy_it::smuggling_corpus` green
  ([`docs/pingora.md`](docs/pingora.md)). There is no tokio cap.
- **Build Pingora's `ServerConf` in code.** Never load a Pingora YAML file:
  `deny.toml` ignores the `unsafe-libyaml` advisory on that ground.
- **Registries change only in `ConfigChanged` handlers** (rule 3; `Edge::dispatcher`). The
  startup loads run once, after the subscriptions exist; afterwards only the handlers swap the
  tenant registry, the route table, the policies, the settings and the principal cache. A
  handler error returns `Err`, so the dispatcher redelivers `reloaded`. A lower `version` (route
  table, policies) is ignored.
- **Never log a token, an assertion, a key or a header value.** `RequestHead`, `ForwardPlan` and
  `Signer` print no header value, no query and no assertion in `Debug`. Audit events name the
  reason, never the credential.
- **Fail closed.** A refused first route table, policy set or a missing bucket keeps the edge
  not ready. Any Cedar construction or evaluation error is `403 Access denied`. A setting outside
  its schema reads as the compiled default.
- **Tests use fake names only** (`acme`, `app.example.test`, `auth.example.test`); keys are
  generated at test time (`testing.rs`).

## Test commands

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo nextest run --workspace --all-features
cargo test --doc --workspace
cargo deny check
```

The NATS tests (`revocation::tests::*`, `startup::tests::*`) start their own NATS 2.11 container
through `kn_nats::testing::NatsServer` (Docker). Stub upstreams run on loopback. CI runs the org
template with `nats: true`, plus the `Pingora fork` job (`.github/workflows/ci.yml`).
