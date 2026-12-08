# acceptance/identity/ — Kelta Next's OIDC provider, sign-in, direct login, claim links, sessions and password change, black-box

Playwright specs for slice p1/09a (kn-identity). Spec:
[`kn-dev/specs/p1/09a-identity-core.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/09a-identity-core.md)
(reviewed 2026-11-01). Kelta Next only. The provider's former `@contract` cases (discovery, the
JWKS, the code flow with PKCE, the token claims, userinfo, R1–R4, R7, R14–R16, R19, R25), from
kn-acceptance's `api/tests/endpoints/oidc.spec.ts` and `identity/tests/sign-in.spec.ts`, are
ported into `tests/oidc.spec.ts` and assert Kelta Next's shape only (kn-dev spec
`specs/ops/acceptance-in-kn-dev.md` §4). The commands and startup refusals with no HTTP surface are
[`../platform/identity-bootstrap.sh` and `identity-startup.sh`](../platform/README.md#identity-slice-p109a).
Slice p1/09b's specs (refresh, revocation, end-session, the refresh cookie and password change)
are in this folder too: see [Sessions and password change](#sessions-and-password-change-slice-p109b).

**These suites run on kn-dev's test stack** (spec §6, review finding 11): kn-dev's
`compose.yaml` plus `compose/overlays/test.yaml`, the all-in-one `kn`, which runs the real edge since
slice 10 (kelta-io/kn-dev#81). Before that a test edge stood in for it; no test named it, so the
suites ran unchanged.

**Phase 1 gate (2026-11-02): passed.** Every gate case of this folder passed twice in a row on
both topologies (kn-dev `gate.yml` run 41391314036, kn-acceptance `80171bb`);
[`../gate/p1.yaml`](../gate/p1.yaml) lists the excluded cases with their reasons. The dated
**Status** notes below record the runs before the gate.

**Status (2026-11-01, slice 10):** ran behind the real edge (kelta-io/kn-dev#81: kn-edge
`v0.1.2`, kn-core `v0.19.0`, kn-identity `v0.4.0`), `KN_SLICES=01,02,03,04,05,06,07,08,09a,09b,09b-p4,10`,
`DIRECT_LOGIN=0`, with every fixture of `../platform/` (`identity-first-access.sh`,
`identity-token.sh`, `identity-refresh-client.sh` and `identity-sessions.sh`): 105 passed, 2
failed, 5 skipped of 112. Both failures are the Chromium cases (`claim-links.spec.ts › a real
browser opens a claim link and sets a password`, `sign-in.spec.ts › a real browser signs in under
the CSP`): that machine had no Playwright Chromium. Skipped: the four direct-login cases (direct
login off) and `a user signs in with email or username` (`OIDC_LOGIN_NAME`). The forced-change
cases use up their accounts: run `identity-sessions.sh` again before each run. Two cases changed
for the real edge: an authorize `GET` over 4096 bytes is the edge's `414` `URI_TOO_LONG` (kn-dev
spec p1/10 §9, difference 5), and a suspended tenant's discovery is the edge's `404`, so
`refresh.spec.ts` reads the token endpoint while the tenant is `ACTIVE`.

Earlier (2026-11-01): ran on that test stack (kn from kelta-io/kn-dev#54, kn-core v0.10.0,
`KN_SLICES=01,02,03,04,05,06,07,09a`): 37 passed, 2 failed, 25 skipped of 64. The two failures
are stack findings, not test bugs (First-run notes). Every skip names what it waits for.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/identity.ts` | shared environment, slice gating, the OIDC browser driver, JWT checks, claim-link and settings helpers, the Chromium runs | — |
| `tests/oidc.spec.ts` | Playwright `request` spec | R1–R4, R6, R7, R14–R17, R19, R24, R25, C1–C3, C9–C15, C24, C28, C29, the session user check |
| `tests/sign-in.spec.ts` | Playwright `request` spec, plus Chromium | R8–R12, R20, C5, C7, C8, C25, C27, C30, Q18 |
| `tests/direct-login.spec.ts` | Playwright `request` spec | R21, R22, C17, C28 |
| `tests/claim-links.spec.ts` | Playwright `request` spec, plus Chromium | C19, C32, the claim-link rules, grant holders |
| `support/slices.ts` | a later phase's slice gating for any spec: `forSlice('p2/13')` (the tag and the skip), `sliceBuilt` (../gate/README.md → Later-phase cases); the same file as every other suite's | — |
| `support/sessions.ts` | slice p1/09b: re-exports `identity.ts`; refresh, end-session, revocation, refresh-cookie, edge and password-change helpers | — |
| `tests/refresh.spec.ts` | Playwright `request` spec (09b) | 09b R1–R3, R5–R7, R12, R15, C1, C4, C10, C12, C13, X9, tenant isolation |
| `tests/sign-out.spec.ts` | Playwright `request` spec (09b) | 09b R8–R12, C5–C8, C12, C20 (P4), the user lock at code redemption |
| `tests/revocation.spec.ts` | Playwright `request` spec (09b) | 09b C9, C10 |
| `tests/password-change.spec.ts` | Playwright `request` spec (09b) | 09b R13, R14, C15, C16, the user lock at code redemption |
| `tests/refresh-cookie.spec.ts` | Playwright `request` spec (09b) | 09b C19 |
| `support/native.ts` | slice p8/03: the native client, DPoP keys and proofs (node's crypto), the native redemption and refresh, the device grant's calls, kn-identity's JSON:API calls on the issuer base | — |
| `tests/native-client.spec.ts` | Playwright `request` spec, tagged `forSlice('p8/03')` | p8/03 R3, R6, R11, R29 |
| `tests/device-grant.spec.ts` | Playwright `request` spec, tagged `forSlice('p8/03')` | p8/03 R16–R19 |
| `tests/device-sessions.spec.ts` | Playwright `request` spec, tagged `forSlice('p8/03')` | p8/03 R20–R23 |

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/identity/`; kn-dev's `extract_acceptance.py` reads this
table as `kn-dev:acceptance/identity/<test>`, and the Phase 1 parity report (kn-dev spec p1/12) maps each
gate case to the rows of its file. Slices p1/09a and p1/09b, by their §6. The former `@contract`
cases of these rows (kn-acceptance `api/tests/endpoints/oidc.spec.ts`, `oidc-sessions.spec.ts` and
the sign-in cases of `identity/`) are ported into `oidc.spec.ts`, `refresh.spec.ts` and
`sign-out.spec.ts`; the sign-in ones carry `identity.password-login`.

| Test | Inventory rows |
|---|---|
| `tests/oidc.spec.ts` | `identity.oidc-provider`, `identity.password-login` |
| `tests/sign-in.spec.ts` | `identity.password-login`, `identity.oidc-provider` |
| `tests/direct-login.spec.ts` | `identity.direct-login` |
| `tests/claim-links.spec.ts` | `core.identity-data.invites-resets` |
| `tests/admin-reset-delivery.spec.ts` | `core.identity-data.invites-resets`, `notify.internal-email` |
| `tests/delivery-notices.spec.ts` | `core.identity-data.invites-resets` |
| `tests/invitation-commands.spec.ts` | `core.identity-data.invites-resets` |
| `tests/invitation-delivery.spec.ts` | `core.identity-data.invites-resets`, `notify.internal-email` |
| `tests/invitation-eligibility.spec.ts` | `core.identity-data.invites-resets` |
| `tests/invitation-permissions.spec.ts` | `core.identity-data.invites-resets` |
| `tests/runtime-first-admin-delivery.spec.ts` | `core.identity-data.invites-resets` |
| `tests/refresh.spec.ts` | `identity.refresh-rotation` |
| `tests/sign-out.spec.ts` | `identity.sessions-signout` |
| `tests/revocation.spec.ts` | `identity.sessions-signout`, `identity.refresh-rotation` |
| `tests/password-change.spec.ts` | `identity.password-change` |
| `tests/refresh-cookie.spec.ts` | `identity.refresh-rotation` |
| `tests/native-client.spec.ts`, `tests/device-grant.spec.ts` | `identity.native-auth` |
| `tests/device-sessions.spec.ts` | `identity.device-sessions` |

## Cases

Every case needs slice 09a (`KN_SLICES`). "Also waits" names what else a case needs; without it
the case skips with that reason. "Test stack" is the 2026-11-01 run.

| File › case | Also waits | Test stack |
|---|---|---|
| `oidc.spec.ts › discovery advertises exactly what is served` | | pass |
| `› the JWKS publishes public keys that verify the tokens` | | ported; not yet run |
| `› another tenant has its own issuer` | `TENANT_B_*` | pass |
| `› an unknown tenant has no issuer` | | pass |
| `› a callback of another tenant is refused` | | pass |
| `› a missing redirect_uri is a 400 page` | | pass |
| `› an unknown client or redirect URI is never redirected to` | | ported; not yet run |
| `› a public client must send an S256 code challenge` | | ported; not yet run |
| `› request objects, repeated parameters and non-openid scopes are refused` | | pass |
| `› oversized parameters are refused` | | **fail** (First-run notes) |
| `› prompt values are checked and handled` | | pass |
| `› a deactivated user's session gets no code` | slice 08 (`/api/users`), `API_*`, `ALLOW_MUTATION` | skip: 08 |
| `› the authorization response carries iss` | | pass |
| `› prompt=none without a session answers login_required` | | pass |
| `› a signed-in browser gets a code at once, and max_age=0 asks again` | | pass |
| `› authorization code with PKCE yields signed tokens` | | ported; not yet run |
| `› the access token carries the tenant and the user's email` | | ported; not yet run |
| `› userinfo answers the signed-in user on GET and POST` | | ported; not yet run |
| `› sub is the user id in every token` | the `/api/me` half: `API_BASE_URL` | pass |
| `› the access token header is typ at+jwt and its scope keeps today's shape` | | pass |
| `› the access token's aud is the tenant API and it carries client_id` | | pass |
| `› the SPA's ID token keeps today's claims` | `OIDC_SPA_CLIENT_ID`, `OIDC_SPA_REDIRECT_URI` | pass |
| `› a client without extra claims gets only the scope's claims` | `OIDC_CLIENT_ID` not the SPA client | pass |
| `› token and userinfo answers are not cached` | | pass |
| `› a failed redemption keeps the code` | | pass |
| `› reusing a code revokes its tokens at userinfo` | | pass |
| `› an ID token is not a bearer token` | the `/api/me` half: `API_BASE_URL` | pass |
| `› alg none, HS256 and an unknown kid are refused at userinfo` | the `/api/me` half: `API_BASE_URL` | pass |
| `› userinfo refuses a token in the query string` | | pass |
| `› another tenant's token is refused at userinfo` | `TENANT_B_*` | pass |
| `› userinfo refuses a deactivated user's token` | slice 08, `API_*`, `ALLOW_MUTATION` | skip: 08 |
| `› CORS answers only the configured origins` | `CORS_ALLOWED_ORIGIN` | pass |
| `› a userinfo call with a bearer token passes the CORS preflight` | `CORS_ALLOWED_ORIGIN` | **fail** (First-run notes) |
| `› a client added to the setting works without a restart` | slices 04 and 06, `PLATFORM_*`, `ALLOW_MUTATION`; `identity.clients` writable | skip: setting 404 |
| `› a redirect URI with a fragment, userinfo or wildcard is refused by the setting` | the same | skip: setting 404 |
| `› a public client without PKCE is refused by the setting` | the same | skip: setting 404 |
| `sign-in.spec.ts › the form keeps today's ids and texts` | | pass |
| `› pages send the security headers` | | pass |
| `› a real browser signs in under the CSP` | Playwright's Chromium; no `AUTH_BASE_URL` | pass |
| `› P2.13 product name › the sign-in page title ends with platform.product-name` | slice p2/13 (`forSlice('p2/13')`, `@p2-13`); `PLATFORM_BASE_URL`, `PLATFORM_TOKEN`, `ALLOW_MUTATION` | not run |
| `› login_hint is pre-filled and escaped` | | pass |
| `› a sign-in page without a request is an error page` | | pass |
| `› a user signs in with email or username` | `OIDC_LOGIN_NAME` | skip: no username on the bootstrap admin |
| `› sign-in issues a new session cookie` | | pass |
| `› the session cookie is named for the tenant` | | pass |
| `› every failure looks the same` | the inactive and unclaimed half: slice 08, `API_*`, `ALLOW_MUTATION` | pass (first half) |
| `› the account locks after the threshold` | slices 04, 06 and 08, `API_*`, `ALLOW_MUTATION`; `identity.password.lockout-threshold` writable | skip: 08 |
| `› an expired form restarts the authorization request` | | pass |
| `› a restart URL outside the authorization endpoint is not followed` | | pass |
| `› a form post from another browser is refused` | | pass |
| `› a second tab signs in after the first` | | pass |
| `› a replayed form post signs nobody in` | | pass |
| `direct-login.spec.ts › off answers 404` | `DIRECT_LOGIN=0` | pass |
| `› on › a missing field answers 400` | `DIRECT_LOGIN=1` | skip: off |
| `› on › every credential failure answers the same 401` | `DIRECT_LOGIN=1` | skip: off |
| `› on › success answers tokens of the tenant issuer and no refresh token` | `DIRECT_LOGIN=1` | skip: off |
| `› on › a tenantSlug field must name the path's tenant` | `DIRECT_LOGIN=1` | skip: off |
| `claim-links.spec.ts` (all 14 cases) | slices 06 and 08 (users are created through `/api/users`), `API_*`, `ALLOW_MUTATION`; per case `TENANT_B_*`, `CORS_ALLOWED_ORIGIN`, `PLATFORM_*`, Chromium | skip: 08 |

## The OIDF probe (kn-dev spec p5/23 C8)

`oidf.sh` is a gate probe, not a Playwright case (`../gate/p5.yaml` `kn-oidf`, 43). It runs the
OpenID Foundation suite's Basic, RP-Initiated Logout and Config OP plans against tenant A's issuer
in the gate stack: the suite's server, nginx and mongo (`compose/oidf.yaml`, profile `oidf`, at
`kn-identity/conformance/pins.env`'s digests, which it checks) share the gate runner's network
namespace, so they reach the issuer at its own URL through `loopback.mjs`. The plans' user is
tenant A's admin; the two static clients are `kn-gate-oidf-1` and `kn-gate-oidf-2`, confidential
`identity.clients` entries in `kn-identity/conformance/clients.json`'s shape, whose secrets
`../gate/fixtures.sh` sets with `kn identity-client-secret`. It reads `plan-config.json`,
`expected-skips.json`, `accepted-warnings.json` and `summarize.py` from `kn-identity/conformance/`
as they are (the plan config's client ids are replaced with the gate's). Each module that
summarize passes (PASSED, or REVIEW) prints `PASS <plan> › <module>`, an expected skip `INFO`,
every other outcome `FAIL`. `../gate/env.sh kn-oidf` gives its variables (`OIDF_ISSUER`,
`OIDF_USERNAME`, `OIDF_PASSWORD`, `OIDF_CLIENT_{1,2}_{ID,SECRET}`, `COMPOSE`, `REGISTER_SECRET`).

## Environment

The full list, with defaults, is the header of `support/identity.ts`.

| Variable | What | Needed by |
|---|---|---|
| `OIDC_ISSUER` | the tenant issuer under test, as its tokens carry it: `<KELTA_AUTH_ISSUER_URI>/<slug>` (spec C1) | every case |
| `OIDC_CLIENT_ID`, `OIDC_REDIRECT_URI` | a public PKCE client without refresh tokens and a callback it accepts for the tenant, e.g. the CLI client's `http://127.0.0.1:<any port>/<slug>/auth/callback`; nothing listens there. From Phase 5 the seeded CLI client has refresh tokens (spec p5/19 C11), so it is a copy of the CLI client with `refreshTokens: false` (C12: the gate's `kn-gate-cli`, or `NO_REFRESH_CLIENT_ID` of `identity-refresh-client.sh`) | every case |
| `OIDC_USERNAME`, `OIDC_PASSWORD` | an ACTIVE internal user of the tenant with a password, not a platform admin | every case |
| `AUTH_BASE_URL` | the origin that reaches the issuer's host when it is not the issuer's own (a container name); the Chromium cases skip when it is set | optional |
| `OIDC_ISSUER_BASE` | `KELTA_AUTH_ISSUER_URI` (default: `OIDC_ISSUER` without its last segment) | the claim links of another tenant |
| `API_BASE_URL`, `API_TOKEN` | `<edge>/<slug>` of the same tenant and its admin (`MANAGE_USERS`, no platform-admin grant) | `/api/me`, user-creating cases |
| `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` | a platform admin's tenant and token | settings and grant-holder cases |
| `TENANT_B_ISSUER`, `TENANT_B_USERNAME`, `TENANT_B_PASSWORD`, `TENANT_B_REDIRECT_URI` | a second tenant | cross-tenant cases |
| `OIDC_SPA_CLIENT_ID`, `OIDC_SPA_REDIRECT_URI` (`OIDC_SPA_ORIGIN`) | the platform SPA client | the SPA's ID token |
| `CORS_ALLOWED_ORIGIN` | one origin of `identity.cors.allowed-origins` | CORS |
| `OIDC_LOGIN_NAME` | the username of the `OIDC_USERNAME` user | sign-in by username |
| `DIRECT_LOGIN` | `1` when the stack has direct login on, `0` when off; unset skips | direct login |
| `ALLOW_MUTATION` | `1` on a throwaway stack: cases that lock accounts, create users or change a setting | |
| `MIN_FAILURE_MS` | the stack's `identity.sign-in.min-failure-ms` (default 400) | |
| `KN_PHASE`, `KN_SLICES` | what the stack has built; unset at the gate | "runs when … lands" |
| `SETTLE_MS` | how long a change may take to reach every replica and the edge (default 2000) | |

No stack can turn direct login on yet: it needs `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` (only
`compose/overlays/test.yaml` sets it) **and** the platform setting `identity.direct-login.enabled`, which
cannot be written until kn-core installs module setting definitions (spec 09a §9, item 2). Run
with `DIRECT_LOGIN=0` until then.

## Fixtures

- **The account.** (slice p1/09b, X10) A password set by `kn bootstrap` must be changed at the
  first sign-in, so the test stack gives first access by claim link: its `kn-bootstrap` writes
  the stack admin's link to a file in its container, and nothing else.
  [`../platform/identity-first-access.sh`](../platform/README.md#identity-sessions-slice-p109b)
  copies the link out, redeems it with `OIDC_PASSWORD` and prints `OIDC_ISSUER` and
  `OIDC_USERNAME`. The stack admin is the platform admin (`PLATFORM_*`). For `OIDC_USERNAME` run
  it again with `TENANT_SLUG=<new slug>`: it bootstraps that tenant, whose admin is a tenant
  admin and not a platform admin (the bootstrap grants the platform-admin grant only when no
  one holds it), and gives that admin first access the same way. A link is single use: once
  per account and stack. Sign the accounts in with the code flow (`OIDC_CLIENT_ID`) for
  `API_TOKEN` and `PLATFORM_TOKEN`: the access tokens last 15 minutes, so take fresh ones before
  each run. A sign-in with a client that has refresh tokens (`kelta-cli` from Phase 5) also prints
  `REFRESH_TOKEN`: revoke it when done (spec p5/19 C12), or sign in with the copy without them.
- **Users and settings.** Cases make their own users with unique `example.com` emails (RFC 2606)
  and deactivate them at the end; Kelta Next has no user delete. Setting changes are restored in
  `finally`. A locked account stays locked until the lock runs out.
- **One worker.** The cases share the `OIDC_USERNAME` account. `every failure looks the same`
  signs in once before it fails on purpose, so the failure count starts at zero, stays under
  the seeded threshold of 5 under a retry, and never locks the account.

## Running

From this folder (`acceptance/identity/`), from the host against the test stack's published ports, or in
a container on its network:

```bash
npm ci
npx playwright install chromium   # the "a real browser …" cases: Playwright's Chromium
# kn-dev: GH_TOKEN=$(gh auth token) docker compose -p <project> -f compose.yaml -f compose/overlays/test.yaml up --build --wait
# First access by claim link (Fixtures): sets OIDC_ISSUER and OIDC_USERNAME for a tenant admin.
export COMPOSE="docker compose -p <project> -f <kn-dev>/compose.yaml -f <kn-dev>/compose/overlays/test.yaml --project-directory <kn-dev>"
export OIDC_PASSWORD=<a new password, at least 15 characters>
export $(TENANT_SLUG=<new slug> ../platform/identity-first-access.sh)
export OIDC_CLIENT_ID=kelta-cli OIDC_REDIRECT_URI=http://127.0.0.1:53682/<slug>/auth/callback
export OIDC_SPA_CLIENT_ID=kelta-platform OIDC_SPA_REDIRECT_URI=http://localhost:5173/<slug>/auth/callback
# Phase 5 (spec p5/19 C12): kelta-cli has refresh tokens. As the stack admin (PLATFORM_ISSUER,
# PLATFORM_USERNAME, PLATFORM_PASSWORD), add the refresh client and a copy of kelta-cli without
# refresh tokens: sets OIDC_REFRESH_* and OIDC_CLIENT_ID=acc-cli. Before Phase 5, kelta-cli will do.
export $(NO_REFRESH_CLIENT_ID=acc-cli ../platform/identity-refresh-client.sh)
export $(../platform/identity-token.sh | sed 's/^ACCESS_TOKEN=/API_TOKEN=/')   # the tenant admin's tokens (ID_TOKEN too)
export API_BASE_URL=http://localhost:<KN_DEV_HTTP_PORT>/<slug>
export PLATFORM_BASE_URL=http://localhost:<KN_DEV_HTTP_PORT>/<platform admin's slug> PLATFORM_TOKEN=<platform admin token>
export TENANT_B_ISSUER=… TENANT_B_USERNAME=… TENANT_B_PASSWORD=… TENANT_B_REDIRECT_URI=…
export CORS_ALLOWED_ORIGIN=http://localhost:5173 DIRECT_LOGIN=0
export KN_SLICES=01,02,03,04,05,06,07,09a   # what the stack has built; unset at the gate
export ALLOW_MUTATION=1                     # throwaway stack only
npx playwright test
npm run typecheck
```

The Playwright image `mcr.microsoft.com/playwright:v1.64.1-noble` has Chromium; with
`--network host` it reaches the published ports as the host does.

## First-run notes

- **`oversized parameters are refused` fails at its GET step** (stack finding). A query over
  `identity.authorize.max-request-bytes` (seeded 8192) must answer the 400 page (spec step 0),
  and the POST form body does. A GET with a query of about 6 KB or more answers `401` before
  kn-identity sees it: the edge's `Kn-Assertion` carries the path and query in `htu`, and
  kn-sdk-rust's verifier refuses an assertion over 8 KiB. Either the edge answers `414` for a
  long target, or the assertion cap and the setting's range must fit together (kn-dev spec
  09a/10).
- **`a userinfo call with a bearer token passes the CORS preflight` fails** (stack finding,
  spec 09a §9 item 4): no service has an `OPTIONS` route yet (kn-sdk-rust `Routes::options`), so
  the preflight answers `405`. A token request needs no preflight (a form post), and its answer
  carries `Access-Control-Allow-Origin`: `CORS answers only the configured origins` checks it.
- A repeated `state` answers `invalid_request` without a `state` (the server cannot pick one), so
  the repeated-parameter check repeats `nonce`.
- A successful sign-in post redirects to the client at once, with the code (spec 09a, Headers);
  `afterPost` follows it, or the restart to the authorization endpoint.

## Sessions and password change (slice p1/09b)

Spec: [`kn-dev/specs/p1/09b-identity-sessions.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/09b-identity-sessions.md)
(reviewed 2026-11-01). Kelta Next only, like the 09a specs. The former `@contract` cases of
refresh, revocation and end-session (R1–R3, R5–R11, C9; kn-acceptance
`api/tests/endpoints/oidc-sessions.spec.ts`) are ported into `refresh.spec.ts` and
`sign-out.spec.ts`; the revocation one is `revocation.spec.ts › a refused revocation ends nothing`
(kn-dev spec `specs/ops/acceptance-in-kn-dev.md` §4). Refresh rotation and reuse (C1) are
`refresh.spec.ts › reusing a rotated refresh token revokes the whole family`; sign-out revoking
the family (C5) is `sign-out.spec.ts › end-session revokes the session's refresh tokens`. The
direct-login half of the forced change (C17) and the forced-change accounts are
[`../platform/identity-sessions.sh`](../platform/README.md#identity-sessions-slice-p109b).

**Status (2026-11-01):** every case needs slices 09a and 09b (`gateOnIdentitySlices('09b')`) and
skips with "runs when 09b / 09a land" until `KN_SLICES` lists both. The edge checks (a revoked
access token refused at the edge within the bound) join once slice 10 lands (`edgeChecks()`: the
test edge has no revocation view). Run on kn-dev's test stack with kn-identity `v0.2.0`
(kelta-io/kn-dev#72), accounts from `../platform/identity-first-access.sh` and the refresh
client from `../platform/identity-refresh-client.sh` (Fixtures): 28 passed, 1 failed, 19
skipped. The failure is `only a listed origin gets CORS with credentials`: the preflight answers
`405` (no `OPTIONS` routes yet, kn-dev spec p1/09b §9 follow-ups). Skipped: 8 need `API_TOKEN`,
6 are the sign-out confirmation (`09b-p4`, kn-identity `v0.3.0`), and one each needs the edge's
revocation view (slice 10), `FORCED_*`, `FORCED_LOCKOUT_*`, `PLATFORM_TOKEN` and `TENANT_B_*`.
The first run, without the refresh client, had 18 more failures: `OIDC_REFRESH_*` fell back to
the SPA, a cookie client, whose token requests answer "The request's Origin is not allowed for
this client".
The sign-out confirmation's cases (spec P4, C20: end-session without `id_token_hint` asks the
user) also skip with "runs when 09b-p4 lands" until `KN_SLICES` lists `09b-p4`, the kn-identity
build with the confirmation.

### Cases

"Also waits" names what a case needs beyond 09a and 09b; without it the case skips with that
reason. "Refresh client" is `OIDC_REFRESH_*` (or `OIDC_SPA_*`, below). "Edge" means the case's
edge checks run only with slice 10 and `API_BASE_URL`; the rest of the case runs without them.

| File › case | Also waits |
|---|---|
| `refresh.spec.ts › discovery advertises exactly the 09b additions` | |
| `› a refresh answer is a full token response of the same user` | refresh client; the `/api/me` half: `API_BASE_URL` |
| `› an unknown refresh token is refused` | refresh client |
| `› a refresh without client_id is refused and spends nothing` | refresh client |
| `› a refreshed ID token keeps sid and auth_time and has no nonce` | refresh client |
| `› reusing a rotated refresh token revokes the whole family` | refresh client |
| `› a revoked family's access token is refused at userinfo and at the edge` | refresh client; edge |
| `› a refresh may narrow the scope, never widen it` | refresh client |
| `› a client without refresh tokens cannot refresh` | |
| `› a refresh token sent with another client's id spends and revokes nothing` | refresh client |
| `› tokens of another tenant are refused everywhere` | refresh client, `TENANT_B_ISSUER` |
| `› refresh after deactivation is refused, and reactivation revives nothing` | refresh client; slices 06 and 08, `API_*`, `ALLOW_MUTATION`; edge |
| `› a deactivation undone at once still ends the older grants` | the same |
| `› a tenant that leaves ACTIVE loses every grant` | refresh client; slice 06, `PLATFORM_*`, `ALLOW_MUTATION`; edge |
| `sign-out.spec.ts › end-session revokes the session's refresh tokens` | refresh client |
| `› end-session signs the browser out and returns to the client with state` | refresh client |
| `› end-session refuses the session's access tokens at the edge` | refresh client; slice 10 and `API_BASE_URL` |
| `› a code issued before end-session is refused after it` | refresh client |
| `› end-session keeps the user's other sessions` | refresh client |
| `› end-session works after the session has ended and twice with one hint` | refresh client |
| `› end-session with another user's hint keeps this browser's session` | refresh client; slices 06 and 08, `API_*`, `ALLOW_MUTATION` |
| `› end-session without a post-logout URI shows the signed-out page and clears the cookie` | refresh client |
| `› end-session errors are pages, never redirects` | refresh client |
| `› a client without a post-logout rule is never redirected` | |
| `› deactivating a user ends their sessions` | slices 06 and 08, `API_*`, `ALLOW_MUTATION`; edge |
| `› sign-out confirmation › end-session without a hint asks and ends nothing` | `09b-p4`; refresh client |
| `› sign-out confirmation › the confirmation signs this browser out and shows the signed-out page` | `09b-p4`; refresh client |
| `› sign-out confirmation › the confirmation returns to a client's listed post-logout URI with state` | `09b-p4`; refresh client |
| `› sign-out confirmation › a post-logout URI without a hint needs client_id` | `09b-p4`; refresh client |
| `› sign-out confirmation › a confirmation posted from another site ends nothing` | `09b-p4`; refresh client |
| `› sign-out confirmation › a spent confirmation is refused` | `09b-p4`; refresh client |
| `revocation.spec.ts › revoking a refresh token ends its grant` | refresh client; edge |
| `› revoking an access token ends its grant` | refresh client; edge |
| `› an unknown or malformed token answers 200` | refresh client |
| `› a refused revocation ends nothing` | refresh client |
| `› a public client cannot revoke or probe another client's token` | refresh client; edge |
| `› revoking a rotated refresh token ends the live family` | refresh client; edge |
| `password-change.spec.ts › self-service change › a user changes their password and keeps only this grant` | refresh client; slices 06 and 08, `API_*`, `ALLOW_MUTATION`; edge |
| `› self-service change › a code issued in another browser before the change is refused after it` | refresh client; slices 06 and 08, `API_*`, `ALLOW_MUTATION` |
| `› self-service change › a wrong current password is refused and counts toward lockout` | the same, plus slice 04 and `identity.password.lockout-threshold` writable |
| `› self-service change › a new password that breaks a rule or repeats the current one is refused` | refresh client; slices 06 and 08, `API_*`, `ALLOW_MUTATION` |
| `› self-service change › the call needs a signed-in user` | refresh client; edge |
| `› forced change › a flagged credential must be changed at sign-in, then continues to the client` | `FORCED_ISSUER`, `FORCED_USERNAME`, `FORCED_PASSWORD`, `FORCED_REDIRECT_URI` |
| `› forced change › a wrong current password on the change form counts toward lockout` | `FORCED_LOCKOUT_ISSUER`, `FORCED_LOCKOUT_USERNAME`, `FORCED_LOCKOUT_REDIRECT_URI`, `FORCED_PASSWORD` |
| `refresh-cookie.spec.ts` (all 8 cases) | `OIDC_SPA_CLIENT_ID`, `OIDC_SPA_REDIRECT_URI` (and `OIDC_SPA_ORIGIN` when the callback's origin is not listed in `identity.cors.allowed-origins`) |

Rules covered elsewhere: R4, C2, C3, C11, C14, C18 and the unit halves of the rows above are
kn-identity, kn-sdk-rust (`kn-revocation`) and `kn` tests (spec §6). The OIDF basic plan with
`oidcc-refresh-token` and the RP-Initiated Logout plan run in kn-identity CI (spec Q17). The edge's
latency bound under load (p99 under 1 s) is slice 10's test; these cases check one token at a time
against `REVOCATION_BOUND_MS`, and each edge check adds a `revocation-ms` annotation.

### Environment

09a's variables (above), plus (the full list, with defaults, is the header of
`support/sessions.ts`):

| Variable | What | Needed by |
|---|---|---|
| `OIDC_REFRESH_CLIENT_ID`, `OIDC_REFRESH_REDIRECT_URI` | a public client with refresh tokens in the token answer's body, `postLogoutRedirectRule: redirect-origin`, and a callback for the `OIDC_ISSUER` tenant (default: `OIDC_SPA_*`) | every refresh, end-session, revocation and self-service change case |
| `OIDC_SPA_CLIENT_ID`, `OIDC_SPA_REDIRECT_URI` (`OIDC_SPA_ORIGIN`) | the platform SPA, a `refreshTokenCookie` client on Kelta Next | `refresh-cookie.spec.ts` |
| `OIDC_POST_LOGOUT_REDIRECT_URI` | a post-logout URI the refresh client accepts (default: its callback's origin plus `/?logged_out=true`) | end-session cases |
| `FOREIGN_POST_LOGOUT_URI` | a URI on an origin no client registers (default `https://post-logout.invalid/`) | |
| `REVOCATION_BOUND_MS` | how long a revoked access token may still pass the edge (default 1500: the 1 s bound plus the 100 ms poll and one request) | edge checks |
| `FORCED_ISSUER`, `FORCED_USERNAME`, `FORCED_PASSWORD`, `FORCED_REDIRECT_URI` | a flagged bootstrap admin, made by `../platform/identity-sessions.sh` | the forced change |
| `FORCED_LOCKOUT_ISSUER`, `FORCED_LOCKOUT_USERNAME`, `FORCED_LOCKOUT_REDIRECT_URI` | a second such account (same `FORCED_PASSWORD`) | the change form's lockout |
| `LOCKOUT_THRESHOLD` | the stack's platform `identity.password.lockout-threshold` (default 5, the seeded value) | the change form's lockout |
| `NATIVE_CLIENT_ID` | the native client (default `kelta-native`, kn-dev spec p8/03 R1) | the p8/03 cases |
| `NATIVE_APP_SCHEME` | the app scheme of a bundle id the stack lists in `native.apple.app-ids` (the bundle id lower-cased, R3), e.g. `io.kelta.app` | `native-client.spec.ts`, `device-sessions.spec.ts` and the P8.03 cases of `refresh.spec.ts`, `revocation.spec.ts` |
| `NATIVE_ANDROID_SCHEME` | a package name of `native.android.app-ids` (R29); optional | `native-client.spec.ts › a listed Android package signs in` |

### Fixtures

- **The refresh client.** On Kelta Next the platform SPA keeps its refresh token in a cookie
  (spec "Refresh cookie", C19), so the stack's setup adds a test client to `identity.clients`
  (`type` `public`, `refreshTokens: true`, `refreshTokenCookie: false`, the SPA's redirect rule
  and URIs, `postLogoutRedirectRule: redirect-origin`) and `OIDC_REFRESH_*` name it.
  [`../platform/identity-refresh-client.sh`](../platform/README.md#the-refresh-client-p109b)
  adds it as an operator would: it signs the platform admin in with the CLI client, copies the
  SPA's entry with those changes (id `acc-refresh` unless `REFRESH_CLIENT_ID` says otherwise),
  writes the list with core's settings API (`PUT /api/admin/settings/identity.clients/platform`),
  waits until kn-identity accepts the client, and prints `OIDC_REFRESH_CLIENT_ID` and
  `OIDC_REFRESH_REDIRECT_URI` (the SPA's callback origin, which the seeded
  `identity.cors.allowed-origins` lists). Nothing in kn-identity or kn-core knows the client. A
  rerun changes nothing.
- **The CLI client.** `OIDC_CLIENT_ID` has no refresh tokens and no post-logout rule; the negative
  cases use it as "another client". From Phase 5 the seeded `kelta-cli` has refresh tokens (spec
  p5/19 C11), so `OIDC_CLIENT_ID` is a copy of it with `refreshTokens: false` (C12): the gate's
  `kn-gate-cli` (`../gate/fixtures.sh` step 4), or the copy `identity-refresh-client.sh` makes with
  `NO_REFRESH_CLIENT_ID`. `refresh.spec.ts › a client without refresh tokens cannot refresh` and
  `revocation.spec.ts`'s CLI part sign in with it.
- **Accounts.** Cases sign in as `OIDC_USERNAME` and end only their own grants and sessions.
  Mutating cases make their own users (`claimUser()`), deactivate them at the end, and restore
  every setting they change in `finally`. A bootstrap admin whose password came from
  `KELTA_BOOTSTRAP_ADMIN_PASSWORD` gets the change form at its first sign-in: do not use it as
  `OIDC_USERNAME`. The test stack's admins get first access by claim link instead (spec Q9, X10):
  `../platform/identity-first-access.sh`, as in 09a's Fixtures above.
- **Tenants.** `a tenant that leaves ACTIVE loses every grant` creates a tenant `acc-p109b-…`
  through the platform tenant API, gives its admin a password through a claim link, then
  suspends and reactivates it. Kelta Next has no tenant delete: run it on a throwaway stack.
- **The forced-change accounts.** `FORCED_PASSWORD=<at least 15 characters> ../platform/identity-sessions.sh`
  bootstraps two tenants whose admins have that password, flagged, and prints the `FORCED_*` and
  `FORCED_LOCKOUT_*` values. The forced case uses its account up and the lockout case locks its
  own: the next run needs new ones.

### Running

```bash
# 09a's variables and stack (Running, above), plus:
export OIDC_SPA_CLIENT_ID=<SPA client id> OIDC_SPA_REDIRECT_URI=<SPA callback for the tenant>
# The stack admin (the platform admin) gets first access too, as PLATFORM_ISSUER and PLATFORM_USERNAME
# (with the same OIDC_PASSWORD), then adds the refresh client: OIDC_REFRESH_CLIENT_ID, OIDC_REFRESH_REDIRECT_URI.
export $(../platform/identity-first-access.sh | sed 's/^OIDC_/PLATFORM_/')
export $(../platform/identity-refresh-client.sh)
export KN_SLICES=01,02,03,04,05,06,07,08,09a,09b   # add 10 once it lands, 09b-p4 once kn-identity has the sign-out confirmation; unset at the gate
(cd ../platform && FORCED_PASSWORD=<a new password> ./identity-sessions.sh)   # prints FORCED_* and FORCED_LOCKOUT_*
export FORCED_ISSUER=… FORCED_USERNAME=… FORCED_REDIRECT_URI=… FORCED_PASSWORD=<the same password>
export FORCED_LOCKOUT_ISSUER=… FORCED_LOCKOUT_USERNAME=… FORCED_LOCKOUT_REDIRECT_URI=…
npx playwright test tests/refresh.spec.ts tests/sign-out.spec.ts tests/revocation.spec.ts tests/password-change.spec.ts tests/refresh-cookie.spec.ts
```

Run each once per topology: split and all-in-one (`kn`).

### Notes for the first run

- **A platform write of kn-identity's settings applies on the first write** from kn-core
  `v0.19.0` (kn-dev spec p1/09b §9 follow-ups). Before it, kn-identity's config handler could
  read core's settings layers before core had applied the write and keep the old value until the
  next one. 09a's `oidc.spec.ts › a client added to the setting works without a restart` is the
  case that checks it; on an older core it fails with "the new client is accepted: not within
  15000 ms" (`SETTLE_MS=15000`).

- The edge checks poll every 100 ms up to `REVOCATION_BOUND_MS`. A failure there with a
  `revocation-ms` close to the bound is the bound, not a flake: report it against slice 10 and
  kn-identity's relay path.
- `a deactivation undone at once still ends the older grants` writes `INACTIVE` then `ACTIVE`
  with no pause, so kn-identity may handle the event after the reactivation. It checks the
  `statusChangedAt` rule (spec Q13) and needs spec 06's internal API to answer
  `statusChangedAt` (X17).
- `a wrong current password is refused and counts toward lockout` writes the tenant value of
  `identity.password.lockout-threshold` (bounds 3–10); before the gate it skips while core
  answers 404 for that key (spec 09a §9, item 2). Every refused attempt takes at least
  `MIN_FAILURE_MS`.

## P2.17 invitations and administrator reset

`tests/invitation-commands.spec.ts`, `tests/invitation-delivery.spec.ts`,
`tests/admin-reset-delivery.spec.ts`, `tests/invitation-eligibility.spec.ts`,
`tests/invitation-permissions.spec.ts`, `tests/runtime-first-admin-delivery.spec.ts` and
`tests/delivery-notices.spec.ts` are the black-box cases of `specs/p2/17-invites-admin-reset.md`
(Q1 mailed ADMIN_RESET, Q2 ordinary default true, Q3 independent first-admin; PAT-origin issuance
prohibited). They are tagged p2/17. The spec's §6 records the local run and what stays open; none
of this is gate evidence, and the suite must not run against an ordinary deployment.

The delivery cases require the disposable `MAILPIT_URL`, current tenant administrator/user
creation credentials and `ALLOW_MUTATION=1`. They temporarily set the tenant's
`identity.auto-invite-on-create`, restore its exact prior override (or absence), create unique
users and deactivate them during cleanup. The sink must be the same one used by Notify;
missing sink/configuration is a failure when these cases are selected. They read real mail
with Node fetch rather than retaining credential-bearing mail bodies in Playwright traces.
Never attach the returned links or message bodies to logs, traces or test reports. The full
retained-evidence secret scan remains required, including browser/redemption artifacts.

The cases cover anonymous/missing-target boundaries, automatic first-password email
and single-use sign-in, explicit resend invalidation, and recommended mailed reset with two-session/refresh revocation, forced change and stale-ticket refusal. Automatic-invite off and cross-tenant emailed-token redemption are also covered. Cross-tenant commands and actual low-permission member refusals are covered, and
`delivery-notices.spec.ts` reads the password-changed and account-locked notices from the sink.
Fault delivery is proven natively in kn-identity and kn-core (spec §6). Eligibility cases cover inactive/PORTAL
targets, missing reset credentials and existing invitation credentials. Concurrent emailed-link
redemption requires exactly one winner and verifies the stored winning password from a fresh jar.
The auto-off case requires a causal committed suppression receipt bound to the actual creation
generation and false-setting revision.

The PAT regression first proves an owned administrator PAT works for ordinary API access
and retains MANAGE_USERS, then requires403 on both credential-issuance commands. This
preserves approved01; reset does not implicitly revoke PATs or invent new token scopes.
Dynamic passwords, action tokens, PATs and OIDC token responses register in the runner's private
secret inventory. Compressed ZIP/gzip scanning merged in Dev219. These local/tooling checks
do not establish deployed safety or complete slice acceptance; production fault proofs remain.

A fresh owned platform-admin grant also proves tenant management authority cannot invoke either
credential command for a grant holder; the operator revokes that exact grant before cleanup.
