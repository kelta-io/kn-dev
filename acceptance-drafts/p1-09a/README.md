# Acceptance drafts — P1.09a identity core

Spec: [`../../specs/p1/09a-identity-core.md`](../../specs/p1/09a-identity-core.md) (reviewed
2026-11-01). The OIDC provider is external contract: `api/oidc.spec.ts` is `@contract` and must
pass on today's Kelta first. Every other draft is a Kelta Next suite and runs on Kelta Next only
(spec §6).

**None of these has run yet.**

Review 2026-11-01 (kn-dev#38): the Kelta Next suites no longer wait for slice 10. They run on
the spec §6 test stack (kn-dev's `compose.test.yaml`: the all-in-one `kn` behind kn-identity's
test edge), and after slice 10 on the real edge, unchanged (finding 11). (slice p1/10 wiring,
2026-11-01) Slice 10 has landed in `kn serve`: the test edge is retired, and the test stack is
the dev stack with the real edge on its one published port. New cases cover the
review's negative paths: ID tokens and forged tokens as bearer tokens, query tokens, oversized
and odd authorization parameters, the PKCE and redirect URI edges, a second tab, a deactivated
user's session, the `__Host-` session cookie, and real-browser runs of sign-in and claim pages in
Chromium (finding 5).

## Where each file goes

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | shared environment, the OIDC browser driver, JWT checks, claim-link fixtures | — |
| `api/oidc.spec.ts` | `api/tests/endpoints/oidc.spec.ts` | `@contract`: today's Kelta first, then Kelta Next | R1–R4, R7, R14–R16, R19, R25, C1 |
| `kn/identity/oidc.spec.ts` | `kn/identity/` | Kelta Next suite | R4, R6, R14, R17, R19, R24, C1–C3, C9–C15, C24, C28, C29, session user check |
| `kn/identity/sign-in.spec.ts` | `kn/identity/` | Kelta Next suite | R8–R12, R20, C5, C7, C8, C25, C27, C30, Q18 |
| `kn/identity/direct-login.spec.ts` | `kn/identity/` | Kelta Next suite | R21, R22, C17, C28 |
| `kn/identity/claim-links.spec.ts` | `kn/identity/` | Kelta Next suite | C19, C32, claim-link rules, grant holders |
| `kn/platform/identity-bootstrap.sh` | `kn/platform/` | Kelta Next suite; bash + compose + docker + psql, sources P1.02's [`lib.sh`](../p1-02/lib.sh) | R13, R23, C6, C16, C18, P3 |
| `kn/platform/identity-startup.sh` | `kn/platform/` | Kelta Next suite; bash + compose + curl + node | R15, R22, C4, C17, Q8 |

Rules covered elsewhere: R5 (redirect URI rules in detail), R18 (seeded lifetimes), C20–C24,
C26, C31, C33, the KV rules, the hashing pool, the secrets tracing test and the equal-work and
equal-timing rules in full are kn-identity unit and integration tests (spec §6). The OIDF basic
and config plans run in kn-identity CI on the test stack (spec Q2), not here.

## When each one runs

- **`@contract` (`api/oidc.spec.ts`)**:
  - On today's Kelta now, through kn-acceptance's `make contract-oracle`. It must pass twice in
    a row, each time on a fresh stack.
  - On Kelta Next once slices 06 and 09a have landed, on the test stack; at the Phase 1 gate
    through slice 10's edge.
  - Its `/api/me` case needs `API_BASE_URL`; it skips without it.
- **`kn/identity/*.spec.ts`**: when slice 09a lands (`claim-links.spec.ts` also needs 06), on the
  test stack until slice 10 lands, then on the real edge. Cases that need more skip with the
  reason, read from the environment (`support.ts`):

  | Needs | Cases |
  |---|---|
  | `API_BASE_URL`, `API_TOKEN`, `ALLOW_MUTATION=1` | every claim-link case; deactivated-user userinfo; a deactivated user's session; lockout; the inactive and unclaimed parts of "every failure looks the same" |
  | `PLATFORM_BASE_URL`, `PLATFORM_TOKEN`, `ALLOW_MUTATION=1` | a client added to the setting; a public client without PKCE; a redirect URI with a fragment, userinfo or wildcard; only a platform admin mints for a platform admin |
  | Playwright's Chromium, no `AUTH_BASE_URL` | "a real browser signs in under the CSP"; "a real browser opens a claim link and sets a password" |
  | `TENANT_B_*` | another tenant's issuer, token and claim link |
  | `OIDC_SPA_CLIENT_ID`, `OIDC_SPA_REDIRECT_URI` (and `OIDC_SPA_ORIGIN` when the callback's origin is not the listed one: the SPA is a refresh-cookie client once 09b lands, spec 11 review 2026-11-01) | the SPA's ID token |
  | `CORS_ALLOWED_ORIGIN` | CORS; (spec 11 review 2026-11-01) `the mint answers CORS without credentials` |
  | `DIRECT_LOGIN` (`1` or `0`) | direct login |
  | `OIDC_LOGIN_NAME` | sign-in by username |

- **`kn/platform/identity-bootstrap.sh`** and **`identity-startup.sh`**: on a compose stack of
  the `kn` image once 09a lands. Their mutating cases need `ALLOW_MUTATION=1`.
  `identity-bootstrap.sh` runs each command in a named one-off container without `--rm`, so it
  can read the container's own log and copy out the `--claim-link-out` or `--out` file; it
  removes the container afterwards. The client-secret cases need `CONFIDENTIAL_CLIENT_ID`.

Output:

- The shell scripts print one `PASS`, `FAIL` or `SKIP` line per case, then the detail. They exit
  non-zero only when a case failed (P1.02's convention).
- The Playwright specs report through Playwright.

## Fixtures

- **The account.** `OIDC_USERNAME` / `OIDC_PASSWORD` is an `ACTIVE` `INTERNAL` user of the
  tenant with a password, not a platform admin.
  - Today's Kelta: a user of a provisioned tenant (kn-acceptance's `provisionTenant` and
    `claimMember`).
  - Kelta Next: a user created through `/api/users` and given a password with `claimUser()`
    (`support.ts`), or the bootstrap admin of a dev stack (`KELTA_BOOTSTRAP_ADMIN_PASSWORD`).
- **The client and callback.** `OIDC_CLIENT_ID` is a public PKCE client of the stack; its id
  differs per install and is never written in a test. The CLI client with a loopback callback
  (`http://127.0.0.1:<any port>/<slug>/auth/callback`) works on both stacks. Nothing listens
  there: the driver stops at the redirect and reads the code from its URL.
- **The issuer.** `OIDC_ISSUER` is the issuer as tokens carry it. On Kelta Next it is
  `<KELTA_AUTH_ISSUER_URI>/<slug>` (spec C1); on today's Kelta its one issuer, which is the auth
  host's origin when `KELTA_AUTH_ISSUER_URI` is unset. `AUTH_BASE_URL` reaches that host from a
  container network when the issuer's host does not resolve there.
- **Claim links.** `claimUser(playwright, request, admin, userId)` mints a link with
  `POST <issuer>/claim-links` and redeems it like a browser: the token is read from the URL
  fragment and posted, never sent in a query. The P1.06 drafts' `WAITS.claimLink` cases use it.
  The bootstrap admin's first link comes only from `kn bootstrap --claim-link-out <path>`; it
  is never printed (spec "Bootstrap", review finding 2).
- **Passwords.** The seeded minimum is 15 characters (spec C32). `newPassword()` makes 27; a
  dev stack's `KELTA_BOOTSTRAP_ADMIN_PASSWORD` must have at least 15.
- **Users and settings.** Cases make their own users with unique `example.com` emails (RFC 2606)
  and deactivate them at the end; Kelta Next has no user delete. Setting changes are restored in
  `finally`. Locked test accounts stay locked until the lock runs out.
- **Tenants.** `identity-bootstrap.sh` provisions tenants `acc-boot-…` through `kn bootstrap`.
  Kelta Next has no tenant delete (spec 02 Q11): run it on a throwaway stack.

## Landing in kn-acceptance

- `api/oidc.spec.ts` becomes `api/tests/endpoints/oidc.spec.ts` and its OIDC driver moves to
  `api/support/oidc.ts`. Update `api/README.md`'s `@contract` table with its nine cases.
  kn-acceptance's existing `AuthBrowser` (`api/support/endpoints3-helpers.ts`) signs in through
  `/login?tenant=` with `_csrf`; the driver here starts at the authorization endpoint and posts
  whatever hidden fields the form has, so it runs on both stacks. `AuthBrowser`'s other uses
  stay on today's Kelta.
- `api/support/auth.ts`'s `directLogin` gets the Kelta Next path `<issuer>/auth/direct-login`
  (spec C17); today's path stays for the reference stack.
- `kn/identity/` is a new folder; `kn/platform/*.sh` source `lib.sh` from their own folder there
  (set `KN_PLATFORM_LIB`, or change the default when landing).
- The p1-06 drafts' `WAITS.claimLink` cases switch to `claimUser()`.

## Running

### `@contract` on today's Kelta

From a container on kn-acceptance's compose network (`make up seed` first):

```bash
export OIDC_ISSUER=<today's issuer>                  # e.g. the auth service's origin
export AUTH_BASE_URL=http://kelta-auth:8081           # when the issuer's host is not reachable as is
export OIDC_CLIENT_ID=<the CLI or SPA client id>      # see ConnectedAppRegistrar
export OIDC_REDIRECT_URI=http://127.0.0.1:53682/<slug>/auth/callback
export OIDC_USERNAME=<tenant user email> OIDC_PASSWORD=<password>
export API_BASE_URL=http://kelta-gateway:8080/<slug>  # optional: the /api/me case
npx playwright test api/oidc.spec.ts
```

### Kelta Next

```bash
# the test stack (spec §6): kn-dev compose.yaml + compose.test.yaml, the edge in `kn serve`
export OIDC_ISSUER=http://<edge>/auth/<slug>          # <KELTA_AUTH_ISSUER_URI>/<slug>
export OIDC_CLIENT_ID=<CLI client id> OIDC_REDIRECT_URI=http://127.0.0.1:53682/<slug>/auth/callback
export OIDC_USERNAME=<email> OIDC_PASSWORD=<password> OIDC_LOGIN_NAME=<username>
export API_BASE_URL=http://<edge>/<slug> API_TOKEN=<tenant admin token>
export PLATFORM_BASE_URL=http://<edge>/<platform admin's slug> PLATFORM_TOKEN=<platform admin token>
export OIDC_SPA_CLIENT_ID=<SPA client id> OIDC_SPA_REDIRECT_URI=http://localhost:5173/<slug>/auth/callback
export CORS_ALLOWED_ORIGIN=http://localhost:5173 DIRECT_LOGIN=1   # DIRECT_LOGIN=1 only with compose.test.yaml
export KN_SLICES=01,02,03,04,05,06,07,08,09a          # what the stack has built; unset at the gate
export ALLOW_MUTATION=1                               # throwaway stack only
npx playwright install chromium                       # the "a real browser" cases
npx playwright test api/oidc.spec.ts kn/identity/

export PGHOST=postgres PGDATABASE=<db> ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
export ISSUER_BASE=http://<edge>/auth CONFIDENTIAL_CLIENT_ID=<a confidential client>
kn/platform/identity-bootstrap.sh
ISSUER=$OIDC_ISSUER USERNAME=$OIDC_USERNAME PASSWORD=$OIDC_PASSWORD STACK_DIRECT_LOGIN_ALLOWED=true \
  INFO_URL=http://<kn>/actuator/info kn/platform/identity-startup.sh
```

Run each once per topology: split and all-in-one (`kn`).

## First-run notes

- On today's Kelta, if the unknown-client or unregistered-redirect case answers another 4xx than
  `400`, record what it answers in the spec (R4) before changing the expectation: the rule is
  "never redirected to", and the status is today's Spring default.
- On today's Kelta the code flow's `sub` is the email (spec C3). The `@contract` cases only
  compare `sub` values with each other; `kn/identity/oidc.spec.ts` checks the UUID.
- `the account locks after the threshold` writes the tenant value of
  `identity.password.lockout-threshold`; it needs the tenant admin to hold `MANAGE_USERS` (the
  setting's `writePermission`, spec "Settings").
- The timing check in `every failure looks the same` is deliberately loose: every failure takes
  at least `MIN_FAILURE_MS` (the seeded `identity.sign-in.min-failure-ms`, 400), and the medians
  of unknown and wrong-password logins differ by under 150 ms. The exact rules are kn-identity's
  counting-hasher unit test and its 200-attempt timing integration test (review finding 8).
- The real-browser cases fail on a CSP that blocks the form's redirect chain: Chromium applies
  `form-action` to every redirect after a form post (review finding 5). Their failure message
  lists the CSP reports the console printed.
- `identity-bootstrap.sh` makes bcrypt hashes with `htpasswd` (`$2y$`, rewritten to `$2a$`,
  the same algorithm), so it needs apache2-utils on the runner.
