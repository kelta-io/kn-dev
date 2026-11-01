# Acceptance drafts — P1.09b identity sessions

Spec: [`../../specs/p1/09b-identity-sessions.md`](../../specs/p1/09b-identity-sessions.md)
(reviewed 2026-11-01). Refresh, end-session and their discovery entries are external contract:
`api/oidc-sessions.spec.ts` is `@contract` and must pass on today's Kelta first. Every other
draft is a Kelta Next suite and runs on Kelta Next only (spec §6).

The review (2026-11-01, kn-dev#43) changed these drafts: the refresh rotation cases that
kn-acceptance's `identity/` suite already tags `@contract` are no longer copied (finding 8); two
shared `@contract` cases were added (the CLI gets no refresh token; revocation without client
authentication is `401`); and the Kelta Next suites gained the cases of findings 1, 9, 11, 12, 13
and 15 (see the spec §6 rows).

The spec 11 review (2026-11-01, spec 11 X16) made the platform SPA a `refreshTokenCookie`
client on Kelta Next: its refresh token is an `HttpOnly` cookie, never in a token answer's body
(spec "Refresh cookie", C19). So on Kelta Next the refresh and end-session cases use a public
test client with refresh tokens in the body (`OIDC_REFRESH_*`), and the new
`kn/identity/refresh-cookie.spec.ts` covers the SPA itself (`OIDC_SPA_*`).

**None of these has run yet.**

## Where each file goes

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | re-exports P1.09a's support; adds refresh, end-session, revocation, edge and password-change helpers | — |
| `api/oidc-sessions.spec.ts` | `api/tests/endpoints/oidc-sessions.spec.ts` | `@contract`: today's Kelta first, then Kelta Next | R1–R3, R5–R11, C9 |
| `kn/identity/refresh.spec.ts` | `kn/identity/` | Kelta Next suite | R5, R7, R12, R15, C1, C4, C10, C12, C13, X9, tenant isolation |
| `kn/identity/sign-out.spec.ts` | `kn/identity/` | Kelta Next suite | R10, R12, C5–C8, C12, user lock and code redemption |
| `kn/identity/revocation.spec.ts` | `kn/identity/` | Kelta Next suite | C9, C10 |
| `kn/identity/password-change.spec.ts` | `kn/identity/` | Kelta Next suite | R13, R14, C15, C16, user lock and code redemption |
| `kn/identity/refresh-cookie.spec.ts` | `kn/identity/` | Kelta Next suite (spec 11 review 2026-11-01) | C19 |
| `kn/platform/identity-sessions.sh` | `kn/platform/` | Kelta Next suite; bash + compose + psql + curl, sources P1.02's [`lib.sh`](../p1-02/lib.sh) | R14, C17 |

Rules covered elsewhere: R4, C2, C3, C11, C14, C18 and the unit halves of the rows above
are kn-identity, kn-sdk-rust (`kn-revocation`) and `kn` tests (spec §6). That a bootstrap
password is stored flagged is P1.09a's `identity-bootstrap.sh`. The OIDF basic plan with
`oidcc-refresh-token` and the RP-Initiated Logout plan run in kn-identity CI (spec Q17), not
here. The edge's latency bound under load (p99 under 1 s) is slice 10's test; the cases here
check one token at a time against `REVOCATION_BOUND_MS`.

### kn-acceptance's `identity/` reference cases (review 2026-11-01, finding 8)

kn-acceptance's `identity/tests/sign-in.spec.ts` already holds cases of this slice. The drafts
neither copy nor contradict them:

- `Refresh-token rotation › a refresh returns a new refresh token and an access token the gateway
  accepts @contract` and `› the replaced refresh token is refused with invalid_grant @contract`
  gate R2 and R3. This folder's R2 case checks only what they do not: the response's fields and
  headers, and the refreshed ID token (R7).
- `Refresh-token rotation › replaying a replaced refresh token revokes its successor too` and
  `Sign-out › after sign-out the session's refresh token is refused` are quarantined in
  `quarantine/identity.md`: they are the C1 and C5 holes of today's Kelta. A `@contract` case
  asserts only what today's Kelta passes, so Kelta Next's gate for C1 and C5 is
  `kn/identity/refresh.spec.ts › reusing a rotated refresh token revokes the whole family` and
  `kn/identity/sign-out.spec.ts › end-session revokes the session's refresh tokens`. The two
  reference cases leave quarantine when today's Kelta is fixed (a separate session); they then
  pass on both stacks and may be tagged `@contract`. `KN_WITH_QUARANTINE=1` runs them meanwhile.
- `Sign-out › sign-out returns to the UI and ends the kelta-auth session` and `› sign-out refuses
  a post-logout redirect outside the UI` pin today's UI; they stay reference cases (R8, R11).

## When each one runs

- **`@contract` (`api/oidc-sessions.spec.ts`)**:
  - On today's Kelta now, through kn-acceptance's `make contract-oracle`. It must pass twice in
    a row, each time on a fresh stack.
  - On Kelta Next once 09b lands, on P1.09a's test stack; at the Phase 1 gate through slice
    10's edge.
  - Every case needs a public client with refresh tokens in the body and a post-logout rule:
    the platform SPA on today's Kelta (`OIDC_SPA_*`), a test client on Kelta Next
    (`OIDC_REFRESH_*`, Fixtures). It skips without it.
- **`kn/identity/*.spec.ts`**: when slice 09b lands, on P1.09a's test stack (its spec §6) until
  slice 10 lands, then on the real edge ((slice p1/10 wiring, 2026-11-01) landed: the test
  stack runs the real edge). The test edge had no revocation view, so every check
  that a revoked access token is refused **at the edge** runs only when `KN_SLICES` includes
  `10` (or is unset) and `API_BASE_URL` is set (`edgeChecks()` in `support.ts`); the rest of each
  case runs without it. Cases that need more skip with the reason:

  | Needs | Cases |
  |---|---|
  | `OIDC_REFRESH_CLIENT_ID`, `OIDC_REFRESH_REDIRECT_URI` (on Kelta Next; `OIDC_SPA_*` stand in on today's Kelta) | every refresh, end-session, revocation and self-service change case |
  | `OIDC_SPA_CLIENT_ID`, `OIDC_SPA_REDIRECT_URI` (and `OIDC_SPA_ORIGIN` when the callback's origin is not listed) | every `refresh-cookie.spec.ts` case |
  | slice 10 and `API_BASE_URL` | `end-session refuses the session's access tokens at the edge`; the edge part of the others |
  | `API_BASE_URL`, `API_TOKEN`, `ALLOW_MUTATION=1` | deactivation and reactivation; `end-session with another user's hint keeps this browser's session`; every self-service change case but `the call needs a signed-in user` |
  | `PLATFORM_BASE_URL`, `PLATFORM_TOKEN`, `ALLOW_MUTATION=1` | `a tenant that leaves ACTIVE loses every grant` |
  | `TENANT_B_ISSUER` (P1.09a's second tenant) | `tokens of another tenant are refused everywhere` |
  | `FORCED_ISSUER`, `FORCED_USERNAME`, `FORCED_PASSWORD`, `FORCED_REDIRECT_URI` | the forced change at sign-in |
  | `FORCED_LOCKOUT_ISSUER`, `FORCED_LOCKOUT_USERNAME`, `FORCED_LOCKOUT_REDIRECT_URI`, `FORCED_PASSWORD` | `a wrong current password on the change form counts toward lockout` |

- **`kn/platform/identity-sessions.sh`**: on a compose stack of the `kn` image once 09b lands.
  Its direct-login case needs `DIRECT_LOGIN=1` (P1.09a's test stack).

Output:

- The shell script prints one `PASS`, `FAIL` or `SKIP` line per case, then the detail. It exits
  non-zero only when a case failed (P1.02's convention).
- The Playwright specs report through Playwright. Every edge check adds a `revocation-ms`
  annotation: how long the edge took to refuse a revoked token.

## Fixtures

- **The refresh client.** The refresh, end-session and revocation cases use a public client
  with refresh tokens in the body and the `redirect-origin` post-logout rule (spec "Clients"):
  `OIDC_REFRESH_CLIENT_ID` and `OIDC_REFRESH_REDIRECT_URI` (a callback it accepts for the
  `OIDC_ISSUER` tenant), else `OIDC_SPA_*`. On today's Kelta the platform SPA is such a client.
  (spec 11 review 2026-11-01) On Kelta Next it is a cookie client, so the stack's setup adds a
  test client to `identity.clients` (`type` `public`, `refreshTokens: true`,
  `refreshTokenCookie: false`, the SPA's redirect rule and URIs, `postLogoutRedirectRule:
  redirect-origin`) and `OIDC_REFRESH_*` name it. The post-logout URI defaults to the callback's
  origin plus `/?logged_out=true` (today's UI shape); `OIDC_POST_LOGOUT_REDIRECT_URI` overrides
  it.
- **The SPA client.** `OIDC_SPA_CLIENT_ID` and `OIDC_SPA_REDIRECT_URI` name the platform SPA, as
  in P1.09a. (spec 11 review 2026-11-01) On Kelta Next it has `refreshTokenCookie: true`;
  `refresh-cookie.spec.ts` sends `OIDC_SPA_ORIGIN` (default: the callback's origin), which must
  be listed in `identity.cors.allowed-origins`, as `Origin`. The cookie is `__Secure-kn_rt` on
  an https issuer and `kn_rt` on an http loopback one (spec "Refresh cookie").
- **The CLI client.** `OIDC_CLIENT_ID` (P1.09a) is the client without refresh tokens and without
  a post-logout rule; the negative cases use it as "another client".
- **Accounts.** Contract cases sign in as `OIDC_USERNAME` and only end their own grants and
  sessions. Mutating cases make their own users (P1.09a's `claimUser()`), deactivate them at the
  end, and restore every setting they change in `finally`.
- **The bootstrap admin.** Once 09b lands, a bootstrap admin whose password came from
  `KELTA_BOOTSTRAP_ADMIN_PASSWORD` gets the change form at its first sign-in (09a's flag, this
  slice's rule). Do not use it as `OIDC_USERNAME`: give the test stack's admin first access by
  `kn bootstrap --claim-link-out` and redeem the link with the password the suites use (spec Q9,
  X10).
- **Tenants.** `a tenant that leaves ACTIVE loses every grant` creates a tenant `acc-p109b-…`
  through the platform tenant API (spec 06), gives its admin a password through a claim link,
  then suspends and reactivates it. `identity-sessions.sh` bootstraps tenants `acc-sess-…`.
  Kelta Next has no tenant delete (spec 02 Q11): run both on a throwaway stack.
- **The forced-change accounts.** Run `kn/platform/identity-sessions.sh` with `FORCED_PASSWORD`
  set (at least 15 characters: P1.09a's password rules) and `OIDC_REDIRECT_URI`: it bootstraps
  two tenants whose admins have that password, flagged, and prints `FORCED_ISSUER`,
  `FORCED_USERNAME`, `FORCED_REDIRECT_URI` and the same three with `FORCED_LOCKOUT_`. Each
  redirect URI is the CLI's loopback origin plus `/<slug>/auth/callback` of its own tenant
  (09a's loopback rule). The forced case uses its account up and the lockout case locks its
  own: the next run needs new ones. The lockout case reads the stack's platform lockout
  threshold from `LOCKOUT_THRESHOLD` (default 5, P1.09a's seed): the suite has no admin of those
  tenants to set it.
- **The session cookie.** P1.09a's `Browser.sessionCookie()` finds the tenant's cookie
  (`__Host-<cookie-name>-<tenant id>`, or without the prefix on an `http` issuer).

## Landing in kn-acceptance

- `api/oidc-sessions.spec.ts` becomes `api/tests/endpoints/oidc-sessions.spec.ts` beside P1.09a's
  `oidc.spec.ts`, and its helpers join P1.09a's driver in `api/support/oidc.ts`. Update
  `api/README.md`'s `@contract` table with its nine cases.
- kn-acceptance's `ui/tests/auth/logout.spec.ts` keeps covering the SPA's own sign-out journey on
  today's Kelta; its Kelta Next run is the Phase 1 gate's (spec §8).
- `kn/identity/` gets the five Kelta Next specs; `kn/platform/identity-sessions.sh` sources
  `lib.sh` from its own folder there (set `KN_PLATFORM_LIB`, or change the default when
  landing).

## Running

### `@contract` on today's Kelta

From a container on kn-acceptance's compose network (`make up seed` first), with P1.09a's
variables set (see `../p1-09a/README.md`):

```bash
export OIDC_SPA_CLIENT_ID=<the SPA client id>        # see ConnectedAppRegistrar
export OIDC_SPA_REDIRECT_URI=<a callback it accepts for the tenant>
npx playwright test api/oidc-sessions.spec.ts
```

### Kelta Next

```bash
# P1.09a's variables and stack (its README), plus:
export OIDC_SPA_CLIENT_ID=<SPA client id> OIDC_SPA_REDIRECT_URI=<SPA callback for the tenant>
export OIDC_REFRESH_CLIENT_ID=<body-refresh test client id> OIDC_REFRESH_REDIRECT_URI=<its callback for the tenant>
export API_BASE_URL=http://<edge>/<slug> API_TOKEN=<tenant admin token>
export PLATFORM_BASE_URL=http://<edge>/<platform admin's slug> PLATFORM_TOKEN=<platform admin token>
export KN_SLICES=01,02,03,04,05,06,07,08,09a,09b      # add 10 once it lands; unset at the gate
export ALLOW_MUTATION=1                               # throwaway stack only

export PGHOST=postgres PGDATABASE=<db> ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
export ISSUER_BASE=http://<edge>/auth DIRECT_LOGIN=1
FORCED_PASSWORD=<a new password> kn/platform/identity-sessions.sh   # prints FORCED_* and FORCED_LOCKOUT_*
export FORCED_ISSUER=… FORCED_USERNAME=… FORCED_REDIRECT_URI=… FORCED_PASSWORD=<the same password>
export FORCED_LOCKOUT_ISSUER=… FORCED_LOCKOUT_USERNAME=… FORCED_LOCKOUT_REDIRECT_URI=…
export TENANT_B_ISSUER=…                              # P1.09a's second tenant
npx playwright test api/oidc-sessions.spec.ts kn/identity/
```

Run each once per topology: split and all-in-one (`kn`).

## First-run notes

- On today's Kelta, if a refused end-session or a refresh without `client_id` answers another
  status than the one asserted (`400`, `401` `invalid_client`), record what it answers in the
  spec (R5, R10, R11) before changing the expectation. The rules are "refused, never redirected
  to, nothing ended" and "the token is not spent"; the statuses are Spring's defaults.
- (review 2026-11-01, finding 8) `the revocation endpoint refuses a caller without client
  authentication` expects `401` `invalid_client` on today's Kelta, which refuses every public
  client there (spike e §5). If its first runs show another status, record it in spec C9 and
  keep only the shared part: refused, and nothing revoked. `the CLI's code redemption returns no
  refresh token` relies on today's CLI client lacking the refresh grant (R6).
- `end-session signs the browser out and returns to the client` needs today's SPA client to
  accept the default post-logout URI (its origin plus `/?logged_out=true`). If the stack's SPA
  runs on another origin, set `OIDC_POST_LOGOUT_REDIRECT_URI`.
- (spec 11 review 2026-11-01) kn-acceptance's `identity/` `Refresh-token rotation` `@contract`
  cases read refresh tokens from the body. On Kelta Next run them with the refresh test client
  (Fixtures), not the SPA, whose refresh token is a cookie there.
- The edge checks poll every 100 ms up to `REVOCATION_BOUND_MS` (default 1500: the 1 s bound plus
  the poll and one request). A failure there with a `revocation-ms` close to the bound is the
  bound, not a flake: report it against slice 10 and kn-identity's relay path.
- `a deactivation undone at once still ends the older grants` writes `INACTIVE` then `ACTIVE`
  with no pause, so kn-identity may handle the event after the reactivation. It checks the
  `statusChangedAt` rule (spec Q13); it needs spec 06's internal API to answer
  `statusChangedAt` (X17).
- `a wrong current password is refused and counts toward lockout` writes the tenant value of
  `identity.password.lockout-threshold` (P1.09a, bounds 3–10); the tenant admin needs
  `MANAGE_USERS`. Every refused attempt takes at least P1.09a's `MIN_FAILURE_MS`.
