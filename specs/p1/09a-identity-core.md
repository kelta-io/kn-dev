# P1.09a — Identity core: OIDC authorization code + PKCE, password sign-in, direct login, bootstrap admin

> **Status:** ✅ Built (2026-11-02). The Phase 1 gate passed (spec p1/12: `gate.yml` workflow run 41391314036, both topologies twice in a row; report `reports/p1-parity.md`, tag `phase-1`) on kn-identity `v0.4.3`: the `kn/identity` suite, the identity `@contract` cases and the identity probes passed, and the four slice-09a rows are green on both topologies. The OIDF job passed on kn-identity `main` at `v0.4.3` (`conformance.yml` workflow run 41395358288, 2026-11-02: basic plan 25 PASSED, 4 REVIEW, 4 SKIPPED, 2 accepted WARNING; logout plan 3 PASSED, 8 REVIEW; config plan PASSED). Both security PRs merged after Craig's review: kelta-io/kn-identity#1 (the service and `kn-identity-admin`, tagged `v0.1.0`) and kn-dev#54 (the `kn` wiring, `kn/src/identity_commands.rs`). Merged: kelta-io/kn-protocol#10 (the contracts), kn-dev#50 (the CI template's `nats` input, X14). The follow-ups merged too (§9 → Follow-ups): kelta-io/kn-identity#11 (the preflights, the declared variables, the bucket sizes, the package copy and `/actuator/info`; tagged `v0.4.0` with #13), and `kn` pins kn-identity `v0.4.3`. §9 "As built" lists what differs from the text, marked "(build 2026-11-01)". Spec reviewed 2026-11-01 by the reviewer bot (kn-dev#38 comment 6556135808) and the main Claude session under Craig's delegation: P1–P3, Q1–Q17 and all 25 findings accepted as amended. Security slice: Craig reviews this spec and every kn-identity code PR; none auto-merges.
> Security slice: the implementation PRs get CODEOWNERS review and are never auto-merged; this
> spec gets the reviewer bot. It carries the spec 06 review decisions that bind 09a (kn-dev#33,
> comment 6555568220, accepted 2026-11-01): claim-link rules, grant-holder protection, no user
> enumeration, the edge's assertion, and identity's calls into core. Where the decisions as
> relayed to this extractor differ from spec 06 as merged (#37), this spec follows spec 06 and
> says so (X3). (spec 10 review 2026-11-01) Amended by spec 10's review (kn-dev#41): the access
> token's audience and `client_id` (C34), the lifetime bound the edge enforces, the claim-link
> redeem check for a new grant holder, the reserved issuer segment, and `GET /internal/jwks` on
> an internal listener, which slice 09a's build adds. Each change is marked "(spec 10 review
> 2026-11-01)". (spec 09b review 2026-11-01) Amended by spec 09b's review (kn-dev#43, comment
> 6556827919) before 09a is built: grants live in Postgres from 09a on (the `KN_IDENTITY_REVOKED`
> bucket is gone and code reuse revokes the grant), the user lock and the session re-read at
> code redemption, the `statusChangedAt` checks, the clients' refresh and post-logout fields
> with a 3600 s access-token cap for a client that can refresh, a tenant value that can only
> shorten the session's lifetime, and discovery's 09b entries. Each change is marked "(spec 09b
> review 2026-11-01)"; "its finding N" and "its X N" there are spec 09b's.
> **Repos:** kn-identity (the provider, and the logic of `kn bootstrap` and
> `kn identity-client-secret`; review 2026-11-01, finding 9); kn-core (the internal-API changes
> of X1); kn-protocol; kn-dev (the wiring of those two subcommands, the dev and test stacks, the
> CI template's `nats` input) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** implementer subagent of kn-dev orchestrator session, 2026-11-01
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
(kn-dev#33, comment 6555568220); its decisions are rules here, not questions. "Finding N" next
to "review 2026-11-01" is item N of this spec's own reviewer-bot comment (kn-dev#38, comment
6556135808); every item it changed carries that mark.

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
- **Bootstrap** (`kn bootstrap`): the first tenant, its admin, the first platform-admin
  grant and that admin's first access, from bootstrap values. (review 2026-11-01, finding 9)
  Its logic is kn-identity library code; kn-dev's `kn/` only wires the subcommand.
- **Storage**: kn-identity's private schema `identity` (credentials, claim links, client
  secrets) and (review 2026-11-01, finding 6) four NATS KV buckets: pending requests, codes,
  revocation markers, sessions. (spec 09b review 2026-11-01, its X5) Also the grants
  (`identity.grant`, `identity.grant_token`), and three buckets: the revocation-marker bucket is
  gone, since code reuse revokes the grant in Postgres.
- **Conformance**: the OIDF basic and config plans in kn-identity CI, and (review 2026-11-01,
  finding 10) the ASVS 5.0 L2 checklist with a test or an approved N/A reason per item.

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
slice 04 (settings and their delivery), slice 05 (NATS, `kn.inval`). (review 2026-11-01,
finding 11) Slice 10 is not a dependency: until it lands, every black-box test and the OIDF
plans run on the test stack (§6), whose test edge signs the assertion with spec 06's test
signer. `specs/p1/README.md` lists 06, 04, 05 (X11). (slice p1/10 wiring, 2026-11-01) Slice 10
has landed in `kn serve`: the suites run through the real edge, and the test edge is retired.

### Terms

| Term | Meaning |
|---|---|
| issuer base | The bootstrap value `KELTA_AUTH_ISSUER_URI`: an absolute URL with no trailing slash. Today it is the one issuer; here each tenant's issuer is built from it. |
| tenant issuer | `{issuer base}/{slug}`, the `iss` of every token of that tenant and the prefix of every kn-identity URL of that tenant. |
| assertion | The `Kn-Assertion` header of spec 06's Caller identity contract (the review, decision 4): a short-lived ES256 JWT the edge signs per request, `iss` `kn-edge`, `aud` the target service, `exp` ≤ 60 s after `iat`, `tid`, and `sub` and `amr` when the edge authenticated the caller. Verified by `kn_service::assertion`. |
| client | An OAuth client definition, an entry of the platform setting `identity.clients` (C15). Today's two system clients are the platform SPA (public) and the CLI (public). |
| pending request | A validated authorization request waiting for the sign-in form, stored under the SHA-256 of an opaque 256-bit id, bound to the browser's cookie. |
| access token, ID token | (review 2026-11-01, finding 1) Two JWTs the token endpoint issues. Only an access token is a bearer token: its header has `typ: at+jwt`; an ID token's has no `typ`. |
| test edge | (review 2026-11-01, finding 11) The test-only proxy of the test stack (§6) that stands in for slice 10 and signs assertions with `kn_service::assertion::testing::TestSigner`. (slice p1/10 wiring, 2026-11-01) Retired: `kn serve` runs the real edge. |
| credential | A user's password hash, a row of `identity.password_credential`. A user with no row has no credential. Never a setting (rule 5). |
| claim link | A one-time URL that lets a user with no credential set a password (spec 06 P2, the review decision 1). |
| equal work | Every password check runs the same hash computations, whatever the outcome (C7). |
| grant holder | A user with an active `platform_admin` row (spec 06). |
| grant | (spec 09b review 2026-11-01, its X5) One authorization of one client for one user: a row of `identity.grant`, made at code redemption or a direct login, with one `identity.grant_token` row per issue of tokens (generation 0 in 09a). Spec 09b defines both tables. |
| user lock | (spec 09b review 2026-11-01, its finding 1) `pg_advisory_xact_lock` on a 64-bit key derived from (tenant id, user id), taken first in a `TenantTx`, before any row lock. In 09a, code redemption, code-reuse revocation and direct login take it; every 09b path that ends a session or revokes a grant takes it too. A `UserLock` value proves it is held. |

### Topology: who serves what

1. kn-identity serves every public route of a tenant under the tenant issuer. Slice 10 forwards
   each request under the issuer base to kn-identity: it strips the issuer base's path, resolves
   `{slug}` like any tenant URL (an unknown or non-routable slug answers `404` before kn-identity
   is called), strips any client-supplied assertion or identity header, and attaches its
   assertion. kn-identity's router serves `/{slug}/…`.
2. The issuer base may be its own origin (today's shape, for example `https://auth.example.com`)
   or a path on the app origin (`https://example.com/auth`). (review 2026-11-01, finding 22)
   The base's first path segment is an edge segment (slice 10 handoff). (spec 10 review
   2026-11-01, its finding 20 and X16; replaces "so spec 06 C6 refuses it as a slug;
   `tenancy.reserved-slugs` stays `[]`", which was stale) Core reads the reserved segments from
   the route registry, but the issuer base is a bootstrap value core does not read yet (spec 10
   Q7). Until it does, an operator whose issuer base has a path adds its first segment to
   `tenancy.reserved-slugs`, and the edge logs an error at startup when a routable tenant's slug
   equals it. (review 2026-11-01,
   finding 23) **Production uses a separate origin for the issuer base.** On the app origin the
   provider shares an origin with the shell and, from Phase 4, with module components: any
   script there could drive it with the user's cookie, read its pages and redeem codes with its
   own verifier, and a cookie is no boundary between paths. The same-origin form is for dev and
   all-in-one installs only; Phase 2 config health flags it. (spec 11 review 2026-11-01, its
   X17) **The separate issuer origin is same-site with the app origin**: both are hosts of one
   registrable domain (for example `app.example.com` and `auth.example.com`). The platform SPA
   keeps its refresh token in a `SameSite=Strict` cookie (spec 09b, `refreshTokenCookie`),
   which the browser never sends from a cross-site app, so with a cross-site issuer the SPA
   cannot refresh and its users sign in every hour. Phase 2 config health flags a cross-site
   issuer base.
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
   (review 2026-11-01, finding 22) kn-identity serves none in 09a. How the edge reads the
   public key set (the public JWKS, or an internal route) is slice 10's decision. (spec 10
   review 2026-11-01, its X8) Decided: kn-identity serves one internal route,
   `GET /internal/jwks`, on a second listener (`KN_IDENTITY_INTERNAL_PORT`) that only the edge
   reaches, with `KN_INTERNAL_TOKEN` (Internal calls). Slice 09a's build adds it (§8). Spec
   p4/02 C19 adds `POST /internal/oauth2/token` beside it, which core reaches too.
6. kn-identity calls core only on routes spec 06 defines and names it as a caller of:
   `/internal/tenants` and `/internal/tenants/{id}` (its registry), `/internal/principals/
   {tenantId}/{userId}` (mint authorization, the redeem check, spec 06 Q5, and (review
   2026-11-01, finding 3) the user check before a session gets a code),
   `/internal/users/lookup` and `/internal/users/{userId}/logins`, plus spec 04's
   `/internal/settings/layers` (spec 04 C21). It reads and writes no core table. Core never
   calls kn-identity in this slice. Spec p5/02 adds `GET /internal/identity/sign-in/{tenantId}`
   (the tenant's sign-in methods, theme and identity copy, read per page render; kn-protocol
   `openapi/internal/identity-sign-in.yaml`).

### OIDC contract (external; ROADMAP Guiding rule 1)

Paths are relative to the tenant issuer `I = {issuer base}/{slug}`. They are Spring
Authorization Server's paths, as today (spike e decision 1).

| Method | Path | Does |
|---|---|---|
| GET | `I/.well-known/openid-configuration` | Discovery (below). `Cache-Control: public, max-age=300`. CORS. |
| GET | `I/.well-known/oauth-authorization-server` | The same document (the appended form, as today). |
| GET | `{origin of I}/.well-known/oauth-authorization-server{path of I}` | (review 2026-11-01, finding 21) The same document at RFC 8414's path-inserted URL, which OAuth-only clients (for example kn-mcp's MCP clients, Phase 5) request. The edge routes it to kn-identity's appended-form handler after resolving the slug (slice 10 handoff). |
| GET | `I/oauth2/jwks` | Public keys only. `Cache-Control: public, max-age=300`. CORS. |
| GET, POST | `I/oauth2/authorize` | Code flow (below). |
| GET, POST | `I/login` | The sign-in form and its post. |
| POST | `I/oauth2/token` | `authorization_code` grant. `Cache-Control: no-store`. CORS; (spec 11 review 2026-11-01, its X16) with `Access-Control-Allow-Credentials: true` for a listed origin, because the SPA's refresh cookie rides on it (spec 09b). |
| GET, POST | `I/userinfo` | Bearer token in the header, or `access_token` in a POST form body. (review 2026-11-01, finding 25) A token in the query string is ignored: the request is answered like one with no token. CORS. |
| POST | `I/auth/direct-login` | Test only (below). |
| GET, POST | `I/claim` | The claim page and its post (below). Not external contract. |
| POST | `I/claim-links` | Mint a claim link (below). Authenticated. Not external contract. (spec 11 review 2026-11-01, its X20) CORS like userinfo, preflight included: the shell's users page mints from the app origin. |

**Discovery** advertises exactly: `issuer` = `I`; `authorization_endpoint`, `token_endpoint`,
`jwks_uri`, `userinfo_endpoint` (absolute, under `I`); `response_types_supported: [code]`;
`response_modes_supported: [query]`; `grant_types_supported: [authorization_code]` (09b adds
`refresh_token` and `revocation_endpoint`); `subject_types_supported: [public]`;
`id_token_signing_alg_values_supported: [RS256]`; `token_endpoint_auth_methods_supported:
[client_secret_basic, client_secret_post, none]`; `code_challenge_methods_supported: [S256]`;
`scopes_supported: [openid, profile, email]`; `claims_supported` (the claims below, plus userinfo's `email_verified`, `given_name`,
`family_name` and `updated_at`);
`acr_values_supported: [password]`; `claims_parameter_supported: false` (claim decisions,
Craig 2026-11-01);
`request_parameter_supported: false`; `request_uri_parameter_supported: false`;
`authorization_response_iss_parameter_supported: true`.

(spec 09b review 2026-11-01, its X9) 09b adds exactly: `refresh_token` in
`grant_types_supported`, `revocation_endpoint`, `revocation_endpoint_auth_methods_supported:
[client_secret_basic, client_secret_post, none]` and `end_session_endpoint`. 09a advertises none
of them; each joins when 09b serves it.

**Authorization endpoint.** Checks run in this order (spike e §1.3):

0. (review 2026-11-01, finding 6) A request (the query, or a POST's form body) longer than
   `identity.authorize.max-request-bytes` answers the error page below with status `400`
   before any other check.
1. `client_id` names a client, and `redirect_uri` passes that client's rule (below). Until both
   hold, every error is an HTML page with status `400` (title "Sign-in error", `p#error`), never
   a redirect. (review 2026-11-01, finding 4) `redirect_uri` is always required (OIDC Core
   §3.1.2.1): a missing one answers this page.
2. Every other check redirects to the redirect URI with `error`, `error_description`, `state`
   and `iss`: a repeated parameter or an empty required one → `invalid_request`; `request` →
   `request_not_supported`; `request_uri` → `request_uri_not_supported`; a missing
   `response_type` → `invalid_request`, any value but `code` → `unsupported_response_type`; a
   `response_mode` other than `query` → `invalid_request`; no `openid` scope or a scope outside
   the client's list → `invalid_scope`; PKCE: a `code_challenge` whose `code_challenge_method`
   is absent (RFC 7636's default, `plain`) or other than `S256` → `invalid_request` (as today),
   no `code_challenge` for a client with `requirePkce` (every public client; (review
   2026-11-01, finding 20) the default for every client) → `invalid_request`; a malformed
   `claims` parameter → `invalid_request`. (review 2026-11-01, findings 4, 6 and 25) Also
   `invalid_request`: a `code_challenge` that is not exactly 43 base64url characters
   (`[A-Za-z0-9_-]{43}`, a SHA-256); a parameter other than `claims` and `id_token_hint` longer
   than `identity.authorize.max-parameter-bytes` (`id_token_hint` and `claims` are bounded by
   step 0); a `prompt` with an unknown value, or `none` together with any other value.
3. Session, `prompt`, `max_age` and `id_token_hint`: a session of this tenant whose `auth_time`
   satisfies `max_age` (`max_age=0` counts as `prompt=login`) gets a code at once, after the
   user check below; `prompt=none` with no such session → `login_required`; otherwise the
   sign-in form. `id_token_hint` is verified with the tenant's keys and issuer, expiry ignored;
   a hint for another user than the session's → `login_required` with `prompt=none`, else the
   form. (review 2026-11-01, finding 25) `prompt=login` and `prompt=select_account` show the
   form (there is one session per tenant per browser and no account chooser); `prompt=consent`
   changes nothing (no Phase 1 client asks consent; the consent page is Phase 5).
   - **User check** (review 2026-11-01, finding 3). Before it issues a code from a session,
     kn-identity reads `/internal/principals/{tenantId}/{userId}`. On a `404`, a `status` other
     than `ACTIVE`, or a `userType` other than the session's, it purges the session key and
     handles the request as having no session (`login_required` for `prompt=none`). The code's
     user snapshot comes from this answer (X1). A core failure or timeout answers the `503` page
     below; it never issues a code.
     (spec 09b review 2026-11-01, its finding 2) The same handling for a session whose
     `createdAt` is earlier than the principal's `statusChangedAt` or the tenant's (the tenant
     registry): the user or the tenant changed status since this sign-in. A database trigger
     stamps both values and spec 06's answers carry them (spec 09b X17).

The success redirect carries `code`, `state` and `iss` (RFC 9207). `ui_locales`,
`claims_locales`, `display` and `acr_values` are accepted; `login_hint` pre-fills `#username`.

(review 2026-11-01, findings 6, 7 and 22) When kn-identity cannot do the check (KV or core
unreachable or over its timeout, a full KV bucket, a full hashing queue), the authorization
endpoint and the sign-in post answer an HTML page with status `503`, title "Sign-in is
temporarily unavailable", and `Retry-After`. It is the same for every user, signs nobody in,
and counts no failed attempt.

**Redirect URI rules.** Each client names one rule (C15). The comparison is on the parsed URI;
userinfo, a fragment and a non-default port spelling are refused except where the rule says.

| Rule | Accepts | Today |
|---|---|---|
| `exact` | a string equal to one of the client's `redirectUris` | `A/config/PlatformRedirectUriValidator.java:53-61` |
| `origin-tenant-callback` | `exact`, or a URI whose origin equals the origin of one of `redirectUris` and whose path is `/{slug}/auth/callback`, no query | `:66-75` (origin + path suffix) |
| `loopback-tenant-callback` | scheme `http`, host the IP literal `127.0.0.1` or `[::1]`, any port, path `/{slug}/auth/callback`, no userinfo, query or fragment (RFC 8252 §7.3) | `:37-38`, `:180-199` |

In both tenant-callback rules `{slug}` must equal the tenant issuer's slug (C2). Today any slug
matching `^[a-z][a-z0-9-]*$` passes and becomes the sign-in tenant.

(review 2026-11-01, finding 19) `exact` compares the raw strings. The tenant-callback rules
parse the URI and refuse, rather than normalize, every spelling that could differ between
parsers: an upper-case scheme or host, an explicit default port, a trailing-dot host, a
backslash, a percent-encoded `/` or `\`, a dot segment (`/./`, `/../`), and any host other than
the literal `127.0.0.1` or `[::1]` for the loopback rule (so `localhost`, `127.0.0.1.nip.io` and
`[0:0:0:0:0:0:0:1]` are refused).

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
the pending request stays for the browser that started it. (review 2026-11-01, finding 14)
One exception: when the cookie is a valid signed-in session of this tenant (another tab signed
in and replaced the anonymous cookie), the post is handled like an expired form: it restarts
the `authorize_url`, whose session then gets a code. A failure re-renders the form with the same `auth_request`, an empty `#username` (the
login name is not echoed, as today, so every failure page is the same bytes) and status `200`
(today's `302` to `/login?error`, then `200`). (review 2026-11-01, finding 8) Every failed
attempt answers no earlier than `identity.sign-in.min-failure-ms` plus a random 0–50 ms after
the request arrived; the failure count is written before that point. (review 2026-11-01,
finding 7) Success takes the pending request with a purge at the revision it read (single use,
Storage), so one post wins; a post after that (a replay, or a second tab) finds
no pending request and is handled like an expired form. An expired or unknown `auth_request`
restarts the `authorize_url`. (review 2026-11-01, finding 19) It restarts only when the raw
value starts with the literal `<path of I>/oauth2/authorize?` and its path holds no `%2F`,
`%5C`, `%0D`, `%0A`, CR, LF, backslash or dot segment (today's open-redirect guard,
`A/config/ExpiredLoginFormHandler.java:83-87`, made exact); the `Location` is built from the
tenant issuer plus that path and query, never from the raw value. Otherwise it shows the
"Sign-in error" page with status `400`. The restart is a `303` to that URL with a one-time
notice cookie (the session cookie's name plus `-notice`, value `expired`, the session cookie's
attributes (Q18), `Max-Age=60`) that the next form render reads, shows as the expired text and
clears; today it is a session attribute (`:59`). The expired path checks no password and signs
nobody in. `GET I/login` without a pending request shows the "Sign-in error" page with status
`400`.

(review 2026-11-01, finding 19) The templates autoescape every value; `login_hint` reaches the
page only as the escaped `value` of `#username`. The error pages show no request value.

**Token endpoint** (`grant_type=authorization_code`). Client authentication: `none` for a
public client (its `client_id` in the body), `client_secret_basic` (form-decoded id and secret)
or `client_secret_post` for a confidential client; two methods at once → `invalid_request`; a
bad secret → `401` `invalid_client` with `WWW-Authenticate: Basic`. (review 2026-11-01,
finding 20) Also `invalid_client`: a method not in the client's `tokenEndpointAuthMethods`, a
public client that sends a secret, and a body `client_id` that differs from the authenticated
one. (review 2026-11-01, finding 6) A secret is checked with HMAC-SHA-256 under
`KN_IDENTITY_HASH_KEY` and a constant-time compare (Clients), which costs microseconds, so an
unauthenticated caller cannot use the token endpoint to burn hashing CPU. The code must be unused,
unexpired (300 s, Q11), issued to this client and this tenant, with the same `redirect_uri` as
the authorization request and a `code_verifier` whose S256 equals the challenge; any failure →
`400` `invalid_grant` and the code stays unused. (review 2026-11-01, finding 4) `redirect_uri`
is compared by exact string equality. PKCE downgrade (RFC 9700 §2.1.1, §4.8.2): a code with a
stored challenge and no `code_verifier` → `invalid_grant`; a code without a stored challenge and
a `code_verifier` → `invalid_grant`; a `code_verifier` that is not 43–128 characters of
`[A-Za-z0-9-._~]` → `invalid_request`. A second use of a used code → `invalid_grant`
and revokes the tokens issued from it (C13). The response: `access_token`, `token_type`
`Bearer`, `expires_in`, `id_token`, `scope`. `Cache-Control: no-store`, `Pragma: no-cache`.
Every error is RFC 6749 JSON (`error`, `error_description`). (review 2026-11-01, finding 7) A KV
failure or timeout answers `503` `{"error":"temporarily_unavailable"}`; it never issues tokens.

(spec 09b review 2026-11-01, its findings 1, 2 and 10; spec 09b "Code redemption") **Redemption.**
After the checks above, in one `TenantTx` of the code's tenant:

1. Take the user lock.
2. Re-read the browser session whose key hash the code holds (Storage). A missing key, a value
   past `expiresAt`, or a `publicSid` other than the code's → `400` `invalid_grant`, and nothing
   is issued.
3. The user check of the authorization endpoint (step 3), `statusChangedAt` included. A failure
   purges the session key and answers `400` `invalid_grant`; a core failure or timeout answers
   `503` `temporarily_unavailable` and leaves the code unused.
4. Insert the grant (client, user, `session_sid` from the code, scope, `auth_time`, `acr`,
   `code_hash` = the code's SHA-256) and its generation-0 grant token (the access token's `jti`
   and expiry). The tokens' `iat` is the transaction's `now()`, the clock of `statusChangedAt`.
5. Mark the code redeemed with the `grantId` (the compare-and-swap of Storage).
6. Commit.

A sign-out or a status change that ends the session (09b) takes the same lock before its purge,
so a redemption either commits first, and the revoke then finds its grant, or runs after the
purge and finds no session. A second use of a redeemed code revokes its grant (`revoked_at`,
reason `code-reuse`, under the user lock), which covers every token issued from it, those 09b
refreshes from it included (C13). Two redemptions of one code at once: the loser's insert hits
`code_hash`'s unique index or its compare-and-swap fails; it rolls back, revokes the grant with
that `code_hash` in a new `TenantTx` under the user lock, and answers `invalid_grant`, so both
end (RFC 6749 §4.1.2). 09b's revoke procedure adds the edge's markers to every revocation.

**Tokens.** Both are compact JWS, RS256. (review 2026-11-01, finding 1; Q12 as amended) The
access token's header is `{"kid","alg","typ":"at+jwt"}` (RFC 9068 §2.1, header only); the ID
token's is `{"kid","alg"}` with no `typ` (spike e §3.1). The two tokens share the key, `iss` and
`aud`, so the header is what keeps an ID token from being used as a bearer token. (spec 10
review 2026-11-01, its finding 12; C34) They no longer share `aud`: the access token's `aud` is
the resource it is for, and it names its client in `client_id` (RFC 9068 §2.2, §3). An ID token
now fails both the header check and the edge's audience check.

**Bearer verification** (review 2026-11-01, finding 1). Every verifier of a kn-identity bearer
token (userinfo here, the edge in slice 10, kn-core if it ever verifies one) requires all of:
header `typ` = `at+jwt`, `alg` = `RS256`, a `kid` in the key set, no `crit` header, and a valid
signature, `iss` and `exp`. So `alg: none`, `HS*` and an ID token are refused. Today's gateway
accepts ID tokens (`G/auth/DynamicReactiveJwtDecoder.java:155-171` refuses only the direct-login
refresh JWT).

| Claim | Access token | ID token |
|---|---|---|
| `iss` | `I` | `I` |
| `sub` | the user's UUID (C3, P2) | same |
| `aud` | (spec 10 review 2026-11-01, C34) `["I/api"]`, the tenant API's resource identifier, when the client has `apiAccess`; else `["I/userinfo"]` | `[client_id]` |
| `client_id` | (spec 10 review 2026-11-01, C34) the client's id | — (`azp` and `aud` name it) |
| `azp`, `auth_time`, `nonce` (when sent), `at_hash` | — | yes |
| `sid` | — | the session's public id (a UUIDv7 stored in the session, never the cookie value; C24) |
| `acr` | — | `password`, when `acr_values` asks (the `claims` parameter is not supported) |
| `iat`, `exp`, `jti` | yes (`nbf` too) | yes |
| `scope` | JSON array of the granted scopes (today's code-flow shape) | — |
| `email`, `preferred_username` (= email), `tenant_id`, `profile_id`, `profile_name`, `user_type`, `auth_method` (`internal`) | always (R16) | — |
| `email`, `name`, `preferred_username`, `tenant_id`, `profile_id`, `user_type`, `profile_name` | — | only the client's `idTokenClaims` list (C12): scope claims are served by userinfo (claim decisions, Craig 2026-11-01); the SPA client lists these 7 |

No access token is issued without a tenant (R16). Lifetimes come from the client (C15). A module
service principal's token (spec p4/02 C21) has no `email` or `preferred_username`, `auth_method`
`service` and `client_id` `kn-module-host`; kn-identity issues it only on the internal listener's
`POST /internal/oauth2/token`, which core calls (spec p4/02 C19, C20). Amended by spec
[p5/01](../p5/01-delegated-tokens.md) C9: a delegated token, minted on the same internal endpoint, has
`auth_method` `delegated`, `sub` the caller, `act` `{sub: <principal id>}`, `source`, `client_id`
`kn-module-host` and no `email` or `preferred_username`. (spec 10
review 2026-11-01, its finding 8) An access token's `exp` − `iat` is at most 86400 s: the edge
refuses a longer-lived token (spec 10 check 8a), and spec 09b sizes the revocation bucket on
that bound.

**Userinfo.** The bearer token must pass bearer verification (above) with `iss` = `I`
(another tenant's token is refused) and must not be revoked (C13). (spec 10 review 2026-11-01)
Userinfo does not check `aud`: every access token of the issuer, `I/api` or `I/userinfo`,
reaches it. kn-identity then calls
`POST /internal/users/lookup {tenantId, login: <token email>}`; a `404` or a different `userId`
than `sub` → `401` with `WWW-Authenticate: Bearer error="invalid_token"` (C14). The answer is
`sub` plus the scope's claims from the lookup (claim decisions, Craig 2026-11-01): `email` and
`email_verified` (`false`: Kelta does not verify addresses; real from spec p5/03, core's `emailVerifiedAt`) for `email`; for `profile`, the
claims Kelta holds: `name` (display name), `given_name` and `family_name` when the user has
them, `preferred_username` (email) and `updated_at` (the user's last change, epoch seconds).
The other standard `profile` claims are absent. Plain JSON, `Cache-Control: no-store`. (review
2026-11-01, finding 7) When the revocation check or the lookup fails or times out, userinfo
answers `503`; it never answers a token it could not check.
(spec 09b review 2026-11-01, its X5 and finding 2) "Not revoked" is read in Postgres, in a
`TenantTx`: the token's `jti` names a grant token of this tenant whose grant has no
`revoked_at`; there is no KV marker. A grant whose `created_at` is earlier than the lookup
answer's `statusChangedAt` (the user's, spec 09b X17) or the tenant's (the registry) → `401`.

### Keys

- `JWK_SET` (bootstrap, today's variable and format; spike g row 25) holds RSA keys. Exactly one
  key carries private members and signs; public-only keys are published for a rotation overlap
  and accepted when verifying. A key under 2,048 bits, a non-RSA key, two private keys, a
  duplicate `kid` or a missing `JWK_SET` refuses to start (exit `78`). (review 2026-11-01,
  finding 25) So does a key with `use` other than `sig`, or with an `alg` other than `RS256`
  (a key without `use` or `alg` is accepted). A key with no `kid` gets
  its RFC 7638 thumbprint. Today's set is carried over byte for byte, so the `kid` stays.
- The signer is `aws-lc-rs` with the key parsed once; `rsa` is banned in `cargo deny`, and
  `openidconnect` and `oauth2` are not used (spike e decisions 12 and 13). The DER bytes are a
  `Secret<T>`.
- All tenants share the key set in Phase 1. Every tenant's `I/oauth2/jwks` serves the same
  public set. (review 2026-11-01, finding 22) There is no `GET /internal/jwks` in 09a; slice 10
  decides how the edge reads the set. (spec 10 review 2026-11-01, its X8) Slice 10 decided:
  `GET /internal/jwks` on the internal listener answers the same public set as `I/oauth2/jwks`
  (public members only), and slice 09a's build adds it (Internal calls, §8).
- Rotation (each step a restart, documented in kn-identity `docs/keys.md`): add the new key as
  public-only and wait at least the JWKS cache age plus the edge's key refresh; make it the
  private key and keep the old one public-only; remove the old one after the longest token
  lifetime. Phase 3 moves the set to a vault credential with rotation without a restart (Q4).

### Sessions (what 09a builds; 09b extends)

- (review 2026-11-01, findings 10 and 13; Q18) One cookie per tenant. Its name is
  `__Host-<identity.session.cookie-name>-<tenant id>` (default
  `__Host-kelta_auth_session-<tenant id>`), with `Path=/`, no `Domain`, `Secure`, `HttpOnly`
  and `SameSite` from `identity.session.cookie-same-site` (default `Lax`). The `__Host-` prefix
  keeps a sibling host from setting or shadowing it (ASVS 5.0 cookie rules). `Secure` comes
  from the issuer base's scheme, never from a forwarded header: an `https` issuer base always
  sets it. An `http` issuer base, allowed only on a loopback host for dev (Bootstrap config),
  drops the prefix and `Secure`: the name is `<cookie-name>-<tenant id>`. A browser therefore
  holds one session per tenant, told apart by the name, not the path.
- `Max-Age`: `identity.authorize.pending-ttl-seconds` while the cookie holds an anonymous id;
  `identity.session.max-age-seconds` once it holds a session.
- Before sign-in the cookie holds an anonymous id (256 random bits, base64url). A pending
  request stores the SHA-256 of it (C5). The authorization endpoint sets the cookie when it is
  missing.
- Sign-in replaces the cookie value with `<userId>.<new 256-bit id>` (a new id on every sign-in:
  no fixation, R20) and writes the KV key `u.<tenantId>.<userId>.<sha256 of the id>` with
  `{publicSid, authTime, acr, userType, createdAt, expiresAt}` (review 2026-11-01, findings 3
  and 7) and a TTL of `identity.session.max-age-seconds`. (spec 09b review 2026-11-01, its
  finding 2) `createdAt` is the database's `now()`, read in the sign-in's transaction, so it
  compares with `statusChangedAt` on one clock.
- The authorization endpoint reads the session from that key. A cookie whose key is missing,
  whose user id does not match, or (review 2026-11-01, finding 7) whose value is past its
  `expiresAt`, is no session. A session gets a code only after the user check (Authorization
  endpoint, step 3).
- 09a has no idle timeout, touch, sign-out or listing (09b). (review 2026-11-01, finding 21)
  `identity.session.max-age-seconds` is absolute; today's 8 h `authenticated-timeout` is an
  idle timeout (`AY:108-110`), which 09b's `idle-timeout-seconds` brings back (C31).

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
  dummies use hashes made at startup from random bytes with the current parameters; (review
  2026-11-01, finding 22) a change of `identity.password.argon2` rebuilds them in the settings
  `ConfigChanged` handler (rule 3). The answer is the same body and status for every failure.
- **Equal timing** (review 2026-11-01, finding 8). Equal hash work is not equal time: a known
  login also reads its credential and writes its failure count, and a bcrypt hash of another
  cost, or an argon2id hash with older parameters, takes another time. So every attempt reads
  a credential row (an unknown login reads a fixed id that does not exist), and every failed
  attempt answers no earlier than `identity.sign-in.min-failure-ms` (seeded 400) plus a random
  0–50 ms after it arrived, with the failure count already written. This meets spec 06 P2's
  "same body and timing".
- **Hashing pool** (review 2026-11-01, finding 6). Hashing runs on a blocking pool of half the
  process's CPUs (at least 1), so sign-in floods cannot starve core in the all-in-one binary. In
  front of it is a bounded queue of `identity.password.hash-queue` attempts. When the queue is
  full, the attempt answers `503` with `Retry-After: 1` at once (the "temporarily unavailable"
  page, or JSON at direct login), checks no password and is not counted toward lockout.
- **Rehash.** A successful check of a bcrypt hash, or of an argon2id hash with other parameters
  than `identity.password.argon2`, writes a new `{argon2}` hash in the same transaction that
  resets the failure count. (review 2026-11-01, finding 12) The write is
  `UPDATE … SET password_hash = $new WHERE id = $id AND password_hash = $old`: when the hash
  changed since it was read (a 09b password change, a concurrent claim), zero rows change and
  there is no rehash, so a rehash never brings back an old password.
- **Lockout** (R12). A failed check for a user with a credential adds 1 to `failed_attempts`
  (an atomic `UPDATE`). Reaching `identity.password.lockout-threshold` sets `locked_until = now +
  identity.password.lockout-duration-seconds`. While locked, every attempt fails like a wrong
  password, is not counted and does not extend the lock. A lock that has run out starts a fresh
  count. A success resets both. Attempts with no credential row are not counted (today's rule).
- **New passwords** (claim and bootstrap only in 09a): length within
  `identity.password.min-length` and `identity.password.max-length` (characters); (review
  2026-11-01, findings 10 and 22) with `identity.password.dictionary-check`, refused when the
  whole value, ignoring case, is in the common-password list. The list is a data file in
  kn-identity's package (`data/common-passwords.txt`): at least the 10,000 most common
  passwords of a public breach corpus, its source and licence in the file's header, plus
  today's entries (`kelta-auth/src/main/resources/common-passwords.txt`). It is not a setting:
  spec 04 C19 caps a setting at 64 KiB. Today's rule also refuses a password that contains a
  listed word, which blocks passphrases; that is dropped. With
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
  changes. (review 2026-11-01, finding 24) `/actuator/info` shows both values
  (`identity.directLogin.allowed`, `identity.directLogin.enabled`). Only the test stack's
  `compose/overlays/test.yaml` override sets `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true`; the dev stack's
  `compose.yaml`, which small installs copy, never does.
- A missing `username` or `password` → `400` `{"error":"username and password are required"}`.
  A `tenantSlug` field, which today's helpers send, is ignored when it equals the path's slug and
  refused with `400` otherwise.
- The check is the sign-in check above: lookup, equal work, lockout, rehash, login recording.
  Any failure → `401` `{"error":"invalid_credentials","error_description":"Authentication
  failed"}`, after the same minimum failure time (review 2026-11-01, finding 8). A check that
  cannot run (core, KV, a full hashing queue) → `503` `{"error":"temporarily_unavailable"}`
  with `Retry-After`, counted nowhere.
- (review 2026-11-01, finding 24) The Phase 5 MFA slice refuses direct login for a user with
  MFA, as today's `mfa_required` does (`A/controller/DirectLoginController.java:124-134`).
- Success → `200` `{access_token, id_token, token_type: "Bearer", expires_in}` with
  `Cache-Control: no-store`, issued as if the client named by `identity.direct-login.client-id`
  ran the code flow with scope `openid profile email`: its `aud`, its lifetimes, its ID-token
  claims, `iss` = `I`, `auth_method` `internal`. No refresh token (C17). One `security` line per
  success (`direct_login.succeeded`, tenant and user ids). (spec 09b review 2026-11-01, its
  finding 1) Under the user lock it records a grant (no `session_sid`, no `code_hash`) and its
  generation-0 grant token, so revocation and the `statusChangedAt` rule cover its access token
  as they cover the code flow's.

### Claim links

The review's decision 1 and 2, as rules:

- **Token.** 32 bytes from the OS CSPRNG, base64url (256 bits). Only the SHA-256 of the 32
  bytes is stored, read into a `Secret<[u8; 32]>` (no `Serialize`). The plain token exists only
  in the mint response and the URL built from it.
- **URL.** `I/claim#<token>`: the token is in the fragment, so it reaches no server log, proxy
  log or `Referer`. (review 2026-11-01, finding 15) The page's inline script (CSP hash) copies
  the token into the hidden field and clears the fragment with `history.replaceState`. Nothing
  is posted until the user submits the form, so a link scanner that runs scripts redeems
  nothing. A re-render after a rule failure puts the token back into the hidden field (the
  response is `no-store`), so the user can retry. `GET I/claim?token=…` never redeems: a token
  in a query is ignored.
- **Binding.** A link belongs to one (tenant, user). It redeems only through its own tenant's
  issuer, only while the user is `ACTIVE` and `INTERNAL` (checked at redeem through
  `/internal/principals/{tenantId}/{userId}`, whose `email` must still equal the email stored at
  mint) and only while the user has no credential.
- **Expiry.** `identity.claim-link.ttl-seconds`: seeded 86400 (24 h), schema bounds 300–604800,
  scopes P and N. The value at mint time is stored as `expires_at`. (review 2026-11-01,
  finding 2) A link minted by `kn bootstrap` uses `identity.bootstrap.claim-link-ttl-minutes`
  instead (seeded 60, bounds 5–1440).
- **Single use.** A link is revoked when it is redeemed, when a newer link is minted for the same
  user, and when kn-identity receives `kn.inval.principal.<userId>` for that user (any change to
  the user's status, profile, email or username, spec 06 Q5). At most one open link per user.
  (review 2026-11-01, finding 16) The event handler revokes only the user's open links whose
  `created_at` is earlier than the event envelope's `timestamp` (spec 05 Q20), so an event of a
  user write committed before the mint cannot revoke the new link. The redeem check (claim
  page, step 3) still refuses a link whose user changed after the mint. Two concurrent mints:
  the second insert hits the partial unique index, retries once (revoking the link the first
  inserted), and answers `409` `CONFLICT` if it fails again.
- **Never exposed.** No log line, trace attribute or error carries the token or the URL. Every
  response that shows the URL, and every claim page response, sends `Cache-Control: no-store`
  and `Referrer-Policy: no-referrer`. (review 2026-11-01, finding 25) That is the mint's `201`,
  and `GET` and `POST I/claim` (which also send the CSP with the script's hash).
- **Audit.** Every mint, redeem, revoke and refused redeem writes one `security` line at INFO:
  action, link id, tenant id, user id, actor tenant and user id (null for `kn bootstrap`), and
  the reason for a revoke or refusal.
- **Who may mint** (decided by kn-identity from core's principals, Q5): a platform admin for any
  tenant's user; a caller with `MANAGE_USERS` for a user of its own tenant; nobody but a platform
  admin for a grant holder. The target must be an `ACTIVE` `INTERNAL` user of a routable tenant.
- **Grant holders.** No credential flow (claim link now; reset, invite and federation link
  later) runs for a grant holder unless a platform admin or that user starts it. `kn bootstrap`
  is an operator action at platform level and counts as a platform admin. (spec 10 review
  2026-11-01) The rule holds at redeem too: a link records whether a platform admin (or
  `kn bootstrap`) minted it, and a link to a user who became a grant holder after a
  non-platform-admin minted it is refused at redeem (claim page, step 3). A grant emits
  `kn.config.platform-admins.changed`, not `kn.inval.principal.<userId>` (spec 06), so the
  event handler does not revoke such a link.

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
| (review 2026-11-01, finding 16) A concurrent mint for the same user won twice | `409` `CONFLICT` |
| Core unreachable or over `identity.core-call.timeout-ms` | `503` |
| Success | `201` `{"data":{"type":"claim-links","id":…,"attributes":{"tenantId","userId","url","expiresAt"}}}`, `Cache-Control: no-store`, `Referrer-Policy: no-referrer` |

kn-identity reads both principals (caller and target) from core, then, in one `TenantTx` of the
target's tenant: checks that no credential exists, revokes the user's open links (reason
`superseded`), inserts the new one with the target's email as `login` (and, spec 10 review
2026-11-01, `minted_by_platform_admin` from the caller's principal), commits, logs. The `url`
is under the target tenant's issuer.

**Claim page (kn-identity):** `GET I/claim` answers the static form (title "Set your password",
fields `newPassword` and `confirmPassword`, hidden `token` filled from the fragment when the
page loads, today's reset-page names). `POST I/claim`, sent only when the user submits:

1. Find the open, unexpired link by the token's SHA-256 in the tenant's `TenantTx`. None, used,
   revoked or expired → `400` page "Link expired" ("This link is no longer valid. Ask your
   administrator for a new one."). One page for every reason.
2. `newPassword` ≠ `confirmPassword`, or a password rule fails → `400`, the form again with
   today's messages and (review 2026-11-01, finding 15) the posted token back in the hidden
   field; the link stays open.
3. Read the user's principal (`/internal/principals/{tenantId}/{userId}`); `404`, not
   `ACTIVE`, not `INTERNAL` or another email than the stored one → revoke the link (reason
   `user-changed`) and answer the "Link expired" page. (spec 10 review 2026-11-01) So does a
   principal with `platformAdmin` `true` when the link's `minted_by_platform_admin` is `false`
   (reason `grant-holder`): the user became a grant holder after a tenant admin minted the
   link, and only a platform admin may start a grant holder's credential flow.
4. In one `TenantTx`: lock the link row, re-check it is open, insert the argon2id credential
   (`UNIQUE (tenant_id, user_id)` refuses a second), mark the link redeemed, commit.
5. `200` "Your password is set. Sign in with it." with a "Continue to sign in" link to
   `{platform.ui-base-url}/{slug}` when that setting is set (X4).

Redeeming signs nobody in.

### Bootstrap (`kn bootstrap`)

A one-shot command of the all-in-one binary (X2), run after `kn migrate` and before or beside
`serve`. A split install runs it from the `kn` image as a Job, like migrate.

**Where the code lives** (review 2026-11-01, finding 9). `kn bootstrap` grants platform admin,
sets credentials and mints claim links; `kn identity-client-secret` creates client credentials.
Their logic is library code of the kn-identity repo (a security repo, rule 10): the crate
`kn-identity-admin`, with `bootstrap::run` and `clients::set_secret`. It links spec 06's kn-core
functions `provision_tenant` and `grant_platform_admin` and kn-identity's store. Only the `kn`
binary links it; kn-identity's `serve` does not. kn-dev's `kn/` only parses the arguments,
reads the config and calls these functions, in one wiring file (`kn/src/identity_commands.rs`).
kn-dev's `CODEOWNERS` gives that file to kn-identity's owners, and a kn-dev PR that touches it is
never auto-merged (§8).

1. Read its config: the `DATABASE_*` values, `KELTA_AUTH_ISSUER_URI`,
   `KN_BOOTSTRAP_TENANT_SLUG`, `KN_BOOTSTRAP_TENANT_NAME`, `KN_BOOTSTRAP_ADMIN_EMAIL`, and the
   optional secret `KELTA_BOOTSTRAP_ADMIN_PASSWORD`. A problem exits `78`, naming the variable,
   never a value. Flags: `--claim-link-out <path>` and `--reset-admin-credential` (below); a
   flag error exits `2` (spec 01).
2. (review 2026-11-01, finding 17) Take spec 06 C10's advisory lock, the one
   `LAST_PLATFORM_ADMIN`'s count runs under, so a concurrent grant revoke and a bootstrap cannot
   both pass the count. Open one `PlatformTx` labelled `bootstrap` (platform infrastructure,
   rule 4) for the core steps 3 and 4.
3. If no tenant has the slug, call `provision_tenant` (tenant, core package, first admin with
   that email). If it exists, the admin is its user with that email; none → exit `1` ("no user
   with KN_BOOTSTRAP_ADMIN_EMAIL in tenant <slug>"). (review 2026-11-01, finding 17) An admin
   who is not `ACTIVE` or not `INTERNAL` → exit `1` ("the KN_BOOTSTRAP_ADMIN_EMAIL user of
   tenant <slug> is not an ACTIVE INTERNAL user"), and nothing changes.
4. If no effective platform admin exists (spec 06 review finding 7: an active grant whose user
   is `ACTIVE` in a routable tenant), call `grant_platform_admin` for the admin. This is the
   break-glass path. Otherwise grant nothing. Commit.
5. (review 2026-11-01, finding 17) First access runs in a `TenantTx` of the bootstrap tenant:
   kn-identity's tables are tenant tables, and it keeps one tenant write path (spec 02 R9).
   Bootstrap is idempotent, so the two transactions need no joint commit. If the admin has no
   credential:
   - with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` set, check it against the password rules (platform
     values) and store its argon2id hash with `force_change` set; a rule failure exits `1`
     naming the rule;
   - (review 2026-11-01, finding 2; P3) else, with `--claim-link-out <path>`: create the file
     exclusively with mode `0600` (an existing path → exit `1`, nothing minted), mint a claim
     link whose expiry is `identity.bootstrap.claim-link-ttl-minutes`, write its URL into the
     file, then commit. A failure after the file was created removes it. The operator reads the
     file through a mounted volume, `docker compose cp` or `kubectl cp`;
   - else mint nothing and print "no credential: run `kn bootstrap --claim-link-out <path>` and
     read the link from that file, or set KELTA_BOOTSTRAP_ADMIN_PASSWORD".
   The link never goes to stdout or stderr, whether or not they are a terminal: container
   runtimes capture a TTY's output too (`docker compose run`, `kubectl run -it`), and log
   shippers forward it. An admin with a credential keeps it; a set
   `KELTA_BOOTSTRAP_ADMIN_PASSWORD` or `--claim-link-out` is then ignored with an INFO line
   naming the account.
6. (review 2026-11-01, finding 17) `--reset-admin-credential` is the recovery when the only
   admin lost its credential. It needs `--claim-link-out` (without it: exit `2`). In the step 5
   `TenantTx` it deletes the admin's credential, revokes the admin's open links, mints a link
   into the file as above, and writes a `security` line (`bootstrap.credential_reset`). It never
   reads `KELTA_BOOTSTRAP_ADMIN_PASSWORD`.
7. Write one `security` line per action (tenant provisioned, grant, credential set, link minted,
   credential reset), each naming the tenant slug and the admin's email and never a value, and
   exit `0`. A rerun is safe and changes nothing that exists.

(review 2026-11-01, finding 17) **A bootstrap password must be changed at its first sign-in**,
as today (`AY:137-141`). 09a stores it with `force_change = true` (Storage); 09b, which builds
password change, enforces the flag at sign-in. This is a rule for 09b, not a decision left to it.

### Clients (`identity.clients`)

A platform setting (protected, platform scope only) holding an array of client definitions,
validated by its JSON Schema and a validator hook (unique ids, at least one redirect URI for the
`exact` and `origin-tenant-callback` rules, `requirePkce` true for public clients). (review
2026-11-01, finding 20) The validator also refuses a redirect URI that is not absolute, not `https`
(`http` only on a loopback host: `localhost`, `127.0.0.1`, `[::1]`; (spec 11 review 2026-11-01) and
`*.localhost`, as `KELTA_AUTH_ISSUER_URI` allows, for the UI gate's same-site split topology), or
that holds a fragment, userinfo or `*`. Every effective change of the setting writes one `security`
line (`clients.changed`: the actor, and the client ids added, removed or changed; never a secret).
Phase 2 config health flags a `localhost` redirect origin in an install whose issuer base is not on
a loopback host. (spec 09b review 2026-11-01, its findings 5 and 16) The validator also caps
`accessTokenTtlSeconds` at 3600 for a client with `refreshTokens`, refuses `exact` without a
`postLogoutRedirectUris` entry, and checks `postLogoutRedirectUris` like `redirectUris`.

| Field | Meaning |
|---|---|
| `clientId`, `name` | as today |
| `type` | `public` (auth method `none`) or `confidential` (secret in `identity.client_secret`) |
| `tokenEndpointAuthMethods` | subset of `client_secret_basic`, `client_secret_post` (confidential only); (review 2026-11-01, finding 20) the token endpoint enforces it |
| `redirectRule`, `redirectUris` | the rule (table above) and its URIs |
| `scopes` | allowed scopes |
| `requirePkce` | (review 2026-11-01, finding 20) defaults to `true` for every client; must be `true` for a public client; a confidential client may set `false` (spike e decision 4) |
| `accessTokenTtlSeconds`, `idTokenTtlSeconds` | lifetimes; (review 2026-11-01, finding 7) each 60–86400, so every token and the code bucket's `max_age` are bounded. (spec 10 review 2026-11-01, its finding 8) 86400 is the upper bound of `accessTokenTtlSeconds` and may not be raised: the edge refuses an access token whose `exp` − `iat` exceeds it (spec 10 check 8a), and the revocation bucket's `max_age` (86520 s, spec 09b) is sized on it |
| `apiAccess` | (spec 10 review 2026-11-01, its finding 12; C34) boolean, default `false`: the client's access tokens get `aud` `I/api` and reach the tenant API through the edge. A client without it gets `aud` `I/userinfo`, which the edge refuses |
| `idTokenClaims` | extra ID-token claims beyond the scope's (C12) |
| `refreshTokens` | (spec 09b review 2026-11-01, its X8 and finding 5) boolean, default `false`: the code grant also returns a refresh token and the client may use the refresh grant (both 09b's). With `true`, `accessTokenTtlSeconds` is at most 3600: a client that can refresh never needs a longer access token, and the cap bounds how long a token revoked during a NATS outage still passes the edge (spec 09b "Revocation reaches the edge"). The 86400 cap stays for clients without refresh |
| `postLogoutRedirectRule` | (spec 09b review 2026-11-01, its X8 and finding 16) absent (no post-logout redirect), `exact` (equal to one of `postLogoutRedirectUris`, raw string compare), or `redirect-origin` (any path and query on the origin of one of `redirectUris` or `postLogoutRedirectUris`). The URI is absolute `http` or `https` with no userinfo or fragment, and the refusal list of the redirect URI rules (finding 19) applies. 09b's end-session reads it |
| `refreshTokenCookie` | (spec 11 review 2026-11-01, its X16) boolean, default `false`: the refresh token travels only in an `HttpOnly` cookie, and the client's token requests need an allowed `Origin` (spec 09b Refresh cookie). The validator refuses it without `refreshTokens` and on a confidential client |
| `postLogoutRedirectUris` | (spec 09b review 2026-11-01, its X8 and finding 16) the URIs of `exact`, or extra origins of `redirect-origin`; `exact` needs at least one. Validated like `redirectUris` |

Seeded default: today's two system clients with today's ids
(`A/config/ConnectedAppRegistrar.java:57`, `:149`), scopes `openid profile email`, PKCE
required, no consent:

- the platform SPA: `origin-tenant-callback` on `["http://localhost:5173/auth/callback"]`
  (today's default UI base), access 3600 s, ID token 1800 s, `idTokenClaims` = today's 7;
- the CLI: `loopback-tenant-callback`, access 900 s, ID token 1800 s, no extra claims.

(spec 10 review 2026-11-01) Both seeded clients have `apiAccess` `true`: they call the API
today. (spec 09b review 2026-11-01) The SPA gets `refreshTokens: true` and
`postLogoutRedirectRule: redirect-origin`; the CLI gets neither (today the CLI gets no refresh
token). (spec 11 review 2026-11-01, its X16 and X17) The SPA also gets
`refreshTokenCookie: true` (spec 09b defines the field): its refresh token travels only in an
`HttpOnly` cookie.

(spec 11 review 2026-11-01, its X4 and finding 8) The shipped seed keeps only today's dev UI
origin (`http://localhost:5173`, above and in `identity.cors.allowed-origins`). A dev stack or
test environment adds its own origins in its setup step, never in the seed: kn-dev's compose
stack writes `http://localhost:8080/auth/callback` to the SPA's `redirectUris` and
`http://localhost:8080` to `identity.cors.allowed-origins`, and the UI gate's split topology
writes its app origin (`http://app.localhost:<port>`) the same way. A production install sets
its own app origin in both.

Refresh lifetimes join in 09b ((spec 09b review 2026-11-01) as the `identity.refresh.*`
settings, not client fields). A secret for a confidential client is set only with
`kn identity-client-secret <clientId> --out <path>`, which needs only the `DATABASE_*` values
and `KN_IDENTITY_HASH_KEY` and calls `kn_identity_admin::clients::set_secret` (Bootstrap,
finding 9). It generates 32 random bytes (base64url), stores their keyed hash in a
`PlatformTx`, and writes the secret once to the new file named by `--out` (mode `0600`; an
existing file exits `1`), which the conformance CI uses (Q2). (review 2026-11-01, findings 2
and 22) The secret is never printed, to a terminal or otherwise, for the claim link's reason
(Bootstrap step 5): without `--out` the command is a usage error, exits `2` and stores nothing.
A client id that is not a confidential client of `identity.clients` exits `1`.

(review 2026-11-01, finding 6) **Client-secret hash.** A client secret is 256 random bits, so a
slow password hash buys nothing and lets an unauthenticated caller burn CPU at the token
endpoint. The stored value is HMAC-SHA-256 of the secret's bytes under the bootstrap secret
`KN_IDENTITY_HASH_KEY`, and the check is a constant-time compare: a database copy alone cannot
test a guess. Bcrypt secrets of Phase 5's migrated connected apps keep their own verifier.
Changing `KN_IDENTITY_HASH_KEY` invalidates every client secret (rerun the command for each).
(review 2026-11-01, finding 25) A second run replaces the secret at once; the old one stops
working with no overlap. Rotation with an overlap comes with vault credentials (Phase 3, Q4).

### Storage

kn-identity's private schema `identity` (ROADMAP data rule: operational state, not tenant
business data). Its migrations run in `kn migrate` after core's, with history table
`_kn_migrations_identity` (spec 02 Q5, Q7), and pass `check_catalog`.

| Table | Kind | Columns |
|---|---|---|
| `identity.password_credential` | tenant | `id`, `tenant_id`, `user_id`, `password_hash text NOT NULL CHECK (password_hash <> '')` (read as `Secret<String>`), `failed_attempts integer NOT NULL DEFAULT 0`, `locked_until timestamptz`, `password_set_at timestamptz NOT NULL`, (review 2026-11-01, finding 17) `force_change boolean NOT NULL DEFAULT false` (set by `kn bootstrap`'s password; 09b enforces it), `created_at`, `updated_at`; `UNIQUE (tenant_id, user_id)`; `FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT` |
| `identity.claim_link` | tenant | `id`, `tenant_id`, `user_id`, `token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32)` (`Secret`), `login text NOT NULL`, `expires_at`, `created_by_tenant_id uuid`, `created_by_user_id uuid` (no FK, null for `kn bootstrap`), (spec 10 review 2026-11-01) `minted_by_platform_admin boolean NOT NULL` (true for a platform admin and for `kn bootstrap`), `redeemed_at`, `revoked_at`, `revoke_reason text`, `created_at`, `updated_at`; one open link per user: `UNIQUE (tenant_id, user_id) WHERE redeemed_at IS NULL AND revoked_at IS NULL`; same FK as above |
| `identity.client_secret` | platform | `id`, `client_id text NOT NULL UNIQUE`, (review 2026-11-01, finding 6) `secret_hash bytea NOT NULL CHECK (octet_length(secret_hash) = 32)` (the HMAC-SHA-256, read as `Secret<[u8; 32]>`), `created_at`, `updated_at` |
| `identity.grant`, `identity.grant_token` | tenant | (spec 09b review 2026-11-01, its X5 and findings 1, 10 and 20) As spec 09b's Storage defines them (`code_hash bytea UNIQUE`, read as `Secret`), created by 09a's migrations so that code reuse and userinfo work on grants from the start. 09a writes the grant and generation 0 at code redemption and direct login; 09b adds refresh generations and the revoke procedure |

NATS KV buckets (NATS ≥ 2.11, `allow_msg_ttl`, history 1, file storage, replicas 3 in
production; spike h decisions 1 and 5). They are declared next to spec 05's streams and created
by a `kn migrate` step; `serve` is not ready until they exist (spec 05 C15). Keys hold hashes,
never a raw id, code or token. (review 2026-11-01, finding 6) Each kind of state has its own
bucket, so a flood of anonymous authorization requests can fill only `KN_IDENTITY_PENDING`, never
the buckets that code redemption, revocation and sessions write to.

| Bucket | Key | Value | TTL | Bucket `max_age` |
|---|---|---|---|---|
| `KN_IDENTITY_PENDING` | `p.<sha256(request id)>` | the pending request (tenant, client, redirect URI, scope, state, nonce, PKCE challenge, `claims`, prompt, `max_age`, `acr_values`, browser binding, `authorize_url`) | `identity.authorize.pending-ttl-seconds` | 3600 s |
| `KN_IDENTITY_CODES` | `c.<sha256(code)>` | the code: request data, user snapshot (email, profile id and name, user type, display name), `auth_time`, public sid, state `issued` or `redeemed`, issued `jti`s. (spec 09b review 2026-11-01, its X5 and finding 1) No `jti`s: the hash of the session key it was issued from, and on redemption the `grantId` | 300 s while issued; on redemption, the client's longest token lifetime | 86400 s |
| `KN_IDENTITY_REVOKED` (removed) | — | (spec 09b review 2026-11-01, its X5) Removed before it is built: code reuse revokes the grant in Postgres, and 09b writes the edge's markers to `KN_REVOCATIONS` | — | — |
| `KN_IDENTITY_SESSIONS` | `u.<tenantId>.<userId>.<sha256(id)>` | the session (above) | `identity.session.max-age-seconds` | 2592000 s |

Each bucket's `max_age` is the largest TTL its settings allow, so it bounds every per-key TTL
and every marker. (review 2026-11-01, findings 6 and 7) Rules for every KV call:

- **Expiry is in the value.** NATS removes an expired key late (spike h saw a 2 s key read at
  3.5 s), so the TTL is cleanup only. Every value carries `expiresAt`, and every read refuses
  an entry past it, as if the key were missing.
- **Single use is a purge at the revision read**, never a plain delete, whose `DEL` marker
  would stay forever with history 1. A pending request is taken by publishing a purge
  (`KV-Operation: PURGE`, `Nats-Rollup: sub`) with `Nats-Expected-Last-Subject-Sequence` set to
  the revision read and a `Nats-TTL` on the marker; the bucket's `max_age` bounds it anyway.
- **Code redemption** is a compare-and-swap update to `redeemed` with a new TTL. The KV client
  libraries' `update` takes no TTL, so it is a raw JetStream publish to
  `$KV.KN_IDENTITY_CODES.c.<hash>` with the headers `Nats-Expected-Last-Subject-Sequence` (the
  revision read) and `Nats-TTL`. A wrong-sequence answer means another request won: the token
  request answers `invalid_grant` ((spec 09b review 2026-11-01, its finding 10) and revokes the
  grant with the code's `code_hash`: Token endpoint, Redemption).
- **Size.** Each bucket's `max_bytes` is the platform setting
  `identity.stream.<slug>.max-bytes` (`<slug>` = the bucket name in lower case with `-` for
  `_`, spec 05 Q33's pattern), applied by the migrate step that provisions the buckets and by
  spec 05's `streams sync`; discard policy `new` refuses a write to a full bucket, which answers
  `503`. Every write checks the value's size first: a pending request is at most
  `identity.authorize.max-request-bytes` plus its fixed fields.
- **Timeouts** (rule 8). Every KV call has a timeout of `identity.kv.timeout-ms`. A KV failure or
  timeout answers `503` (the "temporarily unavailable" page at authorize and sign-in,
  `temporarily_unavailable` at token, `503` at userinfo). It never signs anyone in, never issues
  a token, and never treats a revocation marker it could not read as absent. (spec 09b review
  2026-11-01, its X5) Userinfo's grant check is a Postgres read; a failure there answers `503`
  too.

These are the protocol's own ephemeral state, not a projection of a database change, so they
are written directly and not through the outbox (X8).

### Internal calls

Every call carries `KN_INTERNAL_TOKEN` (spec 04 Q6), compared in constant time by the callee
(spike g §4 item 7); per-caller credentials are Phase 4 (spec 06, X3). Every route below is
spec 06's or spec 04's and names kn-identity as a caller there. (review 2026-11-01, finding 22)
kn-identity serves no internal route in 09a; the draft's `GET /internal/jwks` is gone. (spec 10
review 2026-11-01, its X8) It is back: slice 10 reads the key set from it, and slice 09a's
build adds it (last row).

| From → to | Call | For | Timeout |
|---|---|---|---|
| kn-identity → core | `GET /internal/tenants`, `GET /internal/tenants/{id}` | the tenant registry: slug ↔ id and status (spec 06 finding 20); (spec 09b review 2026-11-01, its X17) `statusChangedAt` | `identity.core-call.timeout-ms` |
| kn-identity → core | `GET /internal/principals/{tenantId}/{userId}` | mint authorization (caller and target), the redeem check, (review 2026-11-01, finding 3) the user check before a session gets a code; (spec 09b review 2026-11-01) and at code redemption, with `statusChangedAt` (its X17) | same |
| kn-identity → core | `POST /internal/users/lookup` `{tenantId, login}` | sign-in, userinfo ((spec 09b review 2026-11-01, its X17) the answer's `statusChangedAt`) | same |
| kn-identity → core | `POST /internal/users/{userId}/logins` `{tenantId}`; core stamps the time | sign-in success | same |
| kn-identity → core | `GET /internal/settings/layers` (spec 04 C21) | its settings | the kn-settings client's |
| (spec 10 review 2026-11-01) kn-edge → kn-identity | `GET /internal/jwks` on the internal listener (`KN_IDENTITY_INTERNAL_PORT`), `KN_INTERNAL_TOKEN` compared in constant time; answers the public set of Keys, `Cache-Control: no-store` | the edge's key cache (spec 10 Keys) | the edge's |

(review 2026-11-01, finding 22) No service calls kn-identity's internal API in 09a: it has none
(Topology 5). (spec 10 review 2026-11-01) Superseded: the edge calls `GET /internal/jwks`. The
internal listener serves only `/internal/**`, and the public listener serves no `/internal/**`
route, so the edge's refusal to route `/internal/**` (Topology 5) is not the only guard.

The tenant registry mutates only in its `kn.config.tenants.>` handler (rule 3); a `reloaded`
delivery reloads it from `/internal/tenants`. Until the first load succeeds, kn-identity is not
ready. (review 2026-11-01, finding 22; Q16 as amended) A lookup that times out or fails answers
the `503` "Sign-in is temporarily unavailable" page (`503` JSON at direct login): a core outage
does not depend on the user, so it reveals nothing, and it tells a user with a correct password
to retry later rather than that the password is wrong. It is logged at WARN and counted
(`identity_core_call_failures_total`), counts no failed attempt and never signs anyone in. A
failed `/logins` call after a correct password does not fail the sign-in: it is logged at WARN
and counted.

### NATS use (spec 05 Q12)

- **Publishes:** (review 2026-11-01, findings 6 and 22) only to its four KV buckets
  (`$KV.KN_IDENTITY_PENDING.>`, `$KV.KN_IDENTITY_CODES.>`, `$KV.KN_IDENTITY_REVOKED.>`,
  `$KV.KN_IDENTITY_SESSIONS.>`) and the JetStream API for them. No other service publishes to
  or reads `$KV.KN_IDENTITY_*.>` or those buckets' JetStream API; spec 05 Q12's `$KV.>` grant
  to kn-core excludes them (X7). kn-identity's own migrate step provisions them (spec 05 C15:
  a module's streams are provisioned by its own migrate job; `kn migrate` runs it in the
  all-in-one binary). (spec 09b review 2026-11-01, its X5) Three buckets:
  `$KV.KN_IDENTITY_REVOKED.>` is gone.
- **Consumes:** the settings deliveries spec 04 C10 names; `kn.config.tenants.>` (its tenant
  registry, like the edge's); and `kn.inval.principal.>` on `KN_INVAL` (claim-link revocation; a
  durable work consumer, so one replica handles each event). A reconnect or a sequence gap
  re-runs a sweep that revokes every open link whose user's principal no longer matches (the
  review's rule needs no missed event to leave a link open). (review 2026-11-01, finding 16)
  The sweep also runs at start: `KN_INVAL` keeps events only 5 minutes.
- **Writes no core table and no outbox row** in 09a, and runs no relay (spec 05 Q4, X6).
  (spec 09b review 2026-11-01, its finding 4) 09b adds kn-identity's own outbox in schema
  `identity` and its own relay, built on spec 05's `kn-outbox` (spec 09b Q4, O2); it still
  writes no core table.
- (spec 09b build 2026-11-01, its X7) As built by 09b: kn-identity also publishes
  `$KV.KN_IDENTITY_TICKETS.>` (its fourth bucket) and, through its relay, `$KV.KN_REVOCATIONS.j.>`,
  the one subject family outside its own buckets in its NATS permissions; it also consumes
  `kn.config.tenants.>` with the durable work consumer `kn-identity-tenant-sweep` (the
  registry's broadcast consumer is unchanged).

### Settings (spec 04 definitions, owner `module:kn-identity`, in kn-protocol's identity package)

(review 2026-11-01, finding 20) A key whose only scope is P has exposure `platform`: only
platform admins read it. A key with a T or N scope has exposure `admin`. A tenant value needs
`writePermission` `MANAGE_USERS`, today's
permission for the password policy (`kelta-worker/src/main/java/io/kelta/worker/controller/PasswordPolicyController.java:26`);
platform and tier values need a platform admin (spec 04). (review 2026-11-01, finding 10) The
password and lockout bounds are chosen so that no allowed value fails ASVS 5.0 L2 (Q15).

| Key | Type, bounds | Default | Scopes | Read by |
|---|---|---|---|---|
| `identity.clients` | array of client objects (above) | today's 2 system clients | P, protected | authorize, token, direct login |
| `identity.cors.allowed-origins` | array of origins | `["http://localhost:5173"]` (spec 04 A.2) | P | discovery, JWKS, token, userinfo; (spec 11 review 2026-11-01, its X3, X16 and X20) 09b's revocation and password change, and the claim-link mint. The token and revocation endpoints also require a cookie client's `Origin` to be listed or the issuer's own (spec 09b) |
| `identity.direct-login.enabled` | boolean | `false` | P, protected (spec 04 Q20) | direct login |
| `identity.direct-login.client-id` | string, a `clientId` of `identity.clients` | the SPA client's id | P | direct login |
| `identity.authorize.pending-ttl-seconds` | integer 60–3600 (review 2026-11-01, finding 7) | 1800 (today's anonymous session timeout, `AY:50`) | P | pending requests |
| `identity.authorize.max-request-bytes` | (P2.13) integer 2048–4096 | 4096 | P | authorization requests (step 0) |
| `identity.authorize.max-parameter-bytes` | (review 2026-11-01, finding 6) integer 128–2048 | 512 | P | authorization requests (step 2) |
| `identity.stream.<slug>.max-bytes` | (review 2026-11-01, finding 6) integer 1048576–4294967296, one per KV bucket ((spec 09b review 2026-11-01) no `kn-identity-revoked`) | 67108864 (64 MiB); `kn-identity-sessions` 268435456 (256 MiB) | P | the bucket's `max_bytes` (Storage) |
| `identity.kv.timeout-ms` | (review 2026-11-01, finding 7) integer 50–10000 | 1000 | P | every KV call (rule 8) |
| `identity.session.cookie-name` | string `^[A-Za-z0-9_]{1,40}$` | `kelta_auth_session` | P | sessions (spec 04 A.2, X4, Q18) |
| `identity.session.cookie-same-site` | (review 2026-11-01, finding 13) enum `Lax`, `Strict`; `None` joins with SAML (Phase 5) | `Lax` | P | sessions (X4) |
| `identity.session.max-age-seconds` | integer 300–2592000 | 28800 | P T N | sessions (X4); (spec 09b review 2026-11-01, its finding 19) a tenant value may only shorten it (below) |
| `identity.password.lockout-threshold` | (review 2026-11-01, finding 10) integer 3–10 | 5 | P T N | lockout (X4) |
| `identity.password.lockout-duration-seconds` | (review 2026-11-01, finding 10) integer 600–86400; with the threshold's bounds, at most 60 failed attempts per hour per account | 1800 | P T N | lockout (X4) |
| `identity.password.min-length` | (review 2026-11-01, finding 10) integer 12–64 | 15 (NIST SP 800-63B-4 for a single-factor password, ASVS 5.0's recommendation) | P T N | new passwords (X4) |
| `identity.password.max-length` | (review 2026-11-01, finding 10) integer 64–128 | 128 | P T N | new passwords (X4) |
| `identity.password.dictionary-check` | boolean (the list is a data file, finding 22) | `true` | P T N | new passwords (X4) |
| `identity.password.personal-data-check` | boolean | `true` | P T N | new passwords (X4) |
| `identity.password.argon2` | object `{memoryKib ≥ 19456, iterations ≥ 2, parallelism 1–8}` | `{19456, 2, 1}` (OWASP floor) | P | hashing (Q7) |
| `identity.password.hash-queue` | (review 2026-11-01, finding 6) integer 1–1024 | 64 | P | the hashing pool's queue |
| `identity.sign-in.min-failure-ms` | (review 2026-11-01, finding 8) integer 100–5000 | 400 | P | every failed sign-in and direct login |
| `identity.claim-link.ttl-seconds` | integer 300–604800 | 86400 | P N | claim links |
| `identity.bootstrap.claim-link-ttl-minutes` | (review 2026-11-01, finding 2) integer 5–1440 | 60 | P | the link `kn bootstrap` mints |
| `identity.core-call.timeout-ms` | integer 100–30000 | 2000 | P | internal calls (rule 8) |

(review 2026-11-01) Removed from the draft: `identity.session.cookie-secure` (finding 13:
`Secure` follows the issuer base's scheme) and `identity.password.common-passwords` (finding
22: a data file).

(spec 09b review 2026-11-01, its finding 19) **A tenant can only shorten a lifetime.** A
validator hook refuses a tenant value of `identity.session.max-age-seconds` above the value the
tenant would get without it (the platform value, or its tier's), whoever writes it, a grant
holder included. The reader takes the smaller of the two, so a platform value lowered later
wins over an older, longer tenant value. Spec 09b applies the same rule to its idle and
refresh limits.

### Bootstrap config (spec 01's `kn-config` schema; Appendix A of spec 04)

| Variable | Read by | Required | Rule |
|---|---|---|---|
| `KELTA_AUTH_ISSUER_URI` | kn-identity `serve`, `kn bootstrap` | yes | the issuer base: absolute; `https`, or `http` only on a loopback host (`localhost`, `*.localhost`, `127.0.0.0/8`, `[::1]`); no userinfo, query, fragment or trailing slash; a path is allowed (spike e decision 19) |
| `JWK_SET` | kn-identity `serve` | yes | Keys above. Secret. |
| `KN_IDENTITY_HASH_KEY` | kn-identity `serve`, `kn identity-client-secret` | yes | (review 2026-11-01, finding 6) the key of the client-secret HMAC: at least 32 bytes, base64url. Secret. Moves to a vault credential in Phase 3 with `JWK_SET` (Q4). |
| `KN_CORE_URL` | kn-identity `serve` | yes in split; wired by `main()` in the all-in-one binary | core's internal address (spec 04 Q6) |
| `KN_INTERNAL_TOKEN` | kn-identity `serve` | yes (spec 04 Q6) | the shared internal secret. Secret. |
| `KN_ASSERTION_PUBLIC_KEYS` | kn-identity `serve` | yes (spec 06 Caller identity contract) | the edge's public keys, a list for rotation |
| `KN_IDENTITY_INTERNAL_PORT` | kn-identity `serve` | yes in split; the all-in-one binary wires the internal router in `main()` (spec 01 Q10) | (spec 10 review 2026-11-01, its X8) the internal listener's port; `GET /internal/jwks` only. Must differ from the public port |
| `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` | kn-identity `serve` | no, default `false` | `true` or `false` |
| `KN_BOOTSTRAP_TENANT_SLUG`, `KN_BOOTSTRAP_TENANT_NAME`, `KN_BOOTSTRAP_ADMIN_EMAIL` | `kn bootstrap` | yes | slug grammar of spec 06; a valid email |
| `KELTA_BOOTSTRAP_ADMIN_PASSWORD` | `kn bootstrap` | no | Secret. Read once. |

### Secrets (rule 5; review 2026-11-01, finding 18)

Each of these is a `Secret<T>` (no `Serialize`, no `Debug` of the value) from the moment it is
parsed to its last use, and appears in no log line, trace attribute, metric label or error:

- **Stored:** password hashes, claim-token hashes, client-secret hashes, the `JWK_SET` private
  key's DER, `KN_IDENTITY_HASH_KEY`, `KN_INTERNAL_TOKEN`, `KELTA_BOOTSTRAP_ADMIN_PASSWORD`.
  (spec 09b review 2026-11-01) Also the code hash `identity.grant.code_hash`. Spec 09b X19
  extends this list with 09b's values and routes when 09b is built.
- **In transit:** the submitted password (sign-in, claim, direct login); the session cookie's
  value and the anonymous id; the `auth_request` id; the authorization code; the
  `code_verifier`; a client secret in a request; the claim token (in the mint's `url`, the claim
  form's field and its post); the issued access and ID tokens; `id_token_hint`.
- (spec 09b build 2026-11-01, its X19) **09b adds:** stored, the refresh-token hash
  `identity.grant_token.refresh_hash`; in transit, the presented refresh token (parameter or
  cookie), `/oauth2/revoke`'s `token`, `currentPassword`, `newPassword`, `confirmPassword` and the
  change ticket. The bodies and query strings of `I/oauth2/revoke`, `I/connect/logout`,
  `I/change-password` and `I/auth/password/change` are never logged or traced.

The bodies of `POST I/login`, `I/claim`, `I/oauth2/token` and `I/auth/direct-login` are never
logged or traced, and no span records a query string or cookie of a kn-identity route. The
mint response reveals the token through one explicit call (`Secret::expose` in the response
writer), which is the only place it is exposed.

### Security headers on kn-identity's HTML pages

(review 2026-11-01, finding 5) `Content-Security-Policy: default-src 'none'; style-src 'self'
'sha256-…'; script-src 'sha256-…'` (only the claim page has a script); `base-uri 'none'`;
`frame-ancestors 'none'`; and `form-action` per page:

- **Sign-in page:** `form-action 'self' <origin of the pending request's redirect_uri>`,
  computed on each render. Chromium applies `form-action` to every redirect of a navigation
  that a form submission started, and a successful sign-in post ends in a redirect to the
  client's origin (so does the R9 restart when a session exists). `'self'` alone would block
  sign-in in Chrome.
- **Claim page:** `form-action 'self'`: its post answers a page and never redirects.
- **Error pages:** `form-action 'none'`: they have no form.

Also `X-Content-Type-Options: nosniff`; `Referrer-Policy: no-referrer`; `Cache-Control:
no-store`. (review 2026-11-01, finding 10) `Strict-Transport-Security` is the edge's: slice 10
sends it on every `https` response, kn-identity's included.

### What other slices get from this one

- **Slice 09b (sessions, refresh, password change):**
  - The session cookie (review 2026-11-01: one `__Host-` cookie per tenant with `Path=/`,
    `SameSite=Lax`, Q18), the `KN_IDENTITY_SESSIONS` key layout, its value with `userType` and
    `expiresAt`, and the public `sid`. 09b adds
    `identity.session.idle-timeout-seconds` with a throttled touch (spike h decision 3), sign-out
    and end-session, per-user listing (spike h decision 4), and the ending of a user's sessions
    on `kn.inval.principal.<userId>` when the user left `ACTIVE`. (review 2026-11-01, finding 3)
    09a already refuses a code to a session whose user is no longer `ACTIVE` or changed type (the
    user check); 09b's sweep removes those sessions sooner, and every 09b path that issues a
    token from a session (refresh) runs the same user check.
  - Refresh rotation with family revocation (spike e decision 11), `refresh_token` in discovery,
    `/oauth2/revoke`. The `j.<jti>` markers (review 2026-11-01: bucket `KN_IDENTITY_REVOKED`) and
    code-reuse revocation are local to kn-identity in
    09a; 09b connects them to the edge's revocation view (spike h decision 6) and decides
    kn-identity's outbox (its own schema and relay, through `kn-outbox`; spec 05 Q4 is closed
    for 09a only). (review 2026-11-01, finding 7) 09b's KV state follows Storage's KV rules:
    `expiresAt` in every value, purge for single use, a bounded TTL and bucket `max_age`, a
    timeout on every call, and `503` on failure.
    (spec 09b review 2026-11-01, its X5, X6 and finding 4) As decided there: no
    `KN_IDENTITY_REVOKED`; 09a records grants and generation 0 in `identity.grant` and
    `identity.grant_token`, and code reuse revokes the grant; 09b adds refresh families, the
    revoke procedure, the `KN_REVOCATIONS` markers, and kn-identity's own outbox and relay on
    `kn-outbox`. 09a's code redemption already takes the user lock and re-reads the session
    (Token endpoint), and its user check, redemption and userinfo apply the `statusChangedAt`
    rule. The clients already carry 09b's fields (Clients).
  - **From spec 06's review (its finding 23; spec 06 "What other slices get → 09b"):** refuse refresh for
    a tenant that is not routable, and end every session of a tenant when it leaves `ACTIVE`.
    09a's tenant registry (`/internal/tenants` plus `kn.config.tenants.>`) already knows each
    tenant's status: 09b adds the session sweep to its handler. 09a's token, userinfo and
    sign-in paths already refuse a tenant that is not routable (Topology 3).
  - Password change and forced change: the same password rules and argon2 settings, the
    equal-work check, the equal-timing rule and the rehash guard (review 2026-11-01, findings 8
    and 12). A changed password ends the user's other sessions and refresh tokens.
    (review 2026-11-01, finding 17) **Rule:** 09a's `password_credential.force_change` is set for
    every password `kn bootstrap` stores, and 09b makes such a user change it at the first
    sign-in (today's rule, `AY:137-141`).
  - Direct login keeps no refresh token unless 09b decides otherwise.
  - (review 2026-11-01, finding 1) Refresh tokens are not bearer tokens either: they must never
    pass bearer verification (`typ: at+jwt`).
- **Slice 10 (edge):**
  - Route every path under the issuer base to kn-identity: strip the base's path, resolve
    `/{slug}` like any tenant URL (`404` when unknown or not routable), strip client identity
    headers, sign spec 06's assertion with `aud` `kn-identity`, never route `/internal/**`.
  - Every kn-identity route is public (`tid`-only assertion) except `POST I/claim-links`, which
    needs an authenticated caller (`sub`, `amr`). These are route-registry data that kn-identity
    declares, not a hand-kept list (rule 7).
  - (review 2026-11-01, finding 22) The issuer base's first path segment (when the base has a
    path) is an edge segment in the route registry, so spec 06 C6 refuses it as a slug.
    (spec 10 review 2026-11-01, its finding 20) Corrected: core does not read the issuer base
    yet (spec 10 Q7), so until it does an operator adds that segment to
    `tenancy.reserved-slugs` (Topology 2).
  - (review 2026-11-01, finding 21) Route RFC 8414's path-inserted metadata URL,
    `{origin}/.well-known/oauth-authorization-server{base path}/{slug}`, to kn-identity's
    `/{slug}/.well-known/oauth-authorization-server`, after resolving the slug like any other
    kn-identity request.
  - Verify kn-identity's access tokens with its public key set, read how slice 10 decides
    (review 2026-11-01, finding 22: 09a has no `GET /internal/jwks`). Spec 10's draft (kn-dev#41,
    its X8) chooses `GET /internal/jwks` on an internal listener; if its review keeps that, the
    route, its contract in kn-protocol and the second listener (X12) are slice 10's work in
    kn-identity, behind kn-identity's CODEOWNERS. (spec 10 review 2026-11-01) Its review kept
    it and moved the work here: slice 09a's build adds the route, its contract
    (`kn-protocol/openapi/identity/internal.yaml`) and the listener on
    `KN_IDENTITY_INTERNAL_PORT` (§8). The edge also requires the access token's `aud` to contain
    `I/api` (C34) and its `exp` − `iat` to be at most 86400 s. (review 2026-11-01,
    finding 1) Bearer verification as 09a defines it: header `typ` = `at+jwt`, `alg` = `RS256`,
    a known `kid`, no `crit`; so an ID token, `alg: none` and `HS*` are refused. Then
    `iss` must equal `{issuer base}/{slug}` of the request's tenant, and `tenant_id` the
    request's tenant; `sub` is the user id; `auth_method` `internal` becomes the assertion's
    `amr` `oidc`. Slice 10's tests include "an ID token is refused by the API".
  - (review 2026-11-01, finding 10) Send `Strict-Transport-Security` on every `https` response,
    kn-identity's pages included: the edge owns HSTS.
  - (review 2026-11-01, Q18) When the issuer base shares the app origin (dev and all-in-one
    installs, finding 23), the identity cookies (`__Host-<cookie-name>-*` and
    `<cookie-name>-*`) reach every path of that origin: strip them from every request forwarded
    to a service other than kn-identity.
  - (review 2026-11-01, finding 11) Replace the test stack's test edge: the 09a suites then run
    through the real edge unchanged. (slice p1/10 wiring, 2026-11-01) Done.
  - The per-IP sign-in limit (`identity.rate-limit.login-page-per-minute`) is opt-in, with the
    edge's limiter (spec p2/18): unset, nothing limits sign-in pages.
- **Slice 06 / kn-core:** (review 2026-11-01, finding 3) the lookup answer adds `profileName`,
  and the principal answer adds `displayName` and `profileName` (X1). Nothing else: kn-identity
  uses spec 06's internal routes as they are, and core never calls kn-identity. (review
  2026-11-01, findings 9 and 17) `kn bootstrap`'s logic calls `provision_tenant` and
  `grant_platform_admin` as library functions under spec 06 C10's advisory lock (X2).
  (spec 09b review 2026-11-01, its X17) The principal, lookup and tenant answers add
  `statusChangedAt`, which a database trigger stamps whenever `status` changes; 09a's user
  check, code redemption and userinfo read it. Spec 06's build PR applies it.
- **Slice 11 (shell):** the SPA discovers `{issuer base}/{slug}` and uses
  `/{slug}/auth/callback`; no authenticated call during bootstrap (agent guide pitfall).
  (spec 11 review 2026-11-01) Its users page mints sign-in links on `POST I/claim-links`
  (CORS above); its token calls send `credentials: 'include'` for the refresh cookie (spec
  09b); its dev and gate setup steps write their origins (Clients).
- **kn-acceptance:** `claimUser()` (the p1-06 drafts' fixture) is `POST I/claim-links` then
  `POST I/claim` (`acceptance-drafts/p1-09a/support.ts`). (review 2026-11-01, finding 11) Until
  slice 10 lands, the 09a suites run on the test stack (§6). (slice p1/10 wiring, 2026-11-01)
  Slice 10 has landed: they run through the real edge.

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
| R20 | The session cookie is `kelta_auth_session`, `HttpOnly`, `Secure` with `SameSite=None` on https; sign-in starts a new session id. (review 2026-11-01, findings 10 and 13) Kept: `HttpOnly`, `Secure` on https, a new session id at sign-in. Changed: the name and `SameSite` (C30). | `AY:110-123`; Spring session-fixation default |
| R21 | Direct login: `POST /auth/direct-login` JSON `{username, password}`; off → `404`; a missing field → `400` `{"error":"username and password are required"}`; bad credentials → `401` `{"error":"invalid_credentials","error_description":"Authentication failed"}`; success → `200` `{access_token, id_token, token_type "Bearer", expires_in}`, `sub` = the user id, today's access claims with `auth_method` `internal`. | `A/controller/DirectLoginController.java:81-117`, `:138-155`, `:195-201`; `HAR/AuthFlowScenarioTest#directLoginReturnsAccessToken`; kn-acceptance `api/tests/endpoints/auth-pages.spec.ts` |
| R22 | Direct login is off by default. | `AY:135-136` |
| R23 | First boot gives the platform admin a way in that the operator controls: a chosen password from `KELTA_BOOTSTRAP_ADMIN_PASSWORD`, or a one-time secret shown once. The value is never logged; the boot output names the account. (review 2026-11-01, finding 2) In 09a the one-time secret is a claim link written once to an operator-named `0600` file, never to the output (C18, P3). | `A/config/BaselineAdminPasswordInitializer.java:65-119`; `HAR/BaselineAdminPasswordScenarioTest#bootLogNamesTheAccountButNotTheValue` |
| R24 | Discovery, JWKS, token and userinfo answer CORS for the configured origins. (spec 11 review 2026-11-01) Kept; the claim-link mint and 09b's revocation and password change join them, and the token and revocation endpoints add credentials for a listed origin (09b Refresh cookie). | `AY:105-107` |
| R25 | An unauthenticated authorization request shows the sign-in form; after sign-in it continues to the code redirect. | `A/config/AuthorizationServerConfig.java:117-121`, `:192-237` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Issuer per tenant**: `iss` = `{KELTA_AUTH_ISSUER_URI}/{slug}`; every kn-identity URL is under it. Today one pinned issuer, or the request's host (`A/config/AuthorizationServerConfig.java:369-381`). | yes: relying parties discover `{issuer base}/{slug}` (P1) | The tenant is explicit in every OIDC URL and token; the edge resolves it like any tenant URL, and kn-identity checks it like every service checks `tid` (spec 06 Caller identity contract) |
| C2 | The tenant comes only from the edge's assertion. A tenant-callback redirect URI must name the issuer's slug. Today the callback slug sets the tenant, and a different slug switches the session's tenant (`A/config/TenantContextFilter.java:203-213`). | yes: a callback of another tenant answers `400` | One tenant source; no tenant switching inside a session |
| C3 | `sub` is the user's UUID in every token. Today the code flow's `sub` is the email (`A/model/KeltaUserDetails.java:136-138`) and direct login's is the id. | yes (P2) | OIDC requires a stable, never-reassigned `sub`; spec 06 "What other slices get" |
| C4 | A signing key is required at start: no random per-boot key; at least 2,048 bits; one private key; extra public-only keys for rotation; `kid` thumbprint fallback; (review 2026-11-01, finding 25) a key with `use` other than `sig` or `alg` other than `RS256` refuses to start. Today an unset `JWK_SET` makes a new key per boot (`:392`, `:471-485`), so every restart invalidates every token. | Operators: yes | Spike e decision 14; a silent per-boot key is a footgun |
| C5 | The sign-in form binds to an opaque single-use `auth_request` id and the browser's cookie hash; there is no `_csrf` field. `authorize_url` is kept only to restart an expired form. (review 2026-11-01, finding 14) A post whose binding no longer matches because another tab signed in restarts instead of failing. Today the session holds the saved request and a CSRF token. | Markup: `_csrf` gone, `auth_request` added, `#submit` added | A forged post cannot choose the client, scope or redirect URI, and cannot sign a victim into another account (spike e decision 16) |
| C6 | A successful check of a bcrypt hash rewrites it as `{argon2}` argon2id with the `identity.password.argon2` parameters. | no | Spike g §4; Kelta Next writes argon2id only |
| C7 | Equal work: every attempt runs one argon2id and one bcrypt computation; a locked account and a user with no credential are checked too. (review 2026-11-01, finding 8) Equal timing: every attempt reads a credential row, and every failure answers no earlier than `identity.sign-in.min-failure-ms` plus jitter. Today a missing or locked user skips the hash (`A/service/KeltaUserDetailsService.java`, Spring pre-authentication checks). | Timing only | The review, decision 3; spec 06 P2 ("same body and timing") |
| C8 | Lockout and password rules are settings (`identity.password.*`), not a per-tenant table with built-in defaults (`A/service/PasswordPolicyService.java:82-99`). (review 2026-11-01, finding 10) Their bounds keep every allowed value within ASVS 5.0 L2: lockout at most 10 attempts per at least 600 s. | Operators: yes | Rule 1; spec 04 B.4 names these keys |
| C9 | Discovery advertises only what 09a serves. Today it also lists `client_credentials`, device code, token exchange, introspection, revocation and end-session. | yes | Advertise only what works; 09b adds refresh and revocation ((spec 09b review 2026-11-01, its X9) and end-session) |
| C10 | An authorization request without `openid` answers `invalid_scope`; `request` and `request_uri` answer `*_not_supported`; a repeated parameter answers `invalid_request`; the authorization response carries `iss`; `acr` `password` is advertised. Today plain OAuth requests pass, and there is no `iss` or `acr`. | yes | Spike e decisions 2, 3, 5, 6, 9; Phase 1 has only OIDC clients |
| C11 | `login_hint`, `prompt`, `max_age`, `id_token_hint`, `ui_locales`, `claims_locales`, `display` and the `claims` parameter are honored (OIDF basic plan). | yes | Spike e §2 |
| C12 | The code-flow ID token carries no scope claims (userinfo serves them; claim decisions, Craig 2026-11-01); a client's `idTokenClaims` adds claims. The SPA client lists today's 7, so its ID token is unchanged. Today every ID token carries the 7. (review 2026-11-01, finding 21) The CLI's ID token loses them; the CLI reads only `access_token` from the token answer (`kelta-web/packages/cli/src/auth/loginFlow.ts:105-116`), so nothing it does changes. | Only to clients other than the SPA: the CLI's ID token | Spike e decision 8; OIDF `EnsureIdTokenDoesNotContainNonRequestedClaims` |
| C13 | A reused code revokes the tokens issued from it: userinfo refuses them (`j.<jti>` markers). The edge's view of it is 09b's. (spec 09b review 2026-11-01, its X5 and finding 10) A reused code revokes its grant in Postgres (no markers in 09a), and userinfo reads the grant. Two concurrent redemptions of one code both end. | yes | OAuth 2.0 Security BCP; OIDF `oidcc-codereuse-30seconds` |
| C14 | Userinfo answers `401` for a user who is no longer `ACTIVE` or whose email changed, and returns current values. Today it returns the ID token's claims. (review 2026-11-01, finding 21) The claims change too: today the ID token's 7 Kelta claims, now `sub` plus the scope's standard claims (`email`, `name`, `preferred_username`). | yes: status and claims | A deactivated user's token stops at userinfo |
| C15 | Clients are data: the platform setting `identity.clients`. Today two Java registrars with ids, URIs and lifetimes in code (`A/config/ConnectedAppRegistrar.java:56-175`). | Operators: yes | Rule 1 |
| C16 | A confidential client's secret is (review 2026-11-01, finding 6) an HMAC-SHA-256 under `KN_IDENTITY_HASH_KEY` in `identity.client_secret`, set by `kn identity-client-secret --out`. | Operators: yes | Rule 5; the OIDF plans need confidential clients (Q2); a fast keyed hash for a high-entropy secret (Clients) |
| C17 | Direct login needs the setting **and** `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true`; its path is under the tenant issuer and the tenant comes from it; `iss` is the tenant issuer (today `null` when `KELTA_AUTH_ISSUER_URI` is unset, `A/controller/DirectLoginController.java:137`); `aud`, lifetimes and ID-token claims come from the configured client (today hardcoded 8 h, `aud` literal, `:59-60`, `:141-175`); no refresh token (today a self-signed JWT nothing accepts, `:181-191`); `user_type` is now in the access token; every success is a `security` log line. | yes: path, response without `refresh_token`, `iss`, lifetimes | Spec 04 Q20; reference bugs |
| C18 | Bootstrap is the `kn bootstrap` command: it provisions the first tenant and admin, grants the first platform admin (also the break-glass path), and gives first access by `KELTA_BOOTSTRAP_ADMIN_PASSWORD` or (review 2026-11-01, findings 2 and 17) a claim link written only to the `0600` file named by `--claim-link-out`, with a short TTL of its own; `--reset-admin-credential` recovers an admin who lost its credential, and a bootstrap password must be changed at first sign-in (09b enforces it). Today a migration seeds a fixed admin with a public hash and a startup runner swaps it, printing a generated password into the log (`A/config/BaselineAdminPasswordInitializer.java:39-44`, `:65-119`). | Operators: yes | No seeded account, no system tenant (spec 02 C12); nothing secret in logs (P3) |
| C19 | Claim links: minted on `POST I/claim-links` by kn-identity, which authorizes the caller from core's principals; redeemed on `I/claim`. | yes (new routes) | Spec 06 P2, C9; the review, decisions 1 and 2 |
| C20 | Sessions and protocol state live in NATS KV; there is no Redis. 09a creates and reads sessions only. | no | Spike h |
| C21 | kn-identity reads tenants and users only through spec 06's internal API, never core tables. Today kelta-auth reads `platform_user`, `profile`, `user_credential` and `tenant` with SQL (`A/service/KeltaUserDetailsService.java:51-71`, `A/config/TenantContextFilter.java:185-200`). | no | Spec 04 C21, spec 05 Q4, spec 06 |
| C22 | kn-identity trusts no identity header. It reads the tenant from the edge's verified assertion and refuses a request without one. | no | The review, decision 4 |
| C23 | Login recording goes through `POST /internal/users/{userId}/logins` `{tenantId}`; core stamps the time. | no | The review, decision 5; spec 06 finding 18 |
| C24 | The ID token's `sid` is a public session id, never the cookie value. | yes (value) | A token must not carry a session secret |
| C25 | kn-identity's HTML pages send a strict CSP, `frame-ancestors 'none'`, `no-store` and `no-referrer`. (review 2026-11-01, finding 5) `base-uri 'none'`; the sign-in page's `form-action` names its own origin and the pending request's redirect origin, so the post-sign-in redirect works in Chromium. HSTS is the edge's (finding 10). | yes (headers) | ASVS 5.0 V3 (review 2026-11-01, finding 10); clickjacking on the sign-in form |
| C26 | The sign-in page text comes from a seeded template (data) rendered at runtime; its defaults are today's markup and text. | no | Rule 1; per-tenant theming later (Q10) |
| C27 | `GET I/login` with no pending request answers the "Sign-in error" page (`400`). Today `/login?tenant=…` shows a form whose success lands on kelta-auth's own root. | yes | A sign-in with no client has nowhere to go |
| C28 | (review 2026-11-01, finding 1) The access token's header carries `typ: at+jwt` (RFC 9068 §2.1), and every bearer verifier requires it with `RS256` and a known `kid`: an ID token, `alg: none` and `HS*` are refused as bearer tokens. Today no token has a `typ`, and the gateway accepts an ID token as a bearer token (`G/auth/DynamicReactiveJwtDecoder.java:155-171`). | yes: the access token's header | Both tokens share key, `iss` and `aud` ((spec 10 review 2026-11-01) `aud` no longer, C34); an ID token travels less carefully (the SPA keeps it, end-session receives it in a query) |
| C29 | (review 2026-11-01, finding 21) The metadata document is also served at RFC 8414's path-inserted URL, `{origin}/.well-known/oauth-authorization-server{issuer path}`. Today only the appended form exists (one issuer with no path, where both are the same URL). | yes: a new URL | With a path in the issuer, OAuth-only clients request the inserted form |
| C30 | (review 2026-11-01, findings 10 and 13; Q18) The session cookie is `__Host-<cookie-name>-<tenant id>` with `Path=/` (one per tenant), `SameSite=Lax` by default, and `Secure` from the issuer base's scheme; `identity.session.cookie-secure` is gone. Today one `kelta_auth_session` cookie with `SameSite=None` (`AY:110-123`), which only SAML's cross-site POST needs. | yes: cookie name and attributes | ASVS 5.0 cookie rules (`__Host-`); `Lax` adds a CSRF defense next to C5's binding |
| C31 | (review 2026-11-01, finding 21) `identity.session.max-age-seconds` is an absolute lifetime. Today's 8 h `authenticated-timeout` is an idle timeout (`AY:108-110`); 09b adds the idle timeout. | yes: a session ends 8 h after sign-in even when in use | 09a creates and reads sessions only (Q13) |
| C32 | (review 2026-11-01, findings 10 and 22) New-password rules: minimum length 15 (today 8), maximum 128; the dictionary check matches the whole value against a bundled list of at least 10,000 common passwords (today: a password containing any of 105 listed words is refused). | yes: users choosing a password | ASVS 5.0 L2; NIST SP 800-63B-4; passphrases are no longer blocked |
| C33 | (review 2026-11-01, findings 6, 7 and 22) A sign-in that cannot be checked (core or KV unreachable, a full bucket, a full hashing queue) answers `503` "Sign-in is temporarily unavailable" and counts nothing. Today a lookup failure fails like a wrong password. | yes | Fail closed without telling a user with a right password that it is wrong |
| C34 | (spec 10 review 2026-11-01, its finding 12 and X14) The access token's `aud` is the resource it is for: `I/api` (the tenant API's resource identifier) for a client with `apiAccess`, else `I/userinfo`; it carries a `client_id` claim (RFC 9068 §2.2, §3). Today `aud` is `[client_id]` and there is no `client_id` claim. The edge requires `I/api` (spec 10 check 6a). | yes: the access token's `aud` and `client_id` claims | RFC 9068; API access becomes client data (`apiAccess`), and an ID token (`aud` the client) fails the audience check as well as the header check |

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

(review 2026-11-01) P1, P2 and P3 are accepted, P3 as amended by finding 2. Q1–Q17 are
accepted as recommended, Q2, Q3, Q6, Q7, Q9, Q12, Q13, Q15, Q16 and Q17 as amended by the
findings named in them. Q18 and X14 are added. All 25 findings are accepted with the reviewer's
fixes, with the choices recorded where each is applied.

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
  (review 2026-11-01, finding 2: accepted as amended) "A terminal" does not mean "not logged":
  `docker compose run` and `kubectl run -it` allocate a TTY and the runtime still captures it,
  and a log shipper forwards it. **As amended:** `kn bootstrap` writes the claim link only to a
  new file with mode `0600`, named by `--claim-link-out <path>`; an existing file is refused.
  Without the flag it mints nothing and says how to get a link. It never writes the link to
  stdout or stderr, interactive or not. The bootstrap link expires after
  `identity.bootstrap.claim-link-ttl-minutes` (seeded 60, at most 1440), not the 24 h of other
  links; rerunning `kn bootstrap --claim-link-out` mints a fresh one while the admin has no
  credential. Unattended installs still set the password variable.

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
  (review 2026-11-01, finding 11) The job runs on the test stack (§6): the all-in-one `kn`
  image behind the test edge, on Postgres and NATS 2.11, with the suite image pinned by digest
  and the runner by commit (spike e ran `latest`). The suite's clients are in
  `identity.clients`, their secrets from `kn identity-client-secret --out`. The 4 modules that
  end in REVIEW are checked by kn-acceptance cases that assert those pages: R4 (an unknown
  client or redirect URI), C10 and C11 (§6).
- **Q3. Stores.** *Recommendation:* pending requests, codes and revocation markers in
  `KN_IDENTITY_FLOW`, sessions in `KN_IDENTITY_SESSIONS`, both with per-key TTL (NATS 2.11, as
  the dev stack pins). Single use is a delete or update at the expected revision. Spike h
  decision 8's alternative, a signed stateless state, cannot be made single use. Postgres holds
  only what must outlive a NATS outage: credentials, claim links, client secrets.
  (review 2026-11-01, findings 6 and 7: amended) Four buckets, one per kind of state
  (`KN_IDENTITY_PENDING`, `KN_IDENTITY_CODES`, `KN_IDENTITY_REVOKED`, `KN_IDENTITY_SESSIONS`),
  each with `max_bytes` (a setting) and `max_age` (its largest TTL). KV expiry is never trusted
  for security: every value carries `expiresAt` and every read checks it. Single use is a purge
  at the revision read, never a plain delete; the code's update is a raw publish with
  `Nats-Expected-Last-Subject-Sequence` and `Nats-TTL`. Every call has a timeout, and a failure
  answers `503` (Storage).
  (spec 09b review 2026-11-01, its X5) Three buckets: revocation is a column of `identity.grant`
  in Postgres, which must outlive a NATS outage anyway.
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
  a bcrypt hash. (review 2026-11-01, finding 8: amended) Equal work does not give equal time, so
  every failure also waits until `identity.sign-in.min-failure-ms` plus jitter (Passwords).
- **Q7. Hashing parameters and the common-password list.** *Recommendation:* both are platform
  settings. `identity.password.argon2`'s schema minimum is the OWASP floor, so an operator can
  raise the cost but never lower it below the floor. The list is today's file, extendable
  without a deploy. (review 2026-11-01, finding 22: amended) The list is a data file in
  kn-identity's package, not a setting: a real breached-password list does not fit spec 04's
  64 KiB setting cap. A setting only turns the check on or off. A change of
  `identity.password.argon2` rebuilds the dummy hashes in the settings `ConfigChanged` handler.
- **Q8. Direct-login guard (spec 04 Q20).** *Recommendation:* two keys. The protected platform
  setting can be flipped at runtime by a platform admin; the bootstrap value
  `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` must also be set in the deployment, which a
  production manifest never carries. Off answers a plain `404`. Startup warns, and every change
  and success is a `security` line. Phase 2's config-health rule flags the setting when true.
- **Q9. `kn bootstrap` instead of serve-time bootstrap.** *Recommendation:* a one-shot command
  of the all-in-one binary, because it writes core's tables (provisioning, grant) and
  kn-identity's (credential or claim link) in one `PlatformTx`, and only `kn` links both. It
  never runs implicitly in `serve`: a serving process has no business creating platform admins.
  (review 2026-11-01, findings 9 and 17: amended) The core steps run in a `PlatformTx` under spec
  06 C10's advisory lock, then the credential or link in a `TenantTx` of the bootstrap tenant:
  bootstrap is idempotent, so it needs no single transaction. Its logic is library code of the
  kn-identity repo (`kn-identity-admin`); `kn` only wires it, still the only binary that links
  core and identity together.
- **Q10. Page templates.** *Recommendation:* the sign-in, claim and error pages render a seeded
  `minijinja` template held as data in kn-identity's package, with today's markup and texts as
  the default. Per-tenant templates arrive with themed identity templates (Phase 5). The
  acceptance suites and the OIDF plan config rely only on the ids and texts in R8.
  Phase 5: spec p5/02 replaced the per-tenant template idea: the markup stays code, and the
  words are `ui-messages` rows of area `identity` with the tenant's theme (p5/02 D3).
- **Q11. Code lifetime.** *Recommendation:* 300 s, a protocol constant, not a setting
  (Spring's default today). No tenant or operator needs another value, and a longer one only
  weakens the code.
- **Q12. Access-token format.** *Recommendation:* keep today's: no `typ` header (today's Nimbus
  verifiers refuse an unknown `typ`), `scope` as a JSON array, `aud` = the client id. RFC 9068's
  shape can come with Phase 5 resource servers.
  (review 2026-11-01, finding 1: amended) The access token's header carries `typ: at+jwt`
  (RFC 9068 §2.1, header only). The claims keep today's shape (`scope` a JSON array, `aud` the
  client id). The reason for no `typ`, today's verifiers during cutover, is gone with P1:
  today's gateway accepts only its primary or a custom-domain issuer, so it already refuses
  `{issuer base}/{slug}` tokens. Every bearer verifier (userinfo, the edge, kn-core if it ever
  verifies) requires `typ: at+jwt`, `RS256` and a known `kid`, and refuses `alg: none`, `HS*`
  and any `crit`. An ID token is refused as a bearer token (C28).
  (spec 10 review 2026-11-01, its finding 12: amended again) The claims follow RFC 9068 too:
  `aud` is `I/api` for a client with `apiAccess` (else `I/userinfo`), not the client id, and a
  `client_id` claim names the client (C34). `scope` stays a JSON array.
- **Q13. Session scope in 09a.** *Recommendation:* create and read only, with the absolute
  `identity.session.max-age-seconds`. Idle timeout, touch, sign-out and listing are 09b's. A
  per-tenant cookie path keeps two tenants' sessions apart in one browser.
  (review 2026-11-01, Q18: amended) The cookie's name, not its path, keeps two tenants'
  sessions apart: one `__Host-` cookie per tenant with `Path=/`.
- **Q14. Userinfo source.** *Recommendation:* the verified token plus a lookup by the token's
  email (C14). A changed email makes old tokens fail at userinfo, which is the safe side.
- **Q15. ASVS.** *Recommendation:* kn-identity keeps `docs/asvs.md`, mapping each ASVS 4.0.3 L2
  requirement of V2 (authentication), V3 (sessions), V6.2 (algorithms), V13 (API) and V14.4
  (headers) to a test or a "not applicable" reason. CI fails when a mapped test is missing. The
  external ASVS L2 review stays the Phase 7 gate (ROADMAP).
  (review 2026-11-01, finding 10: amended) The plan uses **ASVS 5.0.0 L2**. ASVS 4.0.3 has no
  OAuth/OIDC chapter, so the code, redirect, PKCE, client-authentication and token rules mapped
  to nothing. The chapters: V1 (encoding of the pages), V2 (anti-automation), V3 (cookies, CSP,
  browser headers), V6 (authentication), V7 (sessions), V8 (the mint route), V9 (self-contained
  tokens), V10 (OAuth and OIDC: the authorization-server and OpenID-provider sections), V11
  (cryptography), V13 (configuration and secrets), V14 (data protection: secrets in URLs) and
  V16 (security logging). kn-identity keeps `docs/asvs.json`, which lists every L2 requirement
  id of those chapters, copied from the official release file, each with a test or a
  "not applicable" reason that Craig approves. The `asvs-map` CI check fails on an id missing
  from the file and on a named test that does not exist, so an unmapped requirement cannot slip
  through. The seeded values pass it (Settings, C32): password minimum 15 (bounds 12–64),
  maximum 128 (bounds 64–128), lockout 3–10 attempts per at least 600 s, a whole-value check
  against at least 10,000 common passwords, a `__Host-` session cookie (Q18). HSTS is the edge's
  (slice 10), and the kn-identity entry says so.
- **Q16. Internal timeouts and failures.** *Recommendation:* one platform setting,
  `identity.core-call.timeout-ms`, bounds every call kn-identity makes to core. A failed lookup
  fails the sign-in like a wrong password, with a WARN line and a metric; a failed login
  recording does not fail the sign-in; a failed principal read answers the mint route `503`.
  (review 2026-11-01, finding 22: amended) A failed lookup answers the `503` "Sign-in is
  temporarily unavailable" page and counts nothing: a core outage does not depend on the user,
  so the page reveals nothing, and a user with a right password is not told it is wrong.
- **Q17. Security handling.** kn-identity is a security repo (agent guide rule 10). *Recommendation:* CODEOWNERS review, never auto-merged, checked 10 minutes
  after the PR opens; this spec gets the reviewer bot.
  (review 2026-11-01, finding 9: amended) The same holds for kn-dev's wiring of `kn bootstrap`
  and `kn identity-client-secret` (`kn/src/identity_commands.rs`): kn-dev's `CODEOWNERS` names
  kn-identity's owners for it, agent guide rule 10 lists it, and a kn-dev PR that touches it is
  never auto-merged (§8).
- **Q18. The session cookie: `__Host-` per tenant, or a path-scoped cookie** (review 2026-11-01,
  finding 10, with finding 13). ASVS 5.0 asks for the `__Host-` prefix, which keeps a sibling
  host from setting or shadowing the cookie (cookie tossing: a tossed signed-in value would sign
  the victim into the attacker's account at the next authorization). `__Host-` requires
  `Path=/`, but the draft scoped the cookie to the tenant issuer's path. *Recommendation:* a
  `__Host-` cookie named per tenant, `__Host-<cookie-name>-<tenant id>`, with `Path=/`,
  `Secure`, no `Domain`, `HttpOnly` and `SameSite=Lax` (Sessions). The name does what the path
  did: one session per tenant. It needs no deviation from ASVS and no other change: the
  anonymous id, the binding and the notice cookie keep working the same way. An `http` loopback
  issuer base (dev only) cannot set `Secure` reliably, so it drops the prefix. The cost: a
  browser sends every tenant's identity cookie to every path of the issuer's origin, which is
  why production gives the issuer base its own origin (finding 23) and the edge strips these
  cookies from requests to other services when the origin is shared (slice 10 handoff). The
  alternative, keeping the path scope and recording an ASVS deviation, leaves cookie tossing
  open for a gain of nothing a name cannot give.

### Mismatches with specs 01–07

- **X1. Spec 06 Internal tenancy API, lookup row.** The answer
  `{userId, email, profileId, userType, displayName}` has no profile name, which the
  `profile_name` claim needs (R16; today `A/service/KeltaTokenCustomizer.java:203-237`).
  *Recommendation:* the lookup answer adds `profileName` (null when the user has no profile).
  (review 2026-11-01, finding 3) The principal answer (`/internal/principals/{tenantId}/{userId}`)
  adds `displayName` and `profileName`: a code issued from a session takes its user snapshot
  from it (Authorization endpoint, user check).
- **X2. Spec 06 "What other slices get → 09a" and review finding 7.** They describe the bootstrap
  and break-glass grant as a `kn-core` command. 09a's first access writes kn-identity's tables in
  the same transaction. *Recommendation:* `kn bootstrap` in the all-in-one binary (Q9); a split
  install runs it from the `kn` image. Spec 06's line is updated to say so. (review 2026-11-01,
  findings 9 and 17) The first access is a second transaction (a `TenantTx`), the core steps take
  spec 06 C10's advisory lock, and the logic is kn-identity's `kn-identity-admin` crate, which
  calls spec 06's `provision_tenant` and `grant_platform_admin`. Spec 06's recovery line ("the
  `kn-core` command that runs 09a's bootstrap grant") becomes `kn bootstrap`.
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
  (review 2026-11-01) (g) `identity.session.cookie-secure` is dropped (finding 13), and
  `identity.session.cookie-same-site` loses `None` until SAML (Phase 5). (h) The bounds and
  defaults of the `identity.password.*` keys change for ASVS 5.0 L2 (finding 10), and
  `identity.password.common-passwords` is dropped for a data file (finding 22). (i) New keys:
  `identity.authorize.max-request-bytes`, `identity.authorize.max-parameter-bytes`,
  `identity.stream.<slug>.max-bytes`, `identity.kv.timeout-ms`, `identity.password.hash-queue`,
  `identity.sign-in.min-failure-ms`, `identity.bootstrap.claim-link-ttl-minutes`. (j) New
  bootstrap secret `KN_IDENTITY_HASH_KEY` (finding 6). (k) Platform-only keys get exposure
  `platform` (finding 20).
- **X5. Spec 04 Q20.** Decided here: two keys (Q8).
- **X6. Spec 05 Q4.** Closed for 09a: kn-identity writes no core table and no outbox row, and
  runs no relay. 09b decides kn-identity's own outbox for revocation writes.
  (spec 09b review 2026-11-01) Decided there as O2: kn-identity's own outbox in schema
  `identity` and its own relay, on `kn-outbox`.
- **X7. Spec 05 Q12.** kn-identity's NATS permissions are the "NATS use" list above.
  (review 2026-11-01, finding 22) Spec 05 Q12 lets kn-core publish to `$KV.>`, which includes
  `$KV.KN_IDENTITY_*`. *Recommendation:* Q12 is amended so that only kn-identity publishes to or
  reads `$KV.KN_IDENTITY_*.>` and the JetStream API of those buckets; kn-core's grant excludes
  them.
- **X8. Spec 05 C21 ("KV writes go through the outbox").** Read literally, it covers
  kn-identity's protocol state. *Recommendation:* C21 covers KV writes that publish a database
  change (revocations, invalidations). A KV bucket that is itself the store of ephemeral state
  (pending requests, codes, sessions) is written directly: there is no database commit to stay
  consistent with.
- **X9. Spec 05 C15 (streams provisioned by migrate).** kn-identity's two KV buckets join the
  declared list and the same migrate step. (review 2026-11-01, finding 6) Four buckets now; their
  `max-bytes` settings follow spec 05 Q33's per-stream settings pattern in kn-identity's
  namespace (`identity.stream.<slug>.max-bytes`), applied by the provisioning step and
  `streams sync`. (spec 09b review 2026-11-01) Three: `KN_IDENTITY_REVOKED` is removed.
- **X10. Spec 02 Q7.** kn-identity's migrations reference core's `platform_user` (allowed:
  module migrations may reference core tables). The schema `identity` is the first module
  schema; `check_catalog` runs on it in kn-identity's tests.
- **X11. `specs/p1/README.md`.** 09a depends on 06 only. It also needs 04 (settings), 05 (NATS
  KV, `kn.inval`), and 10 for any black-box test. *Recommendation:* add 04 and 05 to the
  dependencies and note that the acceptance drafts run once 10 lands. (review 2026-11-01,
  finding 11) Done in the review PR: row 09a depends on "06, 04, 05". Slice 10 is not a
  dependency: the drafts and the OIDF plans run on the test stack's test edge until 10 lands.
- **X12. Spec 01 Q10 (all-in-one listeners).** kn-identity binds a loopback port that only the
  edge reaches, like the other services behind the edge. Its internal router
  (`/internal/jwks`) binds a second listener that only the edge reaches. No mismatch, noted for
  the wiring. (review 2026-11-01, finding 22) 09a has no internal route, so no second listener;
  slice 10 adds one if it chooses an internal key route. (spec 10 review 2026-11-01, its X8)
  Slice 10 chose it; slice 09a's build adds the listener on `KN_IDENTITY_INTERNAL_PORT` (§8).
- **X13. Spec 01 C19 (subcommands `serve` and `migrate`).** 09a adds `bootstrap` and
  `identity-client-secret` to the `kn` binary. *Recommendation:* spec 01's subcommand list and
  its exit codes (`1` for "no such admin user" and a password-rule failure, `78` for bootstrap
  config) follow this spec when 09a is built. (review 2026-11-01, findings 2, 17 and 22) Also
  `1` for an admin who is not `ACTIVE` `INTERNAL` and for an output file that exists; `2` (a
  usage error) for `kn identity-client-secret` without `--out` and for
  `--reset-admin-credential` without `--claim-link-out`.
- **X14. Spec 01's CI template (review 2026-11-01, finding 11).** `rust-ci.yml` starts only
  PostgreSQL (`postgres: true`), but kn-identity's integration tests need NATS 2.11 with
  JetStream. *Recommendation:* a `nats: true` input that starts NATS 2.11 with JetStream on the
  node's Docker for the Tests step and exports `NATS_URL`, with the same 2 h container limit as
  the Postgres step. It is a spec 01 change; slice 09a's build adds it to kn-dev
  `.github/workflows/rust-ci.yml` with a `ci-template-selftest.yml` case (§8). This PR does not
  change the workflow.

## 6. Test map

Black-box drafts are in `acceptance-drafts/p1-09a/` (none has run). `@contract` tests run on
today's Kelta first (`make contract-oracle`, twice, fresh stacks), then on Kelta Next.

**The test stack before slice 10** (review 2026-11-01, finding 11). kn-identity refuses every
request without the edge's assertion, and it needs core, settings and NATS. So the Kelta Next
suites and the OIDF job run on this stack until slice 10 lands:

- the all-in-one `kn` image (core and identity) on PostgreSQL 15 and NATS 2.11 with JetStream:
  `kn migrate`, then `kn bootstrap` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD`; (spec 09b X10, build
  2026-11-01) from 09b, `kn bootstrap --claim-link-out` with the password variable empty, and a
  setup step (`acceptance/platform/identity-first-access.sh`) that redeems the link with
  the suites' password, since a bootstrap password must be changed at the first sign-in;
- the **test edge** in front of it: a test-only proxy in the kn-identity repo
  (`tools/test-edge`, published as a test image, never listed in `distribution.yaml`). It signs
  spec 06's assertion with `kn_service::assertion::testing::TestSigner`, whose public key the
  stack lists in `KN_ASSERTION_PUBLIC_KEYS`. It does the identity part of the slice 10 handoff:
  strips the issuer base's path, resolves `/{slug}` from `/internal/tenants` (`404` when unknown
  or not routable), strips client identity headers, signs a `tid`-only assertion for
  kn-identity's public routes, and for `POST I/claim-links` and core's `/{slug}/api/…` checks
  the bearer token by 09a's bearer verification and adds `sub` and `amr`;
- kn-dev's `compose/overlays/test.yaml` override (finding 24): the test edge and
  `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true`;
- for the OIDF job: the suite image pinned by digest, the runner pinned by commit, the suite's
  clients in `identity.clients`, their secrets from `kn identity-client-secret --out`.

When slice 10 lands, the same suites run through the real edge; no test names the test edge.
(slice p1/10 wiring, 2026-11-01) It has landed: `kn serve` runs the edge on `SERVER_PORT`,
`compose/overlays/test.yaml` is the dev stack plus `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` and the claim link,
clients use the one published port (`KN_DEV_HTTP_PORT`), and `tools/test-edge` with its workflow
is gone. The list above records the stack as it ran before.
kn-identity's Rust integration tests that need NATS run with the CI template's `nats: true`
input (X14).

| Rule | Test | Where |
|---|---|---|
| R1 | `api/oidc.spec.ts › discovery names the issuer and its endpoints @contract` | `kn-acceptance` `@contract` |
| R2 | `api/oidc.spec.ts › authorization code with PKCE yields signed tokens @contract` | `@contract` |
| R3 | `api/oidc.spec.ts › a public client must send an S256 code challenge @contract` | `@contract` |
| R4 | `api/oidc.spec.ts › an unknown client or redirect URI is never redirected to @contract`; (review 2026-11-01, finding 4) `acceptance/identity/oidc.spec.ts › a missing redirect_uri is a 400 page`; `identity_oidc::authorize::tests::missing_redirect_uri_is_a_400_page` | `@contract`; Kelta Next suite; kn-identity unit |
| R5 | `identity_oidc::redirect::tests::exact`, `::origin_tenant_callback`, `::loopback_any_port`, `::loopback_refuses_localhost_name`, `::refuses_userinfo_query_fragment`; (review 2026-11-01, finding 19) `::refuses_parser_edge_cases` (`127.0.0.1.nip.io`, `[0:0:0:0:0:0:0:1]`, `localhost`, `%2F` in the path, `/../`, an upper-case scheme or host, an explicit default port, a trailing-dot host, a backslash) | kn-identity unit |
| R6, C2 | `acceptance/identity/oidc.spec.ts › a callback of another tenant is refused`; `identity_service::assertion::tests::tenant_comes_only_from_the_assertion` | Kelta Next suite; kn-identity unit |
| R7 | `api/oidc.spec.ts › a code works once and only with its verifier and redirect URI @contract`; (review 2026-11-01, findings 4 and 25) `identity_oidc::token::tests::verifier_without_challenge_is_invalid_grant`, `::challenge_without_verifier_is_invalid_grant`, `::verifier_format`, `::redirect_uri_is_compared_exactly`, `::code_at_301_s_is_refused` (test clock) | `@contract`; kn-identity unit |
| R8 | `acceptance/identity/sign-in.spec.ts › the form keeps today's ids and texts`; the OIDF plan's browser steps; (review 2026-11-01, finding 19) `› login_hint is pre-filled and escaped`; `identity_pages::tests::login_hint_is_escaped`, `::error_page_shows_no_request_value` | Kelta Next suite; kn-identity CI; kn-identity unit |
| R9 | `acceptance/identity/sign-in.spec.ts › an expired form restarts the authorization request`, `› a restart URL outside the authorization endpoint is not followed` ((review 2026-11-01, finding 19) with `%2F` and dot segments); `identity_pages::tests::restart_location_is_built_from_the_issuer` | Kelta Next suite; kn-identity unit |
| R10 | `acceptance/identity/sign-in.spec.ts › a user signs in with email or username`; spec 06's lookup tests | Kelta Next suite; kn-core |
| R11, C7 | `acceptance/identity/sign-in.spec.ts › every failure looks the same`; `identity_password::tests::every_outcome_runs_one_argon2_and_one_bcrypt` (counting hasher over unknown, no credential, locked, wrong, right, bcrypt and argon2 users); (review 2026-11-01, finding 8) `identity_password::it::failure_timing_is_equal` (200 attempts each of unknown, wrong-password, locked and no-credential logins; the trimmed means within 10 ms), `identity_password::tests::every_failure_waits_the_minimum` (test clock), `::unknown_login_reads_a_credential_row` | Kelta Next suite; kn-identity unit and integration |
| R12 | `acceptance/identity/sign-in.spec.ts › the account locks after the threshold`; `identity_password::lockout::tests::expired_lock_starts_a_fresh_count`, `::locked_attempts_are_not_counted`, `::success_resets`, `::concurrent_failures_all_count`; (review 2026-11-01, finding 10) `identity_settings::tests::lockout_bounds_allow_at_most_60_attempts_per_hour` | Kelta Next suite; kn-identity integration and unit |
| R13, C6 | `identity-bootstrap.sh › a bcrypt credential signs in and is rehashed to argon2id`; `identity_password::verify::tests::spike_g_vectors` (rows 3–6), `::refuses_other_ids_with_equal_work`; (review 2026-11-01, finding 12) `identity_password::tests::rehash_does_not_overwrite_a_changed_hash` | `acceptance/platform/`; kn-identity unit and integration |
| R14 | `api/oidc.spec.ts › authorization code with PKCE yields signed tokens @contract`, `› the access token is accepted by the API as the same user @contract`; `acceptance/identity/oidc.spec.ts › token and userinfo answers are not cached`, (review 2026-11-01, finding 1) `› the access token header is typ at+jwt and its scope keeps today's shape` (Q12) | `@contract`; Kelta Next suite |
| R15, C4 | `api/oidc.spec.ts › the JWKS publishes public keys that verify the tokens @contract`; `identity-startup.sh › a missing key set refuses to start`, `› a key under 2048 bits refuses to start`, `› two private keys refuse to start`, `› a non-RSA key refuses to start`, `› an issuer base that is not https, or has a query or trailing slash, refuses to start`, (review 2026-11-01, findings 25 and 6) `› a key for encryption or another algorithm refuses to start`, `› a missing hash key refuses to start`, `› a hash key under 32 bytes refuses to start`; `identity_keys::tests::nimbus_signature_is_byte_identical` (spike e §3.3) | `@contract`; `acceptance/platform/`; kn-identity unit |
| R16 | `api/oidc.spec.ts › the access token carries the tenant and the user's email @contract`; `identity_oidc::claims::tests::access_token_claims`, `::no_token_without_tenant` | `@contract`; kn-identity unit |
| R17, C12 | `acceptance/identity/oidc.spec.ts › the SPA's ID token keeps today's claims`, `› a client without extra claims gets only the scope's claims`; `identity_oidc::claims::tests::scope_driven_plus_client_list` | Kelta Next suite; kn-identity unit |
| R18 | `identity_settings::tests::seeded_clients_match_todays_lifetimes` | kn-identity unit |
| R19 | `api/oidc.spec.ts › userinfo answers the signed-in user @contract`; (review 2026-11-01, finding 25) `acceptance/identity/oidc.spec.ts › userinfo refuses a token in the query string` | `@contract`; Kelta Next suite |
| R20, C30, Q18 | `acceptance/identity/sign-in.spec.ts › sign-in issues a new session cookie` ((review 2026-11-01, findings 10 and 13) the name `__Host-<cookie-name>-<tenant id>` on https, `<cookie-name>-<tenant id>` on http, `Path=/`, `SameSite=Lax`, `Secure` exactly when the issuer is https, a `Max-Age`); `› the session cookie is named for the tenant`; `identity_session::tests::cookie_name_per_tenant_with_host_prefix`, `::secure_follows_the_issuer_scheme_not_forwarded_headers` | Kelta Next suite; kn-identity unit |
| R21, C17 | `acceptance/identity/direct-login.spec.ts › *` | Kelta Next suite |
| R22, C17 | `identity-startup.sh › direct login is 404 unless both keys are on`; `acceptance/identity/direct-login.spec.ts › off answers 404` | `acceptance/platform/`; Kelta Next suite |
| R23, C18, P3 | (review 2026-11-01, findings 2 and 17) `identity-bootstrap.sh › a run without --claim-link-out provisions the tenant and mints no link`, `› --claim-link-out writes one link to a new 0600 file and nowhere else` (the one-off container runs without `--rm`; neither its own `docker logs` nor its output holds `/claim#` or the token), `› an existing --claim-link-out file is refused`, `› the bootstrap link expires within the bootstrap TTL`, `› the password variable sets a credential and is never printed`, `› a rerun changes nothing`, `› with no effective platform admin a rerun grants again`, `› --reset-admin-credential replaces the credential with a link`; `kn_identity_admin::bootstrap::tests::core_steps_take_the_c10_lock`, `::first_access_runs_in_a_tenant_tx`, `::missing_admin_user_exits_1`, `::inactive_or_portal_admin_exits_1`, `::bootstrap_password_sets_force_change`, `::link_never_reaches_stdout_or_stderr` | `acceptance/platform/`; kn-identity unit and integration |
| Q8 | `identity-startup.sh › the direct-login opt-in logs a warning at start`, (review 2026-11-01, finding 24) `› actuator info shows the direct-login keys`; `identity_direct::tests::setting_change_logs_a_security_line`; kn-dev `kn/tests/compose.rs › only_the_test_override_allows_direct_login` | `acceptance/platform/`; kn-identity unit; kn-dev |
| R24 | `acceptance/identity/oidc.spec.ts › CORS answers only the configured origins` ((review 2026-11-01, finding 25) no `Access-Control-Allow-Credentials`; a disallowed origin gets no CORS header at all; (spec 11 review 2026-11-01) the token endpoint excepted, which sends `Access-Control-Allow-Credentials: true` to a listed origin, 09b's `acceptance/identity/refresh-cookie.spec.ts`); (spec 11 review 2026-11-01) `acceptance/identity/claim-links.spec.ts › the mint answers CORS without credentials` (its preflight included) | Kelta Next suite |
| R25 | `api/oidc.spec.ts › authorization code with PKCE yields signed tokens @contract` (the driver walks form and redirects) | `@contract` |
| C1 | `api/oidc.spec.ts › discovery names the issuer and its endpoints @contract` (issuer from the environment); `acceptance/identity/oidc.spec.ts › another tenant has its own issuer`, `› an unknown tenant has no issuer`, `› another tenant's token is refused at userinfo` | `@contract`; Kelta Next suite |
| C3 | `acceptance/identity/oidc.spec.ts › sub is the user id in every token` | Kelta Next suite |
| C5 | `acceptance/identity/sign-in.spec.ts › a form post from another browser is refused`, `› a replayed form post signs nobody in`, (review 2026-11-01, finding 14) `› a second tab signs in after the first` | Kelta Next suite |
| C8 | `acceptance/identity/sign-in.spec.ts › the account locks after the threshold` (sets the tenant value) | Kelta Next suite |
| C9, C29 | `acceptance/identity/oidc.spec.ts › discovery advertises exactly what is served` ((review 2026-11-01, finding 21) it also reads the path-inserted metadata URL) | Kelta Next suite |
| C10, C11 | `acceptance/identity/oidc.spec.ts › request objects, repeated parameters and non-openid scopes are refused`, `› the authorization response carries iss`, `› prompt=none without a session answers login_required`, `› a signed-in browser gets a code at once, and max_age=0 asks again`; (review 2026-11-01, findings 6 and 25) `› prompt values are checked and handled`, `› oversized parameters are refused`; `identity_oidc::authorize::tests::oversized_parameters_are_refused`, `::challenge_must_be_43_base64url`, `::prompt_values`; the OIDF basic and config plans | Kelta Next suite; kn-identity unit; kn-identity CI |
| C13 | `acceptance/identity/oidc.spec.ts › reusing a code revokes its tokens at userinfo`; (spec 09b review 2026-11-01, its X5 and finding 10) `identity_oidc::it::code_reuse_revokes_the_grant`, `::concurrent_redemptions_one_wins_then_both_end`; `identity_userinfo::it::unknown_jti_is_401`, `::revoked_grant_is_401` | Kelta Next suite; kn-identity integration |
| (spec 09b review 2026-11-01) User lock, session re-read, `statusChangedAt` (its findings 1 and 2) | `identity_oidc::it::code_from_a_purged_session_is_invalid_grant`, `::user_check_failure_at_redemption_purges_and_is_invalid_grant`; `identity_oidc::tests::session_older_than_status_change_gets_no_code`; `identity_userinfo::it::grant_older_than_status_change_is_401`; `identity_direct_login::it::records_a_grant_under_the_user_lock`; `trybuild` `identity_store::ui::revoke_needs_a_user_lock` | kn-identity unit, integration and compile-fail |
| (spec 09b review 2026-11-01) A tenant only shortens (its finding 19) | `identity_settings::tests::tenant_session_max_age_above_platform_is_refused`, `::grant_holder_cannot_lengthen_either`, `::reader_takes_the_smaller_value` | kn-identity unit |
| C14 | `acceptance/identity/oidc.spec.ts › userinfo refuses a deactivated user's token` | Kelta Next suite |
| C15, Q1 | `identity_settings::tests::clients_schema_refuses_public_without_pkce`, `::refuses_duplicate_ids`; (review 2026-11-01, finding 20) `::require_pkce_defaults_true`, `::clients_refuse_non_https_fragment_userinfo_wildcard`, `::clients_change_logs_a_security_line`, `::platform_only_keys_have_platform_exposure`; (spec 10 review 2026-11-01, its finding 8) `::access_token_ttl_above_86400_is_refused`, `identity_oidc::claims::tests::access_token_lifetime_is_at_most_one_day`; (spec 09b review 2026-11-01, its findings 5 and 16) `identity_settings::tests::refresh_client_access_ttl_above_3600_is_refused`, `::client_schema_post_logout_fields`, `::post_logout_uris_are_validated`; `identity_oidc::token::tests::unlisted_method_public_secret_or_other_client_id_is_invalid_client`; `acceptance/identity/oidc.spec.ts › a client added to the setting works without a restart`, `› a public client without PKCE is refused by the setting`, `› a redirect URI with a fragment, userinfo or wildcard is refused by the setting` | kn-identity unit; Kelta Next suite |
| C16 | `identity_oidc::token::tests::client_secret_basic_and_post`, `::two_auth_methods_is_invalid_request`, `::bad_secret_is_401_with_www_authenticate`, (review 2026-11-01, finding 6) `::client_secret_check_is_a_constant_time_hmac`; `identity-bootstrap.sh › a client secret is written only to its --out file and stored only as an HMAC`, `› identity-client-secret without --out exits 2`, (finding 25) `› a second run replaces the secret` | kn-identity unit; `acceptance/platform/` |
| C19, Q5 | `acceptance/identity/claim-links.spec.ts › *`; `identity_claim::mint::tests::authz_matrix` (stub principals: platform admin, `MANAGE_USERS` own and other tenant, member, grant-holder target, inactive and portal targets, non-routable tenant, no `sub`, caller not `ACTIVE`, core timeout); (review 2026-11-01, finding 16) `::concurrent_mints_leave_one_open_link` (and `409` on a second collision) | Kelta Next suite; kn-identity unit and integration |
| Claim-link token, hash, expiry, single use | `acceptance/identity/claim-links.spec.ts › a tenant admin mints a link and the user sets a password`, `› a link works once` (replay), `› a newer link revokes the older`, `› a link stops working when the user changes` (after deactivation, after an email change), `› a link of another tenant is refused`, `› a mint for a user who is not ACTIVE is refused`, `› the claim page refuses a weak or mismatched password and keeps the link` ((review 2026-11-01, finding 15) the token comes back in the hidden field), (finding 15) `› a token in the query never redeems`, (finding 5) `› a real browser opens a claim link and sets a password` (Chromium), (finding 25) `› claim responses are not cached and send no referrer`; `identity-bootstrap.sh › no claim token or password is stored or logged in clear`; `identity_claim::tests::token_has_256_bits`, `::stored_hash_is_not_serializable` (trybuild), `::expired_link_is_refused` (test clock), `::ttl_setting_bounds`, `::inval_event_revokes_open_links`, `::gap_sweep_revokes_links_of_changed_users`, `::concurrent_redeems_store_one_credential`, (finding 16) `::inval_older_than_the_link_keeps_it`, `::sweep_runs_at_start` | Kelta Next suite; `acceptance/platform/`; kn-identity unit and integration |
| Claim-link audit | `identity_claim::tests::every_mint_redeem_and_revoke_logs_one_security_line` (captured `tracing` output, no token) | kn-identity unit |
| Grant holders, who may mint | `acceptance/identity/claim-links.spec.ts › only a platform admin mints for a platform admin`, `› a tenant admin cannot mint for another tenant` | Kelta Next suite |
| Grant holders, at redeem (spec 10 review 2026-11-01) | `identity_claim::redeem::tests::new_grant_holder_with_a_tenant_admin_link_is_refused` (revoked, reason `grant-holder`, "Link expired" page, no credential written), `::grant_holder_with_a_platform_admin_link_redeems`, `::bootstrap_link_counts_as_platform_admin`; `acceptance/identity/claim-links.spec.ts › a link minted by a tenant admin stops working when the user becomes a platform admin` (needs `PLATFORM_TOKEN` and `ALLOW_MUTATION=1`) | kn-identity unit and integration; Kelta Next suite |
| C20, Q3 | `identity_store::kv::tests::pending_request_taken_once`, `::code_redeemed_once_under_race`, `::ttl_expires_keys`; (review 2026-11-01, finding 7) `::expired_but_present_entry_is_refused` (test clock), `::single_use_leaves_no_permanent_marker`, `::code_update_sends_expected_sequence_and_ttl`, `::kv_unavailable_fails_closed`, `::every_call_has_a_timeout`; (finding 6) `::pending_flood_does_not_block_codes`, `::value_size_is_checked_before_write`; `kn migrate` integration `provisions_identity_buckets` (four buckets ((spec 09b review 2026-11-01) three), each `max_age`, `max_bytes` from its setting) | kn-identity integration (NATS 2.11, `nats: true`) |
| Hashing pool (finding 6) | `identity_password::tests::saturated_pool_answers_503_and_counts_nothing` | kn-identity unit |
| C21, C23 | `identity_core_client::tests::calls_only_spec_06_routes` (the client's route list equals the Internal calls table); `::every_call_has_a_timeout` (a stub that never answers); `::logins_sends_tenant_id_only` | kn-identity unit |
| C22, Topology 3 | `identity_service::assertion::tests::missing_expired_wrong_audience_or_unknown_key_is_401`, `::tid_other_than_the_url_tenant_is_401`, `::identity_headers_are_ignored`, `::unknown_or_unroutable_slug_is_404`; `identity_service::registry::tests::mutates_only_in_the_config_changed_handler`, `::not_ready_before_first_load` | kn-identity unit |
| C24 | `identity_oidc::claims::tests::sid_is_not_the_cookie_value`; `acceptance/identity/oidc.spec.ts › the access token header is typ at+jwt and its scope keeps today's shape` | kn-identity unit; Kelta Next suite |
| Token endpoint: a failed redemption keeps the code | `acceptance/identity/oidc.spec.ts › a failed redemption keeps the code` | Kelta Next suite |
| C25 | `acceptance/identity/sign-in.spec.ts › pages send the security headers` ((review 2026-11-01, finding 5) `base-uri 'none'`; the sign-in page's `form-action` names its own and the redirect origin); (finding 5) `› a real browser signs in under the CSP` (a Playwright Chromium browser context, not `APIRequestContext`) | Kelta Next suite |
| C26 | `identity_pages::tests::seeded_template_renders_todays_markup` | kn-identity unit |
| C27 | `acceptance/identity/sign-in.spec.ts › a sign-in page without a request is an error page` | Kelta Next suite |
| C28, Q12 | (review 2026-11-01, finding 1) `identity_oidc::userinfo::tests::id_token_is_not_a_bearer_token`, `::alg_none_hs256_unknown_kid_crit_and_expired_are_401`; `acceptance/identity/oidc.spec.ts › an ID token is not a bearer token` (userinfo, and the API when `API_BASE_URL` is set), `› alg none, HS256 and an unknown kid are refused at userinfo`; slice 10: `an ID token is refused by the API` | kn-identity unit; Kelta Next suite; slice 10 |
| C31 | (review 2026-11-01, finding 21) `identity_session::tests::max_age_is_absolute` | kn-identity unit |
| C32 | (review 2026-11-01, findings 10 and 22) `acceptance/identity/claim-links.spec.ts › the claim page refuses a weak or mismatched password and keeps the link` (a 14-character password is refused by the seeded minimum, and a passphrase holding a listed word is accepted); `identity_password::policy::tests::dictionary_is_a_whole_value_match`, `::bundled_list_has_at_least_10000_entries` | Kelta Next suite; kn-identity unit |
| C33, Q16 | (review 2026-11-01, findings 7 and 22) `identity_oidc::tests::core_or_kv_outage_answers_503_and_counts_nothing` | kn-identity unit |
| C34 (spec 10 review 2026-11-01) | `identity_oidc::claims::tests::api_access_client_gets_the_api_audience`, `::client_without_api_access_gets_the_userinfo_audience`, `::client_id_claim_names_the_client`, `::id_token_aud_stays_the_client`; `identity_settings::tests::api_access_defaults_false_and_seeded_clients_have_it`; `acceptance/identity/oidc.spec.ts › the access token's aud is the tenant API and it carries client_id`; slice 10: `acceptance/edge/jwt.spec.ts › the real access token names the tenant API audience and its client` | kn-identity unit; Kelta Next suite; slice 10 |
| Internal key route (spec 10 review 2026-11-01, its X8) | `identity_service::internal::tests::jwks_needs_the_internal_token`, `::jwks_is_the_public_set_only`, `::internal_listener_serves_only_internal_routes`, `::public_listener_serves_no_internal_route`; `bootstrap::tests::internal_port_required_in_split_and_distinct` | kn-identity unit |
| Session user check (finding 3) | `acceptance/identity/oidc.spec.ts › a deactivated user's session gets no code`; `identity_oidc::authorize::tests::session_user_check` (`404`, not `ACTIVE`, another `userType`, core timeout) | Kelta Next suite; kn-identity unit |
| Secrets (finding 18) | `identity_service::tests::no_secret_reaches_tracing` (captures every `tracing` event of a full flow, sign-in to userinfo plus a claim and a direct login, and asserts none of the values listed in Secrets appears) | kn-identity integration |
| Topology | `identity_service::tests::route_table_snapshot` (rule 7; no wildcard under `/{slug}`; (review 2026-11-01, finding 22) no `/internal/**` route in 09a; (spec 10 review 2026-11-01) superseded: the public router has no `/internal/**` route, and the internal router has only `GET /internal/jwks`) | kn-identity unit |
| Code location (finding 9) | kn-dev `.github/CODEOWNERS` names kn-identity's owners for `kn/src/identity_commands.rs`; the 09a build PR's review checks that file holds only argument parsing and calls into `kn-identity-admin` | kn-dev review |
| Q2 | kn-identity CI `conformance` job on the test stack: basic plan 0 FAILURE, and no WARNING but `VerifyScopesReturnedInUserInfoClaims` for the standard `profile` claims Kelta does not hold (Craig 2026-11-01); config plan PASSED; the REVIEW modules are asserted by the R4, C10 and C11 cases | kn-identity CI |
| Q15 | `asvs-map` CI check: every ASVS 5.0.0 L2 id of the chapters in Q15 is in `docs/asvs.json`, each with a test that exists or an approved "not applicable" reason | kn-identity CI |
| X14 | kn-dev `ci-template-selftest.yml` case for `nats: true` (added by the 09a build) | kn-dev CI |

## 7. Contracts touched

- `kn-protocol/openapi/identity/oidc.yaml` (new, external): the routes of "OIDC contract" with
  the discovery, token, error and userinfo schemas; marked contract per ROADMAP rule 1.
  (review 2026-11-01) It also lists the RFC 8414 path-inserted metadata URL (finding 21) and the
  access token's `typ: at+jwt` header (finding 1). (spec 10 review 2026-11-01) And the access
  token's `aud` (`I/api` or `I/userinfo`) and `client_id` claims (C34).
- `kn-protocol/openapi/identity/admin.yaml` (new): `POST I/claim-links` (JSON:API document and
  error envelope; (review 2026-11-01, finding 16) with the `409 CONFLICT` answer).
- (review 2026-11-01, finding 22) No `kn-protocol/openapi/identity/internal.yaml`: 09a has no
  internal route. Slice 10 adds one if it chooses an internal key route. (spec 10 review
  2026-11-01, its X8) It does: `kn-protocol/openapi/identity/internal.yaml` with
  `GET /internal/jwks` (the RFC 7517 set, public members only), added by slice 09a's build.
- `kn-protocol/openapi/internal/tenancy.yaml` (spec 06's): the lookup answer adds
  `profileName`; (review 2026-11-01, finding 3) the principal answer adds `displayName` and
  `profileName` (X1). (build 2026-11-01, claim decision 4) The lookup answer
  (`schemas/internal/user-lookup.v1.schema.json`) also adds `firstName`, `lastName` and
  `updatedAt`, which userinfo serves as `given_name`, `family_name` and `updated_at`
  (kelta-io/kn-protocol#19, kelta-io/kn-core#26).
- `kn-protocol/packages/identity/platform/setting-definitions.json` (new): the `identity.*`
  definitions above, owner `module:kn-identity`, `settingNamespaces: ["identity"]` (spec 04 Q5).
  (review 2026-11-01, findings 6, 7, 8, 10, 13, 20 and 22) With the new and changed keys and
  bounds of "Settings", the platform-only keys at exposure `platform`, and without
  `identity.session.cookie-secure` and `identity.password.common-passwords`.
- `kn-protocol/schemas/identity/clients.schema.json`: the client object ((review 2026-11-01,
  finding 20) `requirePkce` defaults to `true`; redirect URIs refuse non-absolute, non-https
  except loopback, fragment, userinfo and `*`; token lifetimes bounded 60–86400). (spec 10 review
  2026-11-01) `apiAccess` (boolean, default `false`; the seeded SPA and CLI clients `true`), and
  the 86400 upper bound of `accessTokenTtlSeconds` noted as fixed by the edge's check 8a.
  (spec 09b review 2026-11-01, its X8) `refreshTokens`, `postLogoutRedirectRule` and
  `postLogoutRedirectUris`, and the 3600 s cap on `accessTokenTtlSeconds` with `refreshTokens`.
- The route registry entries of kn-identity's public routes and of `POST I/claim-links`
  (authenticated), in the form slice 10 defines. (review 2026-11-01, findings 21 and 22) Also
  the RFC 8414 path-inserted metadata URL, and the issuer base's first path segment as a
  registry segment.
- kn-sdk-rust `kn-config`: the new bootstrap variables (spec 01 rule: an unknown `KN_*` is an
  error). (review 2026-11-01, finding 6) Including the secret `KN_IDENTITY_HASH_KEY`.

## 8. Docs to update

- kn-identity `CLAUDE.md` and `.claude/docs/`: `oidc.md` (routes, checks, claims), `keys.md`
  (rotation runbook), `passwords.md` (schemes, equal work, lockout), `claim-links.md`,
  `asvs.md` (Q15), `conformance.md` (running the OIDF plans). (review 2026-11-01) Also:
  `docs/asvs.json` and the `asvs-map` check (finding 10); `tools/test-edge` and how the test stack
  runs (finding 11); `data/common-passwords.txt` and its source (finding 22); `secrets.md`, the
  Secrets list and its tracing test (finding 18); `kv.md`, the bucket and KV rules (finding 7).
- kn-core `docs/schema.md`: the `identity` schema and its foreign keys to `platform_user`.
  (spec 09b review 2026-11-01) With `identity.grant` and `identity.grant_token`; kn-identity's
  `oidc.md` and `kv.md` describe the redemption under the user lock and the three buckets.
- kn-dev `CLAUDE.md` → All-in-one binary: `kn bootstrap` and `kn identity-client-secret`; Dev
  stack: a `kn-bootstrap` one-shot service with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` (dev value) and
  the NATS 2.11 requirement. (review 2026-11-01, findings 2, 9 and 10) The commands' logic is
  kn-identity's `kn-identity-admin` crate and `kn/src/identity_commands.rs` only parses arguments
  and calls it; the dev password has at least 15 characters; the claim link is written only to
  the `--claim-link-out` file.
- (review 2026-11-01, finding 9) kn-dev `.github/CODEOWNERS`: an entry for
  `kn/src/identity_commands.rs` naming kn-identity's owners. kn-dev `CLAUDE.md` rule 10 lists that
  file as a security path: a PR that touches it needs Craig's review and is never auto-merged,
  although kn-dev docs PRs are. Added by the 09a build PR, which is itself never auto-merged.
- (review 2026-11-01, finding 11) kn-dev `.github/workflows/rust-ci.yml`: the `nats: true` input
  (X14), with a `ci-template-selftest.yml` case, and kn-dev `CLAUDE.md` → CI lists the input. Added
  by the 09a build, not by this PR.
- (review 2026-11-01, findings 11 and 24) kn-dev `compose/overlays/test.yaml`: the test stack's override,
  with the test edge and `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true`; `compose.yaml` never sets it.
  kn-dev `CLAUDE.md` → Dev stack says so.
- `inventory/features.yaml`: `identity.oidc-provider` (owns: drop `/oauth2/introspect` and
  `/oauth2/revoke` from 09a, the second to 09b; tests: the `@contract` rows), `identity.password-login`
  (`table:user_credential` → `identity.password_credential`), `identity.direct-login`,
  `identity.bootstrap-admin`: status and tests when built; replace the note "These paths are
  Spring Authorization Server defaults inferred by the extractor" with "read from code (spec
  p1/09a R1)".
- kn-acceptance `README.md`: the `identity/` suite row gets the `@contract` OIDC tests;
  `api/support/auth.ts` `directLogin` gets the Kelta Next path `{issuer}/auth/direct-login`.
  (review 2026-11-01, findings 5 and 11) The README says the Kelta Next identity suites run on
  the test stack until slice 10, and that `› a real browser …` tests need Playwright's Chromium.
- kn-dev `CLAUDE.md` → Dev stack: `KN_ASSERTION_PUBLIC_KEYS` and `KN_INTERNAL_TOKEN` for the
  kn-identity process once the split topology runs there.
- Spec 01 (X13, X14), spec 04 (X4, X5), spec 05 (X6–X9), spec 06 (X1, X2): each by the PR that
  builds the change, as the X items say. `specs/p1/README.md` (X11): done in this review PR.
- (spec 10 review 2026-11-01, its X8) **Slice 09a's build adds `GET /internal/jwks` and the
  internal listener** on `KN_IDENTITY_INTERNAL_PORT` (Internal calls, Bootstrap config), its
  contract `kn-protocol/openapi/identity/internal.yaml`, the variable in kn-sdk-rust
  `kn-config`, and the all-in-one wiring in `kn` (spec 01 Q10). kn-identity `CLAUDE.md` lists
  the second listener and its one route; kn-identity's route-table snapshot covers both
  routers.
- This status line.

## 9. As built (build 2026-11-01)

What was built:

- kelta-io/kn-identity#1 (merged, tagged `v0.1.0`; pins kn-sdk-rust `v0.8.1` and kn-core `v0.10.0`):
  - crate `kn-identity`: `service()`, the split binary (`serve`, `migrate`), every route of
    "OIDC contract", claim links, direct login, the internal listener, schema `identity`
    (migrations), the three KV buckets and the `provision-identity-buckets` step;
  - crate `kn-identity-admin`: `kn bootstrap` and `kn identity-client-secret`;
  - repo settings: private, ruleset `protect-main` as kn-core's, `delete_branch_on_merge`,
    auto-merge disallowed, `.github/CODEOWNERS` `* @cklinker`; CI on the org template with
    `postgres: true` and `nats: true`.
- kelta-io/kn-protocol#10: `openapi/identity/oidc.yaml` (external), `admin.yaml`,
  `internal.yaml`, `schemas/identity/clients.v1.schema.json`, and the package
  `packages/system-modules/kn-identity/` (`package.json`, `platform/setting-definitions.json`).
- kn-dev#50: the CI template's `nats` input (X14).
- kn-dev#54 (merged after Craig's review): `kn` runs identity, `kn migrate` provisions its
  buckets, `kn bootstrap` and `kn identity-client-secret` (`kn/src/identity_commands.rs`,
  `.github/CODEOWNERS`), the dev stack's `kn-bootstrap` service and identity values, the
  inventory rows. kelta-io/kn-identity#2 (kn-core `v0.11.0`, tagged `v0.1.1`) and kn-dev#59
  (`kn` on kn-core `v0.11.0` and kn-identity `v0.1.1`) moved the pins.

Where the build differs from the text above:

1. **Identity's bootstrap variables are not in kn-sdk-rust's `kn-config` yet** (§7, X13).
   (follow-up 2026-11-01: the mechanism is in kn-sdk-rust `v0.11.3`; kn-core's runners take
   it in `v0.17.0`; kn-identity adopts it and drops `split_vars` in kelta-io/kn-identity#11;
   `kn` follows. See Follow-ups.)
   kn-sdk-rust `v0.8.1` refuses an unknown `KN_*` variable, so kn-identity's
   `config::split_vars` takes its own variables out before `kn_config` reads the rest, in
   `kn-identity serve`, `kn serve` (`kn::read_config`) and both admin commands. Effect: kn-core's
   operator commands (`kn outbox dead`, `kn streams sync`) and `kn migrate` refuse a process
   environment that holds `KN_IDENTITY_HASH_KEY`; the dev stack runs them in a one-off
   `kn-migrate` container. Follow-up: kn-sdk-rust lists the variables, then `split_vars` goes.
2. **Bucket sizes** (X9). (follow-up 2026-11-01: core installs the definitions, kelta-io/kn-core#20;
   the step reads the platform value in kelta-io/kn-identity#11. See Follow-ups.)
   `provision-identity-buckets` creates each bucket with the default of
   `identity.stream.<slug>.max-bytes`: core does not install a module package's setting
   definitions yet (spec 04 Q5), so no other value can be set. Follow-up in kn-core: install
   module definitions; the step then reads the platform value.
3. **Settings come from core's layers with a compiled fallback.** (follow-up 2026-11-01: core
   runs both validators as value checks, kelta-io/kn-core#20. See Follow-ups.)
   kn-identity reads its settings
   through `kn_settings::HttpLayers` (`/internal/settings/layers`) for the prefixes `identity.`,
   `platform.`, `service.`, `cache.`, `telemetry.`, `events.broadcast.` and `events.subscribe.`,
   and compiles in
   its own `setting-definitions.json` (byte-identical to kn-protocol's copy) as the fallback
   registry, so a key core does not know answers its default. The tenant-value check of
   `identity.session.max-age-seconds` (09b finding 19) and the `identity.clients` validator
   exist as functions; core's validator hook for module definitions runs them later (kn-core
   follow-up).
4. **No CORS preflight route.** (follow-up 2026-11-01: `Routes::options` is in kn-sdk-rust
   `v0.11.2`; kn-identity's preflight routes are in kelta-io/kn-identity#11. See Follow-ups.)
   `kn_service::Routes` has no `OPTIONS` registration, so the
   token and userinfo endpoints answer CORS headers on the actual request only. The token
   request is a simple form POST and needs no preflight; a cross-origin browser call to userinfo
   with an `Authorization` header does, and waits for kn-sdk-rust `Routes::options`
   (follow-up).
5. **All-in-one internal route** (X12). `kn` passes `Topology::AllInOne`: `GET /internal/jwks`
   joins the process's one listener next to core's `/internal/**`, and identity reaches core on
   the loopback `SERVER_PORT` unless `KN_CORE_URL` is set. A set `KN_IDENTITY_INTERNAL_PORT`
   also starts the separate listener. The split binary requires both `KN_CORE_URL` and
   `KN_IDENTITY_INTERNAL_PORT`.
6. **Tenant transactions use the data schema `identity`.** `store::scope(tenant)` builds the
   `TenantScope` with schema `identity`, where kn-identity's tenant tables live; kn-identity
   reads no table of a tenant's data schema and so needs no lookup of core's. RLS is the tenant
   boundary, as for core's tenant tables.
7. **Bootstrap finds an existing admin by SQL in the `bootstrap` `PlatformTx`**
   (`platform_user` by tenant and normalized email), after `core_tenancy::registry::read_all`
   finds the tenant: the command links kn-core and runs before core serves, so it does not call
   `/internal/users/lookup`. It builds core's write pipeline as kn-core's own service does
   (settings, registry, emitter, grants, hooks) and commits the provisioning and the grant with
   their events through the outbox. A password that breaks the rules exits `1` after the core
   steps committed; a rerun with a valid password finishes the first access (bootstrap is
   idempotent).
8. **The admin commands read their own config.** `kn-identity-admin`'s `bootstrap::main` and
   `clients::main` read the config, start telemetry on stderr and run on a current-thread
   runtime, so `kn/src/identity_commands.rs` only parses arguments (finding 9 asked it to read
   the config too; this keeps the security path smaller).
9. **`kn identity-client-secret` exits `1` for every seeded client.** (follow-up 2026-11-01:
   with kelta-io/kn-core#20 in `kn`, a confidential client can be added. See Follow-ups.)
   All seeded clients are
   public, and `identity.clients` cannot be changed until core installs module definitions
   (item 2), so no confidential client exists yet. `clients::set_secret` takes the client list as
   a parameter; its tests use a confidential client.
10. **Failure timing (R11, finding 8).** `it::failure_timing_is_equal` checks that every
    failure kind's work stays under the failure floor at the 99th percentile and that the
    trimmed means (10 % cut at each end) of the four kinds are within 10 ms. Medians within 5 ms
    failed about one run in seven on the 0–50 ms jitter alone. The test runs alone
    (`.config/nextest.toml`).
11. **Tracing capture in tests.** A test that captures tracing events with a thread-default
    subscriber keeps a second, no-op `tracing::Dispatch` alive: with only one dispatcher
    registered, callsite interest is cached from whichever thread registers first, and a
    parallel test's events were lost.
12. **kn-protocol paths.** The client schema is `schemas/identity/clients.v1.schema.json` (the
    repo's `.v1` naming, not `clients.schema.json`), and the identity package lives in
    `packages/system-modules/kn-identity/` next to the `routes.json` slice 10 added, not in
    `packages/identity/`.
13. **Dev stack.** (follow-up 2026-11-01: `compose/overlays/test.yaml` is built, kn-dev#56. See
    Follow-ups.) `compose.yaml` gives `kn` the issuer base `http://localhost:<port>`, a
    well-known dev RSA key (`JWK_SET`, kid `kn-dev`) and a dev `KN_IDENTITY_HASH_KEY`, and runs
    `kn-bootstrap` (tenant `KN_DEV_TENANT_SLUG`, default `dev`; dev password
    `KN_DEV_ADMIN_PASSWORD`, at least 15 characters) before `kn`. Every identity route answers 401 until
    the edge signs the `Kn-Assertion`. `compose/overlays/test.yaml` (the test edge,
    `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true`) is a follow-up.

### Follow-ups (build 2026-11-01)

**P2.13 implementation update:** declared admin readers, max-request-bytes bounds/default,
public-base-url fallback, live operational knobs and tenant-only scoped titles are merged
with [validation evidence](../p2/13-edge-identity-knobs.md#9-merged-implementation-and-validation).
A blank `platform.ui-base-url` now falls back to blank-by-default `platform.public-base-url`;
if both are blank no claim-page link is shown. Candidate runtime acceptance remains pending.

After the two security PRs merged, these landed or are open. They supersede items 1, 2, 3, 4, 9
and 13 above as marked; items 5 to 8 and 10 to 12 stand.

**Design calls.**

- **Declared variables (item 1).** A service declares the bootstrap variables it reads, as data,
  and hands the declaration to the reader: `kn_config::ServiceVars { service, vars }` with
  `Bootstrap::from_env_with`, `DatabaseBootstrap::from_env_with`,
  `kn_service::read_bootstrap_with` and `kn_db::migrate::main_with_declared`. The reader accepts
  a declared name and still refuses every other unknown `KN_*` name, so typo detection stays.
  `check_declared` refuses a declaration that is malformed, names a `kn-config` variable or
  repeats a name within one service; two services may share a name. A split binary passes its
  own declaration and `kn` the union. kn-config keeps no list of module variables.
  kelta-io/kn-sdk-rust#17 (merged after Craig's review, `v0.11.3`).
- **Module validators are value checks (items 2, 3).** The `identity.clients` validator and the
  tenant-only-shortens rule are `x-kn-check` names in the definitions, run by core on every write
  (the settings API and the `setting-values` hook), as `response-header-profiles` is for kn-edge.
  A validator hook that calls kn-identity would add a remote call, a timeout and a module that
  must be up for a settings write; a named check is data and needs neither.
  - `oidc-clients` on `identity.clients`: kn-core `core_settings::oidc_clients`, a port of
    kn-identity's `clients::problems` and `uri_problem`. One field error per problem, at the
    member: `unique` (a `clientId` used twice), `required` (`redirectUris` for `exact` and
    `origin-tenant-callback`, `postLogoutRedirectUris` for the post-logout `exact`,
    `tokenEndpointAuthMethods` on a confidential client, `openid` in `scopes`, `refreshTokens`
    with `refreshTokenCookie`), `enum` (`requirePkce` false or auth methods on a public client,
    `refreshTokenCookie` on a confidential one), `maxValue` (`accessTokenTtlSeconds` above 3600
    with `refreshTokens`), `format` (the redirect URI rules). kn-identity's reader keeps its
    copy and drops a failing client; the two lists change together.
  - `at-most-inherited` on `identity.session.max-age-seconds`,
    `identity.session.idle-timeout-seconds`, `identity.refresh.idle-timeout-seconds` and
    `identity.refresh.max-age-seconds`: a value at the tenant scope (or a narrower one) above
    what the tenant would get without it (its tier's value, else the platform's, else the
    default) is refused with `maxValue`. Platform and tier values are free. `value::check` takes
    the write's scope.
- **`platform.ui-base-url` lands in Phase 1 (X4e)**, platform scope, blank default: blank means
  no "Continue to sign in" link on the claim page; Phase 2 derives a blank value from
  `platform.public-base-url`. An `http` or `https` URL without userinfo, query or fragment; a
  trailing slash is ignored. Spec 04 Appendix A.2 follows.
- **CORS preflights (item 4; spec 09b; spec 11 X20).** `OPTIONS` on `I/oauth2/token`,
  `I/oauth2/revoke`, `I/userinfo`, `I/auth/password/change` and `I/claim-links` only; any other
  path keeps answering `405`. A preflight resolves the tenant from the edge's assertion like every
  route (`401` without it, `404` for an unknown slug), then answers `204` with `Allow: OPTIONS,
  <methods>`. A listed origin (`identity.cors.allowed-origins`) also gets
  `Access-Control-Allow-Origin`, `Vary: Origin`, `Access-Control-Allow-Methods` (the path's
  methods) and `Access-Control-Allow-Headers: Authorization, Content-Type`;
  `Access-Control-Allow-Credentials: true` only on token and revocation, which the refresh cookie
  rides on. An unlisted origin, `null` or no origin gets no CORS header. No
  `Access-Control-Max-Age`: a fixed value would be a hardcoded knob, and the browser default is
  short and safe.
- **Bucket sizes at migrate (item 2).** `provision-identity-buckets` runs before core serves, so
  it reads the platform values with core's own one-shot reader
  (`core_settings::layers::job_registry`, the reader of core's `provision-streams`), not over
  HTTP. A key core lacks answers the package default. kn-identity's crate links `core-settings`
  for this one step; its services still read no core table.
- **`/actuator/info` entries (finding 24).** kn-service lets a service add a member next to
  `build` (`InfoEntry`, `Service::info`), computed per request; `build` is reserved and a
  duplicate key fails the process at start. kn-identity adds
  `identity.directLogin.{allowed, enabled}`: the bootstrap opt-in and the setting's current
  value, two booleans. Spec 01 Q7 is amended.
- **`kn outbox dead` lists every outbox.** kn-core's runner takes the module outboxes the binary
  links (`cli::outbox_with(command, declared, modules)`); `list` shows one listing across them
  with a `schema` column, oldest first, and `replay` / `discard` take the id alone (a
  `Nats-Msg-Id` names one row in one outbox). Simpler for the operator than a `--schema` flag.
- **The test edge lives in kn-dev** (`tools/test-edge`), not kn-identity: every slice's test
  stack uses it, and kn-identity stays a service repo. It signs the `Kn-Assertion` with a fixed,
  well-known test key (kid `veD4shPTKfgmsHcHe8RjM1xmOQdUHPumhmkc8IhRVa8`; the public half is
  `compose/overlays/test.yaml`'s `KN_ASSERTION_PUBLIC_KEYS`) instead of `TestSigner`: the distroless `kn`
  image reads no key file, and a random key differs per process.

**Built.**

- kelta-io/kn-sdk-rust#16 (merged, `v0.11.2`): `Routes::options`, the CORS preflight
  registration (item 4).
- kelta-io/kn-sdk-rust#17 (merged after Craig's review, `v0.11.3`): the declared variables
  (item 1).
- kelta-io/kn-protocol#15 (merged): `x-kn-check` `oidc-clients` and `at-most-inherited` in
  `definition-schema.v1`, the kn-identity package annotated with them, the clients schema
  description, and the package schema with `platform.ui-base-url`.
- kelta-io/kn-core#20 (merged, tagged `v0.14.0`): `load-system-module-packages` installs kn-identity's
  package (owner `module:kn-identity`, 36 `identity.*` definitions) as it installs kn-edge's;
  the two checks; `platform.ui-base-url`; `docs/schema.md` → Module schemas documents the
  `identity` schema's five tables. With it in `kn`, `identity.clients`,
  `identity.direct-login.enabled` and the bucket sizes can be set, so a confidential client can
  exist (item 9).
- kn-dev#56 (merged): `tools/test-edge` (38 tests, its own image and CI workflow),
  `compose/overlays/test.yaml` and `kn/tests/compose.rs › only_the_test_override_allows_direct_login`
  (item 13). `GH_TOKEN=$(gh auth token) docker compose -f compose.yaml -f compose/overlays/test.yaml up
  --build --wait` serves the issuer `http://localhost:8090/auth/{slug}` and the API
  `http://localhost:8090/{slug}/api/…` (port `KN_TEST_EDGE_PORT`). The test edge verifies bearers
  as spec 10 check 8 does, routes `/auth/{slug}/…` to identity and `/{slug}/api/…` to core, and
  answers RFC 8414 metadata at `/.well-known/oauth-authorization-server/auth/{slug}`. It differs
  from kn-edge: a malformed or disguised path answers `404`, where kn-edge answers `400`
  `INVALID_PATH`; and it has no PATs, revocation, route checks, CORS, rate limits or route
  registry (its README lists them). Its own variables are `TEST_EDGE_*`, one
  new (`TEST_EDGE_UPSTREAM_TIMEOUT_MS`, rule 8); no kn binary reads them.
- kelta-io/kn-acceptance#16 (merged): `api/tests/endpoints/oidc.spec.ts` (9 `@contract` cases;
  the contract suite passes 90/90 on today's Kelta, three runs), `api/support/oidc.ts`,
  `directLogin` on `{issuer}/auth/direct-login` (`api/support/auth.ts`), a claim-link first
  admin in `api/support/tenants.ts`, and the Kelta Next suites `acceptance/identity/` (`oidc`,
  `sign-in`, `direct-login`, `claim-links`), `acceptance/platform/identity-bootstrap.sh` and
  `identity-startup.sh`. They read `OIDC_ISSUER`, `OIDC_CLIENT_ID` and `OIDC_ISSUER_BASE`, and
  run when `KN_SLICES` lists `09a`.
- kelta-io/kn-identity#3 (merged after Craig's review): `docs/asvs.json` and the `asvs-map`
  check (Q15). 205 requirement ids in 58 sections of 12 chapters: 117 held by tests (116 in the
  repo, 1 external), 20 by files only, 40 planned only, 28 not applicable. 64 planned parts:
  09b 16, slice 10 2, Phase 2 5, Phase 3 3, Phase 5 26, unscheduled 12 (each named in the file).
  The file adds `files` and `planned` to a requirement, maps the whole V10 chapter, records the
  RSA-2048 floor, and corrects userinfo's audience note (userinfo checks no `aud`).
- kelta-io/kn-identity#4 (merged after Craig's review): the OIDF conformance job (Q2). Crate
  `kn-identity-conformance` runs `migrate`, `bootstrap`, `seed-clients`, `client-secret` and
  `serve` (core and identity in one process behind a TLS test edge with a per-process
  `TestSigner`); `conformance/run.sh` runs the suite (release-v5.3.4, images by digest, runner
  commit `23353b36`) on one Docker network; `.github/workflows/conformance.yml` runs nightly and
  on dispatch. `seed-clients` writes `identity.clients` directly, a test-only shortcut until
  core's settings API can (kelta-io/kn-core#20). Local run: config plan PASSED; basic plan 22
  PASSED, 4 REVIEW (`oidcc-prompt-login`, `oidcc-max-age-1`,
  `oidcc-ensure-registered-redirect-uri`, `oidcc-ensure-request-object-with-redirect-uri`:
  screenshots a human checks), 5 SKIPPED as expected (unsigned request object, `scope-address`,
  `scope-phone`, `scope-all`, `refresh-token` until 09b), 4 WARNING (`oidcc-scope-profile`,
  `oidcc-scope-email`, `oidcc-alternate-happy-flow`, `oidcc-claims-essential`). The pins name
  the suite's public hosts (`registry.gitlab.com`, `gitlab.com`, `gcr.io`). The first run on
  `kn-runner` (dispatched, run 41338790614) gave the same counts and is red: the job's gate
  fails on a WARNING, and the four warnings wait for the claim decision below.
- kelta-io/kn-protocol#19 (merged): the claim decisions in `openapi/identity/oidc.yaml`
  (`claims_parameter_supported: false`, `email_verified`, the profile claims) and the lookup
  answer's `firstName`, `lastName` and `updatedAt`.
- kelta-io/kn-identity#8 (merged after Craig's review, 86c25d8; tagged `v0.3.0` with #9): the
  claim decisions in code, and the conformance gate's accepted warnings
  (`conformance/accepted-warnings.json`).
- kelta-io/kn-core#25 and #26 (merged, tagged `v0.17.0`): `migrate::run_with`,
  `cli::outbox_with` and `cli::streams_with` take the declared variables (item 1); `kn outbox
  dead` lists every outbox the binary links (design call above, kn-core
  `docs/runbooks/outbox.md`); the lookup answer's new members. kelta-io/kn-identity#10 (merged,
  pin only) moved kn-identity to it.
- kelta-io/kn-sdk-rust#18 (merged, `v0.11.4`): `InfoEntry` and `Service::info`. kelta-io/kn-core#28
  (merged, tagged `v0.18.1`) moves kn-core to it.
- kelta-io/kn-identity#11 (open, Craig's review): the preflights (item 4), `config::VARS` and no
  `split_vars` (item 1; the admin commands and the conformance harness too), the platform bucket
  sizes (item 2), the package copy with its `x-kn-check` annotations (byte-identical to
  kn-protocol's again, a test ties each annotation to the check kn-identity implements), and
  `/actuator/info` (finding 24). It moves kn-core to `v0.18.1` and kn-sdk-rust to `v0.11.4`
  together; kn-core `v0.18.0` (kelta-io/kn-core#27) takes the reserved segments as a value, so
  bootstrap's provisioning now also refuses the issuer base's path segment as the first tenant's
  slug (spec 10 Q7).

**Test stack results** (kn on kn-identity `v0.1.0`, before kn-core#20): `api` OIDC contract 9
passed; `acceptance/identity/oidc` 23 passed, 2 failed, 5 skipped; `sign-in` 13 passed, 2 skipped;
`direct-login` 1 passed, 4 skipped; `claim-links` 14 skipped; `identity-bootstrap.sh` 9 passed,
4 skipped; `identity-startup.sh` 9 passed, 1 failed, 1 skipped; the `kn/api` claim case passed.

- Failed: an authorization request whose GET query is about 6 KB or more answers `401`
  (below); the userinfo preflight answers `405` (item 4); `/actuator/info` lacks
  `identity.directLogin.allowed` and `.enabled` (finding 24). The last two are built in
  kelta-io/kn-identity#11.
- Skipped until another slice lands: the claim-link cases, the deactivated user and lockout
  need slice 08's `/api/users`; the `identity.clients` cases and the startup direct-login case
  need kn-core#20 in `kn`; the direct-login cases need `identity.direct-login.enabled`; the
  username cases need an admin with a username; the confidential-client cases need item 9.

**Behavior recorded by the suites.**

- Today's discovery lists `scopes_supported: ["openid"]`; the `@contract` case checks that
  `openid` is listed, which both pass. Kelta Next lists `openid profile email` as §1 says.
- R4 and R16 pass as written. A repeated `state` answers `invalid_request` in the redirect
  without `state` (there is no single value to echo); the case that checks the echoed `state`
  repeats `nonce` instead.
- Test map changes: the CORS case checks the token response's `Access-Control-Allow-Origin`; a
  new case sends the userinfo preflight; the oversized case sends a `POST` body; the
  "client added" case expects `aud` `I/userinfo` for a client without `apiAccess` (spec 10 C34).
- Rows R2, R4, R7, R14, R16 and R25 are also covered by kn-acceptance#8's `@contract` cases
  (Keycloak contract stack); the files do not overlap.

**Open decisions.**

- **The assertion cap and `identity.authorize.max-request-bytes`.** The edge puts the whole
  request URL in the `Kn-Assertion`'s `htu`, and the verifier caps the header at 8 KiB, so a GET
  authorization request near 6 KB is refused with `401` before identity's own size check
  (default 8192, up to 32768). *Recommendation:* the edge answers `414` above a URL length that
  still fits the assertion, and the setting's upper bound drops to that length (specs 09a and
  10; spec 10 owns the edge limit).
- **Claims (decided by Craig 2026-11-01).** The four OIDF warnings, and what changes:
  1. `email_verified` joins userinfo for scope `email`, value `false` (Kelta does not verify
     addresses). Spec p5/03 makes it real: the principal's `emailVerified`.
  2. Scope claims stay out of the code-flow ID token: userinfo serves them, and a client's
     `idTokenClaims` adds claims (the SPA's list keeps today's 7). Clears
     `EnsureIdTokenDoesNotContainEmailForScopeEmail`.
  3. The `claims` parameter is not supported: discovery says `claims_parameter_supported: false`
     and `acr` follows `acr_values` only. (build 2026-11-01) This does not clear
     `EnsureUserInfoContainsName`: `oidcc-claims-essential` requests `name` as an essential
     userinfo claim with scope `openid` alone and checks for it whatever discovery says. The
     conformance gate accepts that condition by name for that module only
     (`conformance/accepted-warnings.json`).
  4. Userinfo returns the `profile` claims Kelta holds (`name`, `given_name`, `family_name`,
     `preferred_username`, `updated_at`); the rest are absent, and the conformance job accepts
     `VerifyScopesReturnedInUserInfoClaims` for them by name.
  The text above (discovery, the claims table, userinfo, C12, Q2) is amended. kn-protocol's
  `openapi/identity/oidc.yaml` and kn-identity's code follow (Craig's review).

**Still open.**

- ~~kelta-io/kn-identity#11 waits for Craig's review; then kn-identity is tagged.~~ Merged after
  Craig's review; tagged `v0.4.0` with kn-core `v0.19.0` (kelta-io/kn-identity#13, pin-only).
- ~~`kn` (kn-dev, `kn/src/identity_commands.rs` untouched): pin kn-core `v0.18.1`, kn-sdk-rust
  `v0.11.4` and that kn-identity tag. `kn::read_config` reads `Bootstrap::from_env_with(&[VARS])`
  and `IdentityConfig::from_env` (no `split_vars`); `kn migrate` calls kn-core's `run_with` with
  `&[VARS]` and hands the `CoreSegments` it gets on to `kn_core::migrate::steps`; `kn outbox`
  calls `outbox_with(command, &[VARS], &[kn_identity::store::outbox_schema()])`; `kn streams`
  calls `streams_with`; `kn_core::service` gets `CoreSegments::new(Some(issuer.path()))`. Then
  the operator commands run in the `kn` container too, and `CLAUDE.md` → All-in-one binary and
  Dev stack drop their notes on kn-sdk-rust `v0.8.1` refusing `KN_IDENTITY_HASH_KEY`.~~ Done
  in kn-dev (`kn` on kn-core `v0.19.0`, kn-sdk-rust `v0.11.4`, kn-identity `v0.4.0`), with
  `config_from` reading `Bootstrap::from_vars_with(…, &[VARS])` and `IdentityConfig::from_vars`
  on the same variables, `kn-migrate` given the issuer base, and a `kn::process` check that
  `outbox dead` accepts `KN_IDENTITY_HASH_KEY` and still refuses an undeclared `KN_*` name.
- ~~The test stack: `tools/test-edge`'s image is published, not only built.~~ Moot (slice p1/10
  wiring, 2026-11-01): the test edge is retired, and the test stack runs the real edge in
  `kn serve`. (The issuer base's segment is reserved by core itself since kn-core `v0.18.0`,
  kelta-io/kn-core#27.)
- ~~The OIDF job has not run since the claim decision merged (last run before kelta-io/kn-identity#8);
  the refresh-token test plan runs after 09b.~~ Passed on kn-identity `v0.4.3` (workflow run
  41395358288, 2026-11-02), `oidcc-refresh-token` included. `seed-clients` gives way to core's settings API
  once `kn-identity-conformance` uses it.

**Fixes after the slice 10 run (2026-11-01).**

- `kn identity-client-secret` runs in a one-off container of `kn-bootstrap` (the `kn`
  container's edge variables make it exit `78`), but `kn-bootstrap` had no
  `KN_IDENTITY_HASH_KEY`, so it exited `78` too. kelta-io/kn-dev#91: one compose anchor gives
  `kn` and `kn-bootstrap` the same dev key (`kn/tests/compose.rs`).
- kn/platform `identity-bootstrap.sh`'s bcrypt case replaced the bootstrap credential, which is
  stored with `force_change` (spec 09b), so sign-in answered `403 credentials_expired`. The
  imported credential now clears the flag (kelta-io/kn-acceptance#33).
