# Acceptance drafts — P1.10 edge

Spec: [`../../specs/p1/10-edge.md`](../../specs/p1/10-edge.md) (reviewed 2026-11-01). The
external contract this slice serves is tenant resolution by slug, bearer (JWT) and PAT
authentication, and the error envelope on the record paths: `api/*.spec.ts` are `@contract` and
must pass on today's Kelta first. (review 2026-11-01, Q2 and finding 22) Security headers are
not external contract: their baseline case is in `kn/edge/headers.spec.ts`, untagged. Every draft under `kn/` is a Kelta Next suite and runs on Kelta Next only
(spec §6).

The negative token cases of spec 09a's review (decision 1: an ID token, a missing `typ`, an
unknown `kid`, `alg` `none` and `HS256`) are in `kn/edge/jwt.spec.ts`. The end-to-end proof
that the real signer's assertion passes kn-core's verifier (decision 2) is a kn-edge and `kn`
integration test (spec §6, C7); `kn/edge/caller-identity.spec.ts` adds the black-box view.

**None of these has run yet.**

## Where each file goes

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | shared environment and helpers | — |
| `api/tenant-resolution.spec.ts` | `api/tests/edge/` | `@contract` | R1, R2, R19 |
| `api/jwt.spec.ts` | `api/tests/edge/`, next to `errors/auth.spec.ts` | `@contract` | R3, R4, R5 |
| `api/pat.spec.ts` | `api/tests/edge/` | `@contract` (Kelta Next: PAT slice, Phase 2, Q1) | R2, R6 |
| `kn/edge/tenant-resolution.spec.ts` | `kn/edge/` | Kelta Next suite | R1, C2, C3 |
| `kn/edge/jwt.spec.ts` | `kn/edge/` | Kelta Next suite | R5, C8, C9, C18, C29 |
| `kn/edge/route-check.spec.ts` | `kn/edge/` | Kelta Next suite | R8 |
| `kn/edge/routing.spec.ts` | `kn/edge/` | Kelta Next suite | R15, R18, R21, C4, C21, C23 |
| `kn/edge/errors.spec.ts` | `kn/edge/` | Kelta Next suite | R3, R10, C5, C6, C12 |
| `kn/edge/headers.spec.ts` | `kn/edge/` | Kelta Next suite | R12, C13 |
| `kn/edge/cors.spec.ts` | `kn/edge/` | Kelta Next suite | R13, R14, C14, C26 |
| `kn/edge/limits.spec.ts` | `kn/edge/` | Kelta Next suite | R16, C15 |
| `kn/edge/caller-identity.spec.ts` | `kn/edge/` | Kelta Next suite | R10, C7 |
| `kn/platform/edge-lifecycle.sh` | `kn/platform/` | Kelta Next suite; bash + curl + docker compose | R18, R20, C19, C20 |

Rules covered elsewhere are not repeated here:

- The route table's validation and feed (C1), the JWT checks a black-box client cannot reach
  (`tenant_id`, `nbf`, skew, `token_type`, `sub`), the PAT cache and last-used batch (R6, R7),
  the principal cache drops (C10), the portal rule (R9), client-address resolution (R11),
  upstream timeouts (R17), raw-path forwarding (R21) and the Pingora mitigations (M1–M10):
  kn-edge unit and integration tests (spec §6). (review 2026-11-01) So are the HTTP/1.1 framing
  and smuggling corpus (C28, raw sockets against a recording upstream), the downstream
  deadlines, the upgrade policy, the assertion's `htm`/`htu` (C30), the Cedar policy feed (C11),
  the revocation bucket (C18) and a preflight never being forwarded (R14).
- The `403` `@contract` case for a caller without `API_ACCESS`: spec 06's `me.spec.ts`.
- `/internal/**` through the edge: spec 06's `caller-identity.spec.ts`.
- `/actuator/health/*` shapes: spec 01's `health.spec.ts`, run against the edge.
- The drain on SIGTERM: spec 01's `shutdown-drain.sh`, run against the edge.

## When each one runs

- **`@contract` (`api/*.spec.ts`)**:
  - On today's Kelta now, through kn-acceptance's `make contract-oracle`, with
    `KN_TARGET=reference`. It must pass twice in a row, each time on a fresh stack.
  - On Kelta Next at the Phase 1 gate, once slices 06, 08, 09a and 10 have landed.
  - `api/pat.spec.ts` runs on Kelta Next only with `KN_PATS=1` or from Phase 2 (spec Q1,
    decided: PATs are Phase 2 and the Phase 1 gate has no PAT row); before that it skips with
    that reason.
  - `api/jwt.spec.ts › an expired token is 401` needs `EXPIRED_TOKEN` from the stack it runs on.
- **`kn/edge/*.spec.ts`**: when slice 10 lands on a stack with slices 06, 08 and 09a.
  - `jwt.spec.ts › a revoked access token is refused` skips until slice 09b lands (spec Q5).
  - Cases that need an optional fixture skip with the variable they need (`support.ts` → `WAITS`).
  - `tenant-resolution.spec.ts` cases that create a tenant need `ALLOW_MUTATION=1` and
    `PLATFORM_TOKEN`.
- **`kn/platform/edge-lifecycle.sh`**:
  - `CASES=lifecycle` on a split compose stack (kn-edge, kn-core and NATS as separate services).
    The all-in-one `kn` starts the edge and core together, so it cannot run these.
  - `CASES=proxy` on a stack whose edge runs `KN_EDGE_PROXY_PROTOCOL=required`, from a host that
    is not a trusted PROXY sender, with `HEALTH_URL` pointing at `KN_EDGE_HEALTH_PORT`.

Output:

- The shell script prints one `PASS`, `FAIL` or `SKIP` line per case, then the detail. It exits
  non-zero only when a case failed (P1.02's convention).
- The Playwright specs report through Playwright.

## Fixtures

- **Tenant A.** `API_BASE_URL` is `<edge>/<tenant A slug>`; `API_TOKEN` is a System
  Administrator of tenant A, not a platform admin. `NO_API_ACCESS_TOKEN` is a Minimum Access
  user of tenant A. Same fixtures as the P1.06 drafts.
- **Tenant B.** `TENANT_B_BASE_URL` and `TENANT_B_TOKEN`: a second tenant and its admin, for the
  cross-tenant cases.
- **Tokens.** On Kelta Next:
  - `ID_TOKEN`: the ID token from the same sign-in as an access token (spec 09a token
    response).
  - `EXPIRED_TOKEN`: an access token of tenant A that expired more than two minutes ago. Keep
    one from an earlier run, or sign in on a stack whose access-token lifetime is short. The
    `@contract` case needs one from today's Kelta too.
  - `OIDC_ISSUER`: tenant A's issuer, `<issuer base>/<slug>`. The `HS256` case reads its JWKS;
    the audience case expects `<OIDC_ISSUER>/api` in the access token's `aud`; the routing case
    expects `404` for `internal` and `actuator` under it.
- **Origins.** `CORS_ORIGIN` is one origin that `edge.cors.allowed-origin-patterns` allows for
  tenant A; the stack's seeded value is `[]`, so set the platform value first. The disallowed
  origin is `https://acc-p110.invalid` (RFC 2606).
- **Tenants.** The tenant cases make tenants with slugs `acc-p110-…` and set each one
  `DECOMMISSIONED` at the end. Kelta Next has no tenant delete, so their rows stay: run them on
  a throwaway stack.
- **PATs.** `api/pat.spec.ts` mints PATs named `acc-p110-pat-…` with a one-day expiry and
  revokes them.

## Landing in kn-acceptance

- `api/*.spec.ts` go under `api/tests/edge/` and switch to that suite's support: `fixtures.ts`
  (`otherApi` is the tenant A admin, `anon` the anonymous client) and `errors-support.ts`
  (`ownTenant`, `createUser`). Update `api/README.md`'s `@contract` table.
- `api/jwt.spec.ts` overlaps `api/tests/errors/auth.spec.ts`. Keep both: the errors suite checks
  the envelope, this one the edge's verdicts.
- `kn/edge/*.spec.ts` and `kn/platform/edge-lifecycle.sh` go under `kn/edge/` and `kn/platform/`.
- `support.ts`'s `sendRaw` goes into kn-acceptance's shared support: the dot-segment, ambiguous
  path, absolute-form and chunked cases need a client that does not parse the URL.

## Running

### `@contract` on today's Kelta

From a container on kn-acceptance's compose network (`make up seed` first):

```bash
export KN_TARGET=reference
export API_BASE_URL=http://kelta-gateway:8080/<tenant A slug>
export API_TOKEN=<tenant A admin token>
export TENANT_B_BASE_URL=http://kelta-gateway:8080/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>
npx playwright test api/
```

### Kelta Next

```bash
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export TENANT_B_BASE_URL=http://<kn edge>/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>
export NO_API_ACCESS_TOKEN=<tenant A Minimum Access user token>
export ID_TOKEN=<tenant A ID token> EXPIRED_TOKEN=<expired tenant A access token>
export OIDC_ISSUER=http://<kn edge>/<issuer path>/<tenant A slug>
export CORS_ORIGIN=https://app.example.com            # an origin the stack allows
export PLATFORM_BASE_URL=http://<kn edge>/<platform admin's tenant slug> PLATFORM_TOKEN=<platform admin token>
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10       # what the stack has built; unset at the gate
export ALLOW_MUTATION=1                                # throwaway stack only
npx playwright test api/ kn/edge/

EDGE_URL=http://<kn edge> CASES=lifecycle kn/platform/edge-lifecycle.sh
EDGE_URL=http://<kn edge> HEALTH_URL=http://<kn edge health> CASES=proxy kn/platform/edge-lifecycle.sh
```

Run the Playwright specs once per topology: split and all-in-one (`kn`). `SETTLE_MS` (default
2000) bounds how long a new or suspended tenant may take to reach the edge.

## First-run notes

- `api/tenant-resolution.spec.ts › an unknown slug never reaches a tenant`: today's gateway
  answers an unknown slug with a token `401` (its JWT check runs first), Kelta Next `404`
  (spec C3, X6). The signed-in part accepts both; the anonymous part expects `404` on both.
- `kn/edge/headers.spec.ts › API responses carry the baseline security headers` is the former
  `api/security-headers.spec.ts`, moved untagged (spec Q2, finding 22). It checks a proxied
  `200` from core.
- `kn/edge/jwt.spec.ts`: a black-box client cannot sign, so the no-`typ` and unknown-`kid` cases
  also break the signature. They prove refusal; kn-edge's unit tests prove which check refuses.
  The ID token case is the one with a real signature.
- `kn/edge/jwt.spec.ts › alg HS256 signed with a public key is refused` signs with the PEM, the
  DER and the JWK `n` of every published key, the usual algorithm-confusion secrets.
- `kn/edge/routing.spec.ts` and `errors.spec.ts` send dot segments, ambiguous paths and an
  absolute-form target with `sendRaw` (Node's `http`), because the URL standard removes `.`,
  `..`, `%2e` and `%2e%2e` segments in the Playwright client. A proxy in front of the edge
  (Traefik) may also normalize them; run these against the edge's own listener.
- `kn/edge/cors.spec.ts` expects no `Access-Control-Allow-Credentials` (spec C14, finding 16).
  A browser client that calls with `credentials: 'include'` fails CORS on purpose.
- `kn/edge/limits.spec.ts › headers over the limit are 431` and the `431` row of `errors.spec.ts`
  send a 20 000-byte header. A proxy in front of the edge with a smaller limit answers first,
  without the envelope; run them against the edge's own listener.
- `kn/edge/headers.spec.ts › identity routes keep their own CSP and Referrer-Policy` expects
  kn-identity's discovery `Cache-Control: public, max-age=300` (spec 09a). If 09a changes it,
  change the draft.
