# P1.09a — Identity core: OIDC authorization code + PKCE, password sign-in, direct login, bootstrap admin

> **Status:** ⚪ Draft
> Security slice: the implementation PRs get CODEOWNERS review and are never auto-merged; this
> spec gets the reviewer bot. It carries the spec 06 review decisions that bind 09a (kn-dev#33,
> comment 6555568220, accepted 2026-11-01): claim-link rules, grant-holder protection, no user
> enumeration, the edge's assertion, and identity's calls into core. Where the decisions as
> relayed to this extractor differ from spec 06 as merged (#37), this spec follows spec 06 and
> says so (X3).
> **Repos:** kn-identity; kn-core (the lookup change of X1); kn-protocol; kn-dev
> (`kn bootstrap`, the dev stack) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`,
`AT/` = `kelta-auth/src/main/resources/templates/`,
`AY` = `kelta-auth/src/main/resources/application.yml`,
`HAR/` = `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/`.
"Spec 01" to "spec 07" are the other Phase 1 specs in this folder; their terms (`TenantTx`,
`PlatformTx`, `ConfigRegistry`, `ConfigDelivery`, platform event, `apply_package`,
`provision_tenant`, `grant_platform_admin`, routable, principal, `Secret<T>`) are used as defined
there. "Spike e", "spike g" and "spike h" are `spikes/e-oidc-skeleton/`, `spikes/g-crypto-compat/`
and `spikes/h-no-redis/` (their `RESULT.md`). "The review" is the spec 06 reviewer-bot comment
named in the status line; its decisions are rules here, not questions.

## 1. Scope

Inventory rows: `identity.oidc-provider`, `identity.password-login`, `identity.direct-login`,
`identity.bootstrap-admin`.

This slice makes a person able to sign in to a tenant. It delivers:

- **The OIDC provider** (kn-identity): discovery, the authorization endpoint (code flow only,
  PKCE), the token endpoint (`authorization_code` grant), JWKS and userinfo. Each tenant has its
  own issuer, `{issuer base}/{slug}` (C1, P1).
- **Password sign-in** (kn-identity): today's form markup, `{bcrypt}` verification with a rehash
  to argon2id, per-account lockout, no user enumeration, a minimal browser session.
- **Direct login** (kn-identity): the test-only token endpoint, behind a protected platform
  setting and a bootstrap opt-in. Both must be on.
- **Claim links** (kn-identity): the first access of a user who has no credential (spec 06 P2).
  kn-identity mints, stores and redeems them, and decides who may mint from core's principal.
- **Bootstrap** (kn-dev `kn bootstrap`): the first tenant, its admin, the first platform-admin
  grant and that admin's first access, from bootstrap values.
- **Storage**: kn-identity's private schema `identity` (credentials, claim links, client
  secrets) and two NATS KV buckets (protocol state, sessions).
- **Conformance**: the OIDF basic and config plans in kn-identity CI, and the ASVS L2 checklist
  with a test per item.

Gate suites moved: the `@contract` rows "OIDC discovery, auth code + PKCE" of the Phase 1 gate
(refresh is 09b's), and the sign-in part of the gate's auth journeys (login, unauthorized,
real-sign-in), which also need slices 10 and 11.

Out of scope, owned elsewhere:

- **Slice 09b:** refresh tokens and rotation, `/oauth2/revoke`, sign-out and end-session, session
  idle timeout and touch, per-user session listing and revocation, password change and forced
  change. "What other slices get" lists what 09b builds on.
- **Slice 10:** routing to kn-identity, tenant resolution, the internal assertion, token
  verification at the edge, the per-IP sign-in rate limit (Phase 2 with the edge's limiter).
- **Phase 2:** invites and admin password reset mailed by kn-notify (they reuse the claim link).
- **Phase 3:** signing keys and client secrets as vault credentials (Q4).
- **Phase 5:** MFA, consent, connected apps and `client_credentials`, federation and JIT,
  magic links and portal sign-in, the password-policy admin API and history, forgot password,
  bot challenge, themed identity templates per tenant, introspection.
- **Later:** custom domains (per-domain issuers, today's custom-domain callbacks).

Dependencies: slice 06 (users, the internal API, `provision_tenant`, `grant_platform_admin`),
slice 04 (settings and their delivery), slice 05 (NATS, `kn.inval`), slice 10 for every
black-box test (the edge fronts kn-identity and signs the assertion). `specs/p1/README.md`
lists only 06 (X11).

### Terms

| Term | Meaning |
|---|---|
| issuer base | The bootstrap value `KELTA_AUTH_ISSUER_URI`: an absolute URL with no trailing slash. Today it is the one issuer; here each tenant's issuer is built from it. |
| tenant issuer | `{issuer base}/{slug}`, the `iss` of every token of that tenant and the prefix of every kn-identity URL of that tenant. |
| assertion | The `Kn-Assertion` header of spec 06's Caller identity contract (the review, decision 4): a short-lived ES256 JWT the edge signs per request, `iss` `kn-edge`, `aud` the target service, `exp` ≤ 60 s after `iat`, `tid`, and `sub` and `amr` when the edge authenticated the caller. Verified by `kn_service::assertion`. |
| client | An OAuth client definition, an entry of the platform setting `identity.clients` (C15). Today's two system clients are the platform SPA (public) and the CLI (public). |
| pending request | A validated authorization request waiting for the sign-in form, stored under the SHA-256 of an opaque 256-bit id, bound to the browser's cookie. |
| credential | A user's password hash, a row of `identity.password_credential`. A user with no row has no credential. Never a setting (rule 5). |
| claim link | A one-time URL that lets a user with no credential set a password (spec 06 P2, the review decision 1). |
| equal work | Every password check runs the same hash computations, whatever the outcome (C7). |
| grant holder | A user with an active `platform_admin` row (spec 06). |

### Topology: who serves what

1. kn-identity serves every public route of a tenant under the tenant issuer. Slice 10 forwards
   each request under the issuer base to kn-identity: it strips the issuer base's path, resolves
   `{slug}` like any tenant URL (an unknown or non-routable slug answers `404` before kn-identity
   is called), strips any client-supplied assertion or identity header, and attaches its
   assertion. kn-identity's router serves `/{slug}/…`.
2. The issuer base may be its own origin (today's shape, for example `https://auth.example.com`)
   or a path on the app origin (`https://example.com/auth`; `auth` is already a reserved slug,
   spec 06 Settings).
3. **What kn-identity needs from the assertion:** a valid assertion with `aud` = `kn-identity`
   whose `tid` equals the tenant of the URL's `/{slug}` (spec 06 Caller identity contract).
   kn-identity resolves the slug through its own tenant registry, loaded from
   `/internal/tenants` and kept current by `kn.config.tenants.>` (spec 06, finding 20). The slug
   builds the issuer string; the tenant id binds every lookup, store key and token. kn-identity
   takes the tenant from nothing else: never from an identity header, the `redirect_uri`, a form
   field or the session. A missing or invalid assertion, or a `tid` that differs from the URL's
   tenant, answers `401` with no body and is logged (`security`, `assertion.refused`). A slug
   that is unknown or not routable answers `404` (the edge normally answers first).
4. **What stays public at the edge:** every kn-identity route under `/{slug}` except the mint
   route (discovery, JWKS, authorize, sign-in, token, userinfo, direct login, the claim page).
   The edge sends them a `tid`-only assertion (spec 06 C22). kn-identity authenticates what
   needs it: the client at the token endpoint, the bearer token at userinfo, the password at
   sign-in, the claim token at claim. kn-identity ignores `sub` and `amr` on these routes.
   **The one authenticated route** is `POST I/claim-links`: the edge authenticates the caller
   (OIDC token or PAT) and the assertion carries `sub`; kn-identity reads the caller's principal
   from core.
5. **Internal routes** (`/internal/…`) are never forwarded by the edge (spec 06 finding 13).
   kn-identity serves one: `GET /internal/jwks` (caller kn-edge). It takes `KN_INTERNAL_TOKEN`,
   compared in constant time (spec 04 Q6, spec 06).
6. kn-identity calls core only on routes spec 06 defines and names it as a caller of:
   `/internal/tenants` and `/internal/tenants/{id}` (its registry), `/internal/principals/
   {tenantId}/{userId}` (mint authorization and the redeem check, spec 06 Q5),
   `/internal/users/lookup` and `/internal/users/{userId}/logins`, plus spec 04's
   `/internal/settings/layers` (spec 04 C21). It reads and writes no core table. Core never
   calls kn-identity in this slice.

### OIDC contract (external; ROADMAP Guiding rule 1)

Paths are relative to the tenant issuer `I = {issuer base}/{slug}`. They are Spring
Authorization Server's paths, as today (spike e decision 1).

| Method | Path | Does |
|---|---|---|
| GET | `I/.well-known/openid-configuration` | Discovery (below). `Cache-Control: public, max-age=300`. CORS. |
| GET | `I/.well-known/oauth-authorization-server` | The same document (RFC 8414 metadata, appended form). |
| GET | `I/oauth2/jwks` | Public keys only. `Cache-Control: public, max-age=300`. CORS. |
| GET, POST | `I/oauth2/authorize` | Code flow (below). |
| GET, POST | `I/login` | The sign-in form and its post. |
| POST | `I/oauth2/token` | `authorization_code` grant. `Cache-Control: no-store`. CORS. |
| GET, POST | `I/userinfo` | Bearer token in the header, or `access_token` in a POST form body. CORS. |
| POST | `I/auth/direct-login` | Test only (below). |
| GET, POST | `I/claim` | The claim page and its post (below). Not external contract. |
| POST | `I/claim-links` | Mint a claim link (below). Authenticated. Not external contract. |

**Discovery** advertises exactly: `issuer` = `I`; `authorization_endpoint`, `token_endpoint`,
`jwks_uri`, `userinfo_endpoint` (absolute, under `I`); `response_types_supported: [code]`;
`response_modes_supported: [query]`; `grant_types_supported: [authorization_code]` (09b adds
`refresh_token` and `revocation_endpoint`); `subject_types_supported: [public]`;
`id_token_signing_alg_values_supported: [RS256]`; `token_endpoint_auth_methods_supported:
[client_secret_basic, client_secret_post, none]`; `code_challenge_methods_supported: [S256]`;
`scopes_supported: [openid, profile, email]`; `claims_supported` (the claims below);
`acr_values_supported: [password]`; `claims_parameter_supported: true`;
`request_parameter_supported: false`; `request_uri_parameter_supported: false`;
`authorization_response_iss_parameter_supported: true`.

**Authorization endpoint.** Checks run in this order (spike e §1.3):

1. `client_id` names a client, and `redirect_uri` passes that client's rule (below). Until both
   hold, every error is an HTML page with status `400` (title "Sign-in error", `p#error`), never
   a redirect. A missing `redirect_uri` is allowed only for a client with exactly one exact URI.
2. Every other check redirects to the redirect URI with `error`, `error_description`, `state`
   and `iss`: a repeated parameter or an empty required one → `invalid_request`; `request` →
   `request_not_supported`; `request_uri` → `request_uri_not_supported`; a missing
   `response_type` → `invalid_request`, any value but `code` → `unsupported_response_type`; a
   `response_mode` other than `query` → `invalid_request`; no `openid` scope or a scope outside
   the client's list → `invalid_scope`; PKCE: a `code_challenge` whose `code_challenge_method`
   is absent (RFC 7636's default, `plain`) or other than `S256` → `invalid_request` (as today),
   no `code_challenge` for a client with `requirePkce` (every public client)
   → `invalid_request`; a malformed `claims` parameter → `invalid_request`.
3. Session, `prompt`, `max_age` and `id_token_hint`: a session of this tenant whose `auth_time`
   satisfies `max_age` (`max_age=0` counts as `prompt=login`) gets a code at once; `prompt=none`
   with no such session → `login_required`; otherwise the sign-in form. `id_token_hint` is
   verified with the tenant's keys and issuer, expiry ignored; a hint for another user than the
   session's → `login_required` with `prompt=none`, else the form.

The success redirect carries `code`, `state` and `iss` (RFC 9207). `ui_locales`,
`claims_locales`, `display` and `acr_values` are accepted; `login_hint` pre-fills `#username`.

**Redirect URI rules.** Each client names one rule (C15). The comparison is on the parsed URI;
userinfo, a fragment and a non-default port spelling are refused except where the rule says.

| Rule | Accepts | Today |
|---|---|---|
| `exact` | a string equal to one of the client's `redirectUris` | `A/config/PlatformRedirectUriValidator.java:53-61` |
| `origin-tenant-callback` | `exact`, or a URI whose origin equals the origin of one of `redirectUris` and whose path is `/{slug}/auth/callback`, no query | `:66-75` (origin + path suffix) |
| `loopback-tenant-callback` | scheme `http`, host the IP literal `127.0.0.1` or `[::1]`, any port, path `/{slug}/auth/callback`, no userinfo, query or fragment (RFC 8252 §7.3) | `:37-38`, `:180-199` |

In both tenant-callback rules `{slug}` must equal the tenant issuer's slug (C2). Today any slug
matching `^[a-z][a-z0-9-]*$` passes and becomes the sign-in tenant.

**Sign-in form** (`GET I/login?auth_request=…`, `POST I/login`). Rendered from the seeded
template (Q10), with today's markup where a test or a user reads it (R8):

| Element | Markup |
|---|---|
| Title | `Sign In — Kelta Platform` |
| Login name | `<input id="username" name="username" type="text" autocomplete="username">` |
| Password | `<input id="password" name="password" type="password" autocomplete="current-password">` |
| Submit | `<button id="submit" type="submit" class="btn-primary">Sign In</button>` |
| Request binding | hidden `auth_request` (the opaque pending-request id) |
| Restart | hidden `authorize_url` (the original `I/oauth2/authorize?…` path and query; R9) |
| Failure | `.alert-error`: "Invalid email or password. Please try again." |
| Expired | `.alert-warning`: "Your sign-in page expired. Please sign in again." |

The post is accepted only when the browser's cookie hashes to the pending request's binding
(C5); otherwise it answers the "Sign-in error" page with status `400`, checks no password, and
the pending request stays for the browser that started it. A failure re-renders the form with the same `auth_request`, an empty `#username` (the
login name is not echoed, as today, so every failure page is the same bytes) and status `200`
(today's `302` to `/login?error`, then `200`). Success takes the pending request with a
compare-and-swap delete, so one post wins; a post after that (a replay, or a second tab) finds
no pending request and is handled like an expired form. An expired or unknown `auth_request`
restarts the `authorize_url` when it is a same-tenant `I/oauth2/authorize?…` path with no
CR, LF or backslash (today's open-redirect guard,
`A/config/ExpiredLoginFormHandler.java:83-87`); otherwise it shows the "Sign-in error" page
with status `400`. The restart is a `303` to that path with a one-time notice cookie
(`<cookie name>_notice=expired`, issuer path, `HttpOnly`, `Max-Age=60`) that the next form
render reads, shows as the expired text and clears; today it is a session attribute
(`:59`). The expired path checks no password and signs nobody in.
`GET I/login` without a pending request shows the "Sign-in error" page with status `400`.

**Token endpoint** (`grant_type=authorization_code`). Client authentication: `none` for a
public client (its `client_id` in the body), `client_secret_basic` (form-decoded id and secret)
or `client_secret_post` for a confidential client; two methods at once → `invalid_request`; a
bad secret → `401` `invalid_client` with `WWW-Authenticate: Basic`. The code must be unused,
unexpired (300 s, Q11), issued to this client and this tenant, with the same `redirect_uri` as
the authorization request and a `code_verifier` whose S256 equals the challenge; any failure →
`400` `invalid_grant` and the code stays unused. A second use of a used code → `invalid_grant`
and revokes the tokens issued from it (C13). The response: `access_token`, `token_type`
`Bearer`, `expires_in`, `id_token`, `scope`. `Cache-Control: no-store`, `Pragma: no-cache`.
Every error is RFC 6749 JSON (`error`, `error_description`).

**Tokens.** Both are compact JWS, RS256, header `{"kid","alg"}` with no `typ` (spike e §3.1:
what today's `NimbusJwtEncoder` writes, so today's verifiers accept them during cutover).

| Claim | Access token | ID token |
|---|---|---|
| `iss` | `I` | `I` |
| `sub` | the user's UUID (C3, P2) | same |
| `aud` | `[client_id]` | `[client_id]` |
| `azp`, `auth_time`, `nonce` (when sent), `at_hash` | — | yes |
| `sid` | — | the session's public id (a UUIDv7 stored in the session, never the cookie value; C24) |
| `acr` | — | `password`, when `acr_values` or the `claims` parameter asks |
| `iat`, `exp`, `jti` | yes (`nbf` too) | yes |
| `scope` | JSON array of the granted scopes (today's code-flow shape) | — |
| `email`, `preferred_username` (= email), `tenant_id`, `profile_id`, `profile_name`, `user_type`, `auth_method` (`internal`) | always (R16) | — |
| `email`, `name`, `preferred_username`, `tenant_id`, `profile_id`, `user_type`, `profile_name` | — | the scope's standard claims, plus the client's `idTokenClaims` list (C12); the SPA client lists these 7 |

No access token is issued without a tenant (R16). Lifetimes come from the client (C15).

**Userinfo.** The bearer token must verify: signature with a published key, `iss` = `I`
(another tenant's token is refused), unexpired, not revoked (C13). kn-identity then calls
`POST /internal/users/lookup {tenantId, login: <token email>}`; a `404` or a different `userId`
than `sub` → `401` with `WWW-Authenticate: Bearer error="invalid_token"` (C14). The answer is
`sub` plus the scope's claims from the lookup: `email` for `email`; `name` (display name) and
`preferred_username` (email) for `profile`. Plain JSON, `Cache-Control: no-store`.

### Keys

- `JWK_SET` (bootstrap, today's variable and format; spike g row 25) holds RSA keys. Exactly one
  key carries private members and signs; public-only keys are published for a rotation overlap
  and accepted when verifying. A key under 2,048 bits, a non-RSA key, two private keys, a
  duplicate `kid` or a missing `JWK_SET` refuses to start (exit `78`). A key with no `kid` gets
  its RFC 7638 thumbprint. Today's set is carried over byte for byte, so the `kid` stays.
- The signer is `aws-lc-rs` with the key parsed once; `rsa` is banned in `cargo deny`, and
  `openidconnect` and `oauth2` are not used (spike e decisions 12 and 13). The DER bytes are a
  `Secret<T>`.
- All tenants share the key set in Phase 1. `I/oauth2/jwks` and `GET /internal/jwks` serve the
  same public set.
- Rotation (each step a restart, documented in kn-identity `docs/keys.md`): add the new key as
  public-only and wait at least the JWKS cache age plus the edge's key refresh; make it the
  private key and keep the old one public-only; remove the old one after the longest token
  lifetime. Phase 3 moves the set to a vault credential with rotation without a restart (Q4).

### Sessions (what 09a builds; 09b extends)

- One cookie, named by `identity.session.cookie-name` (default `kelta_auth_session`), `Path` =
  the tenant issuer's path, `HttpOnly`, `Secure` and `SameSite` from
  `identity.session.cookie-secure` and `identity.session.cookie-same-site` (spec 04 defaults
  `auto` and `None`). `auto` sets `Secure` when the browser used https (the request's scheme
  as the edge forwarded it), as today; a cookie sent without `Secure` gets `SameSite=Lax` in
  place of `None`, which browsers refuse without `Secure` (`AY:110-123`). A browser therefore
  holds one session per tenant.
- Before sign-in the cookie holds an anonymous id (256 random bits, base64url). A pending
  request stores the SHA-256 of it (C5). The authorization endpoint sets the cookie when it is
  missing.
- Sign-in replaces the cookie value with `<userId>.<new 256-bit id>` (a new id on every sign-in:
  no fixation, R20) and writes the KV key `u.<tenantId>.<userId>.<sha256 of the id>` with
  `{publicSid, authTime, acr, createdAt}` and a TTL of `identity.session.max-age-seconds`.
- The authorization endpoint reads the session from that key. A cookie whose key is missing, or
  whose user id does not match, is no session.
- 09a has no idle timeout, touch, sign-out or listing (09b).

### Passwords

- **Verify.** A stored hash is `{argon2}` + an argon2id PHC string (what Kelta Next writes;
  Spring's `Argon2PasswordEncoder` reads it, so a rollback during cutover still verifies), or
  `{bcrypt}$2a|b|y$…`, or a bare `$2a|b|y$…` (spike g rows 3 and 4). bcrypt checks truncate at 72
  bytes like Spring's `matches`. Any other `{id}` or an empty hash never matches (spike g rows 5
  and 6); the check still does equal work.
- **Equal work** (the review, decision 3; C7). Every attempt, whatever the outcome, runs one
  argon2id computation and one bcrypt cost-10 computation: the real check against the stored
  hash, the rehash (on a successful bcrypt check) or a dummy (unknown login, no credential,
  locked account, non-ACTIVE user, non-routable tenant, an argon2id user's bcrypt half). The
  dummies use hashes made at startup from random bytes with the current parameters. The answer
  is the same body and status for every failure. Hashing runs on a blocking pool limited to the
  number of CPUs.
- **Rehash.** A successful check of a bcrypt hash, or of an argon2id hash with other parameters
  than `identity.password.argon2`, writes a new `{argon2}` hash in the same transaction that
  resets the failure count.
- **Lockout** (R12). A failed check for a user with a credential adds 1 to `failed_attempts`
  (an atomic `UPDATE`). Reaching `identity.password.lockout-threshold` sets `locked_until = now +
  identity.password.lockout-duration-seconds`. While locked, every attempt fails like a wrong
  password, is not counted and does not extend the lock. A lock that has run out starts a fresh
  count. A success resets both. Attempts with no credential row are not counted (today's rule).
- **New passwords** (claim and bootstrap only in 09a): length within
  `identity.password.min-length` and `identity.password.max-length` (characters); with
  `identity.password.dictionary-check`, refused when equal to, or containing a word of at least
  4 characters from, `identity.password.common-passwords` (case-insensitive); with
  `identity.password.personal-data-check`, refused when it contains a segment of at least 3
  characters of the email local part (split on `.`, `+`, `_`, `-`) or of the display name.
  Today's messages are kept (`A/service/PasswordPolicyService.java:134-188`).

### Direct login (test only)

`POST I/auth/direct-login`, JSON `{username, password}`.

- It exists only when the bootstrap value `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` **and** the
  platform setting `identity.direct-login.enabled` is `true` (protected, platform scope only,
  default `false`; spec 04 Q20). Otherwise it answers `404` with no body, like any unknown path,
  and does no lookup. kn-identity logs one `WARN` at startup when the bootstrap value is `true`,
  and one `security` line (`direct_login.enabled_changed`) whenever the setting's effective value
  changes.
- A missing `username` or `password` → `400` `{"error":"username and password are required"}`.
  A `tenantSlug` field, which today's helpers send, is ignored when it equals the path's slug and
  refused with `400` otherwise.
- The check is the sign-in check above: lookup, equal work, lockout, rehash, login recording.
  Any failure → `401` `{"error":"invalid_credentials","error_description":"Authentication
  failed"}`.
- Success → `200` `{access_token, id_token, token_type: "Bearer", expires_in}` with
  `Cache-Control: no-store`, issued as if the client named by `identity.direct-login.client-id`
  ran the code flow with scope `openid profile email`: its `aud`, its lifetimes, its ID-token
  claims, `iss` = `I`, `auth_method` `internal`. No refresh token (C17). One `security` line per
  success (`direct_login.succeeded`, tenant and user ids).

### Claim links

The review's decision 1 and 2, as rules:

- **Token.** 32 bytes from the OS CSPRNG, base64url (256 bits). Only the SHA-256 of the 32
  bytes is stored, read into a `Secret<[u8; 32]>` (no `Serialize`). The plain token exists only
  in the mint response and the URL built from it.
- **URL.** `I/claim#<token>`: the token is in the fragment, so it reaches no server log, proxy
  log or `Referer`. The page reads it with an inline script (CSP hash), clears the fragment with
  `history.replaceState`, and posts it.
- **Binding.** A link belongs to one (tenant, user). It redeems only through its own tenant's
  issuer, only while the user is `ACTIVE` and `INTERNAL` (checked at redeem through
  `/internal/principals/{tenantId}/{userId}`, whose `email` must still equal the email stored at
  mint) and only while the user has no credential.
- **Expiry.** `identity.claim-link.ttl-seconds`: seeded 86400 (24 h), schema bounds 300–604800,
  scopes P and N. The value at mint time is stored as `expires_at`.
- **Single use.** A link is revoked when it is redeemed, when a newer link is minted for the same
  user, and when kn-identity receives `kn.inval.principal.<userId>` for that user (any change to
  the user's status, profile, email or username, spec 06 Q5). At most one open link per user.
- **Never exposed.** No log line, trace attribute or error carries the token or the URL. Every
  response that shows the URL, and every claim page response, sends `Cache-Control: no-store`
  and `Referrer-Policy: no-referrer`.
- **Audit.** Every mint, redeem, revoke and refused redeem writes one `security` line at INFO:
  action, link id, tenant id, user id, actor tenant and user id (null for `kn bootstrap`), and
  the reason for a revoke or refusal.
- **Who may mint** (decided by kn-identity from core's principals, Q5): a platform admin for any
  tenant's user; a caller with `MANAGE_USERS` for a user of its own tenant; nobody but a platform
  admin for a grant holder. The target must be an `ACTIVE` `INTERNAL` user of a routable tenant.
- **Grant holders.** No credential flow (claim link now; reset, invite and federation link
  later) runs for a grant holder unless a platform admin or that user starts it. `kn bootstrap`
  is an operator action at platform level and counts as a platform admin.

**Mint route (kn-identity):** `POST I/claim-links`, the one kn-identity route the edge
authenticates (Topology 4). A platform admin signed in to any tenant mints for another tenant
through its own issuer, like spec 06's platform API is reached through any tenant URL. The body
and answers use the JSON:API document and error envelope of the admin APIs.

| Step | Answer |
|---|---|
| Body `{"data":{"type":"claim-links","attributes":{"userId": …, "tenantId": … (optional, default the URL's tenant)}}}` | malformed → `400` |
| The assertion has no `sub` | `401` |
| Caller's principal (`/internal/principals/{tid}/{sub}`) missing or not `ACTIVE` | `401` |
| `tenantId` ≠ the URL's tenant and the caller is not a platform admin | `403` `FORBIDDEN`, detail `Platform admin required` |
| Same tenant and the caller has neither `MANAGE_USERS` nor the grant | `403` `FORBIDDEN` |
| Tenant unknown or not routable in kn-identity's registry, or the target's principal `404` | `404` `NOT_FOUND` |
| Target not `ACTIVE`, or not `INTERNAL` | `400`, pointer `/data/attributes/userId` |
| Target is a grant holder (`platformAdmin`) and the caller is not a platform admin | `403` `FORBIDDEN`, detail `Platform admins are managed by platform admins` |
| Target has a credential | `409` `CREDENTIAL_EXISTS` |
| Core unreachable or over `identity.core-call.timeout-ms` | `503` |
| Success | `201` `{"data":{"type":"claim-links","id":…,"attributes":{"tenantId","userId","url","expiresAt"}}}`, `Cache-Control: no-store` |

kn-identity reads both principals (caller and target) from core, then, in one `TenantTx` of the
target's tenant: checks that no credential exists, revokes the user's open links (reason
`superseded`), inserts the new one with the target's email as `login`, commits, logs. The `url`
is under the target tenant's issuer.

**Claim page (kn-identity):** `GET I/claim` answers the static form (title "Set your password",
fields `newPassword` and `confirmPassword`, hidden `token` filled from the fragment, today's
reset-page names). `POST I/claim`:

1. Find the open, unexpired link by the token's SHA-256 in the tenant's `TenantTx`. None, used,
   revoked or expired → `400` page "Link expired" ("This link is no longer valid. Ask your
   administrator for a new one."). One page for every reason.
2. `newPassword` ≠ `confirmPassword`, or a password rule fails → `400`, the form again with
   today's messages; the link stays open.
3. Read the user's principal (`/internal/principals/{tenantId}/{userId}`); `404`, not
   `ACTIVE`, not `INTERNAL` or another email than the stored one → revoke the link (reason
   `user-changed`) and answer the "Link expired" page.
4. In one `TenantTx`: lock the link row, re-check it is open, insert the argon2id credential
   (`UNIQUE (tenant_id, user_id)` refuses a second), mark the link redeemed, commit.
5. `200` "Your password is set. Sign in with it." with a "Continue to sign in" link to
   `{platform.ui-base-url}/{slug}` when that setting is set (X4).

Redeeming signs nobody in.

### Bootstrap (`kn bootstrap`)

A one-shot command of the all-in-one binary (X2), run after `kn migrate` and before or beside
`serve`. A split install runs it from the `kn` image as a Job, like migrate.

1. Read its config: the `DATABASE_*` values, `KELTA_AUTH_ISSUER_URI`,
   `KN_BOOTSTRAP_TENANT_SLUG`, `KN_BOOTSTRAP_TENANT_NAME`, `KN_BOOTSTRAP_ADMIN_EMAIL`, and the
   optional secret `KELTA_BOOTSTRAP_ADMIN_PASSWORD`. A problem exits `78`, naming the variable,
   never a value.
2. Take a platform advisory lock and open one `PlatformTx` labelled `bootstrap` (platform
   infrastructure, rule 4).
3. If no tenant has the slug, call `provision_tenant` (tenant, core package, first admin with
   that email). If it exists, the admin is its user with that email; none → exit `1` ("no user
   with KN_BOOTSTRAP_ADMIN_EMAIL in tenant <slug>").
4. If no effective platform admin exists (spec 06 review finding 7: an active grant whose user
   is `ACTIVE` in a routable tenant), call `grant_platform_admin` for the admin. This is the
   break-glass path. Otherwise grant nothing.
5. If the admin has no credential:
   - with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` set, check it against the password rules (platform
     values) and store its argon2id hash; a rule failure exits `1` naming the rule;
   - else, when stdout is a terminal, mint a claim link and print its URL once to stdout;
   - else print "no credential: run `kn bootstrap` from an interactive terminal, or set
     KELTA_BOOTSTRAP_ADMIN_PASSWORD" and mint nothing (a Job's stdout is collected into logs, and
     the URL is never logged).
   An admin with a credential keeps it; a set `KELTA_BOOTSTRAP_ADMIN_PASSWORD` is then ignored
   with an INFO line naming the account.
6. Commit, write one `security` line per action (tenant provisioned, grant, credential set,
   link minted), each naming the tenant slug and the admin's email and never a value, and exit
   `0`. A rerun is safe and changes nothing that exists.

### Clients (`identity.clients`)

A platform setting (protected, platform scope only) holding an array of client definitions,
validated by its JSON Schema and a validator hook (unique ids, at least one redirect URI for the
`exact` and `origin-tenant-callback` rules, `requirePkce` true for public clients):

| Field | Meaning |
|---|---|
| `clientId`, `name` | as today |
| `type` | `public` (auth method `none`) or `confidential` (secret in `identity.client_secret`) |
| `tokenEndpointAuthMethods` | subset of `client_secret_basic`, `client_secret_post` (confidential only) |
| `redirectRule`, `redirectUris` | the rule (table above) and its URIs |
| `scopes` | allowed scopes |
| `requirePkce` | true for public clients; a per-client flag for confidential ones (spike e decision 4) |
| `accessTokenTtlSeconds`, `idTokenTtlSeconds` | lifetimes |
| `idTokenClaims` | extra ID-token claims beyond the scope's (C12) |

Seeded default: today's two system clients with today's ids
(`A/config/ConnectedAppRegistrar.java:57`, `:149`), scopes `openid profile email`, PKCE
required, no consent:

- the platform SPA: `origin-tenant-callback` on `["http://localhost:5173/auth/callback"]`
  (today's default UI base), access 3600 s, ID token 1800 s, `idTokenClaims` = today's 7;
- the CLI: `loopback-tenant-callback`, access 900 s, ID token 1800 s, no extra claims.

Refresh lifetimes join in 09b. A secret for a confidential client is set only with
`kn identity-client-secret <clientId>`, which needs only the `DATABASE_*` values, generates 32
random bytes (base64url), stores their `{argon2}` argon2id hash in a `PlatformTx`, and hands the
secret over once: printed to an interactive terminal, or written to the new file named by
`--out <path>` (mode 0600; an existing file is refused), which the conformance CI uses (Q2).
With neither it exits 1 and stores nothing. A client id that is not a confidential client of
`identity.clients` exits 1.

### Storage

kn-identity's private schema `identity` (ROADMAP data rule: operational state, not tenant
business data). Its migrations run in `kn migrate` after core's, with history table
`_kn_migrations_identity` (spec 02 Q5, Q7), and pass `check_catalog`.

| Table | Kind | Columns |
|---|---|---|
| `identity.password_credential` | tenant | `id`, `tenant_id`, `user_id`, `password_hash text NOT NULL CHECK (password_hash <> '')` (read as `Secret<String>`), `failed_attempts integer NOT NULL DEFAULT 0`, `locked_until timestamptz`, `password_set_at timestamptz NOT NULL`, `created_at`, `updated_at`; `UNIQUE (tenant_id, user_id)`; `FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT` |
| `identity.claim_link` | tenant | `id`, `tenant_id`, `user_id`, `token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32)` (`Secret`), `login text NOT NULL`, `expires_at`, `created_by_tenant_id uuid`, `created_by_user_id uuid` (no FK, null for `kn bootstrap`), `redeemed_at`, `revoked_at`, `revoke_reason text`, `created_at`, `updated_at`; one open link per user: `UNIQUE (tenant_id, user_id) WHERE redeemed_at IS NULL AND revoked_at IS NULL`; same FK as above |
| `identity.client_secret` | platform | `id`, `client_id text NOT NULL UNIQUE`, `secret_hash text NOT NULL` (`Secret`), `created_at`, `updated_at` |

NATS KV buckets (NATS ≥ 2.11, `allow_msg_ttl`, history 1, file storage, replicas 3 in
production; spike h decisions 1 and 5). They are declared next to spec 05's streams and created
by a `kn migrate` step; `serve` is not ready until they exist (spec 05 C15). Keys hold hashes,
never a raw id, code or token.

| Bucket | Key | Value | TTL |
|---|---|---|---|
| `KN_IDENTITY_FLOW` | `p.<sha256(request id)>` | the pending request (tenant, client, redirect URI, scope, state, nonce, PKCE challenge, `claims`, prompt, `max_age`, `acr_values`, browser binding, `authorize_url`) | `identity.authorize.pending-ttl-seconds` |
| `KN_IDENTITY_FLOW` | `c.<sha256(code)>` | the code: request data, user snapshot (email, profile id and name, user type, display name), `auth_time`, public sid, state `issued` or `redeemed`, issued `jti`s | 300 s while issued; on redemption, a compare-and-swap update to `redeemed` with a TTL of the client's longest token lifetime |
| `KN_IDENTITY_FLOW` | `j.<jti>` | revoked marker (C13) | the token's remaining lifetime |
| `KN_IDENTITY_SESSIONS` | `u.<tenantId>.<userId>.<sha256(id)>` | the session (above) | `identity.session.max-age-seconds` |

These are the protocol's own ephemeral state, not a projection of a database change, so they
are written directly and not through the outbox (X8).

### Internal calls

Every call carries `KN_INTERNAL_TOKEN` (spec 04 Q6), compared in constant time by the callee
(spike g §4 item 7); per-caller credentials are Phase 4 (spec 06, X3). Every route below is
spec 06's or spec 04's and names kn-identity as a caller there, except `GET /internal/jwks`.

| From → to | Call | For | Timeout |
|---|---|---|---|
| kn-identity → core | `GET /internal/tenants`, `GET /internal/tenants/{id}` | the tenant registry: slug ↔ id and status (spec 06 finding 20) | `identity.core-call.timeout-ms` |
| kn-identity → core | `GET /internal/principals/{tenantId}/{userId}` | mint authorization (caller and target), the redeem check | same |
| kn-identity → core | `POST /internal/users/lookup` `{tenantId, login}` | sign-in, userinfo | same |
| kn-identity → core | `POST /internal/users/{userId}/logins` `{tenantId}`; core stamps the time | sign-in success | same |
| kn-identity → core | `GET /internal/settings/layers` (spec 04 C21) | its settings | the kn-settings client's |
| kn-edge → kn-identity | `GET /internal/jwks` | the public key set, if slice 10 reads keys this way | slice 10's |

The tenant registry mutates only in its `kn.config.tenants.>` handler (rule 3); a `reloaded`
delivery reloads it from `/internal/tenants`. Until the first load succeeds, kn-identity is not
ready. A lookup that times out or fails answers the sign-in like a wrong password but is logged
at WARN and counted (`identity_core_call_failures_total`); it never signs anyone in. A failed
`/logins` call after a correct password does not fail the sign-in: it is logged at WARN and
counted.

### NATS use (spec 05 Q12)

- **Publishes:** only to its two KV buckets (`$KV.KN_IDENTITY_FLOW.>`,
  `$KV.KN_IDENTITY_SESSIONS.>`) and the JetStream API for them.
- **Consumes:** the settings deliveries spec 04 C10 names; `kn.config.tenants.>` (its tenant
  registry, like the edge's); and `kn.inval.principal.>` on `KN_INVAL` (claim-link revocation; a
  durable work consumer, so one replica handles each event). A reconnect or a sequence gap
  re-runs a sweep that revokes every open link whose user's principal no longer matches (the
  review's rule needs no missed event to leave a link open).
- **Writes no core table and no outbox row** in 09a, and runs no relay (spec 05 Q4, X6).

### Settings (spec 04 definitions, owner `module:kn-identity`, in kn-protocol's identity package)

Every key has exposure `admin`. A tenant value needs `writePermission` `MANAGE_USERS`, today's
permission for the password policy (`kelta-worker/src/main/java/io/kelta/worker/controller/PasswordPolicyController.java:26`);
platform and tier values need a platform admin (spec 04).

| Key | Type, bounds | Default | Scopes | Read by |
|---|---|---|---|---|
| `identity.clients` | array of client objects (above) | today's 2 system clients | P, protected | authorize, token, direct login |
| `identity.cors.allowed-origins` | array of origins | `["http://localhost:5173"]` (spec 04 A.2) | P | discovery, JWKS, token, userinfo |
| `identity.direct-login.enabled` | boolean | `false` | P, protected (spec 04 Q20) | direct login |
| `identity.direct-login.client-id` | string, a `clientId` of `identity.clients` | the SPA client's id | P | direct login |
| `identity.authorize.pending-ttl-seconds` | integer 60–86400 | 1800 (today's anonymous session timeout, `AY:50`) | P | pending requests |
| `identity.session.cookie-name` | string | `kelta_auth_session` | P | sessions (spec 04 A.2, X4) |
| `identity.session.cookie-secure` | enum `auto`, `always`, `never` | `auto` | P | sessions (X4) |
| `identity.session.cookie-same-site` | enum `Strict`, `Lax`, `None` | `None` | P | sessions (X4) |
| `identity.session.max-age-seconds` | integer 300–2592000 | 28800 | P T N | sessions (X4) |
| `identity.password.lockout-threshold` | integer 1–100 | 5 | P T N | lockout (X4) |
| `identity.password.lockout-duration-seconds` | integer 60–86400 | 1800 | P T N | lockout (X4) |
| `identity.password.min-length` | integer 8–128 | 8 | P T N | new passwords (X4) |
| `identity.password.max-length` | integer 64–1024 | 128 | P T N | new passwords (X4) |
| `identity.password.dictionary-check` | boolean | `true` | P T N | new passwords (X4) |
| `identity.password.personal-data-check` | boolean | `true` | P T N | new passwords (X4) |
| `identity.password.common-passwords` | array of lower-case strings | today's list (`kelta-auth/src/main/resources/common-passwords.txt`) | P | new passwords (Q7) |
| `identity.password.argon2` | object `{memoryKib ≥ 19456, iterations ≥ 2, parallelism 1–8}` | `{19456, 2, 1}` (OWASP floor) | P | hashing (Q7) |
| `identity.claim-link.ttl-seconds` | integer 300–604800 | 86400 | P N | claim links |
| `identity.core-call.timeout-ms` | integer 100–30000 | 2000 | P | internal calls (rule 8) |

### Bootstrap config (spec 01's `kn-config` schema; Appendix A of spec 04)

| Variable | Read by | Required | Rule |
|---|---|---|---|
| `KELTA_AUTH_ISSUER_URI` | kn-identity `serve`, `kn bootstrap` | yes | the issuer base: absolute; `https`, or `http` only on a loopback host (`localhost`, `*.localhost`, `127.0.0.0/8`, `[::1]`); no userinfo, query, fragment or trailing slash; a path is allowed (spike e decision 19) |
| `JWK_SET` | kn-identity `serve` | yes | Keys above. Secret. |
| `KN_CORE_URL` | kn-identity `serve` | yes in split; wired by `main()` in the all-in-one binary | core's internal address (spec 04 Q6) |
| `KN_INTERNAL_TOKEN` | kn-identity `serve` | yes (spec 04 Q6) | the shared internal secret. Secret. |
| `KN_ASSERTION_PUBLIC_KEYS` | kn-identity `serve` | yes (spec 06 Caller identity contract) | the edge's public keys, a list for rotation |
| `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` | kn-identity `serve` | no, default `false` | `true` or `false` |
| `KN_BOOTSTRAP_TENANT_SLUG`, `KN_BOOTSTRAP_TENANT_NAME`, `KN_BOOTSTRAP_ADMIN_EMAIL` | `kn bootstrap` | yes | slug grammar of spec 06; a valid email |
| `KELTA_BOOTSTRAP_ADMIN_PASSWORD` | `kn bootstrap` | no | Secret. Read once. |

### Security headers on kn-identity's HTML pages

`Content-Security-Policy: default-src 'none'; style-src 'self' 'sha256-…'; script-src
'sha256-…'` (only the claim page has a script); `form-action 'self'`; `frame-ancestors 'none'`;
`X-Content-Type-Options: nosniff`; `Referrer-Policy: no-referrer`; `Cache-Control: no-store`.

### What other slices get from this one

- **Slice 09b (sessions, refresh, password change):**
  - The session cookie, the `KN_IDENTITY_SESSIONS` key layout and the public `sid`. 09b adds
    `identity.session.idle-timeout-seconds` with a throttled touch (spike h decision 3), sign-out
    and end-session, per-user listing (spike h decision 4), and the ending of a user's sessions
    on `kn.inval.principal.<userId>` when the user left `ACTIVE`.
  - Refresh rotation with family revocation (spike e decision 11), `refresh_token` in discovery,
    `/oauth2/revoke`. The `j.<jti>` markers and code-reuse revocation are local to kn-identity in
    09a; 09b connects them to the edge's revocation view (spike h decision 6) and decides
    kn-identity's outbox (its own schema and relay, through `kn-outbox`; spec 05 Q4 is closed
    for 09a only).
  - **From the review (finding 23; spec 06 "What other slices get → 09b"):** refuse refresh for
    a tenant that is not routable, and end every session of a tenant when it leaves `ACTIVE`.
    09a's tenant registry (`/internal/tenants` plus `kn.config.tenants.>`) already knows each
    tenant's status: 09b adds the session sweep to its handler. 09a's token, userinfo and
    sign-in paths already refuse a tenant that is not routable (Topology 3).
  - Password change and forced change: a `force_change` column on `password_credential`, the
    same password rules and argon2 settings, and the equal-work check. A changed password ends
    the user's other sessions and refresh tokens. Today a bootstrap password must be changed at
    first sign-in (`AY:137-141`); 09a stores it without that flag, and 09b decides whether
    `kn bootstrap` sets `force_change`.
  - Direct login keeps no refresh token unless 09b decides otherwise.
- **Slice 10 (edge):**
  - Route every path under the issuer base to kn-identity: strip the base's path, resolve
    `/{slug}` like any tenant URL (`404` when unknown or not routable), strip client identity
    headers, sign spec 06's assertion with `aud` `kn-identity`, never route `/internal/**`.
  - Every kn-identity route is public (`tid`-only assertion) except `POST I/claim-links`, which
    needs an authenticated caller (`sub`, `amr`). These are route-registry data that kn-identity
    declares, not a hand-kept list (rule 7).
  - Verify kn-identity's tokens with the public set (`GET /internal/jwks`, or the public JWKS):
    `iss` must equal `{issuer base}/{slug}` of the request's tenant, and `tenant_id` the
    request's tenant; `sub` is the user id; `auth_method` `internal` becomes the assertion's
    `amr` `oidc`.
  - The per-IP sign-in limit (`identity.rate-limit.login-page-per-minute`) is Phase 2, with the
    edge's limiter.
- **Slice 06 / kn-core:** the lookup answer adds `profileName` (X1). Nothing else: kn-identity
  uses spec 06's internal routes as they are, and core never calls kn-identity.
- **Slice 11 (shell):** the SPA discovers `{issuer base}/{slug}` and uses
  `/{slug}/auth/callback`; no authenticated call during bootstrap (agent guide pitfall).
- **kn-acceptance:** `claimUser()` (the p1-06 drafts' fixture) is `POST I/claim-links` then
  `POST I/claim` (`acceptance-drafts/p1-09a/support.ts`).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Discovery at `{issuer}/.well-known/openid-configuration` answers `200` JSON whose `issuer` equals the issuer and whose authorize, token, JWKS and userinfo endpoints are `{issuer}/oauth2/authorize`, `/oauth2/token`, `/oauth2/jwks`, `/userinfo`. | `A/config/AuthorizationServerConfig.java:369-381`; Spring Authorization Server defaults; inventory `identity.oidc-provider` owns |
| R2 | The authorization code flow with PKCE S256 issues tokens to a public client; `state` comes back unchanged. | `A/config/ConnectedAppRegistrar.java:79-94` |
| R3 | A public client without `code_challenge`, or with `code_challenge_method=plain`, gets an error redirect `invalid_request` with `state`. | `:91-94` (`requireProofKey(true)`); Spring Authorization Server (S256 only) |
| R4 | An unknown `client_id` or an unregistered `redirect_uri` answers `400` and is never redirected to. | `A/config/PlatformRedirectUriValidator.java:99-118` |
| R5 | Redirect URI rules: exact match; the SPA's same origin with `/{slug}/auth/callback`; the CLI's loopback IP literal, any port, `http`, `/{slug}/auth/callback`, no userinfo, query or fragment. | `:37-38`, `:53-97`, `:180-199` |
| R6 | The sign-in tenant is the one in the callback path `/{slug}/auth/callback`. | `A/config/TenantContextFilter.java:69-70`, `:96-111` |
| R7 | A code works once; a wrong `code_verifier`, another client or another `redirect_uri` answers `invalid_grant`. | Spring Authorization Server; spike e §1.4 |
| R8 | Sign-in form markup: `#username` (`name=username`), `#password`, submit button "Sign In" with class `btn-primary`, post to `/login`, title "Sign In — Kelta Platform", failure text "Invalid email or password. Please try again." | `AT/login.html:6`, `:204-206`, `:250-265`; kn-acceptance `ui/helpers/internal-login.ts` |
| R9 | A sign-in form that outlived its request restarts the authorization request from its hidden `authorize_url` (same-origin authorize path only) and says "Your sign-in page expired. Please sign in again." | `A/config/ExpiredLoginFormHandler.java:51-87`; `AT/login.html:208-214` |
| R10 | The login name is the email or the username of an `ACTIVE`, non-`SERVICE` user of the sign-in tenant. | `A/service/KeltaUserDetailsService.java:43-71` (via spec 06's lookup, C14 there) |
| R11 | An unknown login, a wrong password, an inactive user and a locked account get the same failure. | `A/config/LoginFailureHandler.java`; `AT/login.html:204-206` |
| R12 | Lockout: 5 failed attempts lock the account for 30 min; only failures of a loaded user count; a lock that has run out starts a fresh count; a success resets the count. | `A/service/PasswordPolicyService.java:82-85`, `:263-293`; `A/service/AuthenticationEventListener.java:41-86` |
| R13 | `{bcrypt}` and bare `$2a$` hashes verify; an empty hash never matches; other encoder ids are refused. | `A/config/AuthorizationServerConfig.java:423-434`; spike g rows 3–6 |
| R14 | The token response carries `access_token` (an RS256 JWT), `id_token`, `token_type` `Bearer` and `expires_in`, with `Cache-Control: no-store`. | Spring Authorization Server; `HAR/AuthFlowScenarioTest#accessTokenHasRequiredClaims` |
| R15 | Tokens are signed with the configured `JWK_SET` key and carry its `kid`; the JWKS publishes only public members. | `A/config/AuthorizationServerConfig.java:384-395`; spike g row 25 |
| R16 | Access-token claims: `email`, `preferred_username` (the email), `tenant_id`, `profile_id`, `profile_name`, `user_type`, `auth_method` `internal`. No access token is issued without a tenant. | `A/service/KeltaTokenCustomizer.java:88-92`, `:203-237`, `:265-269` |
| R17 | The platform SPA's ID token carries `email`, `name`, `preferred_username`, `tenant_id`, `profile_id`, `user_type`, `profile_name`. | `:189-201` |
| R18 | Lifetimes: SPA access token 1 h; CLI access token 15 min and no refresh token. | `A/config/ConnectedAppRegistrar.java:29-30`, `:147-175` |
| R19 | Userinfo answers `GET` and `POST` with a bearer token; its `sub` equals the ID token's. | Spring Authorization Server; OIDC Core §5.3.2 |
| R20 | The session cookie is `kelta_auth_session`, `HttpOnly`, `Secure` with `SameSite=None` on https; sign-in starts a new session id. | `AY:110-123`; Spring session-fixation default |
| R21 | Direct login: `POST /auth/direct-login` JSON `{username, password}`; off → `404`; a missing field → `400` `{"error":"username and password are required"}`; bad credentials → `401` `{"error":"invalid_credentials","error_description":"Authentication failed"}`; success → `200` `{access_token, id_token, token_type "Bearer", expires_in}`, `sub` = the user id, today's access claims with `auth_method` `internal`. | `A/controller/DirectLoginController.java:81-117`, `:138-155`, `:195-201`; `HAR/AuthFlowScenarioTest#directLoginReturnsAccessToken`; kn-acceptance `api/tests/endpoints/auth-pages.spec.ts` |
| R22 | Direct login is off by default. | `AY:135-136` |
| R23 | First boot gives the platform admin a way in that the operator controls: a chosen password from `KELTA_BOOTSTRAP_ADMIN_PASSWORD`, or a one-time secret shown once. The value is never logged; the boot output names the account. | `A/config/BaselineAdminPasswordInitializer.java:65-119`; `HAR/BaselineAdminPasswordScenarioTest#bootLogNamesTheAccountButNotTheValue` |
| R24 | Discovery, JWKS, token and userinfo answer CORS for the configured origins. | `AY:105-107` |
| R25 | An unauthenticated authorization request shows the sign-in form; after sign-in it continues to the code redirect. | `A/config/AuthorizationServerConfig.java:117-121`, `:192-237` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Issuer per tenant**: `iss` = `{KELTA_AUTH_ISSUER_URI}/{slug}`; every kn-identity URL is under it. Today one pinned issuer, or the request's host (`A/config/AuthorizationServerConfig.java:369-381`). | yes: relying parties discover `{issuer base}/{slug}` (P1) | The tenant is explicit in every OIDC URL and token; the edge resolves it like any tenant URL, and kn-identity checks it like every service checks `tid` (spec 06 Caller identity contract) |
| C2 | The tenant comes only from the edge's assertion. A tenant-callback redirect URI must name the issuer's slug. Today the callback slug sets the tenant, and a different slug switches the session's tenant (`A/config/TenantContextFilter.java:203-213`). | yes: a callback of another tenant answers `400` | One tenant source; no tenant switching inside a session |
| C3 | `sub` is the user's UUID in every token. Today the code flow's `sub` is the email (`A/model/KeltaUserDetails.java:136-138`) and direct login's is the id. | yes (P2) | OIDC requires a stable, never-reassigned `sub`; spec 06 "What other slices get" |
| C4 | A signing key is required at start: no random per-boot key; at least 2,048 bits; one private key; extra public-only keys for rotation; `kid` thumbprint fallback. Today an unset `JWK_SET` makes a new key per boot (`:392`, `:471-485`), so every restart invalidates every token. | Operators: yes | Spike e decision 14; a silent per-boot key is a footgun |
| C5 | The sign-in form binds to an opaque single-use `auth_request` id and the browser's cookie hash; there is no `_csrf` field. `authorize_url` is kept only to restart an expired form. Today the session holds the saved request and a CSRF token. | Markup: `_csrf` gone, `auth_request` added, `#submit` added | A forged post cannot choose the client, scope or redirect URI, and cannot sign a victim into another account (spike e decision 16) |
| C6 | A successful check of a bcrypt hash rewrites it as `{argon2}` argon2id with the `identity.password.argon2` parameters. | no | Spike g §4; Kelta Next writes argon2id only |
| C7 | Equal work: every attempt runs one argon2id and one bcrypt computation; a locked account and a user with no credential are checked too. Today a missing or locked user skips the hash (`A/service/KeltaUserDetailsService.java`, Spring pre-authentication checks). | Timing only | The review, decision 3 |
| C8 | Lockout and password rules are settings (`identity.password.*`), not a per-tenant table with built-in defaults (`A/service/PasswordPolicyService.java:82-99`). | Operators: yes | Rule 1; spec 04 B.4 names these keys |
| C9 | Discovery advertises only what 09a serves. Today it also lists `client_credentials`, device code, token exchange, introspection, revocation and end-session. | yes | Advertise only what works; 09b adds refresh and revocation |
| C10 | An authorization request without `openid` answers `invalid_scope`; `request` and `request_uri` answer `*_not_supported`; a repeated parameter answers `invalid_request`; the authorization response carries `iss`; `acr` `password` is advertised. Today plain OAuth requests pass, and there is no `iss` or `acr`. | yes | Spike e decisions 2, 3, 5, 6, 9; Phase 1 has only OIDC clients |
| C11 | `login_hint`, `prompt`, `max_age`, `id_token_hint`, `ui_locales`, `claims_locales`, `display` and the `claims` parameter are honored (OIDF basic plan). | yes | Spike e §2 |
| C12 | ID-token claims follow the scope; a client's `idTokenClaims` adds claims. The SPA client lists today's 7, so its ID token is unchanged. Today every ID token carries the 7. | Only to clients other than the SPA | Spike e decision 8; OIDF `EnsureIdTokenDoesNotContainNonRequestedClaims` |
| C13 | A reused code revokes the tokens issued from it: userinfo refuses them (`j.<jti>` markers). The edge's view of it is 09b's. | yes | OAuth 2.0 Security BCP; OIDF `oidcc-codereuse-30seconds` |
| C14 | Userinfo answers `401` for a user who is no longer `ACTIVE` or whose email changed, and returns current values. Today it returns the ID token's claims. | yes | A deactivated user's token stops at userinfo |
| C15 | Clients are data: the platform setting `identity.clients`. Today two Java registrars with ids, URIs and lifetimes in code (`A/config/ConnectedAppRegistrar.java:56-175`). | Operators: yes | Rule 1 |
| C16 | A confidential client's secret is an argon2id hash in `identity.client_secret`, set by `kn identity-client-secret`. | Operators: yes | Rule 5; the OIDF plans need confidential clients (Q2) |
| C17 | Direct login needs the setting **and** `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true`; its path is under the tenant issuer and the tenant comes from it; `iss` is the tenant issuer (today `null` when `KELTA_AUTH_ISSUER_URI` is unset, `A/controller/DirectLoginController.java:137`); `aud`, lifetimes and ID-token claims come from the configured client (today hardcoded 8 h, `aud` literal, `:59-60`, `:141-175`); no refresh token (today a self-signed JWT nothing accepts, `:181-191`); `user_type` is now in the access token; every success is a `security` log line. | yes: path, response without `refresh_token`, `iss`, lifetimes | Spec 04 Q20; reference bugs |
| C18 | Bootstrap is the `kn bootstrap` command: it provisions the first tenant and admin, grants the first platform admin (also the break-glass path), and gives first access by `KELTA_BOOTSTRAP_ADMIN_PASSWORD` or a claim link printed only to a terminal. Today a migration seeds a fixed admin with a public hash and a startup runner swaps it, printing a generated password into the log (`A/config/BaselineAdminPasswordInitializer.java:39-44`, `:65-119`). | Operators: yes | No seeded account, no system tenant (spec 02 C12); nothing secret in logs (P3) |
| C19 | Claim links: minted on `POST I/claim-links` by kn-identity, which authorizes the caller from core's principals; redeemed on `I/claim`. | yes (new routes) | Spec 06 P2, C9; the review, decisions 1 and 2 |
| C20 | Sessions and protocol state live in NATS KV; there is no Redis. 09a creates and reads sessions only. | no | Spike h |
| C21 | kn-identity reads tenants and users only through spec 06's internal API, never core tables. Today kelta-auth reads `platform_user`, `profile`, `user_credential` and `tenant` with SQL (`A/service/KeltaUserDetailsService.java:51-71`, `A/config/TenantContextFilter.java:185-200`). | no | Spec 04 C21, spec 05 Q4, spec 06 |
| C22 | kn-identity trusts no identity header. It reads the tenant from the edge's verified assertion and refuses a request without one. | no | The review, decision 4 |
| C23 | Login recording goes through `POST /internal/users/{userId}/logins` `{tenantId}`; core stamps the time. | no | The review, decision 5; spec 06 finding 18 |
| C24 | The ID token's `sid` is a public session id, never the cookie value. | yes (value) | A token must not carry a session secret |
| C25 | kn-identity's HTML pages send a strict CSP, `frame-ancestors 'none'`, `no-store` and `no-referrer`. | yes (headers) | ASVS V14.4; clickjacking on the sign-in form |
| C26 | The sign-in page text comes from a seeded template (data) rendered at runtime; its defaults are today's markup and text. | no | Rule 1; per-tenant theming later (Q10) |
| C27 | `GET I/login` with no pending request answers the "Sign-in error" page (`400`). Today `/login?tenant=…` shows a form whose success lands on kelta-auth's own root. | yes | A sign-in with no client has nowhere to go |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Issuer from each request's host; custom-domain callbacks; reserved hosts list | Custom domains are `later`. The reserved hosts are a hardcoded list naming deployments (reference finding, rule 0). | `A/config/AuthorizationServerConfig.java:369-381`; `A/config/PlatformRedirectUriValidator.java:66-75`; `A/service/AuthDomainResolver.java:264-300` |
| Random signing key per boot | Footgun (C4) | `A/config/AuthorizationServerConfig.java:392`, `:471-485` |
| The seeded baseline admin and its hash swap | No seeded account (C18). The converter asserts no credential equals the public baseline hash (spike g §4 item 8). | `A/config/BaselineAdminPasswordInitializer.java:39-44` |
| `/oauth2/introspect` | No caller; Phase 5 if a connected app needs it | inventory `identity.oidc-provider`: 0 requests in 30 days |
| `client_credentials`, device code and token exchange | Connected apps are Phase 5 (`identity.connected-app-oauth`) | `A/service/KeltaTokenCustomizer.java` client-credentials branch |
| Consent page | Phase 5 (`identity.consent`); every Phase 1 client skips consent today | `A/config/ConnectedAppRegistrar.java:90`, `:166` |
| MFA step at sign-in; direct login's `mfa_required` | Phase 5 (`identity.mfa`): 0 enrolled users | `A/service/LoginMfaPolicy.java:40-51`; `A/controller/DirectLoginController.java:124-134`; inventory `rowCount: 0` |
| Forced password change at sign-in; direct login's `403` `credentials_expired` | 09b (`identity.password-change`) | `A/config/LoginFailureHandler.java`; `A/controller/DirectLoginController.java:100-110` |
| Direct login's refresh token | Reference bug: never stored, so no endpoint accepts it (C17) | `A/controller/DirectLoginController.java:181-191` |
| `{noop}`, `{pbkdf2}`, `{scrypt}`, `{sha256}`, `{MD5}` hashes | Never written by Kelta (spike g §3) | spike g rows 5–6 |
| Internal OAuth clients (`internal-clients`) | Dropped with internal auth (spec 04 A.2) | `A/config/AuthProperties.java:11` |
| The Superset client | Phase 6 (kn-analytics) | `A/config/ConnectedAppRegistrar.java:177-230` |
| `_csrf` and the session-saved request | Replaced by C5 | `A/config/AuthorizationServerConfig.java:240-253` |
| Account-locked email | Needs kn-notify (Phase 2) | `A/service/PasswordPolicyService.java:295-319` |
| Password complexity flags, history, expiry, admin unlock | Phase 5 (`core.identity-data.password-policy`: 1 tenant, 2 rows) | `A/service/PasswordPolicyService.java:146-158`, `:224-256` |
| The form's "Forgot password?" link | Forgot password is Phase 5; the seeded template shows no link until a slice serves the page | `AT/login.html:267` |
| The form's SSO and SAML buttons, federation error and "pending activation" notices | Federation and JIT are Phase 5; "pending activation" is shown only after a federated first sign-in | `AT/login.html:212-214`; `A/federation/FederatedLoginSuccessHandler.java:102` |

## 5. Open questions

### Product decisions for Craig

- **P1. One issuer per tenant.** Today all tenants share one issuer (pinned) unless a custom
  domain sets the host. *Recommendation:* each tenant's issuer is `{issuer base}/{slug}` (C1).
  The base keeps today's value, so `https://auth.example.com` becomes
  `https://auth.example.com/<slug>`. Gains: the tenant is explicit in every OIDC URL and token,
  so kn-identity resolves it like every service resolves its URL's tenant (spec 06 Caller
  identity contract) and no redirect URI chooses it; a token of one tenant can never verify at
  another's issuer; per-tenant sign-in options (`auth-methods`, federation, Phase 5) get a
  natural home. Cost: every relying party
  configures the tenant's issuer. In Phase 1 these are kn-shell (new) and the CLI (it already
  knows the slug for its callback; an old CLI build must be updated). No connected app uses the
  provider (0 requests in 30 days). The `@contract` tests read the issuer from the environment,
  so they pass on both stacks. The alternative is today's single issuer with the tenant taken
  from `redirect_uri` (`A/config/TenantContextFilter.java:96-111`): a client-chosen tenant source
  outside the URL, which spec 06's `tid` check cannot cover, and a tenant switch inside one
  session (C2).
- **P2. `sub` is the user's UUID** (C3). Spec 06 states it; this is the contract change to
  confirm. Today's code flow sends the email, which changes when the user's email changes, and
  OIDC forbids reassigning a `sub`. Relying parties that keyed users by `sub` see new values once
  at cutover; `email` and `preferred_username` keep the email. *Recommendation:* UUID.
- **P3. First access when `KELTA_BOOTSTRAP_ADMIN_PASSWORD` is blank.** Today a generated password
  is printed into the startup log, where log collection keeps it. *Recommendation:* a claim link
  printed only to an interactive terminal (`kn bootstrap` run with `docker compose run` or
  `kubectl exec -it`); a non-interactive run mints nothing and says how to get one. Unattended
  installs (CI, the dev stack) set the password variable. The link expires after 24 h; rerunning
  `kn bootstrap` mints a fresh one while the admin has no credential.

### Design calls (recommended; no decision needed unless Craig disagrees)

- **Q1. Where clients live.** *Recommendation:* the platform setting `identity.clients` (C15).
  It is data, editable through the settings API, validated by its schema, and broadcast to every
  replica (rule 3). Secrets never sit in it (C16). Tenant connected apps (Phase 5) come from
  core's registry and join the same resolver.
- **Q2. Confidential clients and conformance.** The OIDF basic plan needs `client_secret_basic`
  and `client_secret_post` clients (spike e §2.1). *Recommendation:* support confidential
  clients now (C16); kn-identity CI defines the suite's clients in `identity.clients`, sets
  their secrets with `kn identity-client-secret`, and runs the basic and config plans on every
  PR (spike e decision 21), gating on FAILURE and WARNING, with REVIEW as pass and
  `expected-skips.json` for the request-object module. Formal certification (screenshots, the
  hosted suite) is the Phase 5 gate. Dynamic registration is not offered, so 3 basic modules
  never run (spike e decision 22); certification with static clients is enough.
- **Q3. Stores.** *Recommendation:* pending requests, codes and revocation markers in
  `KN_IDENTITY_FLOW`, sessions in `KN_IDENTITY_SESSIONS`, both with per-key TTL (NATS 2.11, as
  the dev stack pins). Single use is a delete or update at the expected revision. Spike h
  decision 8's alternative, a signed stateless state, cannot be made single use. Postgres holds
  only what must outlive a NATS outage: credentials, claim links, client secrets.
- **Q4. Signing keys: bootstrap now, vault later.** The task brief says signing keys live in
  vault credentials; the vault is Phase 3 and spec 04 A.2 classifies `JWK_SET` as bootstrap.
  *Recommendation:* `JWK_SET` stays bootstrap in Phases 1–2 (refused at start when invalid), and
  Phase 3 moves the set to a vault credential with rotation without a restart. Client secrets
  follow the same move.
- **Q5. Where the mint route lives.** The rules need the caller's `MANAGE_USERS` and grant, the
  target's status, type, email and grant, and the tenant's status. Spec 06's
  `/internal/principals/{tenantId}/{userId}` answers all of them except the tenant status, which
  kn-identity's tenant registry holds. *Recommendation:* the route is kn-identity's
  (`POST I/claim-links`, C19). kn-identity owns the credential state and the token, so the
  check "no credential yet", the revocation of older links and the insert run in one
  transaction, and core never calls kn-identity (no core-to-identity address, timeout or
  internal route). The alternative, a core route that calls kn-identity, splits one decision
  across two services and needs kn-identity's address in core, which spec 04 Q6 gives no source
  for. Phase 2 invites and admin resets reuse the same route.
- **Q6. Equal work across hash schemes.** With bcrypt hashes imported at cutover and argon2id
  written after, one dummy scheme cannot hide which scheme a user has, and that reveals that the
  login exists. *Recommendation:* run one computation of each scheme on every attempt (about
  60–90 ms per attempt; C7). A later release may drop the bcrypt half once no installation holds
  a bcrypt hash.
- **Q7. Hashing parameters and the common-password list.** *Recommendation:* both are platform
  settings. `identity.password.argon2`'s schema minimum is the OWASP floor, so an operator can
  raise the cost but never lower it below the floor. The list is today's file, extendable
  without a deploy.
- **Q8. Direct-login guard (spec 04 Q20).** *Recommendation:* two keys. The protected platform
  setting can be flipped at runtime by a platform admin; the bootstrap value
  `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` must also be set in the deployment, which a
  production manifest never carries. Off answers a plain `404`. Startup warns, and every change
  and success is a `security` line. Phase 2's config-health rule flags the setting when true.
- **Q9. `kn bootstrap` instead of serve-time bootstrap.** *Recommendation:* a one-shot command
  of the all-in-one binary, because it writes core's tables (provisioning, grant) and
  kn-identity's (credential or claim link) in one `PlatformTx`, and only `kn` links both. It
  never runs implicitly in `serve`: a serving process has no business creating platform admins.
- **Q10. Page templates.** *Recommendation:* the sign-in, claim and error pages render a seeded
  `minijinja` template held as data in kn-identity's package, with today's markup and texts as
  the default. Per-tenant templates arrive with themed identity templates (Phase 5). The
  acceptance suites and the OIDF plan config rely only on the ids and texts in R8.
- **Q11. Code lifetime.** *Recommendation:* 300 s, a protocol constant, not a setting
  (Spring's default today). No tenant or operator needs another value, and a longer one only
  weakens the code.
- **Q12. Access-token format.** *Recommendation:* keep today's: no `typ` header (today's Nimbus
  verifiers refuse an unknown `typ`), `scope` as a JSON array, `aud` = the client id. RFC 9068's
  shape can come with Phase 5 resource servers.
- **Q13. Session scope in 09a.** *Recommendation:* create and read only, with the absolute
  `identity.session.max-age-seconds`. Idle timeout, touch, sign-out and listing are 09b's. A
  per-tenant cookie path keeps two tenants' sessions apart in one browser.
- **Q14. Userinfo source.** *Recommendation:* the verified token plus a lookup by the token's
  email (C14). A changed email makes old tokens fail at userinfo, which is the safe side.
- **Q15. ASVS.** *Recommendation:* kn-identity keeps `docs/asvs.md`, mapping each ASVS 4.0.3 L2
  requirement of V2 (authentication), V3 (sessions), V6.2 (algorithms), V13 (API) and V14.4
  (headers) to a test or a "not applicable" reason. CI fails when a mapped test is missing. The
  external ASVS L2 review stays the Phase 7 gate (ROADMAP).
- **Q16. Internal timeouts and failures.** *Recommendation:* one platform setting,
  `identity.core-call.timeout-ms`, bounds every call kn-identity makes to core. A failed lookup
  fails the sign-in like a wrong password, with a WARN line and a metric; a failed login
  recording does not fail the sign-in; a failed principal read answers the mint route `503`.
- **Q17. Security handling.** kn-identity is a security repo (agent guide rule 10). *Recommendation:* CODEOWNERS review, never auto-merged, checked 10 minutes
  after the PR opens; this spec gets the reviewer bot.

### Mismatches with specs 01–07

- **X1. Spec 06 Internal tenancy API, lookup row.** The answer
  `{userId, email, profileId, userType, displayName}` has no profile name, which the
  `profile_name` claim needs (R16; today `A/service/KeltaTokenCustomizer.java:203-237`).
  *Recommendation:* the lookup answer adds `profileName` (null when the user has no profile).
- **X2. Spec 06 "What other slices get → 09a" and review finding 7.** They describe the bootstrap
  and break-glass grant as a `kn-core` command. 09a's first access writes kn-identity's tables in
  the same transaction. *Recommendation:* `kn bootstrap` in the all-in-one binary (Q9); a split
  install runs it from the `kn` image. Spec 06's line is updated to say so.
- **X3. The review's decision 5 as relayed to this extractor, against spec 06 as merged (#37).**
  The relayed decision: kn-identity calls only `/internal/users/lookup` and `/logins`, each with
  its own caller credential. Spec 06 as merged follows the review comment's own fix for finding
  20 instead: kn-identity also loads `/internal/tenants` and consumes `kn.config.tenants.>`; it
  is named as a caller of `/internal/principals` (spec 06 Q5); one shared `KN_INTERNAL_TOKEN`,
  compared in constant time, stays until per-caller credentials in Phase 4 (spec 04 Q6).
  *Recommendation:* follow spec 06 as merged. Its tenant registry gives kn-identity the
  standard `tid` check and 09b's tenant-status rule; its principals give the mint check (Q5). In
  Phase 1 only platform services hold the token (core, edge, identity), and the edge already
  signs every caller's identity, so per-caller tokens add little before modules hold one. No
  spec changes.
- **X4. Spec 04 Appendix A.2 and B.4.** (a) `identity.session.cookie-name`, `-secure`,
  `-same-site` and `max-age-seconds` land in 09a, not 09b (09a creates sessions);
  `idle-timeout-seconds` stays 09b's. (b) Seven `identity.password.*` keys land in 09a, not
  Phase 5 (B.4), because Phase 1 sign-in needs lockout and the claim page needs password rules.
  (c) `KELTA_BOOTSTRAP_ADMIN_PASSWORD` blank means "claim link", not "a random password, printed
  once" (P3). (d) `KELTA_AUTH_ISSUER_URI` becomes the issuer base (P1). (e) The claim page reads
  core's `platform.ui-base-url`, which A.2 lands in P2; *recommendation:* land it in Phase 1
  with its blank default (the page then shows no link). (f) `identity.rate-limit.login-page-per-minute`
  stays P2, with the edge's limiter. *Recommendation:* spec 04's rows follow this spec.
- **X5. Spec 04 Q20.** Decided here: two keys (Q8).
- **X6. Spec 05 Q4.** Closed for 09a: kn-identity writes no core table and no outbox row, and
  runs no relay. 09b decides kn-identity's own outbox for revocation writes.
- **X7. Spec 05 Q12.** kn-identity's NATS permissions are the "NATS use" list above.
- **X8. Spec 05 C21 ("KV writes go through the outbox").** Read literally, it covers
  kn-identity's protocol state. *Recommendation:* C21 covers KV writes that publish a database
  change (revocations, invalidations). A KV bucket that is itself the store of ephemeral state
  (pending requests, codes, sessions) is written directly: there is no database commit to stay
  consistent with.
- **X9. Spec 05 C15 (streams provisioned by migrate).** kn-identity's two KV buckets join the
  declared list and the same migrate step.
- **X10. Spec 02 Q7.** kn-identity's migrations reference core's `platform_user` (allowed:
  module migrations may reference core tables). The schema `identity` is the first module
  schema; `check_catalog` runs on it in kn-identity's tests.
- **X11. `specs/p1/README.md`.** 09a depends on 06 only. It also needs 04 (settings), 05 (NATS
  KV, `kn.inval`), and 10 for any black-box test. *Recommendation:* add 04 and 05 to the
  dependencies and note that the acceptance drafts run once 10 lands.
- **X12. Spec 01 Q10 (all-in-one listeners).** kn-identity binds a loopback port that only the
  edge reaches, like the other services behind the edge. Its internal router
  (`/internal/jwks`) binds a second listener that only the edge reaches. No mismatch, noted for
  the wiring.
- **X13. Spec 01 C19 (subcommands `serve` and `migrate`).** 09a adds `bootstrap` and
  `identity-client-secret` to the `kn` binary. *Recommendation:* spec 01's subcommand list and
  its exit codes (`1` for "no such admin user" and a password-rule failure, `78` for bootstrap
  config) follow this spec when 09a is built.

## 6. Test map

Black-box drafts are in `acceptance-drafts/p1-09a/` (none has run). `@contract` tests run on
today's Kelta first (`make contract-oracle`, twice, fresh stacks), then on Kelta Next.

| Rule | Test | Where |
|---|---|---|
| R1 | `api/oidc.spec.ts › discovery names the issuer and its endpoints @contract` | `kn-acceptance` `@contract` |
| R2 | `api/oidc.spec.ts › authorization code with PKCE yields signed tokens @contract` | `@contract` |
| R3 | `api/oidc.spec.ts › a public client must send an S256 code challenge @contract` | `@contract` |
| R4 | `api/oidc.spec.ts › an unknown client or redirect URI is never redirected to @contract` | `@contract` |
| R5 | `identity_oidc::redirect::tests::exact`, `::origin_tenant_callback`, `::loopback_any_port`, `::loopback_refuses_localhost_name`, `::refuses_userinfo_query_fragment` | kn-identity unit |
| R6, C2 | `kn/identity/oidc.spec.ts › a callback of another tenant is refused`; `identity_service::assertion::tests::tenant_comes_only_from_the_assertion` | Kelta Next suite; kn-identity unit |
| R7 | `api/oidc.spec.ts › a code works once and only with its verifier and redirect URI @contract` | `@contract` |
| R8 | `kn/identity/sign-in.spec.ts › the form keeps today's ids and texts`; the OIDF plan's browser steps | Kelta Next suite; kn-identity CI |
| R9 | `kn/identity/sign-in.spec.ts › an expired form restarts the authorization request`, `› a restart URL outside the authorization endpoint is not followed` | Kelta Next suite |
| R10 | `kn/identity/sign-in.spec.ts › a user signs in with email or username`; spec 06's lookup tests | Kelta Next suite; kn-core |
| R11, C7 | `kn/identity/sign-in.spec.ts › every failure looks the same`; `identity_password::tests::every_outcome_runs_one_argon2_and_one_bcrypt` (counting hasher over unknown, no credential, locked, wrong, right, bcrypt and argon2 users) | Kelta Next suite; kn-identity unit |
| R12 | `kn/identity/sign-in.spec.ts › the account locks after the threshold`; `identity_password::lockout::tests::expired_lock_starts_a_fresh_count`, `::locked_attempts_are_not_counted`, `::success_resets`, `::concurrent_failures_all_count` | Kelta Next suite; kn-identity integration |
| R13, C6 | `identity-bootstrap.sh › a bcrypt credential signs in and is rehashed to argon2id`; `identity_password::verify::tests::spike_g_vectors` (rows 3–6), `::refuses_other_ids_with_equal_work` | `kn-acceptance` `kn/platform/`; kn-identity unit |
| R14 | `api/oidc.spec.ts › authorization code with PKCE yields signed tokens @contract`, `› the access token is accepted by the API as the same user @contract`; `kn/identity/oidc.spec.ts › token and userinfo answers are not cached`, `› the access token keeps today's header and scope shape` (Q12) | `@contract`; Kelta Next suite |
| R15, C4 | `api/oidc.spec.ts › the JWKS publishes public keys that verify the tokens @contract`; `identity-startup.sh › a missing key set refuses to start`, `› a key under 2048 bits refuses to start`, `› two private keys refuse to start`, `› a non-RSA key refuses to start`, `› an issuer base that is not https, or has a query or trailing slash, refuses to start`; `identity_keys::tests::nimbus_signature_is_byte_identical` (spike e §3.3) | `@contract`; `kn/platform/`; kn-identity unit |
| R16 | `api/oidc.spec.ts › the access token carries the tenant and the user's email @contract`; `identity_oidc::claims::tests::access_token_claims`, `::no_token_without_tenant` | `@contract`; kn-identity unit |
| R17, C12 | `kn/identity/oidc.spec.ts › the SPA's ID token keeps today's claims`, `› a client without extra claims gets only the scope's claims`; `identity_oidc::claims::tests::scope_driven_plus_client_list` | Kelta Next suite; kn-identity unit |
| R18 | `identity_settings::tests::seeded_clients_match_todays_lifetimes` | kn-identity unit |
| R19 | `api/oidc.spec.ts › userinfo answers the signed-in user @contract` | `@contract` |
| R20 | `kn/identity/sign-in.spec.ts › sign-in issues a new session cookie` | Kelta Next suite |
| R21, C17 | `kn/identity/direct-login.spec.ts › *` | Kelta Next suite |
| R22, C17 | `identity-startup.sh › direct login is 404 unless both keys are on`; `kn/identity/direct-login.spec.ts › off answers 404` | `kn/platform/`; Kelta Next suite |
| R23, C18, P3 | `identity-bootstrap.sh › a run without a terminal provisions the tenant and prints no link`, `› a run on a terminal prints one claim link`, `› the password variable sets a credential and is never printed`, `› a rerun changes nothing`, `› with no effective platform admin a rerun grants again`; `kn_bootstrap::tests::one_platform_tx_under_the_advisory_lock`, `::missing_admin_user_exits_1` | `kn-acceptance` `kn/platform/`; kn-dev `kn` integration |
| Q8 | `identity-startup.sh › the direct-login opt-in logs a warning at start`; `identity_direct::tests::setting_change_logs_a_security_line` | `kn/platform/`; kn-identity unit |
| R24 | `kn/identity/oidc.spec.ts › CORS answers only the configured origins` | Kelta Next suite |
| R25 | `api/oidc.spec.ts › authorization code with PKCE yields signed tokens @contract` (the driver walks form and redirects) | `@contract` |
| C1 | `api/oidc.spec.ts › discovery names the issuer and its endpoints @contract` (issuer from the environment); `kn/identity/oidc.spec.ts › another tenant has its own issuer`, `› an unknown tenant has no issuer`, `› another tenant's token is refused at userinfo` | `@contract`; Kelta Next suite |
| C3 | `kn/identity/oidc.spec.ts › sub is the user id in every token` | Kelta Next suite |
| C5 | `kn/identity/sign-in.spec.ts › a form post from another browser is refused`, `› a replayed form post signs nobody in` | Kelta Next suite |
| C8 | `kn/identity/sign-in.spec.ts › the account locks after the threshold` (sets the tenant value) | Kelta Next suite |
| C9 | `kn/identity/oidc.spec.ts › discovery advertises exactly what is served` | Kelta Next suite |
| C10, C11 | `kn/identity/oidc.spec.ts › request objects, repeated parameters and non-openid scopes are refused`, `› the authorization response carries iss`, `› prompt=none without a session answers login_required`, `› a signed-in browser gets a code at once, and max_age=0 asks again`; the OIDF basic and config plans | Kelta Next suite; kn-identity CI |
| C13 | `kn/identity/oidc.spec.ts › reusing a code revokes its tokens at userinfo` | Kelta Next suite |
| C14 | `kn/identity/oidc.spec.ts › userinfo refuses a deactivated user's token` | Kelta Next suite |
| C15, Q1 | `identity_settings::tests::clients_schema_refuses_public_without_pkce`, `::refuses_duplicate_ids`; `kn/identity/oidc.spec.ts › a client added to the setting works without a restart`, `› a public client without PKCE is refused by the setting` | kn-identity unit; Kelta Next suite |
| C16 | `identity_oidc::token::tests::client_secret_basic_and_post`, `::two_auth_methods_is_invalid_request`, `::bad_secret_is_401_with_www_authenticate`; `identity-bootstrap.sh › a client secret is stored only as a hash` | kn-identity unit; `kn/platform/` |
| C19, Q5 | `kn/identity/claim-links.spec.ts › *`; `identity_claim::mint::tests::authz_matrix` (stub principals: platform admin, `MANAGE_USERS` own and other tenant, member, grant-holder target, inactive and portal targets, non-routable tenant, no `sub`, caller not `ACTIVE`, core timeout) | Kelta Next suite; kn-identity unit |
| Claim-link token, hash, expiry, single use | `kn/identity/claim-links.spec.ts › a tenant admin mints a link and the user sets a password`, `› a link works once` (replay), `› a newer link revokes the older`, `› a link stops working when the user changes` (after deactivation, after an email change), `› a link of another tenant is refused`, `› a mint for a user who is not ACTIVE is refused`, `› the claim page refuses a weak or mismatched password and keeps the link`; `identity-bootstrap.sh › no claim token or password is stored or logged in clear`; `identity_claim::tests::token_has_256_bits`, `::stored_hash_is_not_serializable` (trybuild), `::expired_link_is_refused` (test clock), `::ttl_setting_bounds`, `::inval_event_revokes_open_links`, `::gap_sweep_revokes_links_of_changed_users`, `::concurrent_redeems_store_one_credential` | Kelta Next suite; `kn/platform/`; kn-identity unit and integration |
| Claim-link audit | `identity_claim::tests::every_mint_redeem_and_revoke_logs_one_security_line` (captured `tracing` output, no token) | kn-identity unit |
| Grant holders, who may mint | `kn/identity/claim-links.spec.ts › only a platform admin mints for a platform admin`, `› a tenant admin cannot mint for another tenant` | Kelta Next suite |
| C20, Q3 | `identity_store::kv::tests::pending_request_taken_once`, `::code_redeemed_once_under_race`, `::ttl_expires_keys`; `kn migrate` integration `provisions_identity_buckets` | kn-identity integration (NATS 2.11) |
| C21, C23 | `identity_core_client::tests::calls_only_spec_06_routes` (the client's route list equals the X3 table); `::every_call_has_a_timeout` (a stub that never answers); `::logins_sends_tenant_id_only` | kn-identity unit |
| C22, Topology 3 | `identity_service::assertion::tests::missing_expired_wrong_audience_or_unknown_key_is_401`, `::tid_other_than_the_url_tenant_is_401`, `::identity_headers_are_ignored`, `::unknown_or_unroutable_slug_is_404`; `identity_service::registry::tests::mutates_only_in_the_config_changed_handler`, `::not_ready_before_first_load` | kn-identity unit |
| C24 | `identity_oidc::claims::tests::sid_is_not_the_cookie_value`; `kn/identity/oidc.spec.ts › the access token keeps today's header and scope shape` | kn-identity unit; Kelta Next suite |
| Token endpoint: a failed redemption keeps the code | `kn/identity/oidc.spec.ts › a failed redemption keeps the code` | Kelta Next suite |
| C25 | `kn/identity/sign-in.spec.ts › pages send the security headers` | Kelta Next suite |
| C26 | `identity_pages::tests::seeded_template_renders_todays_markup` | kn-identity unit |
| C27 | `kn/identity/sign-in.spec.ts › a sign-in page without a request is an error page` | Kelta Next suite |
| Topology | `identity_service::tests::route_table_snapshot` (rule 7; no wildcard under `/{slug}`), `::internal_routes_name_their_caller` | kn-identity unit |
| Internal credentials (X3) | `identity_service::internal::tests::missing_or_wrong_token_is_401` (constant-time compare); `caller-identity.spec.ts › the edge never routes the internal API` (spec 06's, which covers kn-identity's `/internal/jwks`) | kn-identity unit; `kn-acceptance` `kn/api/` |
| Q2 | kn-identity CI `conformance` job: basic plan 0 FAILURE, 0 WARNING; config plan PASSED | kn-identity CI |
| Q15 | `asvs-map` CI check: every mapped test exists | kn-identity CI |

## 7. Contracts touched

- `kn-protocol/openapi/identity/oidc.yaml` (new, external): the routes of "OIDC contract" with
  the discovery, token, error and userinfo schemas; marked contract per ROADMAP rule 1.
- `kn-protocol/openapi/identity/admin.yaml` (new): `POST I/claim-links` (JSON:API document and
  error envelope).
- `kn-protocol/openapi/identity/internal.yaml` (new): `GET /internal/jwks` (caller kn-edge).
- `kn-protocol/openapi/internal/tenancy.yaml` (spec 06's): the lookup answer adds
  `profileName` (X1).
- `kn-protocol/packages/identity/platform/setting-definitions.json` (new): the `identity.*`
  definitions above, owner `module:kn-identity`, `settingNamespaces: ["identity"]` (spec 04 Q5).
- `kn-protocol/schemas/identity/clients.schema.json`: the client object.
- The route registry entries of kn-identity's public routes and of `POST I/claim-links`
  (authenticated), in the form slice 10 defines.
- kn-sdk-rust `kn-config`: the new bootstrap variables (spec 01 rule: an unknown `KN_*` is an
  error).

## 8. Docs to update

- kn-identity `CLAUDE.md` and `.claude/docs/`: `oidc.md` (routes, checks, claims), `keys.md`
  (rotation runbook), `passwords.md` (schemes, equal work, lockout), `claim-links.md`,
  `asvs.md` (Q15), `conformance.md` (running the OIDF plans).
- kn-core `docs/schema.md`: the `identity` schema and its foreign keys to `platform_user`.
- kn-dev `CLAUDE.md` → All-in-one binary: `kn bootstrap` and `kn identity-client-secret`; Dev
  stack: a `kn-bootstrap` one-shot service with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` (dev value) and
  the NATS 2.11 requirement.
- `inventory/features.yaml`: `identity.oidc-provider` (owns: drop `/oauth2/introspect` and
  `/oauth2/revoke` from 09a, the second to 09b; tests: the `@contract` rows), `identity.password-login`
  (`table:user_credential` → `identity.password_credential`), `identity.direct-login`,
  `identity.bootstrap-admin`: status and tests when built; replace the note "These paths are
  Spring Authorization Server defaults inferred by the extractor" with "read from code (spec
  p1/09a R1)".
- kn-acceptance `README.md`: the `identity/` suite row gets the `@contract` OIDC tests;
  `api/support/auth.ts` `directLogin` gets the Kelta Next path `{issuer}/auth/direct-login`.
- kn-dev `CLAUDE.md` → Dev stack: `KN_ASSERTION_PUBLIC_KEYS` and `KN_INTERNAL_TOKEN` for the
  kn-identity process once the split topology runs there.
- Spec 04 (X4, X5), spec 05 (X6–X9), spec 06 (X1, X2), `specs/p1/README.md` (X11): each by the
  PR that builds the change, as the X items say.
- This status line.
