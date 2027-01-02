# acceptance/auth/ — Kelta Next's Phase 5 identity, black-box

Playwright specs for the Phase 5 identity slices p5/01–p5/11 (kn-dev
[`specs/p5/README.md`](../../specs/p5/README.md) → Definition of done: these cases never go into a
suite that a Phase 1–4 gate lists). Kelta Next only, through the edge. Each case is tagged with its
slice by `forSlice('p5/NN')` (`support/slices.ts`) and skips until the stack under test has built
it. The Phase 5 gate lists it as `kn-auth` (`acceptance/gate/p5.yaml`, spec p5/23); no earlier
gate does. `../gate/env.sh kn-auth` gives every case its variables (`../gate/README.md` → The
Phase 5 list).

The suite uses collection-typed record IDs for core's record API (spec p10/09). OAuth claims and
module assertions carry stored UUIDs, as do the MFA and federated-identity endpoints on the issuer
(p5/05, p5/06). The connected-app secrets, grants and consents (p5/08, p5/09) have UUID ids of their
own and name their app by its wire id, `coa_…` (p8/06 R18a).
Use `wire(prefix, uuid)` and `storedId(prefix, id)` from `../support/wire.ts` at those explicit
boundaries; the remaining issuer resource-ID conversions are tracked by p10/09 R40.

**Status (2026-11-14):** draft. The cases of slices p5/01 (17, `tests/delegated-tokens.spec.ts`:
acting module routes, their consent, the delegated token a module receives, what it reaches, who a
write and an audit entry name, what it cannot do, an acting `sse` route with a PAT, and every way it
ends; and 10 in `tests/acting-principal-token.spec.ts` for C22–C28: the `principal` route, its consent,
the install principal's token beside the delegated token, what it reaches, its audit and its end), p5/02 (27, `tests/sign-in-methods.spec.ts` and `tests/sign-in-pages.spec.ts`: the config
type `auth-methods` and the tenant sign-in pages drawn from it, the theme and `ui-messages`) and
p5/04 and p5/08 (38, `tests/connected-apps.spec.ts`, from its reviewed spec) and p5/06 (51,
`tests/oidc-federation.spec.ts`: the config type `oidc-providers`, discovery, the client secret as a
vault credential, the `oidc` method, the broker flow to Keycloak, federated identities and every
refusal; added 2026-11-17) and p5/07 (26, `tests/jit-provisioning.spec.ts`: the `provisioning` member of
`oidc-providers`, creation on a verified first federated sign-in, the profile rules and their default,
`PENDING_ACTIVATION`, reapply at each sign-in and their audit; added 2026-11-17) and p5/10 (34,
`tests/portal-sign-in.spec.ts`: portal users through the users API, the portal invite, the
`magic-link` method on the one sign-in page, the request, the landing and the redemption of a mailed
link, and the portal home; added 2026-11-17, from its reviewed spec) and p5/03 (33,
`tests/password-recovery.spec.ts`: the "Forgot password?" link and request, the mailed reset link on
the claim page, what a reset ends, the verification command, its mailed link and landing, and the
user's `emailVerifiedAt`; added 2026-11-18, from its reviewed spec) typecheck and list.
So do p5/05's (24, `tests/mfa.spec.ts`: the per-profile MFA rule, TOTP enrolment with its recovery
codes, the challenge, replay and the lock, direct login's `mfa_required`, the admin's status and
reset through `I/mfa-factors`, and their audit; added 2026-11-18, from its reviewed spec). The p5/05
cases change only a scratch profile's rule, never the admin's, and reset with a freshly signed-in
admin. So do p5/09's (27, `tests/consent.spec.ts`: the app's `requireConsent`, the consent screen
in the code flow, approve and deny, asking again when scopes widen, `prompt=none` and
`prompt=consent`, the token endpoint's re-check, the user's `I/app-consents` list and withdrawal,
and their audit; added 2026-11-18, from its reviewed spec). `support/issuer.ts`'s `authorize`
approves a consent screen by default for a connected app (`kca_…`) only, so the p5/08 code-flow cases pass once apps ask, and a platform client that shows one fails its case.
So do p5/11's (40, `tests/headless-portal.spec.ts`: the portal fields of `connected-apps`, the headless
request `I/sign-in-links` and its mailed link-code, the link-code at the token endpoint with PKCE and
the tokens it gives (refresh, revocation, reuse), self-signup through `I/portal-signups`, the bot
challenge `I/bot-challenges`, invites that land on the landing app, and CORS for portal apps; added
2026-11-18, from its reviewed spec; built 2026-11-19, kn-identity `headless`, `bot_challenge`).
p5/02 is building (2026-11-15: code PRs open, nothing released or pinned), and so is p5/01 (2026-11-16:
its code is on `feature/p5-01-delegated-tokens`, one monorepo PR); no case of this suite
had run against a stack before p5/06. p5/06's 51 cases ran on a local all-in-one Phase 5 test stack (2026-11-17): 50 passed, and `a grant holder never signs in by federation` skipped (no `GRANT_HOLDER_EMAIL`; kn-identity's `it::federation::a_grant_given_after_the_link_refuses_the_link` covers the rule).

This suite has its own helpers (`support/auth.ts` for p5/04; `support/sign-in.ts` for p5/02; `support/api.ts`,
`support/delegation.ts` and `support/test.ts` for p5/01; `support/issuer.ts` and
`support/connected-apps.ts` for p5/08; `support/portal.ts` for p5/10; `support/recovery.ts` for p5/03). It never imports another suite's
Playwright helpers: they import `@playwright/test` from that suite's `node_modules`, and a second
copy of it fails at load time. p5/01 imports only framework-free files of `acceptance/modules`: the
module fixture `support/module-fixture.mjs` (a worker fixture in `support/test.ts`) and the
run-secret inventory `support/run-secrets.ts`.

## Environment

| Variable | Meaning |
|---|---|
| `OIDC_ISSUER` | tenant A's issuer, `<issuer base>/<slug>` |
| `OIDC_CLIENT_ID`, `OIDC_REDIRECT_URI` | a public code-flow client of tenant A (the SPA client); p5/09's `a platform client never asks` skips without them |
| `API_BASE_URL`, `API_TOKEN` | tenant A's API base and its admin's access token (`MANAGE_USERS`; p5/02 also `CUSTOMIZE_APPLICATION`, `VIEW_SETUP` and the audit log's read) |
| `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` | optional: the platform admin, for the cases that need another tenant (the platform setting `edge.image-origins`, the seat and portal quotas; every platform call goes to `PLATFORM_BASE_URL`, else tenant A's API base on a stack whose platform admin is tenant A's) |
| `ALLOW_MUTATION=1` | the cases create users and change tenant A's settings, and put the settings back |
| `KN_PHASE`, `KN_SLICES` | which slices the stack has built (`KN_PHASE=5 KN_SLICES=p5/04`) |
| `SETTLE_MS` | optional: how long a settings change takes to reach every replica (default 2000) |
| `AUTH_INSECURE_TLS=1` | optional: accept the stack's self-signed certificate |
| `MEMBER_TOKEN` | optional (p5/01, p5/08, p5/03): a Standard User's access token (no `MANAGE_CONNECTED_APPS`, no `MANAGE_USERS`); `the delegated token reaches only what the caller may do`, `a member without MANAGE_CONNECTED_APPS cannot create an app` and `only the user or a manager may ask` skip without it |
| `OIDC_USERNAME`, `OIDC_PASSWORD` | p5/08: tenant A's admin, for the code-flow cases (`API_TOKEN` is that admin's session token, holding `MANAGE_CONNECTED_APPS`) |
| `DELEGATE_TOKEN` | optional (p5/08): a session token of a tenant A user who holds `MANAGE_CONNECTED_APPS` and no grant on the cases' scratch collections (the grant-bound cases) |
| `TENANT_B_ISSUER`, `TENANT_B_TOKEN` | optional (p5/08): tenant B's issuer and its admin's session token (the cross-tenant cases) |
| `AUTH_BASE_URL` | optional (p5/08): reach the issuer's origin through this origin instead |
| `SESSION_TOKEN`, `SESSION_CLIENT_ID` | optional (p5/01): a disposable tenant A user's fresh access token and its public client. The session case revokes that grant and deactivates the user, so never point it at a user you need; it skips without them and `OIDC_ISSUER` |
| `OIDC_USERNAME`, `OIDC_PASSWORD` | p5/02: an ACTIVE internal user of tenant A with a password (the audit case) |
| `TENANT_B_ISSUER`, `TENANT_B_API_BASE_URL`, `TENANT_B_TOKEN` | optional (p5/02): a second tenant's issuer, API base and admin token; the tenant-isolation cases skip without them |
| `CUSTOMIZER_TOKEN` | optional (p5/02): a user's token with `CUSTOMIZE_APPLICATION` and without `MANAGE_USERS`; the identity-copy permission case skips without it |
| `KEYCLOAK_URL` | p5/06: where the suite reaches Keycloak, the test IdP (default `https://localhost:8443`; the gate runner uses `https://keycloak:8443`). Only these requests accept Keycloak's test-only certificate |
| `KEYCLOAK_ISSUER_ORIGIN` | p5/06: the origin Keycloak issues (default `https://keycloak:8443`, its fixed `KC_HOSTNAME`); the helper sends each such URL to `KEYCLOAK_URL` |
| `KEYCLOAK_ADMIN`, `KEYCLOAK_ADMIN_PASSWORD` | p5/06: Keycloak's master-realm admin (the test overlay's local-only literals); every p5/06 case skips without them |
| `GRANT_HOLDER_EMAIL` | optional (p5/06): the email of a tenant A user with a platform-admin grant and a password; the grant-holder link case skips without it |
| `PLATFORM_TOKEN` | optional (p5/07): the seat-limit case sets tenant A's protected `quota.max-users` through `…/admin/tenants/{id}/setting-values` and skips without it |
| `MAILPIT_URL` | optional (p5/07): the creation case checks no mail reached the created address. Required (p5/10, p5/03): every portal case reads the mailed sign-in link from it, and every p5/03 case its mailed reset or verification link, and fails without it |
| `PLATFORM_TOKEN` | optional (p5/10): the portal seat-limit case sets tenant A's protected `quota.max-portal-users` and skips without it |
| `MAILPIT_URL`, `TENANT_B_ISSUER`, `PLATFORM_TOKEN` | p5/11: `MAILPIT_URL` is required (every link-code is read from it); without `TENANT_B_ISSUER` the cross-tenant challenge case skips and without `TENANT_B_API_BASE_URL`, `TENANT_B_TOKEN` and `TENANT_B_ISSUER` the cross-tenant link-code case, without `PLATFORM_TOKEN` the seat-limit case. Its portal apps use the redirect URI `http://127.0.0.1:53683/p511/callback`, which no server answers |
| `MAILPIT_URL` | p6/03 (`tests/sandbox-admin.spec.ts`, 12 cases, draft): `MAILPIT_URL` is required (the first admin's claim link and the "Forgot password?" link are read from it). Each case creates a sandbox of tenant A as `API_TOKEN`'s System Administrator, signs in to it at `OIDC_ISSUER` and `OIDC_REDIRECT_URI` with tenant A's slug replaced by the sandbox's, and archives it; tenant A's `quota.max-sandboxes` must allow one |
| `MODULE_FIXTURE_*` | p5/01: the module fixture the stack fetches modules from, as in `acceptance/modules` ([`../modules/support/module-fixture.mjs`](../modules/support/module-fixture.mjs)) |
| `API_BASE_URL`, `API_TOKEN`, `OIDC_ISSUER`, `OIDC_USERNAME`, `OIDC_PASSWORD` | p8/07 (`tests/mcp-oauth.spec.ts`, 23 cases, `forSlice('p8/07')`, and p8/41's four at the admin address, `forSlice('p8/41')`): tenant A's admin signs in with URL clients; `ALLOW_MUTATION=1` (the cases change tenant A's `identity.client-metadata-documents.*` settings and put them back, disable and enable kn-mcp's install, and make a scratch profile and user). `beforeAll` installs kn-mcp in tenant A, or upgrades an install older than 1.6.0 (1.34.0 for the p8/41 cases), through the admin's plan and apply. The stack needs the client document host (`compose/overlays/p8.test.yaml`) and `client-docs.test:443` in `identity.client-metadata-documents.private-hosts` (`scripts/stack-origin.sh`, `acceptance/gate/fixtures.sh`) |

Run on kn-dev's Phase 5 test stack (`compose/overlays/p5.test.yaml`, slice p5/23) after
`acceptance/platform/identity-first-access.sh` and `scripts/stack-origin.sh`:

```bash
npm ci && KN_PHASE=5 KN_SLICES=p5/04 ALLOW_MUTATION=1 npx playwright test
```

The p5/06 cases also need the test IdP, which both Phase 5 test overlays run
(`compose/keycloak.yaml`, published on `127.0.0.1:${KN_DEV_KEYCLOAK_PORT:-8443}`), and its
overlay's admin literals; `scripts/stack-origin.sh` with `KN_PHASE=5` lets the stack reach
`keycloak:8443`:

```bash
KN_PHASE=5 KN_SLICES=p5/06 ALLOW_MUTATION=1 KEYCLOAK_ADMIN=admin KEYCLOAK_ADMIN_PASSWORD=keycloak-test-only \
  npx playwright test tests/oidc-federation.spec.ts
```

The p5/10 cases read mail from the stack's Mailpit (`MAILPIT_URL`). `an expired link is refused`
waits out the 300 s floor of `identity.magic-link.ttl-seconds`, so it takes about five minutes:

```bash
KN_PHASE=5 KN_SLICES=p5/10 ALLOW_MUTATION=1 MAILPIT_URL=http://localhost:8025 npx playwright test tests/portal-sign-in.spec.ts
```

The p5/01 cases' module fixture listens on this machine's port 8443 too: in a run that has both,
publish Keycloak elsewhere (`KN_DEV_KEYCLOAK_PORT=8445`, `KEYCLOAK_URL=https://localhost:8445`).

The p8/07 cases sign in with URL clients: a `client_id` that is the `https` URL of the client's
metadata document. The client document host `client-docs` (`compose/client-docs.yaml`, which only
`compose/overlays/p8.test.yaml`, or `split.p8.test.yaml` on split, runs, layered last on a Phase 5 or 6 test stack) serves them as
`https://client-docs.test/…` from [`fixtures/client-docs/`](fixtures/client-docs/), under a
test-only CA that is the sixth in `compose/test-ca-bundle.test-only.pem`; kn-identity reaches the
private address because the stack lists `client-docs.test:443` in
`identity.client-metadata-documents.private-hosts`. The documents (each `client_id` is its own URL
unless the name says otherwise):

| URL | Document |
|---|---|
| `/valid.json` | valid: `client_name` "Acme Agent", redirect URIs `https://client-docs.test/callback` and `https://app.client-docs.test/callback` (no server answers either) |
| `/wrong-client-id.json` | its `client_id` is `/valid.json`'s URL |
| `/over-cap.json` | valid, but about 17 KiB: over the largest `…max-bytes` (16384) |
| `/redirecting.json` | a `302` to `/redirect-target.json`, whose `client_id` is the redirecting URL: only a fetch that followed the redirect would accept it |
| `/private-key-jwt.json` | `token_endpoint_auth_method: private_key_jwt` with a `jwks_uri` |
| `/foreign-redirect.json` | its one redirect URI is on another site (`https://acme.example.test/callback`) |
| `/loopback-only.json` | loopback redirect URIs only (`127.0.0.1`, `localhost`, `[::1]`, port 53690) |
| `/family/<id>` | generated by `compose/client-docs/nginx.conf`: `/valid.json`'s shape for any id of 1–400 of `[a-z0-9-]`, so each case takes a fresh client with no cached document and no consent (`support/mcp-oauth.ts` `familyClient`) |
| `/loopback/<id>` | generated: `/loopback-only.json`'s shape (`loopbackClient`) |

The edge counts a URL client's authorization requests per address (30 a minute, spec p8/07 C8);
the cases' driver waits out a `429` after its `Retry-After`, so a run may pause. A failed check
before the consent decision is kn-identity's `400` sign-in error page, which names no OAuth error:
the cases assert the page and that nothing reached the redirect URI; which error it was is
kn-identity's unit tests' (`kn_identity::it::oauth_resources`).

```bash
# a Phase 5 test stack with compose/overlays/p8.test.yaml last, after scripts/stack-origin.sh with KN_PHASE=5
KN_PHASE=8 KN_SLICES=p8/07 ALLOW_MUTATION=1 npx playwright test tests/mcp-oauth.spec.ts
```

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/auth.ts` | shared environment, API client, settings, users, the issuer's browser flow, audit reads | — |
| `support/slices.ts` | the one `forSlice`, re-exported from `../support/slices.ts` | — |
| `tests/password-policy.spec.ts` | Playwright `request` spec (p5/04) | R1, R2, R4–R10, R12, R13, C1–C3, C6–C14 |
| `support/api.ts`, `support/delegation.ts`, `support/test.ts` | p5/01's environment, JSON:API client, fixture modules and installs, route calls, the module fixture as a worker fixture | — |
| `tests/delegated-tokens.spec.ts` | Playwright `request` spec (p5/01) | R1, R3–R5, C1–C3, C5, C7, C9–C18 |
| `support/sign-in.ts` | p5/02's clients, config rows and plans, themes, the sign-in page and its CSP | — |
| `tests/sign-in-methods.spec.ts` | Playwright `request` spec (p5/02) | C1–C5, C13, C14, access attributes |
| `tests/sign-in-pages.spec.ts` | Playwright `request` spec and Chromium (p5/02) | R1–R4, R8, C6–C11, C15, C16 |
| `support/issuer.ts` | p5/08: the environment, JSON:API calls, kn-identity's issuer routes, the token endpoint, JWT reads, a minimal code-flow driver | — |
| `support/connected-apps.ts` | p5/08's fixtures: apps, secrets, machine tokens, grants, scratch collections, audit entries | — |
| `tests/connected-apps.spec.ts` | Playwright `request` spec (p5/08) | R1–R7, R9–R12, C1–C3a, C5–C7, C9–C22 |
| `support/federation.ts` | p5/06: Keycloak's admin API (realms, clients, users), the `oidc-client` credential, providers and `oidc` methods, the federated sign-in driver (start, Keycloak's login, the callback, the code), federated identities, audit reads | — |
| `tests/oidc-federation.spec.ts` | Playwright `request` spec (p5/06) | R1–R6, R9–R13, C1–C8, C10–C17 |
| `support/provisioning.ts` | p5/07: Keycloak groups and the claims the rules read (the groups mapper, a nested claim), the `provisioning` value, the created users, the seat limit | — |
| `tests/jit-provisioning.spec.ts` | Playwright `request` spec (p5/07) | R1–R6, R9, C1–C3, C5, C7–C14 |
| `support/portal.ts` | p5/10: the mailed sign-in links (Mailpit), the `magic-link` method, portal users, the invite command, the portal seat limit, the request, the landing and the redemption, the manifest's home | — |
| `tests/portal-sign-in.spec.ts` | Playwright `request` spec (p5/10) | R1–R13, C1, C2, C4–C9, C11–C13, C15–C17 |
| `support/recovery.ts` | p5/03: the mailed reset and verification links (Mailpit), the forgot-password request, the claim page's reset, the verification landing and command, `emailVerifiedAt`, userinfo | — |
| `tests/password-recovery.spec.ts` | Playwright `request` spec (p5/03) | R1–R9, R11–R13, C2–C13, C15 |
| `support/mfa.ts` | p5/05: TOTP from the enrolment page's seed (RFC 6238), the challenge, enrolment and codes pages, the scratch-profile rule, `I/mfa-factors`, direct login | — |
| `tests/mfa.spec.ts` | Playwright `request` spec (p5/05) | R1, R2, R4–R9, R11, R14–R17, C2–C4, C6–C17 |
| `support/consent.ts` | p5/09: consent apps, the code flow with a consent decision, redemption and refresh for a public app, `I/app-consents`, the consent page's scopes | — |
| `tests/consent.spec.ts` | Playwright `request` spec (p5/09) | R1–R7, C1–C9, C11–C13 |
| `support/headless.ts` | p5/11: portal apps, the bot challenge and its solver, the headless request and the signup, the mailed link-code (Mailpit), its redemption, refresh and revocation, CORS preflights | — |
| `tests/headless-portal.spec.ts` | Playwright `request` spec (p5/11) | R1–R3, R5–R10, C1–C7, C9–C11 |
| `support/mcp-oauth.ts` | p8/07: URL clients of the client document host, kn-mcp's resource from its challenge and metadata, the install's upgrade, the code flow with `resource`, the error page, redemption and refresh, `I/app-consents`, the issuer metadata, a member without `KN_MCP__USE` | — |
| `tests/mcp-oauth.spec.ts` | Playwright `request` spec (p8/07) | R2, R4, C5, C7–C14, C17; p8/41 R26, R27 |
| `fixtures/client-docs/` | p8/07: the client documents the client document host serves | — |

The provisioning-off case checks that every attempt issues no code and creates no user. If the
federation callback returns the explicit failure-floor `503` with `Retry-After: 1` (p2/11), it begins
a fresh sign-in at most twice. It still requires the terminal failure notice and the matching
`no-account` audit reason.

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](../../inventory/features.yaml). Test paths are
relative to `acceptance/auth/`; kn-dev's `extract_acceptance.py` reads this table as
`kn-dev:acceptance/auth/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/password-policy.spec.ts` | `core.identity-data.password-policy` |
| `tests/sign-in-methods.spec.ts` | `identity.password-login` |
| `tests/sign-in-pages.spec.ts` | `identity.password-login` |
| `tests/delegated-tokens.spec.ts` | — (p5/01 maps no row: it is the mechanism the mcp slices build on) |
| `tests/connected-apps.spec.ts` | `core.identity-data.connected-apps`, `identity.connected-app-oauth` |
| `tests/oidc-federation.spec.ts` | `identity.oidc-federation` |
| `tests/jit-provisioning.spec.ts` | `identity.jit-provisioning` |
| `tests/portal-sign-in.spec.ts` | `core.identity-data.portal-users`, `identity.magic-link-login` |
| `tests/password-recovery.spec.ts` | `identity.forgot-password`, `identity.email-verification` |
| `tests/mfa.spec.ts` | `identity.mfa`, `identity.mfa-admin` |
| `tests/consent.spec.ts` | `identity.consent` |
| `tests/headless-portal.spec.ts` | `identity.headless-portal-auth`, `identity.portal-signup`, `identity.bot-challenge` |
| `tests/sandbox-admin.spec.ts` | `environments.sandboxes` |
| `tests/mcp-oauth.spec.ts` | `mcp.oauth-discovery`, `identity.consent` |
| `tests/sandbox-delivery.spec.ts` | `environments.sandboxes`, `notify.channels` |

The Phase 5 gate (slice 23) sets every optional token and issuer above, so no p5/08 case skips
there. The p5/08 code-flow cases use the redirect URI `http://127.0.0.1:53682/p508/callback`, which
no server answers: they read the code from the redirect itself. Every client secret, token, PAT,
code and verifier a p5/08 case receives is registered with the gate's secret inventory before it is
kept.
