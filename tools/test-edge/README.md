# test-edge

A test-only proxy that stands in for slice p1/10's edge (kn-edge) in the Kelta Next **test
stack** (`compose.test.yaml` at the repo root; spec p1/09a §6). kn-identity and kn-core refuse
every request without the edge's `Kn-Assertion`, so until kn-edge lands the black-box suites and
the OIDF conformance plans reach `kn` through this proxy. When kn-edge lands it replaces this
proxy, and the same suites run through it unchanged; no test names the test edge.

**Never deployed.** It is not in `distribution.yaml`, no manifest runs it, and its image
(`kelta-next/test-edge:dev`) is built locally by `compose.test.yaml`.

It lives in kn-dev, not in kn-identity as spec p1/09a §6 first said: it fronts the whole test
stack (core and identity), holds no kn-identity code, and is never deployed with either.

## What it does

For each request, in this order:

1. **Path hygiene** (spec p1/10 Matching 6, a little stricter): a target that is not
   origin-form, a dot or empty segment, `;`, `\`, a control character, or a percent-encoded
   unreserved character, `/` or `\` answers `404`. So `%69nternal`, `/./internal` and
   `/x/../internal` never become `/internal`. (kn-edge answers these `400 INVALID_PATH`.)
2. **Never forwarded**: `/internal/**` and `/actuator/**`, and a segment after the slug equal to
   `internal` or `actuator`, answer `404`.
3. **Routes**, with the issuer base path `P` (`/auth` in the test stack):
   - `{P}/{slug}/…` → kn-identity as `/{slug}/…` (the issuer base's path removed), assertion
     `aud` `kn-identity`;
   - `GET`/`HEAD` `/.well-known/oauth-authorization-server{P}/{slug}` (RFC 8414's
     path-inserted form) → kn-identity's `/{slug}/.well-known/oauth-authorization-server`;
   - `/{slug}/api` and `/{slug}/api/…` → kn-core unchanged, assertion `aud` `kn-core`;
   - everything else → `404`. `TRACE` and `CONNECT` → `405`. `GET /healthz` → `200` (the
     compose healthcheck).
4. **Tenant**: the slug resolves through core's `GET /internal/tenants` (with
   `KN_INTERNAL_TOKEN`). Only an `ACTIVE` tenant is routable; an unknown or not routable slug
   answers `404 TENANT_NOT_FOUND` before any upstream call. The list is reused for 3 s; a slug it
   misses refetches it (concurrent misses share one fetch), so a tenant created a moment ago
   resolves. A failed fetch keeps the old list (`503` for a slug not in it).
5. **Caller**:
   - kn-identity's public routes (all but the mint route): a `tid`-only assertion; the client's
     `Authorization` and `Cookie` reach kn-identity unread (its token endpoint, userinfo and
     sign-in authenticate them).
   - `POST {P}/{slug}/claim-links`: a bearer token is required (`401` without one).
   - kn-core: without `Authorization`, a `tid`-only assertion (core decides); with one, the
     token must pass. Core never gets `Authorization` or `Cookie`.
   - **Bearer verification** (spec p1/09a, spec p1/10 Access tokens): header `typ` `at+jwt`,
     `alg` `RS256`, no `crit`, a `kid` in kn-identity's key set (`GET {identity}/internal/jwks`
     with `KN_INTERNAL_TOKEN`; cached 300 s, refetched once on an unknown `kid`), a valid
     signature, `iss` = `{issuer base}/{slug}`, `aud` contains `{issuer base}/{slug}/api`,
     `tenant_id` = the slug's tenant, `exp` not passed, `iat` and `nbf` not in the future (30 s
     skew), `exp − iat` ≤ 86400, `sub` a UUID, `token_type` not `refresh`, `auth_method`
     `internal`. Then `sub` and `amr` `oidc` join the assertion. Any failure answers `401` with
     `WWW-Authenticate: Bearer error="invalid_token"`, and nothing is forwarded; another scheme
     answers `401` with `WWW-Authenticate: Bearer`.
6. **Strip**: every client `Kn-*`, `X-User-*`, `X-Tenant-*`, `X-Kelta-*`, `X-Geo-*` header,
   every header with `_` in its name, the forwarding, request-id, path-override and client-IP
   headers of spec p1/10's list, the hop-by-hop headers and the headers `Connection` nominates.
7. **Sign and forward**: a fresh `Kn-Assertion` per request (ES256, header
   `{alg: ES256, typ: JWT, kid}`, `kid` the RFC 7638 thumbprint; claims `iss` `kn-edge`, `aud`,
   `iat`, `exp` = `iat` + 30, `tid`, `htm`, `htu` = the forwarded path and query exactly, plus
   `sub` and `amr` for a verified caller), plus `X-Request-Id`, `X-Forwarded-For`,
   `X-Forwarded-Proto` (the issuer base's scheme) and `X-Forwarded-Host`; `Host` is kept. The
   upstream's answer comes back as it is (`Location` and every `Set-Cookie` included): no
   redirect is followed. Every upstream call (forwarding, tenants, keys) has one timeout over
   connect, head and body: `504` when it passes, `502` when the upstream fails.

The tests check every assertion the stub upstreams receive with kn-sdk-rust's real
`kn_service::assertion::Verifier`.

## What it does not do

Slice 10's edge does these; the test edge does not:

- **PATs** (`klt_…` tokens): refused like any token that is not a kn-identity access token.
- **Revocation**: no `jti` check, no revocation markers.
- Principals, Cedar route checks, CORS (preflights reach kn-identity as they are), rate limits,
  body limits per route (one 10 MiB limit), the route registry, HSTS, NATS-fed registries,
  PROXY protocol, HTTPS, WebSockets, a second host for a separate issuer origin.

## Configuration

Read from the environment at start. Every bad variable is named (never its value) and the
process exits `78`. An unknown `TEST_EDGE_*` variable is refused too.

| Variable | Required | Value |
|---|---|---|
| `KELTA_AUTH_ISSUER_URI` | yes | The issuer base, the same value kn-identity gets: canonical `http(s)` URL with a non-empty path and no trailing slash, such as `http://localhost:8090/auth`. The path tells kn-identity's routes apart on this one origin. |
| `TEST_EDGE_CORE_URL` | yes | kn-core, `http://host:port` (no TLS client). |
| `TEST_EDGE_IDENTITY_URL` | no | kn-identity, `http://host:port`; default: the core URL (the all-in-one `kn`, whose one listener also serves `GET /internal/jwks`). |
| `KN_INTERNAL_TOKEN` | yes | The shared internal secret (32–512 characters, no whitespace). |
| `TEST_EDGE_SIGNING_KEY` | yes | The assertion signing key: a PKCS#8 PEM P-256 private key (literal `\n` allowed, as kn-config allows). Its public key goes in every service's `KN_ASSERTION_PUBLIC_KEYS`. |
| `TEST_EDGE_LISTEN` | no | Listen address; default `0.0.0.0:8090`. |
| `TEST_EDGE_UPSTREAM_TIMEOUT_MS` | no | Timeout of every upstream call, 1–600000 ms; default 30000. |

`RUST_LOG` sets the log filter (default `info`). One line per request logs the method, the path
(never the query), the status and the time.

## Build and test

A standalone cargo package (its own `Cargo.lock` and toolchain), checked in CI by
`.github/workflows/test-edge.yml` on the org Rust template.

```sh
cd tools/test-edge
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo nextest run && cargo deny check
GH_TOKEN=$(gh auth token) docker build --secret id=github_token,env=GH_TOKEN -t kelta-next/test-edge:dev .
```

The binary links no private crate, but cargo fetches the whole lockfile, including the private
dev-dependency kn-sdk-rust (the verifier the tests use), so the image build needs the BuildKit
secret `github_token`, as `kn/Dockerfile` does.
