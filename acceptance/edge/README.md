# acceptance/edge/ — Kelta Next's edge, black-box

Playwright specs for slice p1/10 (kn-edge): tenant resolution, access tokens, the route check,
routing, the edge's own errors, response headers, CORS, limits and what core sees of the caller.
Spec: [`kn-dev/specs/p1/10-edge.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/10-edge.md)
(reviewed 2026-11-01). Kelta Next only. The edge's former `@contract` cases (tenant resolution by
slug, R1, R2, R19; access tokens, R3–R5; PATs, R2, R6) were kn-acceptance's reference suite
`api/tests/edge/`, retired with Java compatibility. Readiness and the PROXY listener, which need a
stack to stop and start, are [`../platform/edge-lifecycle.sh`](../platform/README.md#edge-slice-p110).

**Phase 1 gate (2026-11-02): passed.** Every gate case of this folder passed twice in a row on
both topologies (kn-dev `gate.yml` run 41391314036, kn-acceptance `80171bb`);
[`../gate/p1.yaml`](../gate/p1.yaml) lists the excluded cases with their reasons. The dated
**Status** notes below record the runs before the gate.

**Status (2026-11-01):** ran on kn-dev's test stack with the edge in the all-in-one `kn`
(kelta-io/kn-dev#81: kn-edge `v0.1.3` on the Pingora fork's `0.9.0-kn.3`, kn-core `v0.19.0`,
kn-identity `v0.4.0`, kn-sdk-rust `v0.11.4`, kn-shell `v0.1.0`),
`KN_SLICES=01,02,03,04,05,06,07,08,09a,09b,10`, real tokens from
`../platform/identity-first-access.sh` and `../platform/identity-token.sh`: 51 passed, 1 failed,
1 skipped of 53, the early-refusal cases of kelta-io/kn-acceptance#26 included. Every case needs
slices 06, 08, 09a and 10 and skips with "runs when 06 / 08 / 09a / 10 land" until `KN_SLICES`
lists them (`gateOnEdgeSlices`). The failure is a stack finding (First-run notes):

- `limits.spec.ts › a chunked body over the limit is 413`: core answers first, a plain-text
  `413 Failed to buffer the request body` (axum's 2 MiB default body limit, below the edge's
  `edge.request.max-body-bytes` of 10 MiB). Any body between 2 MiB and 10 MiB gets that answer.

It is known and being fixed in kn-core and kn-sdk-rust. The first run, on kn-edge `v0.1.2`, also
failed `routing.spec.ts › an absolute-form target is 400`: Pingora answered its own bare `400`
(`Server: Pingora`) before kn-edge saw the request. kn-edge `v0.1.3` answers it with the edge's
envelope, and it passes.

Skipped: `an expired token is refused` needs `EXPIRED_TOKEN`: it passed with an access token
kept from an earlier stack signed with the same key. `a revoked access token is refused` was a
placeholder then; it is written now (spec 09b → Revocation endpoint) and passes with
`REVOCABLE_TOKEN`.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/edge.ts` | shared environment, slice gating, the HTTP client, `sendRaw` (a request whose target goes on the wire byte for byte), `sendBytes` (raw bytes on a new connection, for heads no HTTP client sends), envelope checks (every edge error also has no `Server` header), JWT helpers, the platform tenant calls | — |
| `tests/tenant-resolution.spec.ts` | Playwright `request` spec | R1, C2, C3 |
| `tests/jwt.spec.ts` | Playwright `request` spec | R5, C8, C9, C18, C29 |
| `tests/route-check.spec.ts` | Playwright `request` spec | R8 |
| `tests/routing.spec.ts` | Playwright `request` spec, plus `sendRaw` and `sendBytes` | R15, R18, R21, C4, C5, C21, C23 |
| `tests/errors.spec.ts` | Playwright `request` spec, plus `sendRaw` | R3, R10, C5, C6, C12; from Phase 2, p2/40 A24 |
| `tests/headers.spec.ts` | Playwright `request` spec | R12, C13 |
| `tests/cors.spec.ts` | Playwright `request` spec | R13, R14, C14, C26 |
| `tests/limits.spec.ts` | Playwright `request` spec, plus `sendRaw` and `sendBytes` | R16, C15 |
| `tests/caller-identity.spec.ts` | Playwright `request` spec | R10, C7 |
| `support/slices.ts` | a later phase's slice gating for any spec: `forSlice('p2/02')` (the tag and the skip), `sliceBuilt` | — |
| `support/realtime.ts` | spec p2/02: `handshake` (a WebSocket opening handshake with Node's `http`, so a refusal shows its status and envelope) | — |
| `tests/realtime.spec.ts` | `handshake` spec, from Phase 2 | p2/02 R1, R11, C4, E1–E9 |
| `tests/pat.spec.ts` | Playwright `request` spec, from Phase 2 | p2/01 R1, R9, R13–R15, C2, C5, C11, C13 |
| `tests/apple-app-site-association.spec.ts` | Playwright `request` spec, from Phase 8 | p8/02 R51, C5 |

Rows covered elsewhere are not repeated here: the route table's validation and feed (C1), the
JWT checks a black-box client cannot reach (`tenant_id`, `nbf`, skew, `token_type`, `sub`), the
PAT cache and last-used batch (R6, R7), the principal cache drops (C10), the portal rule (R9),
client-address resolution (R11), upstream timeouts (R17), raw-path forwarding (R21), the
HTTP/1.1 framing and smuggling corpus (C28), the downstream deadlines, the upgrade policy, the
assertion's `htm`/`htu` (C30), the Cedar policy feed (C11), the revocation bucket (C18), a
preflight never being forwarded (R14) and the Pingora mitigations (M1–M10) are kn-edge unit and
integration tests (spec §6). The `403` for a caller without `API_ACCESS` on `/api/me` is spec
06's `../api/tests/me.spec.ts`, `/internal/**` through the edge is spec 06's
`../api/tests/caller-identity.spec.ts`, `/actuator/health/*` is spec 01's `health.spec.ts` and the
drain on SIGTERM spec 01's `shutdown-drain.sh`, each run against the edge.

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/edge/`; kn-dev's `extract_acceptance.py` reads this table
as `kn-dev:acceptance/edge/<test>`, and the Phase 1 parity report (kn-dev spec p1/12) maps each gate case
to the rows of its file, or of its file and title. Slice p1/10's specs, by spec 10 §6.

| Test | Inventory rows |
|---|---|
| `tests/tenant-resolution.spec.ts` | `edge.tenant-resolution` |
| `tests/jwt.spec.ts` | `edge.jwt-auth` |
| `tests/route-check.spec.ts` | `edge.route-authz` |
| `tests/routing.spec.ts` | `edge.routing` |
| `tests/routing.spec.ts` › routing › only health and info are public under /actuator | `platform-ops.health-shutdown` |
| `tests/errors.spec.ts` | `edge.routing`, `core.query.error-envelope` |
| `tests/headers.spec.ts` | `edge.security-headers` |
| `tests/cors.spec.ts` | `edge.security-headers` |
| `tests/limits.spec.ts` | `edge.routing`, `core.query.error-envelope` |
| `tests/caller-identity.spec.ts` | `edge.jwt-auth` |
| `tests/realtime.spec.ts` | `edge.realtime` |
| `tests/pat.spec.ts` | `edge.pat-auth`, `core.identity-data.pats` |
| `tests/apple-app-site-association.spec.ts` | `shell.native-apple` |

## Cases

Every case needs slices 06, 08, 09a and 10 (`KN_SLICES`). "Also waits" names what else a case
needs; without it the case skips with that reason.

| File › case | Also waits |
|---|---|
| `tenant-resolution.spec.ts › an unknown slug is 404 TENANT_NOT_FOUND with or without a token` | |
| `› X-Tenant-ID selects nothing` | `TENANT_B_*` |
| `› a new tenant becomes reachable within SETTLE_MS` | `PLATFORM_*`, `ALLOW_MUTATION` |
| `› a suspended tenant is 404 within SETTLE_MS` | `PLATFORM_*`, `ALLOW_MUTATION` |
| `› a decommissioned tenant is 404` | `PLATFORM_*`, `ALLOW_MUTATION` |
| `jwt.spec.ts › the real access token has typ at+jwt, alg RS256 and a kid` | |
| `› the real access token names the tenant API audience and its client` | `OIDC_ISSUER` |
| `› an optional route with an invalid token is 401, not anonymous` | |
| `› an ID token is refused` | `ID_TOKEN` |
| `› a token without typ is refused` | |
| `› alg none is refused` | |
| `› alg HS256 signed with a public key is refused` | `OIDC_ISSUER` |
| `› an unknown kid is refused` | |
| `› another tenant's issuer is refused` | `TENANT_B_*` |
| `› an expired token is refused` | `EXPIRED_TOKEN` |
| `› a revoked access token is refused` | `REVOCABLE_TOKEN` |
| `route-check.spec.ts › a user without API_ACCESS gets 403 on every core route` | `NO_API_ACCESS_TOKEN` |
| `› the anonymous tenant view has no route check` | |
| `routing.spec.ts › robots.txt answers as today` | |
| `› P2.13 robots.txt › robots.txt answers edge.robots-txt` | slice p2/13 (`@p2-13`); `PLATFORM_BASE_URL`, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `apple-app-site-association.spec.ts › P8.02 apple-app-site-association › answers 404 with no app ids` | slice p8/02 (`@p8-02`); `PLATFORM_BASE_URL`, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› serves the app ids from native.apple.app-ids without sign-in` | the same |
| `› is cached for an hour` | the same |
| `› / is the shell, or 503 without one` | |
| `› only health and info are public under /actuator` | |
| `› a service's actuator is not reachable under the slug` | |
| `› a slug-less /api path is 404 NOT_FOUND` | |
| `› a first segment that is not slug-shaped is 404` | |
| `› a dot segment is 400 INVALID_PATH` | |
| `› an ambiguous path is 400 INVALID_PATH` | |
| `› an absolute-form target is 400` | |
| `› a head the edge cannot parse or validate is 400 BAD_REQUEST` | |
| `› CONNECT is 405 METHOD_NOT_ALLOWED` | |
| `› internal and actuator under the issuer are 404` | `OIDC_ISSUER` |
| `› TRACE is 405` | |
| `errors.spec.ts › every edge error is the envelope with requestId` | |
| `› 401 envelope has the path after the slug` | |
| `› 401 carries WWW-Authenticate` | |
| `› X-Request-Id is a UUIDv7 and replaces the client's` | |
| `› meta.requestId equals the header` | |
| `› P2.40 edge refusals › an edge refusal is a JSON:API document whatever Accept says` | slice p2/40 (`@p2-40`) |
| `headers.spec.ts › API responses carry the baseline security headers` | |
| `› edge errors carry the api profile` | |
| `› the api CSP is the API policy` | |
| `› identity routes keep their own CSP and Referrer-Policy` | `OIDC_ISSUER` |
| `cors.spec.ts › a preflight needs no credential` | `CORS_ORIGIN` |
| `› an allowed origin gets the origin and exposed headers, no credentials header` | `CORS_ORIGIN` |
| `› X-Request-Id and ETag are exposed` | `CORS_ORIGIN` |
| `› errors carry CORS headers` | `CORS_ORIGIN` |
| `› a disallowed origin is 403` | |
| `› Origin null is 403` | |
| `› identity routes get kn-identity's CORS, not the edge's` | `OIDC_ISSUER` |
| `limits.spec.ts › a body over the limit is 413 with the envelope` | |
| `› a chunked body over the limit is 413` | |
| `› headers over the limit are 431` | |
| `› a head over 64 KiB is 431 before the edge reads the rest` | |
| `› P2.13 identity body limit › a body over the limit to the token endpoint is 413 as a JSON:API error` | slice p2/13 (`@p2-13`); `OIDC_ISSUER` |
| `caller-identity.spec.ts › a token's user is the caller core sees` | |
| `› forged identity headers do not change the caller` | the API_ACCESS half: `NO_API_ACCESS_TOKEN` |

### Realtime handshake (slice p2/02)

`tests/realtime.spec.ts` (kn-dev spec p2/02, the edge's part) needs slices 06, 08, 09a and 10 as
above, and slice p2/02: its describe takes `forSlice('p2/02')` (`support/slices.ts`), which tags
it `@p2-02` (out of the Phase 1 gate by rule, `../gate/README.md` → Later-phase cases) and, below
`KN_PHASE=2` or at `KN_PHASE=2` with a `KN_SLICES` that does not name `p2/02`, skips every case with
"runs when p2/02 lands". The expired-token case waits for
`EXPIRED_TOKEN`, the API_ACCESS case for `NO_API_ACCESS_TOKEN`, the tenant B case for
`TENANT_B_BASE_URL` and `TENANT_B_TOKEN`, and the PAT case for `PAT_TOKEN` (a personal access
token of a tenant A user, slice p2/01). **Run (2026-11-02):** `KN_PHASE=2 KN_SLICES=p2/02` on a
local test stack (
kn-core `v0.23.0`, kn-edge `v0.2.0`, kn-identity `v0.5.1`, kn-sdk-rust `v0.14.0`, kn-shell `v0.2.0` (kelta-io/kn-dev#155's `kn`)): 17 passed, 3 skipped (`EXPIRED_TOKEN`, `NO_API_ACCESS_TOKEN` and `PAT_TOKEN`
not set).

### JSON:API refusals (slice p2/40)

`errors.spec.ts › P2.40 edge refusals` (kn-dev spec p2/40, A24) takes `forSlice('p2/40')` (tag
`@p2-40`): every edge refusal on an API path (`401` without or with a bad credential, `404` for an
unknown tenant and for the tenantless `/api/**` handler, `405` for `TRACE`) answers
`Content-Type: application/vnd.api+json` and a JSON:API error document with `jsonapi.version`
`1.1`, whether the client sends `Accept: application/json`, `Accept: */*` or no `Accept`. It
sends with `sendRaw`, which drops a header given as `''`, so "no `Accept`" is really none. The
other cases' envelope check (`expectEdgeError`) still admits `application/json` until p2/40 is
pinned. Not run yet (2026-11-02).

### Personal access tokens (slice p2/01)

`tests/pat.spec.ts` (kn-dev spec p2/01 → Edge and Route policy) needs slices 06, 08, 09a and 10 as
above, and slice p2/01: its describe takes `forSlice('p2/01')` (tag `@p2-01`), so below
`KN_PHASE=2`, or at `KN_PHASE=2` with a `KN_SLICES` that does not name `p2/01`, every case skips
with "runs when p2/01 lands". The cases mint tokens as the tenant A
admin through `POST /api/me/tokens` and revoke every one at the end. The tenant B case waits for
`TENANT_B_BASE_URL` and `TENANT_B_TOKEN`; the last-used case sets the platform value
`edge.pat.last-used-window-seconds` to 10 and removes it, so it needs `PLATFORM_BASE_URL`,
`PLATFORM_TOKEN` and `ALLOW_MUTATION=1`; the credential-issuance case also checks the issuer's
claim-link route when `OIDC_ISSUER` is set. **Run (2026-11-02, slice p2/01 built):** 9 passed on
the local stack of `../api/README.md` → Personal access tokens (spec p2/01 §9).

## Environment

The full list, with defaults, is the header of `support/edge.ts`.

| Variable | What | Needed by |
|---|---|---|
| `API_BASE_URL` | `<edge>/<tenant A slug>`: the base URL up to, not including, `/api` | every case |
| `API_TOKEN` | an access token of a tenant A admin (System Administrator, not a platform admin) | every case |
| `EDGE_URL` | the edge without a slug (default: `API_BASE_URL` without its last segment) | optional |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a second tenant and its admin | cross-tenant cases |
| `NO_API_ACCESS_TOKEN` | a tenant A user on a profile without `API_ACCESS` (Minimum Access) | route check |
| `ID_TOKEN` | the ID token from the same sign-in as an access token of tenant A (spec 09a token response) | the ID token case |
| `EXPIRED_TOKEN` | an access token of tenant A that expired more than two minutes ago | the expired case |
| `REVOCABLE_TOKEN` | an access token of tenant A from its own sign-in with a public client (`client_id` in the token), used by nothing else: the case revokes its grant at the issuer's `revocation_endpoint` | the revoked case |
| `REVOCATION_BOUND_MS` | how long a revoked access token may still pass the edge (default 1500: spec 09b's 1 s plus a margin) | the revoked case |
| `OIDC_ISSUER` | tenant A's issuer, `<issuer base>/<slug>` | audience, `HS256`, issuer routing, identity headers and CORS |
| `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` | a platform admin's tenant and token | tenant lifecycle cases |
| `ALLOW_MUTATION` | `1` on a throwaway stack: the cases that create and suspend tenants | tenant lifecycle cases |
| `CORS_ORIGIN` | one origin `edge.cors.allowed-origin-patterns` allows for tenant A; the seeded value is `[]`, so set the platform value first | CORS |
| `MAX_BODY_BYTES` | the stack's `edge.request.max-body-bytes` (default 10485760) | limits |
| `KN_PHASE`, `KN_SLICES` | what the stack has built; unset at the gate | "runs when … lands" |
| `SETTLE_MS` | how long a new or suspended tenant may take to reach the edge (default 2000) | tenant lifecycle cases |

## Fixtures

- **Tenants.** The tenant lifecycle cases make tenants with slugs `acc-p110-…` through the
  platform tenant API and set each one `DECOMMISSIONED` at the end. Kelta Next has no tenant
  delete, so their rows stay: run them on a throwaway stack.
- **Origins.** The disallowed origin is `https://acc-p110.invalid` (RFC 2606), which no pattern
  may match.
- **Tokens.** Take fresh access tokens before each run. Keep an expired one from an earlier run
  for `EXPIRED_TOKEN`, or sign in on a stack whose access-token lifetime is short. Sign in once
  more for `REVOCABLE_TOKEN`: the revoked case ends that sign-in's grant, so it must not be
  `API_TOKEN`'s.
- **One worker.** The specs share tenant A, and the tenant cases create and suspend tenants on the
  same edge.

## Running

From this folder (`acceptance/edge/`), from the host against the stack's published ports, or in a
container on its network. Run once per topology: split and all-in-one (`kn`).

```bash
npm ci
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export TENANT_B_BASE_URL=http://<kn edge>/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>
export NO_API_ACCESS_TOKEN=<tenant A Minimum Access user token>
export ID_TOKEN=<tenant A ID token> EXPIRED_TOKEN=<expired tenant A access token>
export REVOCABLE_TOKEN=<tenant A access token from its own sign-in>
export OIDC_ISSUER=http://<kn edge>/<issuer path>/<tenant A slug>
export CORS_ORIGIN=https://app.example.com            # an origin the stack allows
export PLATFORM_BASE_URL=http://<kn edge>/<platform admin's tenant slug> PLATFORM_TOKEN=<platform admin token>
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10       # what the stack has built; unset at the gate
export ALLOW_MUTATION=1                                # throwaway stack only
npx playwright test
npm run typecheck
```

## First-run notes

- (2026-11-01, first run) **Every `GET` under a tenant is a shell page** (spec 11 X20: kn-core's
  `shell.pages` route, `/{slug}/**`). A tenant path no other route owns answers the shell's
  `200` HTML, not `404`. The `no route` cases use `/ui/no-such-route` at the edge root (a reserved
  segment), and the `%2F` case posts, so `shell.pages` answers `405`. The edge root `/` is the
  shell too, with the `shell` profile, not the `api` profile.
- (2026-11-01, first run) **The `413` for a declared length is sent before the body is read.**
  The edge answers and closes the connection, and the Playwright client fails with `EPIPE` before
  reading that answer. The `413` cases send the body with `sendRaw`'s `body`, which sends
  `Expect: 100-continue` and writes the body only after `100 Continue`, as curl does.
- (2026-11-01, first run) **The edge could miss a platform settings write** until the next one,
  on kn-core `v0.17.0`. Fixed in kn-core `v0.19.0` (the layers endpoint reads the database, kn-dev
  spec p1/04 §9 item 14): `edge.cors.allowed-origin-patterns` written once applied on the first
  probe. Write `CORS_ORIGIN`'s pattern once, as the platform value, before the run.
- `routing.spec.ts` and `errors.spec.ts` send dot segments, ambiguous paths and an absolute-form
  target with `sendRaw` (Node's `http`), because the URL standard removes `.`, `..`, `%2e` and
  `%2e%2e` segments in the Playwright client. A proxy in front of the edge (Traefik) may also
  normalize them: run these against the edge's own listener.
- `limits.spec.ts › headers over the limit are 431` and the `431` row of `errors.spec.ts` send a
  20 000-byte header. A proxy in front of the edge with a smaller limit answers first, without
  the envelope: run them against the edge's own listener.
- (2026-11-01 acceptance run) The early refusals: `routing.spec.ts › an absolute-form target is
  400` (another authority than `Host`), `› a head the edge cannot parse or validate is 400
  BAD_REQUEST`, `› CONNECT is 405 METHOD_NOT_ALLOWED` and `limits.spec.ts › a head over 64 KiB is
  431 before the edge reads the rest`. Pingora refuses these heads before any edge filter; kn-edge
  `v0.1.3` (Pingora fork `0.9.0-kn.3`, its hook `early_error_response`) answers them with the
  envelope, the `api` profile and `Connection: close`. An older edge answers Pingora's bare
  `400`/`405` with `Server: Pingora`, and these cases fail. They need the edge as the first HTTP
  parser: a proxy in front answers malformed heads and `CONNECT` itself.
- `jwt.spec.ts`: a black-box client cannot sign, so the no-`typ` and unknown-`kid` cases also
  break the signature. They prove refusal; kn-edge's unit tests prove which check refuses. The ID
  token case is the one with a real signature. The `HS256` case signs with the PEM, the DER and
  the JWK `n` of every published key, the usual algorithm-confusion secrets.
- `cors.spec.ts` expects no `Access-Control-Allow-Credentials` (spec C14, finding 16). A browser
  client that calls with `credentials: 'include'` fails CORS on purpose.
- `headers.spec.ts › API responses carry the baseline security headers` was drafted as
  `api/security-headers.spec.ts` with the former `@contract` tag and moved here untagged (spec
  Q2, finding 22): it checks a proxied `200` from core. `› identity routes keep their own CSP and Referrer-Policy`
  expects kn-identity's discovery `Cache-Control: public, max-age=300` (spec 09a).
