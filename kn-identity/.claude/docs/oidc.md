# OIDC provider

Spec: kn-dev `specs/p1/09a-identity-core.md` → OIDC contract. The contract is external
(ROADMAP Guiding rule 1); kn-protocol `openapi/identity/oidc.yaml` is its machine form.

## Issuer and routes

Each tenant has its own issuer `I = {KELTA_AUTH_ISSUER_URI}/{slug}`. The edge strips the issuer
base's path, so kn-identity's router serves `/{slug}/…` (`routes::table()`; snapshot
`src/snapshots/kn_identity__routes__tests__route_table.snap`):

| Route | Module |
|---|---|
| `GET I/.well-known/openid-configuration`, and the RFC 8414 path-inserted form | `oidc::discovery` |
| `GET I/oauth2/jwks` | `oidc::jwks` (the public set; every tenant serves the same set in Phase 1) |
| `GET`/`POST I/oauth2/authorize` | `oidc::authorize` |
| `GET`/`POST I/login` | `oidc::signin` |
| `POST I/oauth2/token` | `oidc::token` |
| `GET`/`POST I/userinfo` | `oidc::userinfo` |
| `POST I/auth/direct-login` | `direct` (test only) |
| `GET`/`POST I/claim`, `POST I/claim-links` | `claim` |

The tenant comes only from the edge's `Kn-Assertion` (`web::resolve`): no assertion, a bad one,
or a `tid` that is not the URL's tenant is `401`; an unknown or unroutable slug is `404`.

## Authorization endpoint

Checks in spike e's order: request size, then the client and its redirect URI (a `400` page
until both hold; never a redirect to an unchecked URI), then `response_type=code`, PKCE `S256`
(required unless a confidential client sets `requirePkce: false`), scope, `prompt`, `max_age`.
A valid request is stored in `KN_IDENTITY_PENDING` (key: the request id's SHA-256) and the
browser goes to the sign-in form, or straight back with a code when its session is good
(`session_user_check`: the user is still `ACTIVE` and the session is newer than its
`statusChangedAt`).

`idp_hint=<method name>` (kn-dev spec p5/06) names an offered `oidc` method: after the pending
request is stored the browser goes straight to that provider (the federation start), skipping
the sign-in form; an unknown or unready method shows the form. `prompt=login` and `max_age` are
kept on the pending request and forwarded to the provider, whose `auth_time` must then be fresh
(`.claude/docs/federation.md`).

## Sign-in form

`I/login` reads the tenant's sign-in data per request (spec p5/02): its methods, theme and copy.
A failed read answers `503`, as the post and direct login do. The form shows one section per
offered method. Details are in `pages.md`.

A method that succeeds goes through the MFA step before any session starts (kn-dev spec p5/05,
`.claude/docs/mfa.md`): the step is nothing, a challenge or an enrolment, and the session starts
only at the step's completion. Direct login answers `mfa_required` whenever the step is not
nothing.

## Token endpoint

`grant_type=authorization_code`, and `refresh_token` for a client with `refreshTokens`
(`refresh.md`; the revocation endpoint: `revocation.md`). Client authentication: `none` for public clients;
`client_secret_basic` or `client_secret_post` for confidential ones, as the client lists, against
the HMAC in `identity.client_secret` (constant-time compare). Redemption runs under the user
lock: the code's KV entry moves `issued` → `redeemed` by compare-and-swap; a reuse or a lost
race revokes the grant (`identity.grant` by `code_hash`) and answers `invalid_grant`. A code
older than 300 s, from a purged session, or of a user whose status changed after the session is
`invalid_grant`.

The public endpoint also serves `client_credentials` for a confidential connected app (kn-dev
spec p5/08 C11, `connected-apps.md`) and no other grant: any other `grant_type`, the JWT bearer
grant included, is `400` `unsupported_grant_type` before client authentication, and discovery's
`grant_types_supported` is `["authorization_code", "refresh_token", "client_credentials"]` and
`scopes_supported` adds `api`. A service principal's token
comes from the internal listener's `POST /internal/oauth2/token` (`service-tokens.md`).

## Tokens and userinfo

RS256 compact JWS. The access token has `typ: at+jwt`, `aud` `I/api` (client `apiAccess`) or
`I/userinfo`, `client_id`, the scope as an array and today's tenant and user claims. The ID
token has the ID-token claims (`iss`, `sub`, `aud`, `azp`, `auth_time`, `at_hash`, `iat`,
`exp`, `jti`, `nonce` and `sid` when there are any, `acr` when `acr_values` asks for
`password`) and the client's `idTokenClaims`, nothing else: the scope's claims are userinfo's
(C12; claim decisions, Craig 2026-11-01). After a second factor the ID token also carries `amr` (spec p5/05 C18): `otp` and `mfa`
after a TOTP code or an enrolment, `mfa` after a recovery code, the IdP's accepted values and
`mfa` after a federated sign-in that satisfied the rule. The access token's `amr` is unchanged. The `claims` request parameter is not supported
(`claims_parameter_supported: false`): authorize checks that it is a JSON object (else
`invalid_request`) and ignores it. Userinfo verifies the bearer (`typ`, `alg`, `kid`, signature,
issuer, expiry, the grant still live in Postgres) and reads the user by email from core. It does
not check `aud`: every access token of the issuer, `I/api` or `I/userinfo`, reaches it (spec
→ Userinfo); the edge requires `I/api`. Its answer (`userinfo::answer`) is `sub`, then for
`email` the `email` and `email_verified` (core's principal `emailVerified`, kn-dev spec p5/03; also an `idTokenClaims` value), and for `profile` `name`, `given_name` and
`family_name` when held, `preferred_username` and `updated_at` (epoch seconds), from the lookup
answer's `displayName`, `firstName`, `lastName` and `updatedAt`. The three name fields are
optional, so an older core's answer still reads.

## CORS and preflights

Discovery, JWKS, token, userinfo, revocation, the password change and the claim-link mint answer
CORS for the origins in `identity.cors.allowed-origins` (`web::cors`, R24): a listed `Origin`
gets `Access-Control-Allow-Origin` (that origin) and `Vary: Origin`; any other origin gets no
CORS header at all. Only token and revocation add `Access-Control-Allow-Credentials: true`, for
the refresh cookie (spec 09b).

A browser preflights a call with a non-safelisted header (a bearer token, a JSON body).
`crate::preflight` answers `OPTIONS` on token, revocation, userinfo, `auth/password/change` and
`claim-links`: the edge forwards a preflight without a credential (spec 10 → Preflights on
`upstream` routes), so the route resolves the tenant from the assertion like every route (`401`
without it, `404` for an unknown slug), then answers `204` with `Allow`. A listed origin also
gets the path's methods (`Access-Control-Allow-Methods`), `Access-Control-Allow-Headers:
Authorization, Content-Type` and, on token and revocation only, the credentials header. No
`Access-Control-Max-Age` is sent, so browsers keep their own short default. Any other path
answers `OPTIONS` with `405`.
