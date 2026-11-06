# P1.09b — Identity sessions: refresh rotation, sign-out and revocation, password change

> **Status:** ✅ Built (2026-11-01). kelta-io/kn-identity#7 merged after Craig's review (8ea0a23, tagged `v0.2.0`); every PR it builds on is merged: kelta-io/kn-sdk-rust#14 and #15 (tagged `v0.11.0`, `v0.11.1`), kelta-io/kn-protocol#13, kelta-io/kn-core#16 and #23, kelta-io/kn-identity#5 and #6 (`v0.1.2`), kelta-io/kn-acceptance#18. `kn` serves kn-identity `v0.2.0` from kelta-io/kn-dev#72 (C10, C18, X10; §9). §9 "As built" lists what differs from the text, marked "(build 2026-11-01)". Spec reviewed 2026-11-01 by the reviewer bot (kn-dev#43 comment 6556827919) and the main Claude session under Craig's delegation: P1–P3, Q1–Q20 and all 23 findings accepted as amended. Security slice: Craig reviews this spec and every kn-identity code PR; none auto-merges.
> **Follow-up (Craig, 2026-11-01):** P4, the sign-out confirmation (C20): ✅ Built. kelta-io/kn-identity#9 merged after Craig's review (86300d3, in `v0.3.0`; `kn` serves it from kelta-io/kn-dev#78, kn-identity `v0.3.1`); kelta-io/kn-protocol#20 and kelta-io/kn-acceptance#21 are merged. §9 items 16–24 record what the build decided. The six Kelta Next C20 cases run once the test stack's `KN_SLICES` lists `09b-p4` (slice 12's gate run). The rest of the slice is unchanged.
> Security slice: the implementation PRs get CODEOWNERS review and are never auto-merged; this
> spec gets the reviewer bot. It builds on spec 09a as reviewed (#42, 🟡 Spec reviewed) and carries spec 06's
> review decisions that bind 09b (R17, findings 1 and 23). Where this spec changes 09a or another
> merged spec, §5 "Mismatches" names the section; the other spec is not edited here.
> (review 2026-11-01, finding 23) Two exceptions, made in the PR that marks this spec reviewed:
> spec 09a is amended now (X5, X8, X9 and the amendments of findings 1, 2, 5, 10 and 19, each marked
> "(spec 09b review 2026-11-01)" there), because 09a is not built yet and would otherwise build
> what this slice deletes; and spec 10 gets one X item with this slice's handoffs (X20, spec 10's
> X19).
> **Repos:** kn-identity; kn-sdk-rust (`kn-revocation`); kn-protocol; kn-dev (the test and dev
> stacks' first access, X10) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** subagent of kn-dev orchestrator session, 2026-11-01
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations
(09a's, plus three):
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`,
`AT/` = `kelta-auth/src/main/resources/templates/`,
`AY` = `kelta-auth/src/main/resources/application.yml`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`UI/` = `kelta-ui/app/src/`.
"Spec 01" to "spec 09a" are the other Phase 1 specs in this folder; their terms (`TenantTx`,
`PlatformTx`, routable, principal, assertion, tenant issuer `I`, client, pending request,
credential, equal work, grant holder, `Secret<T>`, outbox, `kv` family) are used as defined
there. "Spike e" and "spike h" are `spikes/e-oidc-skeleton/` and `spikes/h-no-redis/`
(their `RESULT.md`). "Finding N" next to "review 2026-11-01" is item N of this spec's own
reviewer-bot comment (kn-dev#43, comment 6556827919); every item it changed carries that mark.

## 1. Scope

Inventory rows: `identity.refresh-rotation`, `identity.sessions-signout`,
`identity.password-change`.

09a lets a person sign in. This slice makes a sign-in last as long as it should and end when it
must. It delivers:

- **Refresh** (kn-identity): the `refresh_token` grant with rotation on every use, reuse
  detection that revokes the whole family, idle and absolute lifetimes as settings, and a
  re-check of the user and tenant on every refresh.
- **Grants** (kn-identity): every token kn-identity issues is recorded with the grant it belongs
  to, so any grant can be revoked exactly, together with its live access tokens. (review
  2026-11-01, finding 23) Spec 09a now creates the grant tables and records generation 0 (X5);
  this slice adds refresh families, the revoke procedure and the markers.
- **Revocation at the edge** (kn-identity, kn-sdk-rust): a revoked grant's access tokens are
  written as markers to the NATS KV bucket `KN_REVOCATIONS` through (review 2026-11-01, finding
  4) kn-identity's own outbox and relay (Q4, O2); the edge (slice 10) refuses a marked token
  within 1 s.
- (review 2026-11-01, finding 1) **One lock per user** (kn-identity): every transaction that
  creates a grant, revokes a grant or ends a session takes the user's advisory lock first, so a
  code redemption and a sign-out never interleave.
- **Sign-out** (kn-identity): OIDC RP-Initiated Logout at `I/connect/logout`, the RFC 7009
  revocation endpoint at `I/oauth2/revoke`, and the browser session's idle timeout with a
  throttled touch.
- **Ending access on events** (kn-identity): a user who leaves `ACTIVE` and a tenant that leaves
  `ACTIVE` lose every session and grant; reactivation revives nothing.
- **Password change** (kn-identity): a self-service change API, and the forced change at sign-in
  for a credential flagged `force_change`, which 09a's `kn bootstrap` sets on every bootstrap
  password.

Gate suites moved: the `@contract` rows "refresh grant" and "end-session / logout" of the Phase 1
gate, and the logout part of the gate's auth journeys (`ui/tests/auth/logout.spec.ts`), which also
needs slices 10 and 11.

Out of scope, owned elsewhere:

- **Slice 10:** the edge's revocation view, its readiness and outage behavior (spec 10
  "Revocation view"), and the access-token checks that refuse ID tokens as bearer tokens (spec
  10 R5, C8). This slice needs no new edge route and no new assertion claim ("What other slices
  get"). (review 2026-11-01, findings 2, 3, 5 and 17) Also the `iat` rule, the view's local
  expiry, its staleness gauge and opt-in fail-closed setting, and no logged query strings on
  kn-identity's routes (X20).
- **Slice 11:** kn-shell's refresh (cross-tab lock, adopting a token another tab rotated), its
  sign-out button, and a password-change page (P2). (spec 11 review 2026-11-01, its X16) This
  slice builds the refresh cookie the shell relies on (Refresh cookie, C19).
- **Phase 2:** admin password reset and invites (they end sessions through this slice's revoke
  procedure), PAT revocation markers (`pat.<sha256>` in the same bucket), the password-changed
  email (kn-notify).
- **Phase 5:** the cleanup job for old grants (`identity.authorization-retention`), password
  history and expiry, MFA, SAML single logout, introspection.
- **Later:** a self-service "your sessions" page (P3), front- and back-channel logout.

Dependencies: 09a (sessions, codes, tokens, credentials, the tenant registry, the claim-link
sweep), 06 (principals, lookup, `kn.inval.principal`), 05 (the outbox, the `kv` family,
`KN_INVAL`, `KN_CONFIG`), 04 (settings), and slice 10 for the edge's view and the black-box
edge checks. Until slice 10 lands, the Kelta Next suites run on 09a's test stack (09a §6).
(slice p1/10 wiring, 2026-11-01) Slice 10 has landed in `kn serve`: the test stack is the dev
stack with the real edge, and the test edge is retired.
`specs/p1/README.md` lists only 09a and spike h (X16). (review 2026-11-01) Done in the review
PR: the row lists 09a, 04, 05 and 06.

### Terms

| Term | Meaning |
|---|---|
| browser session | 09a's session: the cookie, the KV key `u.<tenantId>.<userId>.<sha256(id)>` and its public `sid`. It lets the authorization endpoint answer without the password form (SSO). Short-lived. |
| grant | One authorization of one client for one user: the row of `identity.grant` made when a code is redeemed or a direct login succeeds. A **family** is a grant's chain of refresh tokens. |
| grant token | One issue of tokens for a grant: an access token (its `jti`) and, for a client with refresh tokens, a refresh token (its SHA-256). A row of `identity.grant_token`. Generation 0 is the code redemption; each refresh adds the next. |
| rotate | Spend a refresh token: mark its row rotated and issue the next generation. |
| reuse | Presenting a refresh token that was already rotated. It revokes the whole grant (C1), and ends its session with every grant bound to it (spec p2/11 C19). |
| revoke a grant | Set `revoked_at` on the grant and write a marker for each of its live access tokens, in one `TenantTx` (the revoke procedure below). Its refresh tokens then answer `invalid_grant`. |
| end a session | Purge a browser session's KV key and revoke the grants bound to its `sid`. |
| marker | A KV entry `j.<jti>` in `KN_REVOCATIONS`: "this access token is revoked". It lives until the token's expiry plus 120 s. |
| revocation view | The edge's in-memory set of markers, fed by a KV watch (spike h §3). |
| flagged credential | A credential with `force_change = true`: its owner must set a new password before a sign-in completes. |
| change ticket | A single-use id that binds the forced-change form to the sign-in that showed it. |
| user lock | (review 2026-11-01, finding 1) `pg_advisory_xact_lock` on a 64-bit key derived from (tenant id, user id), taken first in a `TenantTx`, before any row lock. Code redemption, direct login, refresh step 9, the revoke procedure's callers and every session purge take it. A `UserLock` value proves it is held: `revoke_grants` and the session purge take one, so a path without the lock does not compile. |
| kn-identity's outbox | (review 2026-11-01, finding 4) spec 05's outbox tables in schema `identity`, drained by kn-identity's own relay (Q4, O2). |

### Two lifetimes

A browser session and a grant are separate things with separate lifetimes (Q1):

| | Browser session | Grant (refresh family) |
|---|---|---|
| Lets the user | sign in again without the password (SSO), and be signed out by end-session | keep calling APIs from one client (refresh) |
| Stored | NATS KV `KN_IDENTITY_SESSIONS` (09a) | Postgres `identity.grant`, `identity.grant_token` |
| Idle limit | `identity.session.idle-timeout-seconds` (1800, Q8) | `identity.refresh.idle-timeout-seconds` (2592000 = 30 days, today's value) |
| Absolute limit | `identity.session.max-age-seconds` (28800, 09a) | `identity.refresh.max-age-seconds` (7776000 = 90 days, P1) |
| Kept alive by | the authorization endpoint using it (throttled touch) | each refresh (the new token gets a fresh idle window, never past the absolute limit) |
| Ends when | a limit passes, end-session, password change, reuse of one of its grants, the user or tenant leaves `ACTIVE` | a limit passes, its session is **ended** (not when it idles out), reuse, `/oauth2/revoke`, password change, the user or tenant leaves `ACTIVE`, code reuse |

A grant made in a browser session records the session's public `sid` (`session_sid`). Ending
the session revokes every grant bound to that `sid`. A session that simply runs out does not
revoke its grants: the SPA keeps working on its refresh token, as today (refresh never needed
the HTTP session, `A/config/ConnectedAppRegistrar.java:113-125`).

### OIDC contract additions (external; ROADMAP Guiding rule 1)

Paths are relative to the tenant issuer `I` (09a C1).

| Method | Path | Does |
|---|---|---|
| POST | `I/oauth2/token` | adds `grant_type=refresh_token` (below). |
| POST | `I/oauth2/revoke` | RFC 7009 revocation (below). `Cache-Control: no-store`. CORS like the token endpoint ((spec 11 review 2026-11-01) credentials included for a listed origin, Refresh cookie). |
| GET, POST | `I/connect/logout` | RP-Initiated Logout 1.0 (below). |
| POST | `I/change-password` | The forced-change form's post (below). Not external contract. |
| POST | `I/auth/password/change` | Self-service password change with a bearer access token that kn-identity verifies itself, as at userinfo (below). CORS like userinfo. Not external contract. |

**Discovery** gains exactly: `refresh_token` in `grant_types_supported` (now
`[authorization_code, refresh_token]`); `revocation_endpoint` = `I/oauth2/revoke`;
`revocation_endpoint_auth_methods_supported` = `[client_secret_basic, client_secret_post,
none]`; `end_session_endpoint` = `I/connect/logout`. Everything else stays as 09a lists it
(X9). (review 2026-11-01, finding 23) Applied to spec 09a's discovery in the review PR.

**Code redemption** (09a's token endpoint; (review 2026-11-01, findings 1, 2, 10 and 23) 09a as
amended by this review builds all of it except the refresh token, X5). After 09a's checks on
the code (client, redirect URI, PKCE, expiry), in one `TenantTx` of the code's tenant:

1. Take the user lock.
2. Re-read the browser session whose key hash the code holds (09a's code value). A missing key,
   a value past `expiresAt` or the idle limit, or a `publicSid` other than the code's →
   `400` `invalid_grant`, and nothing is issued (the session cannot come back, so the unused
   code stays useless).
3. The user check, as at 09a's authorization endpoint (step 3, as amended): principal
   `ACTIVE`, the session's `userType`, and the session's `createdAt` not earlier than the
   principal's or the tenant's `statusChangedAt` (The rule). A failure purges the session key
   and answers `400` `invalid_grant`. A core failure or timeout answers `503`
   `temporarily_unavailable` and leaves the code unused.
4. Insert the grant (client, user, `session_sid` from the code, scope, `auth_time`, `acr`,
   `code_hash` = the code's SHA-256) and its generation-0 grant token (the access token's `jti`
   and expiry; for a client with `refreshTokens`, a new refresh token's hash and expiry). The
   tokens' `iat` is the transaction's `now()` (finding 2).
5. Mark the code redeemed with the grant id in its KV value (09a's compare-and-swap).
6. Commit. The response adds `refresh_token` for a client with `refreshTokens`. (spec 11
   review 2026-11-01, its X16) For a client with `refreshTokenCookie` it sets the refresh cookie
   instead and adds `refresh_expires_in` (Refresh cookie below).

Because every path that ends sessions or revokes grants by session or by user takes the same
lock before its purge, a redemption either commits first, and the revoke then sees its grant,
or runs after the purge and finds no session (finding 1).

A second use of a redeemed code revokes its grant (reason `code-reuse`, under the user lock),
which covers every token refreshed from it too (C11; 09a C13 as amended). (finding 10) Two
redemptions of one code at once: the second's insert waits on `code_hash`'s unique index, or
its compare-and-swap fails. It rolls back, revokes the grant with that `code_hash` in a new
`TenantTx` (user lock), and answers `invalid_grant`; so both end, as RFC 6749 §4.1.2 asks.

**Refresh grant** (`grant_type=refresh_token`). Checks run in this order:

1. Client authentication, as 09a's token endpoint: a public client sends `client_id` and no
   secret; a confidential one authenticates with its secret. No `client_id` and no credentials,
   or an unknown client → `401` `invalid_client`; a repeated `client_id` → `400`
   `invalid_request` (R5).
2. The client has no `refreshTokens` → `400` `unauthorized_client`.
3. `refresh_token` missing or empty → `400` `invalid_request`. (spec 11 review 2026-11-01,
   its X16) For a client with `refreshTokenCookie`, the Refresh cookie checks run here instead,
   and the presented token is the cookie's.
4. Find the grant token by the SHA-256 of the presented value, in the request tenant's
   `TenantTx`, without a lock. None → `400` `invalid_grant`, nothing else.
5. The grant belongs to another client → `400` `invalid_grant`; `security` line
   `refresh.client_mismatch`; nothing revoked.
6. The grant is revoked → `400` `invalid_grant`; `security` line
   `refresh.revoked_grant_presented`. The token is rotated → **reuse**, under the user lock and in one
   transaction: revoke every grant bound to the grant's session (reason `refresh-reuse`; spec p2/11
   C19), or the grant alone when it has no `sid`; if that revoked nothing, a concurrent presentation won,
   and this one writes no event and no line. Otherwise enqueue the audit event, list and purge the
   session, then commit. A session already gone is not an error; a failed listing or purge fails the
   reuse, so the next presentation retries. `security` line `refresh.reuse_detected`, `400` `invalid_grant`. The token's
   or the grant's refresh expiry has passed → `400` `invalid_grant`.
   (review 2026-11-01, finding 11) Steps 4, 5 and 6 answer the same body, `error_description`
   included, so the answer does not tell a live family from a dead or foreign one.
7. `scope` present and not a subset of the grant's scope → `400` `invalid_scope`. A subset
   narrows only the new access token; the grant keeps its scope (RFC 6749 §6, R15).
8. The user: `GET /internal/principals/{tenantId}/{userId}`. `404`, `status` other than
   `ACTIVE`, or a `statusChangedAt` later than the grant's `created_at` (the user was inactive
   at some point since this sign-in, X17) → revoke the grant (reason `user-inactive`), `400`
   `invalid_grant`. The same comparison with the tenant's `statusChangedAt` from kn-identity's
   registry → revoke (reason `tenant-inactive`), `invalid_grant`. Then
   `POST /internal/users/lookup {tenantId, login: <principal email>}` for the claims (09a's
   lookup, with `profileName` per 09a X1); `404` or another `userId` → the same revoke and
   `invalid_grant`. A call that fails or exceeds `identity.core-call.timeout-ms` → `503`
   `{"error":"temporarily_unavailable"}` with `Retry-After: 1`, and nothing is spent (R4, Q11).
   No database lock is held during these calls.
9. One `TenantTx`: (review 2026-11-01, finding 1) take the user lock; `SELECT … FOR UPDATE`
   the grant token and its grant; re-check steps 6 (a concurrent rotation is now a reuse) and
   the revocation; insert the next generation (new access `jti`; new refresh token; its expiry
   = the earlier of now + `identity.refresh.idle-timeout-seconds` and the grant's
   `refresh_expires_at`); set the presented token's `rotated_at`; raise the grant's
   `expires_at` (Storage); commit. (finding 2) `now` and the tokens' `iat` are the transaction's
   `now()`.
10. `200` with `access_token`, `token_type` `Bearer`, `expires_in`, `refresh_token`, `scope`
    and, when the access token's scope holds `openid`, `id_token`; `Cache-Control: no-store`,
    `Pragma: no-cache`. (spec 11 review 2026-11-01, its X16) For a client with
    `refreshTokenCookie`, the new refresh token goes in the cookie and the body has
    `refresh_expires_in` in place of `refresh_token`.

A tenant that is not routable never reaches step 1: the edge and kn-identity answer `404` for
its issuer (09a Topology 3), and the tenant sweep has revoked its grants (below). Only `401` and
`400` `invalid_grant` mean "this refresh token is dead"; every transient failure answers `5xx`
(R4).

**Tokens from a refresh.** The access token has 09a's claims (R16 there), a new `jti`, and the
claims re-read in step 8. The ID token keeps `iss`, `sub`, `aud`, `azp`, `auth_time`, `acr` and
`sid` (the grant's `session_sid`, absent for a grant without one) of the original
authentication, has a new `iat`, `exp` and `at_hash`, carries no `nonce` (OIDC Core §12.2), and
takes the scope's and client's claims from current data.

**Refresh tokens.** 32 bytes from the OS CSPRNG, base64url (43 characters). Only their SHA-256
is stored (`identity.grant_token.refresh_hash`, read as `Secret<[u8; 32]>`). No grace window:
a token works exactly once (Q5). (review 2026-11-01, finding 6) A presented refresh token is a
`Secret<String>` from parsing on (Secrets).

**Refresh cookie** ((spec 11 review 2026-11-01, its X16 and Q11; C19) for a client with
`refreshTokenCookie`, which is the seeded platform SPA). The refresh token never reaches script:
kn-identity keeps it in an `HttpOnly` cookie on the tenant issuer's `/oauth2/` path, so an XSS
on the app origin can take a 1-hour access token but not the refresh family.

- **Name and attributes.** `__Secure-kn_rt`, `HttpOnly`, `Secure`, `SameSite=Strict`,
  `Path=<path of I>/oauth2/`, no `Domain`, `Max-Age` = the seconds until the token's refresh
  expiry. On an `http` loopback issuer base (dev and test stacks) the name is `kn_rt` and
  `Secure` is left out, as 09a's session cookie drops its prefix there (09a C30). One cookie per
  tenant and browser: a new one replaces the old.
- **Set** by code redemption (step 6) and by every refresh (step 10), holding the new token. The
  body has no `refresh_token`; it adds `refresh_expires_in` (seconds until the refresh expiry),
  so the client knows when its session ends without seeing the token.
- **Origin.** Every token-endpoint and revocation request of such a client, once client
  authentication has named it, must carry an `Origin` that is `I`'s own origin or listed in
  `identity.cors.allowed-origins`; otherwise `400` `invalid_request`, and nothing is read,
  redeemed or spent. Browsers send `Origin` on every `fetch` `POST`, and `SameSite=Strict` keeps
  the cookie off cross-site requests, so a page on another site can neither send nor spend it.
  This is why 09a Topology 2 requires the issuer to be same-site with the app.
- **Read** by the refresh grant and the revocation endpoint only (the path keeps the browser
  from sending it anywhere else). At the refresh grant the token comes from the cookie alone: a
  `refresh_token` parameter, or no cookie, → `400` `invalid_request`, so a refresh token never
  travels where script reads it. At revocation, no `token` revokes the cookie's grant; a `token`
  that is an access token works as before; any other `token` → `400` `invalid_request`.
- **CORS.** The token and revocation endpoints answer a listed origin with
  `Access-Control-Allow-Origin` (that origin), `Access-Control-Allow-Credentials: true` and
  `Vary: Origin`, preflights included. No other kn-identity route sends
  `Access-Control-Allow-Credentials` (09a R24).
- **Cleared** (same name and path, `Max-Age=0`) when the refresh grant answers `400`
  `invalid_grant` (reuse detection included), when a revocation read it, and by end-session
  under the condition that clears the session cookie (End-session, finding 12). A cookie left
  behind is dead: end-session revoked its grant (C6), and the next refresh answers
  `invalid_grant` and clears it.
- **Not external contract.** A client without the flag keeps the refresh token in the body (R2);
  the flag is client data (rule 1).

**Revocation endpoint** (`POST I/oauth2/revoke`, form `token`, optional `token_type_hint`):

1. Client authentication as at the token endpoint; a public client sends `client_id`. Missing
   or unknown client → `401` `invalid_client`.
2. `token` missing → `400` `invalid_request`. (spec 11 review 2026-11-01, its X16) For a client
   with `refreshTokenCookie`, the Refresh cookie rules apply instead: the `Origin` check, no
   `token` reads the cookie, and a `token` that is not an access token is refused.
3. A value of three dot-separated parts is read as an access token: header `typ` `at+jwt` (an
   ID token has none; 09a review decision 1, spec 10 R5), RS256 with a published key, `iss` =
   `I`, expiry ignored; its grant token is found by `jti`. Any other value is read as a refresh
   token and found by its SHA-256.
   `token_type_hint` is ignored: the two shapes cannot be confused.
4. Not found, unverifiable, an ID token, or already revoked → `200`, empty body (RFC 7009 §2.2).
5. Issued to another client → nothing revoked, `security` line `revocation.foreign_client`
   (Q7). (review 2026-11-01, finding 11) A confidential client that authenticated with its
   secret gets `400` `invalid_request` ("token was issued to another client"). A public caller
   gets `200` with an empty body, like step 4: anyone can send a public `client_id`, so a
   different answer would tell a token holder whether its family is live without spending it.
   This deviates from RFC 7009 §2.1 for public clients, on purpose.
6. Otherwise revoke the whole grant (reason `client-revoke`, under the user lock) → `200`,
   empty body (Q6). (spec 11 review 2026-11-01) A revocation that read the refresh cookie clears
   it, whatever it answers.

(review 2026-11-01, finding 6) `token` is a `Secret<String>` from parsing on.

**End-session** (`GET` or `POST I/connect/logout`; parameters `id_token_hint`, `client_id`,
`post_logout_redirect_uri`, `state`; `ui_locales` and `logout_hint` are accepted and ignored).
Every check runs before any effect:

1. A repeated parameter → error page.
2. `id_token_hint` missing → the sign-out confirmation below (P4, C20) instead of the steps that
   follow. (Today, and before P4: the error page, R10.)
3. The hint must verify with the tenant's published keys, have `iss` = `I`, and not have the
   header `typ` `at+jwt` (an access token is not a hint). Expiry is ignored and a hint whose grant is
   revoked is accepted (OIDC RP-Initiated Logout §2: the OP need not refuse an expired hint).
   Otherwise → error page.
4. `client_id`, when sent, must be in the hint's `aud`. The client is `client_id`, else the
   hint's `azp`.
5. `post_logout_redirect_uri`, when sent, must pass that client's post-logout rule (Clients
   below); a client with no rule refuses every URI. Otherwise → error page.

Then the effect, in one `TenantTx` of the issuer's tenant:

- (review 2026-11-01, finding 1) take the user lock of the hint's `sub`;
- the sessions to end: the hint's `sid` session of the hint's `sub` (found by listing the user's
  KV keys, spike h decision 4), and the browser's own cookie session when it belongs to the
  same `sub` (the cookie names the user, 09a Sessions). The hint's session is found without the
  cookie, so a cross-site `POST`, which a `SameSite=Lax` cookie does not join, still ends it;
- revoke every grant whose `session_sid` is one of those sessions' `sid`s (reason `sign-out`);
- purge the KV keys of those sessions, (review 2026-11-01, finding 7) unconditionally: no
  expected sequence, so a concurrent touch never fails the sign-out (Browser sessions);
- commit, `security` line `end_session.completed` (tenant, user, `sid`s, number of grants), and
  (review 2026-11-01, finding 12) clear the tenant's session cookie (09a's name and attributes,
  `Max-Age=0`) only when it holds an anonymous id or a session of the hint's `sub`. A cookie
  of another user's session is left alone with no `Set-Cookie`: otherwise a cross-site
  top-level `GET` with the attacker's own valid hint would delete the victim's cookie
  (`SameSite=Lax` honors a `Set-Cookie` on a top-level navigation). (spec 11 review 2026-11-01,
  its X16) Under the same condition it also clears the tenant's refresh cookie (Refresh cookie).
  End-session lies outside that cookie's path and never reads it; the grants it revokes include
  the one behind the cookie whenever the browser's SPA sent the hint.

A KV purge or the commit that fails answers `503` with the error page ("Sign-out did not finish.
Try again."); a retry with the same hint finishes it (Q12). Success: with a
`post_logout_redirect_uri`, `302` to it with `state` added to its query when sent; without one,
`200` with the "Signed out" page (title "Signed out — Kelta Platform", text "You are signed
out."). The error page is `400`, title "Sign-out error", `p#error`, and never redirects (R11). A
browser session of another user than the hint's `sub` is left alone. Every page carries 09a's
security headers; (review 2026-11-01, finding 15) the "Signed out" page and the error page have
no form, so their `form-action` is `'none'`.

(review 2026-11-01, findings 6 and 17) `id_token_hint` is already one of 09a's in-transit
secrets. A `GET` puts it in the query string, so neither kn-identity nor the edge logs or traces
the query string of a kn-identity route (spec 10 handoff, X20), and kn-shell signs out with a
`POST` form (slice 11; RP-Initiated Logout §2 allows it). `GET` stays for other relying parties.

**Sign-out confirmation** (P4, Craig 2026-11-01; C20). RP-Initiated Logout 1.0 §2: the OP must
ask the user when no `id_token_hint` is sent. End-session without a hint ends nothing until the
user confirms in this browser.

- **Checks**, before any page; each failure is the error page (`400`): step 1 (a repeated
  parameter); a `post_logout_redirect_uri` needs a `client_id` of a client of the issuer's tenant
  (without a hint nothing else ties the URI to a client, RP-Initiated Logout §3) and must pass
  that client's post-logout rule (Clients below). A `client_id` alone is not checked, as with a
  hint (§9, item 9).
- **The page** (`GET` or `POST I/connect/logout` without a hint): `200`, title "Sign out —
  Kelta Platform", text "Do you want to sign out?", one form posting to
  `I/connect/logout/confirm` with a hidden `logout_request` and `button#submit` "Sign out". There
  is no cancel control: the user leaves the page. The request stores a sign-out ticket
  `l.<sha256(ticket)>` in `KN_IDENTITY_TICKETS` (value: tenant, the browser's cookie hash,
  `client_id`, the checked `post_logout_redirect_uri`, `state`), with the bucket's TTL. A browser
  without the tenant's session cookie first gets an anonymous id, as 09a's sign-in form does, so
  the ticket always has a binding. The page carries 09a's security headers with `form-action
  'self'` and `frame-ancestors 'none'` (a confirm button must never be framed).
- **`POST I/connect/logout/confirm`.** `logout_request` is a `Secret<String>` from parsing on,
  and the body is never logged or traced. An unknown, used or expired ticket, or a browser whose
  cookie does not hash to the ticket's binding → the error page, `400`, nothing ended. A
  cross-site post carries no `SameSite=Lax` cookie, so it fails here. Otherwise take the ticket
  with a purge at the revision read, then End-session's effect for the browser's own cookie
  session only: the user lock of that session's user; revoke the grants bound to its `sid`
  (reason `sign-out`); purge its KV key; commit; `security` line `end_session.completed` with
  `confirmed: true`; clear the session cookie and the refresh cookie. An anonymous cookie ends
  nothing and still succeeds. A KV purge or commit that fails answers `503` as above; the ticket
  is spent, so the user starts again.
- **Success:** with the ticket's `post_logout_redirect_uri`, `302` to it with `state` added
  when sent; otherwise `200` with the "Signed out" page.
- End-session with a valid hint still signs out without asking (above). kn-shell always sends
  the hint, so its users never see this page.

### The revoke procedure

One function, used by every path that ends access: `revoke_grants(&mut TenantTx, &UserLock,
selector, reason) -> Revoked`. (review 2026-11-01, finding 1) The caller holds the user lock of
the user whose grants it revokes; every selector names one user.

1. `UPDATE identity.grant SET revoked_at = now(), revoke_reason = $reason WHERE <selector> AND
   revoked_at IS NULL RETURNING id`. Selectors: one grant; the grants of a `session_sid`; the
   grants of a user; the grants of a user except one. (review 2026-11-01, finding 1) The tenant
   selector is gone: the tenant sweep applies the user selector to each user (Ending access).
2. `SELECT access_jti, access_expires_at FROM identity.grant_token WHERE grant_id = ANY($ids)
   AND access_expires_at > now() - interval '120 seconds'`.
3. For each row, `kn_revocation::enqueue_access_revoked(&mut tx, jti, exp)`: one row of
   (review 2026-11-01, finding 4) kn-identity's outbox, `kv` family (spec 05), with subject
   `$KV.KN_REVOCATIONS.j.<jti>`, body `{"revokedAtMs": <now>, "expiresAtMs": <exp + 120 s>}`
   (milliseconds; spec 10's marker value), header `Nats-TTL: <ttl>s`, partition key
   `(KN_REVOCATIONS, j.<jti>)`. (review 2026-11-01, finding 3) `ttl` = max(1, ceil(exp + 120 s
   − now)) whole seconds, with `now` the transaction's `now()` (the clock of step 2's filter),
   so the server never gets `0s` or a negative TTL, which it refuses and the relay would retry
   for ever.
4. The caller commits through kn-identity's `Outbox::commit` (spec 05's `kn_outbox::commit` on
   kn-identity's outbox). After commit, one `security` line `grant.revoked` per grant (tenant,
   user, client, grant id, reason, markers written).

A rolled-back transaction leaves no marker and revokes nothing (spec 05 C1). Reasons:
`sign-out`, `refresh-reuse`, `code-reuse`, `client-revoke`, `password-change`, `user-inactive`,
`tenant-inactive` (a `CHECK` list; Phase 2 adds `admin-reset`).

### Revocation reaches the edge

- **Bucket** `KN_REVOCATIONS` (X4): a KV bucket with per-key TTL (`allow_msg_ttl`, NATS ≥ 2.11),
  delete markers on expiry so watchers see a key end (spike h decision 1), history 1, file
  storage, replicas 3 in production, duplicate window 2 min, `max_age` 86520 s: the longest
  access-token lifetime 09a allows (`accessTokenTtlSeconds` ≤ 86400) plus the markers' 120 s
  margin. So the bucket bounds every key, as 09a's KV rules ask, and never cuts a marker short;
  a shorter bucket age would revive a revoked token. Declared in `kn-nats`'s
  list and created by `kn migrate` (spec 05 Streams contract). (review 2026-11-01) Spec 10's
  review (its X17) makes slice 10 the owner of the declaration, with these parameters; if 09b
  is built first, its build adds the same declaration and slice 10 keeps it. Either way this
  slice only writes to the bucket.
  (review 2026-11-01, finding 3) The `max_age` is computed in code from 09a's upper bound on
  `accessTokenTtlSeconds` plus 120 s, and is **not a setting**: the declaration opts out of
  spec 05's `events.stream.<slug>.max-age-ms`, and `provision-streams` and `streams sync` set
  the server's value back when it differs (they never keep a lower one). A unit test ties the
  two bounds. `max_bytes` and `max_msgs` are unlimited (−1) and the discard policy is `new`,
  never `old`: no burst, such as a tenant sweep, can evict a live marker. The TTLs bound the
  bucket's size. (finding 4) `kn migrate` creates it, and kn-identity's `serve` (and kn-edge's,
  spec 10) is not ready until it exists, as for spec 05's streams.
- **Keys:** `j.<jti>` for a revoked access token (this slice); `pat.<sha256>` for a revoked PAT
  (Phase 2, core). The key grammar, the marker schema and the enqueue helpers are
  `kn-revocation` (kn-sdk-rust), generated from kn-protocol (§7).
- **Writers:** only an outbox relay. (review 2026-11-01, finding 4: Q4 reversed, O2)
  kn-identity enqueues its markers on its own outbox in the revoking `TenantTx`, and its own
  relay publishes them (kn-identity's outbox, below). Core's relay publishes the `pat.` markers
  of Phase 2 from core's outbox. kn-identity's NATS permissions allow it to publish only
  `$KV.KN_REVOCATIONS.j.>` there, besides its own buckets.
- **Readers:** kn-edge, through `kn_revocation::RevocationView`: `watch_with_history` replay of
  every key, then live changes; the watch is recreated from the last revision on every reconnect
  (spike h §3); a marker is dropped locally at its `expiresAtMs` even if no delete arrives
  (spec 10 "Revocation view"). (review 2026-11-01, finding 3) The view also **keeps** a `j.`
  entry until its `expiresAtMs` on the edge's own clock when the server's delete marker arrives
  earlier (a writer clock ahead of the edge's), so the 120 s margin needs to cover only the
  edge's skew (X18, X20).
- **Bound.** (review 2026-11-01, finding 4) While Postgres, NATS and kn-identity's relay are up
  and kn-identity's outbox is draining (its oldest row younger than 1 s), every edge replica
  refuses a revoked access token within 1 s of the revoking commit, p99: the commit wakes the
  relay of the same process (the 100 ms poll covers a partition another replica holds), then a
  JetStream publish and the watch fan-out, measured at 0.44 ms p99 in spike h. Markers never
  queue behind core's events. A sweep that revokes thousands of tokens at once may pass the
  bound for its own markers. kn-outbox's `kn.outbox.lag_seconds` on kn-identity's relay is the
  marker's age at publish. The same check runs without delay at userinfo, refresh and the
  password-change call, which read the grant in Postgres (C11).
- **Outage.** (review 2026-11-01, finding 5) During a NATS or kn-identity relay outage the
  markers wait in the outbox and arrive within 1 s of recovery, and the edge keeps enforcing
  the markers it holds. A token revoked during the outage (by `/oauth2/revoke`, reuse, sign-out
  or a password change, which keep working on Postgres alone) passes the edge for the outage's
  length plus 1 s, but never past its own expiry: at most 3600 s for a client with
  `refreshTokens` (09a's client validator, as amended) and at most 86400 s for a client without
  (SPA 1 h, CLI 15 min as seeded). A deactivation is bounded separately by the edge's principal
  cache (spec 10, 300 s). The edge measures how stale its view is
  (`edge_revocation_view_staleness_seconds`, with an alert), and an operator who prefers
  failing closed sets `edge.revocation.max-stale-seconds` (X20).
- **What the edge does with it** is slice 10's, and spec 10 as merged does it: refuse a token
  whose `jti` is marked like an invalid token (Access tokens step 11); stay not ready until the
  replay finished; keep enforcing the markers it holds while NATS is down. One limit comes from
  here: the edge's clock skew on `exp` must stay at most 60 s, inside the markers' 120 s margin
  (X18). (review 2026-11-01, findings 2, 3 and 5) The rest of slice 10's part is X20: the `iat`
  rule against `statusChangedAt`, the view's local expiry above, the staleness gauge and
  `edge.revocation.max-stale-seconds`.

### kn-identity's outbox (review 2026-11-01, finding 4)

Q4 is reversed: kn-identity has its own outbox and relay (O2), built on spec 05's `kn-outbox`
crate. No outbox or relay code is copied.

- **Tables.** Spec 05's outbox tables (Outbox contract: the tenant and platform queues, their
  dead tables and `outbox_partition`) in schema `identity`, from the same DDL, written out once
  in a kn-identity migration and checked by `kn_outbox::testing::check_queue_tables` for that
  schema. The migration inserts 16 `outbox_partition` rows. Only the tenant queue is used: every
  marker is written in a `TenantTx`. kn-identity writes no core table (09a C21 stands).
- **kn-sdk-rust.** `kn-outbox` names its tables without a schema today; it gains the queue
  schema as a parameter of `Outbox` and `Relay` (X3).
- **Relay.** Every kn-identity `serve` process (and the all-in-one `kn`) runs kn-outbox's
  `Relay` over schema `identity`, publishing on kn-identity's NATS connection, with its
  permissions. Its settings mirror spec 05's relay settings in kn-identity's namespace
  (Settings). A drain task that ends is a critical background task (spec 01 C18).
- **Isolation.** A missing or full bucket, or a permission error, stalls only kn-identity's
  relay. Core's partitions never block on a marker, and markers never wait behind a bulk import's
  record events.
- **Operations.** kn-outbox's metrics, with the outbox named in an attribute, and spec 05's
  alerts on this outbox too: a dead row, or an oldest row older than 60 s. The 09b build wires
  `kn_outbox::dead` (list, replay, discard) for this schema into `kn`, next to `kn-core outbox
  dead`. A marker is a few hundred bytes, so `MaxPayloadExceeded`, the only error that
  dead-letters, does not happen in practice.
- **Finding 18 is moot.** kn-identity's relay publishes with kn-identity's own NATS permissions
  (`$KV.KN_REVOCATIONS.j.>` and its own buckets), so nothing kn-identity enqueues can reach a
  core subject or a `pat.` key, and kn-identity has no access to core's outbox.

### Browser sessions (09a's, extended)

- **Value.** 09a's `{publicSid, authTime, acr, userType, createdAt, expiresAt}` gains
  `touchedAt`. `expiresAt` stays the absolute end (`createdAt` + `identity.session.max-age-seconds`).
  (review 2026-11-01, finding 2) `createdAt` is the database's `now()` of the sign-in's
  `TenantTx` (09a Sessions, as amended), so it shares a clock with `statusChangedAt` (X17).
- **Idle and absolute.** A session is valid while `now < touchedAt + idle` and `now <
  expiresAt` (idle read from the tenant's effective value when the session is read). The read
  path checks both, as 09a's KV rules require ("expiry is in the value"); the KV TTL, min(idle,
  `expiresAt` − now), is cleanup only.
- **Touch.** Only the authorization endpoint uses a session, and it touches it: when
  `now − touchedAt ≥ idle / 10`, a raw JetStream publish of the new value with
  `Nats-Expected-Last-Subject-Sequence` (the revision read) and `Nats-TTL`, as 09a's code
  redemption does (the KV client's `update` takes no TTL); on a wrong-sequence answer re-read
  and retry once, then give up (the touch is best effort; spike h decision 3). Refresh,
  userinfo and the token endpoint never touch a session. (review 2026-11-01, finding 7) A touch
  never creates a key: the retry writes only when the re-read returns a live value with the
  same `publicSid` and `expiresAt` still ahead. A missing, deleted or purged key ends the
  request as "no session", so a touch racing a sign-out cannot bring the session back.
- **Listing.** "The sessions of user U" is a headers-only listing of `u.<tenantId>.<U>.>` plus
  a read of each value (spike h decision 4). It is used only by end-session, password change,
  refresh reuse and the two sweeps, never on a hot path.
- **Ending** a session purges its key inside the transaction that revokes its grants, before
  the commit (Q12). (review 2026-11-01, findings 1 and 7) That transaction holds the user lock,
  and the purge is unconditional: no expected sequence.

### Ending access: who ends what

| Trigger | Sessions ended | Grants revoked (reason) | Where |
|---|---|---|---|
| End-session | the hint's `sid` session, and the browser's own session of the same user | grants bound to those `sid`s (`sign-out`) | `I/connect/logout` |
| `/oauth2/revoke` | none | the token's grant (`client-revoke`) | revocation endpoint |
| Refresh reuse | the grant's session | every grant bound to that `sid` (`refresh-reuse`) (spec p2/11 C19) | refresh step 6 or 9 |
| Code reuse | none | the code's grant (`code-reuse`) | token endpoint |
| Self-service password change | (review 2026-11-01, finding 13) every session of the user, the caller's included | every grant of the user except the caller's (`password-change`) | below |
| Forced change completed | every session of the user | every grant of the user (`password-change`) | below |
| User leaves `ACTIVE` (or is gone), or changed status since | every session of the user (created before the change) | every grant of the user (created before the change) (`user-inactive`) | `kn.inval.principal.<userId>` |
| Tenant leaves `ACTIVE` (or is gone), or changed status since | every session of the tenant (created before the change) | every grant of the tenant (created before the change) (`tenant-inactive`) | `kn.config.tenants.>` |
| Refresh finds the user or tenant inactive, or changed in status since the grant | none | the grant (`user-inactive` or `tenant-inactive`) | refresh step 8 |

**The rule.** A grant or browser session created before its user's or its tenant's last status
change is dead. Core stamps `statusChangedAt` in the write that changes a user's or a tenant's
status and returns it with the principal and the tenant (X17). (review 2026-11-01, finding 21)
A database trigger sets it, so no write path can forget it (X17). This makes the handlers below
exact without reading the status at the moment of the event, and closes the race of a
deactivation undone before the event is handled.

(review 2026-11-01, finding 1: the premise reworded) A grant or session **can** still be created
after a deactivation: a code redeemed in the gap before kn-identity's registry or a sweep sees
it, or a sign-in in that gap. While the user or tenant stays inactive, every use of it is
refused by status (refresh, userinfo, the edge, the user check). The reactivation then stamps a
`statusChangedAt` later than its creation, so the rule ends it for good.

(review 2026-11-01, finding 2) The rule is applied wherever a session or a grant is used, not
only in the sweeps:

- 09a's user check at the authorization endpoint (as amended): a session whose `createdAt` is
  earlier than the principal's or the tenant's `statusChangedAt` is purged and treated as no
  session;
- code redemption (above), against the session;
- refresh (step 8), userinfo (09a, as amended) and the self-service password change, against the
  grant's `created_at`;
- the edge (X20): an access token whose `iat` is earlier than the principal's or the tenant's
  `statusChangedAt` (truncated to whole seconds) answers `401`. Both values are in answers the
  edge already caches. This is today's `iat` rule (`G/auth/RevokedUserFilter.java:108-116`)
  without a marker, and it replaces the dropped `user.` family exactly. A token issued in the
  same second as the change is left to its markers.

Every `createdAt`, `created_at` and `iat` compared here is a database `now()`, like
`statusChangedAt`, so the comparison uses one clock.

**User status.** 09a's durable work consumer on `kn.inval.principal.>` (one replica handles each
event) reads `/internal/principals/{tenantId}/{userId}` (tenant from the event's `X-Tenant-Id`).
`404` or not `ACTIVE`: revoke every grant of the user and purge every session key of the user.
`ACTIVE`: revoke the grants and purge the sessions created before `statusChangedAt` (usually
none). (review 2026-11-01, finding 1) One `TenantTx` under the user lock. Commit, then revoke the
user's claim links when 09a's rule says so, then ack. A failure
naks the event for redelivery. Reactivation revives nothing: the grants stay revoked and the
markers outlive every token they name (C12, X11). (review 2026-11-01, finding 21) Spec 06 C16
also emits this event for email, profile, type and username changes, and a session listing
costs about 55 ms (spike h). So the `ACTIVE` branch skips the listing when `statusChangedAt` is
older than now minus the platform value of `identity.session.max-age-seconds`: no live session
can predate it, since a tenant can only shorten that value (Settings). The grant query is an
indexed `UPDATE` and always runs.

**Tenant status.** A new durable work consumer `kn-identity-tenant-sweep` on
`kn.config.tenants.>` (one replica handles each event; the registry's broadcast consumer from
09a is unchanged, rule 3) reads `/internal/tenants/{id}`. `404` or not `ACTIVE`: end everything
of every user of the tenant. `ACTIVE`: the same for what was created before `statusChangedAt`.
(review 2026-11-01, finding 1) It works user by user, one `TenantTx` under that user's lock
each, so it takes the same lock as a redemption: the users with an unrevoked grant
(`identity.grant`) and the users of the keys under `u.<tenantId>.>` (one listing), each user's
grants revoked (`tenant-inactive`) and session keys purged. Running it twice changes nothing.

**Missed events.** `KN_INVAL` keeps 5 min and `KN_CONFIG` 24 h (spec 05). 09a's sweep, run on
start, on reconnect and on a consumer sequence gap, is extended: for each tenant of the
registry, one `TenantTx` each (rule 4), apply the tenant rule from the registry's values; then
list the users with an unrevoked grant whose `expires_at` is ahead ((review 2026-11-01,
finding 20) `expires_at` covers the refresh family too, Storage), plus the users of the
tenant's session keys, read their principals (at most 8 calls in flight) and apply the user
rule. A `reloaded` delivery of `kn.config.tenants.>` runs the tenant part. Refresh applies both
rules on every use (step 8), so a grant never refreshes past a missed event. The edge and core
refuse a non-`ACTIVE` user and a non-routable tenant on their own (spec 06 C16, C24); the rule
and the sweeps make sure nothing revives on reactivation.

### Password change (self-service)

`POST I/auth/password/change`. The route lies under kn-identity's public issuer route (spec 10
"Route registry": `/{slug}/**`, `auth` `public`, `forwardCredentials` true), so the edge
forwards the `Authorization` header and kn-identity authenticates the call itself, as userinfo
does (Q14): a bearer access token of this tenant (header `typ` `at+jwt`, RS256 with a published
key, `iss` = `I`, not expired), whose grant token is found by `jti` and whose grant is not
revoked. The session cookie is not a credential here; an ID token, a personal access token and
another tenant's token are refused. JSON:API document
`{"data":{"type":"password-changes","attributes":{"currentPassword":"…","newPassword":"…"}}}`;
answers use the JSON:API error envelope of 09a's mint route.

| Step | Answer |
|---|---|
| No bearer token, or one that fails a check above | `401`, `WWW-Authenticate: Bearer error="invalid_token"` |
| Malformed body or a missing attribute | `400`, pointer to the attribute |
| No grant token with that `jti` for this tenant and `sub`, or its grant is revoked | `401` |
| Principal `404` or not `ACTIVE`; lookup `404`; (review 2026-11-01, finding 2) the grant's `created_at` earlier than the principal's or the tenant's `statusChangedAt` | `401` |
| Current password wrong, the account locked, or no credential (one check with 09a's equal work and equal timing; a wrong password counts toward lockout, a locked account is not counted) | `400` `CURRENT_PASSWORD_INVALID`, pointer `/data/attributes/currentPassword`, detail "Current password is incorrect." — the same answer for all three |
| `newPassword` equals `currentPassword` | `400`, pointer `/data/attributes/newPassword`, detail "Password was recently used" |
| A password rule fails (09a's rules and messages, with the user's email and display name) | `400`, one error per failed rule, pointer `/data/attributes/newPassword` |
| Core unreachable or over `identity.core-call.timeout-ms`; 09a's hashing queue full | `503` (`Retry-After: 1` for the queue) |
| The hash changed since it was read (a concurrent change, claim or rehash) | (review 2026-11-01, finding 14) `409` `CONFLICT`, detail "Your password changed meanwhile. Try again."; counts nothing. The caller has already proved the current password, so the distinct answer reveals nothing, and a rehash by a concurrent sign-in (common right after cutover, when many hashes are bcrypt) never looks like a wrong password |
| Success | `204` |

On success, in one `TenantTx`: (review 2026-11-01, finding 1) take the user lock; write the new
`{argon2}` hash with 09a's rehash guard
(`WHERE password_hash = <the hash read>`; zero rows is the row above), `password_set_at = now()`,
`failed_attempts = 0`, `locked_until = NULL`, `force_change = false`; revoke every grant of the
user except the caller's (reason `password-change`); (review 2026-11-01, finding 13) purge every
session key of the user, the caller's included; commit; `security` line `password.changed`.
The caller's client keeps working on its grant; every browser session ends, so the next
authorization request in any browser, this one included, asks for the new password. A user who
changes the password because a session cookie was stolen thereby ends the thief's copy too; the
SPA does not need its session, since refresh never touches one (Q1). A grant holder
may change their own password: the user starts it (spec 06 finding 1). No admin can set another
user's password in Phase 1.

(review 2026-11-01, finding 6) `currentPassword` and `newPassword` are `Secret<String>` from
parsing on, and the body of `POST I/auth/password/change` is never logged or traced (Secrets).

### Forced change at sign-in

- **Column.** `identity.password_credential.force_change boolean NOT NULL DEFAULT false` (09a's,
  since its review).
- **Who sets it.** In Phase 1 only `kn bootstrap` (09a, below). Setting it is a credential-setting
  flow: for a grant holder only a platform admin or `kn bootstrap` may (spec 06 finding 1).
- **Sign-in.** 09a's `POST I/login` with the correct password of a flagged credential (all of
  09a's other checks passed) creates no session and no code. It takes the pending request as
  09a does (a purge at the revision read), stores a change ticket `t.<sha256(ticket)>` in the
  new bucket `KN_IDENTITY_TICKETS` (value: tenant, user, login, the pending request, the
  browser binding, `expiresAt`; TTL `identity.authorize.pending-ttl-seconds`), and answers
  `200` with the change form.
- **Form** (seeded template, today's markup; R14): title "Change Password — Kelta Platform";
  `.alert-info` "You must change your password before continuing."; `#currentPassword`
  (`autocomplete="current-password"`), `#newPassword` and `#confirmPassword`
  (`autocomplete="new-password"`); hidden `change_request` (the ticket) and `authorize_url`
  (09a's restart URL); `<button class="btn-primary">Change Password</button>`; errors in
  `.alert-error`. (review 2026-11-01, finding 15) Its CSP has the sign-in page's
  `form-action 'self' <origin of the ticket's redirect_uri>`: a completed change redirects to
  the client, and Chromium applies `form-action` to every redirect of a navigation that a form
  submission started, so `'self'` alone would block C16 in Chrome.
- **`POST I/change-password`.** A ticket that is unknown, used or expired restarts
  `authorize_url` like 09a's expired sign-in form (R9 there), or shows the "Sign-in error" page
  when that URL fails 09a's check. A browser whose cookie does not hash to the ticket's binding
  → "Sign-in error", `400`, nothing checked. Then, re-rendering the form with the same ticket on
  any failure: `newPassword` ≠ `confirmPassword` → "New passwords do not match."; the current
  password check (09a's equal work, equal timing with `identity.sign-in.min-failure-ms`, and
  lockout; wrong, locked and missing look alike) → "Current password is incorrect."; new equals
  current → "Password was recently used"; a rule fails →
  today's messages joined with "; ". (review 2026-11-01, finding 14) A rehash-guard miss
  re-renders the form with "Your password changed meanwhile. Try again." and counts nothing.
  (review 2026-11-01, finding 6) `currentPassword`, `newPassword`, `confirmPassword` and the
  ticket are `Secret<String>` from parsing on; the post's body is never logged or traced.
- **Success.** Take the ticket with a purge at the revision read; in one `TenantTx`
  ((review 2026-11-01, finding 1) under the user lock) write the
  credential as the self-service change does, revoke every grant of the user and purge every
  session key of the user (reason `password-change`); commit. Then finish the sign-in as 09a
  does: record the login, start a new session, issue the code, redirect to the client (C16).
- **Direct login** with the correct password of a flagged credential → `403`
  `{"error":"credentials_expired","error_description":"Password must be changed before this
  account can authenticate"}`, no tokens, not counted as a failure (C17). (review 2026-11-01,
  finding 1) A direct login that issues tokens records its grant (Q18) under the user lock, as
  09a amended says.

### Bootstrap (09a's rule, enforced here)

09a stores every password `kn bootstrap` sets with `force_change = true` and leaves the
enforcement to this slice ("a rule for 09b, not a decision left to it", 09a Bootstrap; today's
rule, `AY:137-140`). This slice enforces it with the forced change above; there is no opt-out.
A password set through a claim link is the user's own choice and is never flagged. A rerun
leaves an existing credential and its flag alone (09a step 5). Stacks that need a known
password, such as CI and 09a's test stack, give first access by claim link (Q9, X10).

### Clients (`identity.clients`, 09a)

New fields (X8; (review 2026-11-01, finding 23) added to spec 09a's Clients in the review PR,
so 09a's schema and validator already hold them and this slice gives them effect):

| Field | Meaning |
|---|---|
| `refreshTokens` | boolean, default `false`. The code grant also returns a refresh token, and the client may use the refresh grant. (review 2026-11-01, finding 5) With `true`, the validator caps `accessTokenTtlSeconds` at 3600: a client that can refresh never needs a long access token, and the cap bounds how long a token revoked during a NATS outage passes the edge. 09a's 86400 cap stays for clients without refresh. |
| `postLogoutRedirectRule` | absent (no post-logout redirect), `exact` (equal to one of `postLogoutRedirectUris`), or `redirect-origin` (any path and query on the origin of one of `redirectUris` or `postLogoutRedirectUris`; today's platform rule, R11). Either way the URI is absolute `http` or `https`, with no userinfo and no fragment. (review 2026-11-01, finding 16) Both rules also apply 09a's refusal list for redirect URIs (09a finding 19): an upper-case scheme or host, an explicit default port, a trailing-dot host, a backslash, a percent-encoded `/` or `\`, and a dot segment are refused, never normalized. `exact` compares the raw strings. |
| `refreshTokenCookie` | (spec 11 review 2026-11-01, its X16) boolean, default `false`; the validator refuses it without `refreshTokens` and on a confidential client. The refresh token travels only in the refresh cookie, and the client's token and revocation requests need an allowed `Origin` (Refresh cookie). |
| `postLogoutRedirectUris` | the URIs of `exact`, or extra origins of `redirect-origin`. `exact` needs at least one. (review 2026-11-01, finding 16) 09a's `identity.clients` validator checks them like `redirectUris`: absolute, `https` except on a loopback host, no fragment, userinfo or `*`. |

Seeded values: the platform SPA gets `refreshTokens: true`, `postLogoutRedirectRule:
redirect-origin` and (spec 11 review 2026-11-01) `refreshTokenCookie: true`; the CLI gets none
(today: no refresh token, `A/config/ConnectedAppRegistrar.java:133-146`). kn-identity CI's
conformance clients use `refreshTokens: true` and `exact` (Q17).

### Storage

New and changed tables in kn-identity's schema `identity` (09a Storage; migrations in
`kn migrate`, history `_kn_migrations_identity`). (review 2026-11-01, finding 23) Spec 09a, as
amended, creates `identity.grant` and `identity.grant_token` as defined here, so that code
reuse and userinfo work on grants from the start (X5); this slice adds no column to them.

| Table | Kind | Columns |
|---|---|---|
| `identity.grant` | tenant | `id uuid` (UUIDv7), `tenant_id`, `user_id`, `client_id text NOT NULL`, `session_sid uuid` (null for direct login), (review 2026-11-01, finding 10) `code_hash bytea UNIQUE CHECK (code_hash IS NULL OR octet_length(code_hash) = 32)` (the redeemed code's SHA-256, `Secret`; null for direct login), `scope text[] NOT NULL`, `auth_time timestamptz NOT NULL`, `acr text`, `refresh_expires_at timestamptz` (the family's absolute end; null when the client has no refresh tokens), `expires_at timestamptz NOT NULL` (when no token of the grant can still be valid: (review 2026-11-01, finding 20) the later of the newest access token's expiry and the newest refresh token's `refresh_expires_at`, raised on each rotation), `revoked_at timestamptz`, `revoke_reason text CHECK (…the reasons above…)`, `created_at`, `updated_at`; `UNIQUE (tenant_id, id)`; `FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT`; indexes `(tenant_id, user_id) WHERE revoked_at IS NULL`, `(tenant_id, session_sid) WHERE revoked_at IS NULL`, `(expires_at)` |
| `identity.grant_token` | tenant | `id uuid`, `tenant_id`, `grant_id uuid NOT NULL`, `generation integer NOT NULL`, `access_jti uuid NOT NULL UNIQUE`, `access_expires_at timestamptz NOT NULL`, `refresh_hash bytea UNIQUE CHECK (refresh_hash IS NULL OR octet_length(refresh_hash) = 32)` (`Secret`), `refresh_expires_at timestamptz`, `rotated_at timestamptz`, `created_at`; `CHECK ((refresh_hash IS NULL) = (refresh_expires_at IS NULL))`; `UNIQUE (grant_id, generation)`; `FOREIGN KEY (tenant_id, grant_id) REFERENCES identity.grant (tenant_id, id) ON DELETE CASCADE` |
| `identity.password_credential` | tenant | unchanged: 09a's review added `force_change`, which this slice reads and clears |
| `identity.outbox`, `identity.outbox_dead`, `identity.platform_outbox`, `identity.platform_outbox_dead`, `identity.outbox_partition` | as spec 05's | (review 2026-11-01, finding 4) kn-identity's outbox: spec 05's DDL in schema `identity`, 16 partition rows (kn-identity's outbox above) |

Both new tables have spec 02's tenant RLS policy and pass `check_catalog`. Rows are never
deleted in Phase 1 (Q15). (review 2026-11-01, finding 4) The outbox tables are `check_catalog`
exceptions through `kn_outbox::testing::catalog_exceptions`, as core's are.

NATS KV changes (09a's KV rules apply to every new bucket and value: expiry in the value, purge
for single use, a bucket `max_age`, a timeout on every call, `503` on failure):

| Bucket | Key | Value | TTL | Bucket `max_age` |
|---|---|---|---|---|
| `KN_IDENTITY_CODES` | `c.<sha256(code)>` | 09a's code value; on redemption the issued `jti`s are replaced by the `grantId`. (review 2026-11-01, findings 1 and 23) As amended in 09a: the value holds the issuing session key's hash, and on redemption the `grantId`; it never holds `jti`s | 09a's | 09a's |
| `KN_IDENTITY_TICKETS` (new) | `t.<sha256(ticket)>` | change ticket (above) | `identity.authorize.pending-ttl-seconds` | 3600 s |
| `KN_IDENTITY_TICKETS` | `l.<sha256(ticket)>` | (P4) sign-out ticket (End-session → Sign-out confirmation) | `identity.authorize.pending-ttl-seconds` | as above |
| `KN_IDENTITY_REVOKED` | `j.<jti>` | **bucket removed**: 09a's local markers become grant revocations and `KN_REVOCATIONS` markers (X5). (review 2026-11-01, finding 23) Removed from spec 09a before it is built, with its `identity.stream.kn-identity-revoked.max-bytes` setting, so no migrate step deletes it | — | — |
| `KN_IDENTITY_SESSIONS` | `u.<tenantId>.<userId>.<sha256(id)>` | adds `touchedAt` | min(idle, `expiresAt` − now) | 09a's |
| `KN_REVOCATIONS` (new, spec 05's list) | `j.<jti>` | `{"revokedAtMs": <ms>, "expiresAtMs": <exp + 120 s, ms>}` | `exp + 120 s − now`; (review 2026-11-01, finding 3) max(1, ceil(…)) whole seconds, database clock | 86520 s, fixed in code (not a setting); `max_bytes` and `max_msgs` −1, discard `new` |

`KN_IDENTITY_TICKETS` gets 09a's size setting pattern (`identity.stream.kn-identity-tickets.max-bytes`,
default 64 MiB).

### NATS use (09a's list, changed)

- **Publishes:** only its own KV buckets, directly (09a's, minus `KN_IDENTITY_REVOKED`, plus
  `KN_IDENTITY_TICKETS`). Markers are outbox rows, which (review 2026-11-01, finding 4)
  kn-identity's own relay publishes to `$KV.KN_REVOCATIONS.j.>`, the one other subject family
  its NATS permissions allow (X7).
- **Consumes:** 09a's list, plus the durable work consumer `kn-identity-tenant-sweep` on
  `kn.config.tenants.>`.
- **Writes** (review 2026-11-01, finding 4) its own outbox in schema `identity`, in its own
  `TenantTx`, and runs its own relay (Q4, X3, X7). It writes no core table, the outbox included
  (09a C21 stands).

### Internal calls

No new route. kn-identity now also calls, with 09a's timeout setting:
`/internal/principals/{tenantId}/{userId}` (refresh step 8, password change, the user sweep,
`kn.inval.principal`), `/internal/users/lookup` (refresh step 8, password change), and
`/internal/tenants/{id}` (the tenant sweep). Spec 06 names kn-identity as a caller of all three.
The principal and the tenant answers (and `/internal/tenants`) gain `statusChangedAt` (X17).
(review 2026-11-01, finding 2) So does the lookup answer, which userinfo reads (09a, as
amended): userinfo then needs no second call to apply the rule.

### Settings (spec 04 definitions, owner `module:kn-identity`)

Exposure `admin`; a tenant value needs `MANAGE_USERS` (09a Settings).

| Key | Type, bounds | Default | Scopes | Read by |
|---|---|---|---|---|
| `identity.session.idle-timeout-seconds` | integer 300–86400 | 1800 | P T N | sessions (Q8, X1) |
| `identity.refresh.idle-timeout-seconds` | integer 300–7776000 | 2592000 (30 days; today `A/config/ConnectedAppRegistrar.java:30`) | P T N | refresh (P1) |
| `identity.refresh.max-age-seconds` | integer 3600–31536000 | 7776000 (90 days) | P T N | refresh (P1) |
| `identity.outbox.relay.tasks`, `.batch-size`, `.poll-ms`, `.ack-timeout-ms`, `.idle-in-transaction-timeout-ms`, `identity.outbox.stats-interval-ms` | (review 2026-11-01, finding 4) spec 05's `events.outbox.relay.*` and `events.outbox.stats-interval-ms`: the same types and bounds | spec 05's, except `tasks` 1 | P | kn-identity's relay |

(review 2026-11-01, finding 22) When each value is read: `identity.session.idle-timeout-seconds`
when the session is used (read and touched), so a change applies to live sessions at once; the
two refresh limits when a refresh token is issued, so a change applies to tokens issued
afterwards. `identity.revocation.retention-seconds` (spec 04) is not created (X2).

(review 2026-11-01, finding 19) **A tenant can only shorten.** For the three keys above and 09a's
`identity.session.max-age-seconds` (09a, as amended), a validator hook refuses a tenant value
above the value the tenant would get without it (the platform value, or its tier's), whoever
writes it, a grant holder included. Readers also take the smaller of the two, so a platform or
tier value lowered later wins over an older, longer tenant value. A tenant's shorter value
applies to every user of the tenant, grant holders included. It can only end their sessions
and families sooner, never keep them alive longer than the platform allows, so it does not get
around spec 06 C23, which keeps tenant admins off a grant holder's account.

### Secrets (09a's list, extended; review 2026-11-01, finding 6)

09a's Secrets rule (rule 5) covers this slice's values too. Each of these is a `Secret<T>` from
parsing on and appears in no log line, trace attribute, metric label or error:

- **Stored:** the refresh-token hash and the code hash (`identity.grant_token.refresh_hash`,
  `identity.grant.code_hash`).
- **In transit:** the presented refresh token (`refresh_token` at the token endpoint);
  `/oauth2/revoke`'s `token`; `id_token_hint` (already 09a's); `currentPassword`,
  `newPassword` and `confirmPassword`; the change ticket (`change_request`); the bearer token of
  `POST I/auth/password/change`; (spec 11 review 2026-11-01) the refresh cookie's value, in the
  `Cookie` header of a request and the `Set-Cookie` header of an answer. Neither header of
  `I/oauth2/token` or `I/oauth2/revoke` is logged or traced.

The bodies and query strings of `I/oauth2/revoke`, `I/connect/logout`, `I/change-password` and
`I/auth/password/change`, and the refresh grant's body at `I/oauth2/token` (09a already names
that route), are never logged or traced. 09a's Secrets list gains them (X19).

### Logs and metrics

`security` lines (INFO; tenant id, user id, client id, grant id where they apply; never a token,
password or hash): `refresh.reuse_detected` (WARN), `refresh.revoked_grant_presented`,
`refresh.client_mismatch`, `grant.revoked`, `session.ended`, `end_session.completed`,
`revocation.foreign_client`, `password.changed`, `password.change_refused` (reason class only;
(review 2026-11-01, finding 14) `conflict` for a rehash-guard miss),
`password.forced_change_completed`, (review 2026-11-01, finding 10)
`code.concurrent_redemption`. Metrics: `identity_refresh_total{outcome}`,
`identity_grants_revoked_total{reason}`, `identity_sessions_ended_total{reason}`,
`identity_revocation_markers_total`, `identity_sweep_runs_total{kind,outcome}`. (review
2026-11-01, finding 4) kn-outbox's `kn.outbox.*` instruments for kn-identity's outbox, with the
outbox named in an attribute, and spec 05's two outbox alerts for it.

### What other slices get from this one

- **Slice 10 (edge):** spec 10 as merged already plans most of what this slice needs:
  - The revocation view on `KN_REVOCATIONS` (spec 10 "Revocation view"), with `kn-revocation`'s
    `RevocationView`: replay before ready, recreate the watch on every reconnect, keep enforcing
    while NATS is down. kn-identity writes only `j.<jti>`, value `{revokedAtMs, expiresAtMs}`;
    per-key TTLs under a bucket `max_age` of 86520 s, and nobody writes `user.…` (X12).
  - Access tokens only (spec 10 R5, C8: header `typ` `at+jwt`). An ID token has the same issuer
    and key and its `jti` is never marked, so it must not pass.
  - `edge.jwt.clock-skew-seconds` at most 60 (X18).
  - No new route and no new assertion claim: `I/oauth2/revoke`, `I/connect/logout`,
    `I/change-password` and `I/auth/password/change` all lie under kn-identity's public issuer
    route (spec 10 "Route registry"), which forwards `Authorization` and `Cookie`;
    kn-identity authenticates the password-change call itself (Q14).
  - (review 2026-11-01) From this review, recorded in spec 10 as its X item (X20):
    - refuse an access token whose `iat` is earlier than the principal's or the tenant's
      `statusChangedAt`, truncated to whole seconds (finding 2);
    - keep a `j.` entry until its `expiresAtMs` on the edge's clock, even when the server's
      delete marker arrives earlier (finding 3);
    - a gauge `edge_revocation_view_staleness_seconds` (time since the watch last confirmed it
      is current) with an alert rule shipped in the deploy templates (finding 5);
    - the setting `edge.revocation.max-stale-seconds` (platform scope, integer, seeded `0` =
      disabled). When it is above 0 and the view is staler than that, the edge answers `503`
      on every authenticated route: an operator's opt-in to fail closed (finding 5);
    - never log or trace the query string of a kn-identity issuer route (finding 17).
- **Slice 11 (shell):** refresh under a cross-tab lock (Web Locks) and adopt a token another
  tab already rotated (today `UI/context/AuthContext.tsx:280`, `:366-381`, `:466-481`); with
  strict rotation two tabs presenting one token end the family. Treat only `401` and `400`
  `invalid_grant` as final (R4). Store the `id_token` of every refresh and sign out through
  `end_session_endpoint` with it as `id_token_hint`, (review 2026-11-01, finding 17) in a `POST`
  form, never a `GET` query (today's UI uses `GET`, `UI/context/AuthContext.tsx:765-783`). A
  password-change page calls `POST I/auth/password/change` (P2); (review 2026-11-01, finding
  13) after a change the SPA keeps its grant, but its browser session has ended, so the next
  authorization request (a new tab's sign-in) asks for the new password. (spec 11 review
  2026-11-01, its X16) The SPA is a `refreshTokenCookie` client: its token calls send
  `credentials: 'include'` and no `refresh_token`, it stores `refresh_expires_in`, and its CSP's
  `form-action` names the issuer origin for the sign-out form.
- **Slice 06 / kn-core:** stamp `statusChangedAt` (database `now()`) in every write that changes
  a user's or a tenant's `status`, and return it from `/internal/principals/…`,
  `/internal/tenants` and `/internal/tenants/{id}` (X17). (review 2026-11-01, findings 2 and 21)
  A `BEFORE UPDATE OF status` trigger (and the insert's default) sets it, and the lookup answer
  returns it too.
- **Spec 09a's build** (review 2026-11-01, finding 23): the amendments this review made to spec
  09a (each marked "(spec 09b review 2026-11-01)" there) are built with 09a: the grant tables
  and generation 0, the user lock at code redemption and direct login, the code value's session
  key hash and `grantId`, code reuse revoking the grant, userinfo reading the grant, the
  `statusChangedAt` checks at the user check, redemption and userinfo, session `createdAt` from
  the database, the client fields and the 3600 s cap, the discovery additions, no
  `KN_IDENTITY_REVOKED`, and the tenant-only-shortens rule on `identity.session.max-age-seconds`.
- **kn-core / Phase 2:** PAT revocation writes `pat.<sha256>` markers with `kn-revocation`'s
  enqueue helper in core's own transaction. Admin password reset (a claim link for a user who
  has a credential) revokes the user's grants and sessions through kn-identity's revoke
  procedure, reason `admin-reset`. The password-changed email is kn-notify's.
- **Phase 5:** the cleanup job deletes grants whose `expires_at` passed long ago
  (`identity.authorization-retention`); password history replaces the "equals current" rule.
  (review 2026-11-01, finding 20) `expires_at` covers the refresh family, so the job keeps a
  grant's rows, the rotated ones that reuse detection reads included, until both its access
  tokens and its refresh tokens have expired. Today's retention sweep (`AY:124-133`) is
  deferred, not dropped.
- **kn-acceptance:** the logout journey (`ui/tests/auth/logout.spec.ts`) runs on Kelta Next once
  10 and 11 land; `acceptance-drafts/p1-09b/support.ts` adds refresh, end-session and revoke
  helpers to 09a's driver. (review 2026-11-01, finding 8) The `identity/` reference suite already
  holds two `@contract` refresh cases, which gate R2 and R3 here, and the two quarantined
  cases that C1 and C5 fix (§6). Those two leave quarantine when today's Kelta is fixed, a
  separate session the review proposes; until then Kelta Next's gate for C1 and C5 is the
  `acceptance/identity/` cases.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Discovery lists `refresh_token` in `grant_types_supported`, `revocation_endpoint` = `{issuer}/oauth2/revoke` and `end_session_endpoint` = `{issuer}/connect/logout`. | Spring Authorization Server defaults; `A/config/AuthorizationServerConfig.java:94-96` (OIDC logout on); `UI/context/AuthContext.tsx:771-776` (the UI reads `end_session_endpoint`) |
| R2 | A public client refreshes with `grant_type=refresh_token`, `client_id` and `refresh_token`, no secret, and gets `200` with a new `access_token`, a new `refresh_token`, an `id_token`, `token_type` `Bearer`, `expires_in` and `Cache-Control: no-store`. The SPA's code redemption returns a `refresh_token`. (spec 11 review 2026-11-01) Kept for every client without `refreshTokenCookie`; Kelta Next's platform SPA gets its refresh token as a cookie instead (C19), so the `@contract` cases use a public test client with refresh tokens in the body. | `A/config/PublicClientRefreshTokenAuthenticationConverter.java:40-69`; `A/config/PublicClientRefreshTokenAuthenticationProvider.java:58-73`; `A/config/ConnectedAppRegistrar.java:88-89`, `:113-125` (`reuseRefreshTokens(false)`); `UI/context/AuthContext.tsx:403-419`, `:437-446` |
| R3 | A refresh token works once: a rotated or unknown one answers `400` `invalid_grant`. | `A/config/ConnectedAppRegistrar.java:123`; spike e §5 |
| R4 | The client treats only `401` and `400` `invalid_grant` as "the refresh token is dead"; any other answer is transient and keeps the token. | `UI/context/AuthContext.tsx:132-143`, `:426-433` |
| R5 | A refresh without `client_id` or with an unknown client is `401` `invalid_client`; a repeated `client_id` is `invalid_request`; a client without the refresh grant is refused. | `A/config/PublicClientRefreshTokenAuthenticationConverter.java:40-69`; `A/config/PublicClientRefreshTokenAuthenticationProvider.java:58-73` |
| R6 | The SPA's refresh token expires after 30 days without use and every rotation starts a new 30 days; its access token lives 1 h; the CLI gets no refresh token and a 15 min access token. | `A/config/ConnectedAppRegistrar.java:29-30`, `:113-125`, `:133-175` |
| R7 | A refreshed ID token keeps `iss`, `sub` and `aud`. | OIDC Core §12.2; Spring Authorization Server refresh provider; `UI/context/AuthContext.tsx:440` |
| R8 | End-session (`GET {issuer}/connect/logout` with `id_token_hint`, `post_logout_redirect_uri`, `state`) ends the browser session and redirects to the URI with `state`. | `A/config/AuthorizationServerConfig.java:94-96`; `UI/context/AuthContext.tsx:765-783`; kn-acceptance `ui/tests/auth/logout.spec.ts` |
| R9 | After end-session, a new authorization request in that browser shows the sign-in form. | kn-acceptance `ui/tests/auth/logout.spec.ts` (fresh tab gets `#username`) |
| R10 | `id_token_hint` is required; a hint that is not this issuer's ID token is refused with `400`; an expired one is accepted. | Spring Authorization Server `OidcLogoutAuthenticationConverter` and `OidcLogoutAuthenticationProvider` ("Expired ID Token should be accepted") |
| R11 | The platform SPA's post-logout URI may have any path and query on the origin of a registered redirect or post-logout URI; it must be absolute `http(s)` with no userinfo or fragment. A refused URI answers `400`, is never redirected to, and leaves the session signed in. | `A/config/PlatformPostLogoutRedirectUriValidator.java:55-76`, `:79-101` |
| R12 | A user who leaves `ACTIVE` loses every session and refresh token, and earlier access tokens stop working (spec 06 R17). | `W/listener/UserSessionRevocationHook.java:112-132`; `A/session/UserSessionRevoker.java:105-126`; `W/service/UserAccessRevocationMarker.java`; `G/auth/RevokedUserFilter.java:94`, `:108-116` |
| R13 | Changing a password needs the current password and passes the password rules; afterwards every other browser session of the user ends and the one that made the change stays signed in (today every OAuth grant ends too, the caller's included: C15). (review 2026-11-01, finding 13) Kept as: the client that made the change stays signed in on its grant; every browser session ends, its own included (C15). | `A/controller/PasswordController.java:75-124`; `A/session/UserSessionRevoker.java:78-92` |
| R14 | A flagged credential cannot finish a sign-in: the browser gets the change form (title "Change Password — Kelta Platform", fields `currentPassword`, `newPassword`, `confirmPassword`, texts "You must change your password before continuing.", "New passwords do not match.", "Current password is incorrect.", "Password was recently used"); direct login answers `403` `credentials_expired`. A bootstrap password is flagged. | `A/config/LoginFailureHandler.java:28-32`; `A/controller/ForcePasswordChangeController.java:112-182`; `AT/change-password.html:6`, `:133-160`; `A/controller/DirectLoginController.java:100-112`; `A/config/BaselineAdminPasswordInitializer.java:85-89`; `AY:137-140`; `A/service/PasswordPolicyService.java:222-241`; kn-acceptance `stack/kelta-ref/admin-first-sign-in.sh` |
| R15 | A refresh may narrow the scope (the new access token only) and may not widen it (`invalid_scope`). | RFC 6749 §6; Spring Authorization Server refresh provider; spike e §1.4 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Reuse revokes the family.** A rotated refresh token presented again revokes the whole grant: every refresh token of it and every live access token. Today it answers `invalid_grant` and the newer token keeps working (spike e §5). | yes: a reuse also kills the newer token | RFC 9700 §4.14.2; ASVS 5.0 V10.4.5; spike e decision 11. Rotation without family revocation detects theft and does nothing about it. Spec p2/11 C19 widens this to the session |
| C2 | Refresh tokens are 32 random bytes (today 96, `A/config/PublicClientRefreshTokenGenerator.java:35-62`) and only their SHA-256 is stored; today the authorization row stores token values. | Token length only (opaque) | Rule 5; spike e §6 |
| C3 | Refresh gets an absolute limit, `identity.refresh.max-age-seconds`, and both refresh limits are tenant settings. Today 30 days idle in code, no absolute limit (`A/config/ConnectedAppRegistrar.java:113-125`). (review 2026-11-01, finding 19) A tenant value can only shorten a limit, never lengthen it past the platform's (Settings). | yes, after 90 days | ASVS 5.0 V10.4.8; rule 1 (P1) |
| C4 | Every refresh re-reads the user: a user who is not `ACTIVE` gets `invalid_grant` and the grant is revoked; claims come from current data, so an email change does not end the grant. Today refresh trusts that the deactivation hook removed the authorization (`A/session/UserSessionRevoker.java:105-126`), best effort after commit (`W/listener/UserSessionRevocationHook.java:112-132`). | yes: claims follow changes | No refresh may outlive a missed or failed deactivation call |
| C5 | **Sign-out revokes.** End-session revokes the grants bound to the session: their refresh tokens stop at once and their access tokens at the edge within 1 s. Today end-session ends only the HTTP session (`A/config/AuthorizationServerConfig.java:94-96`, Spring's provider; no authorization is removed) and the UI only drops its copy (`UI/context/AuthContext.tsx:748-759`). | yes | ASVS 5.0 V7.4.1: a sign-out must end what it signed in |
| C6 | End-session needs no live session and never compares `sid`s: a valid hint ends the hint's session (if it still exists) and the browser's own session of the same user, and revokes their grants. Today Spring refuses a hint whose `sid` differs from the browser's session and needs the stored authorization of exactly that ID token. (review 2026-11-01, finding 12) The cookie is cleared only when it holds an anonymous id or a session of the hint's user. | yes: fewer refusals | An idle-expired session must not block revoking its grants; a newer sign-in in the same browser ends too |
| C7 | End-session without `post_logout_redirect_uri` shows a "Signed out" page; errors are a `400` page, never a redirect. | yes | Spring's defaults are not a page the user can read |
| C8 | Post-logout URIs are client data (`postLogoutRedirectRule`, `postLogoutRedirectUris`); the CLI has none. Today a Java validator per client and custom domains (`A/config/PlatformPostLogoutRedirectUriValidator.java:55-101`). | Operators: yes | Rule 1; custom domains are `later` (09a §4) |
| C9 | `/oauth2/revoke` serves public clients (`client_id`, method `none`), and revoking either token revokes the whole grant. Today a public client gets `401` there (spike e §5). (review 2026-11-01, finding 11) Another client's token answers `400` only to an authenticated confidential client; a public caller gets `200` and nothing is revoked. | yes | The CLI and the SPA can end their own grant; RFC 7009 §2.1 |
| C10 | **Revocation reaches the edge.** A revoked grant's live access tokens are marked in `KN_REVOCATIONS` through the outbox, and the edge refuses them within 1 s. Today only a deactivation reaches the gateway (`user:revoked:<tenant>:<user>`, `iat` rule, best-effort write, 2 h TTL, `W/service/UserAccessRevocationMarker.java`), and nothing at all for sign-out, password change or reuse. | yes | Spike h decision 6; spec 05 C21 |
| C11 | Every access token kn-identity issues is recorded with its grant; userinfo refuses a token whose grant is revoked or unknown, from Postgres; code reuse revokes the whole grant, refreshed tokens included. 09a used local `j.<jti>` KV markers for the code's own tokens. (review 2026-11-01, finding 23) 09a, as amended, builds the grant records, code reuse and userinfo this way; this slice adds the refreshed tokens and the markers. | yes (code reuse) | One revocation model; spike e §6 (`access` by `jti`) |
| C12 | Reactivating a user revives no token: the grants stay revoked and the markers outlive the tokens, even when the reactivation lands before kn-identity handled the deactivation (the `statusChangedAt` rule). Today the `iat` marker has the same effect for 2 h. | no | Spec 06 "What other slices get → 09b" asks for the decision; this keeps today's outcome without a per-user marker |
| C13 | A tenant that leaves `ACTIVE` loses every grant and session (spec 06 finding 23). Today suspension touches no session (spec 06 C3). | yes | Spec 06 finding 23 |
| C14 | The browser session has an idle limit (`identity.session.idle-timeout-seconds`, 1800) and an absolute limit (`identity.session.max-age-seconds`, 28800, 09a), both enforced by (review 2026-11-01, finding 22) the read path, which checks `touchedAt` and `expiresAt` in the value; the KV TTL is cleanup only. A throttled touch keeps the idle window open. Today a signed-in session has an 8 h **idle** limit and no absolute limit (`AY:108-110`, `A/session/SignedInSessionTimeoutFilter.java:17-29`). | yes: SSO without the password lasts 30 min after the last use, 8 h at most | ASVS 5.0 V7.3.1, V7.3.2 for the session (Q8, X1) |
| C15 | Self-service change is `POST I/auth/password/change` with an OIDC access token (verified by kn-identity as at userinfo, its grant found by `jti`), a JSON:API body, `204`, JSON:API errors; a wrong current password counts toward lockout and a locked account answers the same; (review 2026-11-01, finding 13) the caller's grant is kept exactly and every browser session ends, the caller's included; new equal to current is refused; (finding 14) a rehash-guard miss answers `409` and counts nothing. Today `/auth/password/change` is authenticated by kelta-auth's HTTP session, answers `{"status":"ok"}` or `{"error":…}`, counts nothing, and revokes every authorization of the user including the caller's (`A/controller/PasswordController.java:75-124`, `A/session/UserSessionRevoker.java:78-92`). | yes (no caller today) | ASVS 5.0 V6.2.2, V6.2.3, V7.5.1; no password oracle without lockout (P2) |
| C16 | A forced change continues the authorization request: after it the user is signed in and the client gets its code. Today it redirects to `/login?passwordChanged` and the user signs in again (`A/controller/ForcePasswordChangeController.java:180-181`). The form is bound to the sign-in by a single-use ticket instead of the HTTP session. | yes | The user just proved the old and set a new password; a second sign-in adds nothing (Q10) |
| C17 | Direct login on a flagged credential answers `403` `credentials_expired` without `force_change_url` (today `A/controller/DirectLoginController.java:103-111`): the change form exists only inside a browser sign-in. | yes | No such URL exists outside a sign-in |
| C18 | kn-identity enqueues its markers on the shared outbox in its own `TenantTx`; core's relay publishes them. (review 2026-11-01, finding 4: Q4 reversed) kn-identity enqueues its markers on its own outbox in schema `identity`, in the revoking `TenantTx`, and its own relay, built on `kn-outbox`, publishes them; a revocation-bucket failure stalls only that relay. | no | Spec 05 Q4 (Q4, O2) |
| C19 | (spec 11 review 2026-11-01, its X16 and Q11) **The platform SPA's refresh token is an `HttpOnly` cookie.** For a client with `refreshTokenCookie`, code redemption and refresh set `__Secure-kn_rt` (`SameSite=Strict`, the issuer's `/oauth2/` path) and leave `refresh_token` out of the body; refresh and revocation read it after an `Origin` check; `invalid_grant`, a revocation and end-session clear it (Refresh cookie). Today the UI keeps the refresh token in `localStorage` (spec 11 R10, C23). | the platform SPA only: its token answers carry `refresh_expires_in` and no `refresh_token`; other clients keep the body token (R2) | A script on the app origin (an XSS, a compromised dependency, later module UI) can take a 1-hour access token, not a refresh family that lives up to 90 days (spec 11 Q11) |
| C20 | (Craig 2026-11-01, P4) **Without a hint, end-session asks.** End-session without `id_token_hint` shows the sign-out confirmation; only its form, bound to this browser, ends the browser's own session, then redirects to a post-logout URI checked against `client_id` or shows "Signed out". Today a missing hint is refused with `400` (R10). | yes: a page instead of `400` | RP-Initiated Logout 1.0 §2 (ask the user when no hint is sent) and §3 (no redirect without a way to confirm the target); OIDF `oidcc-rp-initiated-logout-no-params` and `-only-state` |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `POST`/`DELETE /auth/session` and the `kelta_session` cookie | The SSO record it writes is never read | `A/controller/SessionController.java`; spike h §1 row 15 |
| `POST /internal/tenants/{tenantId}/users/{userId}/revoke-sessions` | Replaced by `kn.inval.principal` (deactivation) and kn-identity's own revoke procedure (Phase 2 reset); core never calls kn-identity (09a) | `A/controller/InternalSessionRevocationController.java:58-79`; `W/service/AuthSessionRevocationClient.java`; inventory: its 27 requests in 30 days are the worker hook's |
| The `user:revoked:<tenant>:<user>` marker and the gateway's `iat` rule | Replaced by grant revocation and per-token markers (C10, C12, Q3) | `W/service/UserAccessRevocationMarker.java`; `G/auth/RevokedUserFilter.java` |
| The `revoked_token:` write | Never read | spike h §1 row 11, decision 7 |
| The password-changed email | Needs kn-notify (Phase 2) | `A/controller/PasswordController.java:123` |
| Password history (3 by default) and expiry | Phase 5 (`core.identity-data.password-policy`); Phase 1 refuses only the current password | `A/service/PasswordPolicyService.java:82-85`, `:222-256`, `:337-358` |
| The authorization retention sweep | Phase 5 (`identity.authorization-retention`); Phase 1 rows stay (Q15) | `AY:124-133` |
| `/logout/saml2/initiate` before end-session | SAML is Phase 5 | `UI/context/AuthContext.tsx:778-783` |
| Spring Session in Redis, the OIDC `SessionRegistry`, the two-timeout filter | Replaced by 09a's KV sessions and C14 | `A/session/HttpSessionConfig.java`; `A/session/SignedInSessionTimeoutFilter.java:17-29` |
| A "sign out everywhere" call made by the worker on SCIM and delegated-admin changes | SCIM is Phase 5; delegated admin changes go through spec 06's user writes, which emit `kn.inval.principal`. (review 2026-11-01, finding 22) Corrected: the delegated action that signs a user out today is a password reset that sets `force_change_on_login` (`W/controller/DelegatedUserAdminController.java:232-239`), as is the admin reset (`W/controller/PasswordResetAdminController.java:76`). That job is Phase 2's admin reset (reason `admin-reset`, "What other slices get"); a status change still ends everything through `kn.inval.principal` | `W/scim/service/ScimUserService.java:40-46`; `W/controller/DelegatedUserAdminController.java:81-90` |

## 5. Open questions

(review 2026-11-01) P1, P2 and P3 are accepted, P1 as amended by finding 19. Q1–Q20 are
accepted as recommended, except where a finding amends one: Q4 is reversed by finding 4 (O2),
and Q7, Q12, Q13, Q14, Q15, Q16 and Q18 are amended by the findings named in them. X19 and X20
are added. All 23 findings are accepted with the reviewer's fixes, with the choices recorded
where each is applied; finding 18 is moot under O2.

### Product decisions for Craig

- **P1. Refresh lifetimes.** Today the SPA stays signed in as long as some tab refreshes at
  least once in 30 days, with no absolute limit. ASVS 5.0 L2 asks for an absolute expiry on
  refresh tokens (V10.4.8) and for idle and absolute session limits set by a documented risk
  analysis (V7.3.1, V7.3.2). *Recommendation:* keep the 30-day idle limit
  (`identity.refresh.idle-timeout-seconds` 2592000) and add a 90-day absolute limit
  (`identity.refresh.max-age-seconds` 7776000), both tenant settings, so a tenant that wants
  shorter limits sets them. kn-identity's `docs/asvs.json` (09a Q15) maps V10.4.8 to the
  absolute limit and V7.3.x to the browser session (Q8) and these settings, with the risk
  analysis ("the default favors staying signed in"). Alternatives: a short default (users sign
  in every day); no absolute limit (today, which fails V10.4.8).
  (review 2026-11-01, finding 19: accepted as amended) The defaults stay (30 days idle, 90 days
  absolute), but as written a tenant admin could set 365 days and lengthen every user's family,
  grant holders' included. **As amended:** a tenant may only shorten the lifetimes below the
  platform values, never lengthen them, for every user of the tenant, grant holders included
  (Settings: a validator hook, and readers take the smaller value). For the SPA the refresh
  family is the session the user sees, so `docs/asvs.json` maps V7.3.1 and V7.3.2 to both
  lifetimes, not only to the browser session.
- **P2. Self-service password change without a page.** Today the API exists with no caller
  (0 requests in 30 days) and the UI has no page; only the forced change is used.
  *Recommendation:* build the API now (it shares the forced change's checks and the revoke
  procedure, and ASVS 5.0 V6.2.2–V6.2.3 need it) and let kn-shell's account page (slice 11 or
  `core.identity-data.self-profile`) call it. The alternative is to defer the API with the page.
- **P3. "Your sessions" and "end this user's sessions".** ASVS 5.0 L2 asks that users can see
  their active sessions and end any of them (V7.5.2), that an administrator can end one user's
  sessions or everyone's (V7.4.5), and that a user can revoke a client's refresh tokens from the
  authorization server's interface (V10.4.9). Today's Kelta has none of these pages.
  *Recommendation:* not in Phase 1; the grants, the session listing and the revoke procedure
  built here are what those pages call (Phase 2's `admin-reset` reason is the admin action).
  Meanwhile an admin ends a user's sessions by deactivating and reactivating the user, which
  revives nothing (C12). `docs/asvs.json` lists the three as planned with that note.
- **P4. Sign-out without a hint** (raised by the build, decided by Craig 2026-11-01). Today
  end-session without `id_token_hint` answers the "Sign-out error" page (R10), so OIDF's
  `oidcc-rp-initiated-logout-no-params` and `-only-state` end on REVIEW; RP-Initiated Logout §2
  asks the OP to confirm with the user. **Decision:** add the sign-out confirmation
  (End-session → Sign-out confirmation, C20).

### Design calls (recommended; no decision needed unless Craig disagrees)

- **Q1. Two lifetimes.** *Recommendation:* the browser session (KV, short, SSO only) and the
  grant (Postgres, long, refresh) are separate (§1 Two lifetimes). Refresh never needs a live
  browser session, so a 30-minute session idle limit does not sign the SPA out; ending a session
  on purpose revokes its grants. Tying refresh to the session would make the session as long as
  the refresh window, which is worse for SSO.
- **Q2. Grants in Postgres.** *Recommendation:* rotation is a read-check-write that must be
  atomic and must remember spent tokens (reuse detection), and revocation must write markers in
  the same commit. Postgres with `SELECT … FOR UPDATE` and the outbox does both (spike e §6). KV
  stays for short-lived protocol state (09a Q3).
- **Q3. How the edge learns of a revocation.** Options: (a) a `sid` claim in access tokens and
  session markers; (b) per-user `iat` markers (spike h decision 6, today's rule); (c) a marker
  per access token. *Recommendation:* (c). kn-identity records every `jti` it issues, so the
  marked set is exact: signing out one device leaves the others working, which (b) cannot do;
  09a keeps `sid` out of access tokens (09a table "Tokens"). At most a few live access tokens
  exist per grant, so the marker count stays small. `pat.<sha256>` (Phase 2) shares the bucket.
- **Q4. kn-identity's outbox.** Options: (O1) enqueue on the shared outbox through `kn-outbox`
  in kn-identity's `TenantTx`, drained by core's relay; (O2) own outbox tables in schema
  `identity` and an own relay (09a's handoff text). *Recommendation:* O1. Spec 05 Q5 chose one
  outbox and one relay for every family; kn-identity's tables already live in the same database
  and run in the same `TenantTx` kind; core already publishes `$KV.>` (spec 05 Q12) and will
  write `pat.` markers itself. In the all-in-one binary the shared relay wakes at once; split, it
  polls every 100 ms, inside the 1 s bound. O2 duplicates four tables, a relay, its settings and
  its metrics for a few markers a minute. Cost of O1: revocations wait while core's relay is
  down; so do core's own events, and the access-token lifetime still bounds the exposure.
  (review 2026-11-01, finding 4: **reversed, O2 chosen**) O1 also couples the other way: spec
  05's relay retries every publish error but `MaxPayloadExceeded`, and a failing row blocks its
  partition. Markers spread over all 16 partitions, so a missing or full revocation bucket, or a
  missing permission on `$KV.KN_REVOCATIONS.>`, would stall every record, config and inval event
  of the platform behind the first marker of each partition; and markers would queue behind a
  bulk import's record events. **Decided:** kn-identity has its own outbox tables in schema
  `identity` and its own relay, built on `kn-outbox` with the queue schema as a parameter (X3),
  no copied code (§1 kn-identity's outbox). A bucket failure then stalls only kn-identity's
  relay; markers never wait behind core's events, and the commit always wakes the relay of the
  same process. kn-identity writes no core table (09a C21 stands), and its relay publishes with
  kn-identity's own NATS permissions, which makes finding 18 moot. This reverts X6. The cost is
  the one named above: the tables, a relay and its settings, from the same crate.
- **Q5. No reuse grace window.** *Recommendation:* strict: a second use is always reuse. A lost
  refresh response then signs the user in again, which is also today's outcome (since spec p2/11 C19 it also ends the SSO session and its sibling clients' grants) (the old token is
  dead either way, R3). kn-shell keeps today's cross-tab lock and adoption so tabs never race.
- **Q6. Revoking one token revokes the grant.** *Recommendation:* yes, either token type (RFC 7009
  §2.1 allows it for access tokens and asks it for refresh tokens). A grant is one sign-in of one
  client; there is no use for half of it.
- **Q7. Another client's token at `/oauth2/revoke`.** RFC 7009 §2.1 says to refuse it and tell
  the client. *Recommendation:* `400` `invalid_request`, nothing revoked, a `security` line. A
  `200` would let a client believe it revoked a token it did not.
  (review 2026-11-01, finding 11: amended) That reason holds only for a confidential client. A
  public client authenticates with a `client_id` anyone can send, so its `400` against step 4's
  `200` would tell a token holder whether a family is live. **As amended:** `400` only to an
  authenticated confidential client; a public caller gets `200`, nothing is revoked, and the
  `security` line is still written.
- **Q8. Browser session defaults.** *Recommendation:* spec 04's defaults, idle 1800 s and
  absolute 28800 s (ASVS 5.0 V7.3.1, V7.3.2). Visible effect: SSO without the password lasts 30
  minutes after the last authorization request instead of 8 hours; the SPA is unaffected (Q1).
- **Q9. Stacks that need a known password.** 09a's review made the bootstrap flag a rule with no
  opt-out, and this slice enforces it, so a stack bootstrapped with
  `KELTA_BOOTSTRAP_ADMIN_PASSWORD` can no longer sign in with it before changing it.
  *Recommendation:* CI, 09a's test stack and the dev stack give first access with `kn bootstrap
  --claim-link-out <file>` (09a) and a setup step redeems the link with the password they use;
  a password set by claim link is never flagged. The alternative is a setup step that completes
  the forced change once. An opt-out variable is not offered: it would leave a deployment
  secret working as a password for good.
- **Q10. Forced change continues the sign-in.** *Recommendation:* C16. The ticket proves this
  browser just passed the password check; making the user type the new password again adds a
  step and no assurance.
- **Q11. The user check at refresh.** *Recommendation:* principal (status, current email) then
  lookup by that email (claims), because neither call alone answers both; outside any database
  lock. A failed call answers `503` and spends nothing, so a core outage never signs anyone out
  (R4). Two calls per refresh, about one refresh per user per hour.
- **Q12. Order of a session end.** *Recommendation:* purge the KV keys inside the open
  `TenantTx`, then commit. Success means both happened; a failure answers an error and a retry
  finishes it. Session markers in `KN_REVOCATIONS` would make the purge transactional at the
  cost of a second marker kind and a view in kn-identity; not needed while the caller sees the
  failure and the event consumers retry.
  (review 2026-11-01, findings 1 and 7: amended) The transaction takes the user lock first, so a
  code redemption cannot slip a new grant in between the revoke and the purge, and the purge is
  unconditional (no expected sequence), so a concurrent touch can neither fail the sign-out nor
  recreate the key.
- **Q13. Ending access on status changes.** *Recommendation:* the rule "a grant or session
  created before its user's or tenant's last status change is dead" (§1 Ending access), with
  core's `statusChangedAt` (X17). Reading only the current status would let a deactivation
  that is undone before the event is handled revive every token, the same race as a status
  read at the edge. The tenant handler runs on a durable work consumer (once per event, not
  once per replica); the user sweep extends 09a's claim-link sweep; both are idempotent and
  catch events `KN_INVAL`'s 5-minute retention dropped. If spec 06 declines the field, the
  fallback is a durable consumer of the `users` and `tenants` record-change events, whose
  `previousData` and `changedFields` show the status change (spec 05 R6).
  (review 2026-11-01, findings 2 and 21: amended) The rule runs wherever a session or grant is
  used (the user check, code redemption, refresh, userinfo, the password-change call and the
  edge's `iat` rule), not only in the sweeps, so a missed event never lets an old session mint
  codes. `statusChangedAt` is set by a database trigger (X17), and every time it is compared
  with is a database `now()`.
- **Q14. How the password-change call names its grant.** The call must keep the caller's grant
  and session, so kn-identity must know which access token made it. Options: (a) the edge's
  assertion carries the token's `jti` (a new claim in spec 06's contract and spec 10's signer);
  (b) kn-identity verifies the forwarded bearer token itself, as userinfo already does (spec 10
  forwards `Authorization` on kn-identity's issuer route); (c) end everything, caller included
  (today's actual effect on OAuth grants). *Recommendation:* (b): no other spec changes, the
  issuer checks its own token the way userinfo does, and the grant is read from Postgres, so a
  token revoked a moment ago is refused at once rather than within the edge's bound.
  (review 2026-11-01, finding 13: amended) The call keeps the caller's grant only; every browser
  session ends, the caller's included, so a stolen copy of that session's cookie ends too.
  kn-identity still needs the caller's grant, so (b) stands.
- **Q15. No cleanup in Phase 1.** *Recommendation:* grant rows stay until the Phase 5 job. One
  grant per sign-in and one grant token per refresh is about 10 rows per active user per day;
  200 users make about 0.7 million rows a year, which the `(expires_at)` and partial indexes keep
  cheap.
  (review 2026-11-01, finding 20: amended) `expires_at` is the later of the newest access
  token's and the newest refresh token's expiry, so the Phase 5 job never deletes a live family
  or the rotated rows reuse detection reads.
- **Q16. Marker lifetime.** *Recommendation:* each marker's TTL is its token's remaining life plus
  120 s, the bucket's `max_age` is the longest allowed access-token lifetime plus 120 s, and
  the edge's clock skew stays at most 60 s (X18). No setting:
  the right value follows from the token. Spec 04's `identity.revocation.retention-seconds`
  existed for today's per-user marker and is dropped (X2).
  (review 2026-11-01, finding 3: amended) "No setting" now covers spec 05's generic one too: the
  bucket's `max_age` is computed in code and `streams sync` restores it. No size limit (−1),
  discard `new`. The TTL is max(1, ceil(…)) seconds on the database clock. The edge keeps an
  entry until its `expiresAtMs` on its own clock, so the margin covers only the edge's skew.
- **Q17. Conformance.** *Recommendation:* the OIDF basic plan's `oidcc-refresh-token` module
  passes (09a's CI plan), and kn-identity CI also runs the OIDF RP-Initiated Logout plan with
  `exact` post-logout clients, gating on FAILURE and WARNING like 09a Q2.
- **Q18. Direct login and grants.** *Recommendation:* direct login keeps no refresh token (09a
  C17) but records a grant without a session, so its access token is revoked like any other
  (password change, deactivation). (review 2026-11-01, finding 1: amended) It records the grant
  under the user lock, like a code redemption (09a, as amended).
- **Q19. End-session hints.** *Recommendation:* accept an expired hint and a hint whose grant is
  already revoked (a second sign-out with the same token must still clear the browser), refuse a
  token with the header `typ` `at+jwt` (an access token), and do not require a live session
  (C6).
- **Q20. Security handling.** kn-identity is a security repo (agent guide rule 10), and
  `kn-revocation` is on the edge's authorization path. *Recommendation:* CODEOWNERS review,
  never auto-merged, checked 10 minutes after the PR opens; this spec gets the reviewer bot.

### Mismatches with specs 01–10

- **X1. Spec 04 "Identity sessions" table.** It maps `kelta.auth.session.authenticated-timeout`
  (8 h) to `identity.session.max-age-seconds` and `spring.session.timeout` (30 min) to
  `identity.session.idle-timeout-seconds`. In today's code the 8 h value is the **idle** limit
  of a signed-in session (`AY:108-110`) and the 30 min value is the idle limit **before**
  sign-in (`AY:48-50`, which 09a already maps to `identity.authorize.pending-ttl-seconds`).
  *Recommendation:* keep both keys and spec 04's defaults (Q8); spec 04's rows name C14 as the
  change and the 30 min source as a new default rather than a carried value.
- **X2. Spec 04, `identity.revocation.retention-seconds`** (from
  `kelta.security.user-revocation-ttl`). Not needed: markers carry their own TTL (Q16).
  *Recommendation:* spec 04 drops the row.
- **X3. Spec 05 Q4** ("defer to slice 09a … kn-identity writes no core table, the outbox
  included"). 09a deferred it to 09b (09a X6). *Recommendation:* decided here as O1 (Q4):
  kn-identity writes the shared outbox's tenant queue and nothing else of core's; spec 05 Q4
  records the decision.
  (review 2026-11-01, finding 4: replaced) Decided as O2: kn-identity runs its own outbox in
  schema `identity` and its own relay, and writes no core table. *Recommendation:* spec 05 Q4
  records that; spec 05's Outbox contract says a module may hold the same queue tables in its
  own schema, and `kn-outbox` (kn-sdk-rust) takes the queue schema as a parameter of `Outbox`,
  `Relay`, `dead` and `testing::check_queue_tables` (its SQL names no schema today). Spec 05
  Q12's deploy template lets kn-identity publish `$KV.KN_REVOCATIONS.j.>` and keeps core's
  `$KV.>` grant for the Phase 2 `pat.` markers. kn-outbox's metrics name the outbox in an
  attribute. Built by the 09b PRs (kn-sdk-rust first).
- **X4. Spec 05 Streams contract.** The row "KV bucket streams, owner slice 09b" becomes the
  declaration of `KN_REVOCATIONS` (per-key TTL, delete markers on expiry, history 1, `max_age`
  86520 s, duplicate window 2 min); the `kv` family's first user is this slice.
  (review 2026-11-01, finding 3) The declaration fixes `max_age` in code: it gets no
  `events.stream.kn-revocations.max-age-ms` setting, and `provision-streams` and `streams sync`
  set a differing server value back. `max_bytes` and `max_msgs` −1, discard `new`.
  (finding 4) `kn-identity`'s and kn-edge's `serve` stay not ready until it exists.
- **X5. Spec 09a C13 and Storage.** The bucket `KN_IDENTITY_REVOKED` and its `j.<jti>` markers
  are removed; code reuse revokes the grant; userinfo checks the grant in Postgres; the code
  value in `KN_IDENTITY_CODES` holds the `grantId`.
  (review 2026-11-01, finding 23) **Applied to spec 09a in the review PR**, so 09a's implementer
  never builds the bucket, its `identity.stream.kn-identity-revoked.max-bytes` setting, the
  `jti`s in the code value or the userinfo marker check. 09a now creates `identity.grant` and
  `identity.grant_token` (Storage here) and writes generation 0. With them, 09a also gained the
  findings 1 and 2 changes to its own paths: the session key hash in the code value, the user
  lock and the session re-read at redemption, the `statusChangedAt` checks, and session
  `createdAt` from the database.
- **X6. Spec 09a "What other slices get → 09b"** says kn-identity's outbox is "its own schema and
  relay". *Recommendation:* O1 instead (Q4).
  (review 2026-11-01, finding 4) **Reverted:** O2 is chosen, which is what 09a says. No change to
  09a beyond naming `kn-outbox` as the base (done in the review PR).
- **X7. Spec 09a "NATS use" and C21** ("writes no core table and no outbox row"). kn-identity
  now writes outbox rows on the shared outbox, still reads core data only through the internal
  API, and consumes `kn.config.tenants.>` with a second, durable consumer.
  (review 2026-11-01, finding 4) As amended: kn-identity writes rows of its **own** outbox, so
  C21 ("writes no core table") stands; its relay publishes `$KV.KN_REVOCATIONS.j.>`, the one
  subject family outside its own buckets in its NATS permissions. Applied by the 09b build PR
  to 09a's "NATS use".
- **X8. Spec 09a Clients.** New fields `refreshTokens`, `postLogoutRedirectRule`,
  `postLogoutRedirectUris`, and their seeded values (§1 Clients).
  (review 2026-11-01, findings 5, 16 and 23) **Applied to spec 09a in the review PR**, with the
  3600 s access-token cap for a client with `refreshTokens` and the post-logout URI checks.
- **X9. Spec 09a discovery and C9.** Discovery adds `refresh_token`, `revocation_endpoint`,
  `revocation_endpoint_auth_methods_supported` and `end_session_endpoint` (09a named only the
  first two).
  (review 2026-11-01, finding 23) **Applied to spec 09a in the review PR.** 09a still serves
  none of them: its discovery lists exactly what 09a serves, and each joins when 09b builds it.
- **X10. Spec 09a §6 "The test stack before slice 10" and the 09a drafts' fixtures.** The test
  stack runs `kn bootstrap` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD`, and the drafts' README offers
  "the bootstrap admin of a dev stack" as the test account. Once 09b enforces the flag, that
  admin gets the change form instead of a code. *Recommendation:* the 09b build PR moves the
  test stack (and the dev stack, when it gains a bootstrap step) to `--claim-link-out` with a
  setup step that redeems the link (Q9).
- **X11. Spec 06 "What other slices get → 09b".** The reactivation question is answered (C12).
  Finding 1: no admin sets another user's password in Phase 1; the self-service change is
  started by the user, and `force_change` is set only by `kn bootstrap`.
- **X12. Spec 10 "Revocation view", Q5 and "What other slices get → 09b"** (merged as a draft
  while this spec was written). Three differences:
  - Spec 10 Q5 recommends `max_age` 2 h on `KN_REVOCATIONS`. An access token may live up to
    86400 s (09a `accessTokenTtlSeconds`), so a 2 h bucket age would drop a marker while its
    token still lives and revive the token. This spec gives every key its own TTL (the token's
    expiry plus 120 s) under a bucket `max_age` of 86520 s (Q16, X4; 09a's rule that a bucket's
    `max_age` is the largest TTL its settings allow). Per-key TTLs also send delete markers,
    which a bucket age does not. The view's local expiry at `expiresAtMs` (spec 10) covers every
    `j.` marker; the PAT slice gives `pat.` markers an `expiresAtMs` too.
  - Spec 10 reads `user.<tenantId>.<userId>` markers. kn-identity writes none: a deactivation
    revokes the user's grants and marks their live access tokens, and the `statusChangedAt`
    rule keeps them dead after reactivation (C12, Q3, Q13). *Recommendation:* the view drops
    the `user.` family and its test `::user_marker_refuses_tokens_issued_before`, since a family
    nobody writes is dead code on the authorization path.
  - Spec 10 Q5 has kn-identity write `j.<jti>` "in addition to its own `KN_IDENTITY_FLOW`
    marker" (09a's review renamed that bucket `KN_IDENTITY_REVOKED`). That marker is gone (X5);
    the bucket, the key and the outbox path are as spec 10 recommends.

  *Recommendation:* spec 10's Q5 and Revocation view follow this spec when slice 10 is built;
  the marker value is spec 10's (`revokedAtMs`, `expiresAtMs`).
  (review 2026-11-01) Spec 10's own review applies the per-key TTL under a bucket `max_age` of
  86520 s and drops the `user.` family. The `iat` rule of X20 replaces what the `user.` family
  did (finding 2).
- **X13. Spec 09a §4** lists the forced change and direct login's `credentials_expired` as 09b's.
  They land here (R14, C16, C17); no conflict.
- **X14. Spec 09a Sessions** ("09a has no idle timeout, touch, sign-out or listing"): the
  session value gains `touchedAt`, its TTL becomes min(idle, `expiresAt` − now), and a touch
  rewrites it (§1 Browser sessions). No conflict.
- **X15. Inventory.** `identity.oidc-provider` owns `/oauth2/revoke` (09a §8 already moves it
  here). `identity.sessions-signout` owns `POST`/`DELETE /auth/session` and the internal
  revoke-sessions route, which are not ported (§4). Updated by the build PR (§8).
- **X16. `specs/p1/README.md`.** 09b depends on "09a · spike h". It also needs 04, 05 and 06
  (09a's row now lists them too), and slice 10 for the edge checks. *Recommendation:* add 04,
  05 and 06. (review 2026-11-01) Done in the review PR.
- **X17. Spec 06 Internal tenancy API.** The principal answer, `/internal/tenants` and
  `/internal/tenants/{id}` gain `statusChangedAt`: core sets it to the database's `now()` in the
  same write that changes `status` (and at creation), so it shares a clock with kn-identity's
  `created_at` columns (Q13). Spec 06 C16 and Q5 stay: `kn.inval.principal` is still the trigger
  and kn-identity still reads the principal. *Recommendation:* add the field (spec 06 and
  `openapi/internal/tenancy.yaml`).
  (review 2026-11-01, findings 2 and 21: amended) A `BEFORE UPDATE OF status` trigger on
  `platform_user` and `tenant` sets `status_changed_at = now()` when the value changes, and
  the column defaults to `now()` on insert, so no write path can forget it (record CRUD on
  `users`, the platform tenant API, bootstrap, later SCIM and imports); one test per write path.
  The lookup answer returns it too (userinfo). Spec 06 is not edited by this PR: its build PR
  applies this item.
- **X18. Spec 10 Settings, `edge.jwt.clock-skew-seconds` (0–300, default 30).** A skew above
  120 s lets the edge accept a revoked access token after its marker expired (`exp` + 120 s).
  *Recommendation:* the range becomes 0–60, and spec 10 names the markers' margin as the reason.
  Raising the margin instead would make every marker live longer for a value no clock needs.
  (review 2026-11-01, finding 3) The margin covers the skew alone only because the view keeps
  a `j.` entry until its `expiresAtMs` on the edge's clock (X20); otherwise the offset between
  the writer's clock and the edge's would count too. Spec 10's own review applies the 60 s cap.
- **X19. Spec 09a Secrets** (review 2026-11-01, finding 6). 09a names the in-transit secrets
  and the request bodies that are never logged for its own routes. *Recommendation:* its list
  gains this slice's values and routes (§1 Secrets): the presented refresh token,
  `currentPassword`, `newPassword`, `confirmPassword`, the change ticket and `/oauth2/revoke`'s
  `token`, and the bodies and query strings of `I/oauth2/revoke`, `I/connect/logout`,
  `I/change-password` and `I/auth/password/change`. Applied by the 09b build PR.
- **X20. Spec 10** (review 2026-11-01, findings 2, 3, 5 and 17). Slice 10's part of this
  review, recorded in spec 10 as one X item for slice 10's build (§1 "What other slices get
  → Slice 10"): the `iat` rule against `statusChangedAt`; keeping a `j.` entry until its
  `expiresAtMs`; the gauge `edge_revocation_view_staleness_seconds` with an alert rule; the
  setting `edge.revocation.max-stale-seconds` (platform scope, seeded `0` = disabled; above 0, a
  staler view makes the edge answer `503` on authenticated routes, an operator's opt-in to fail
  closed); and no logged query string on kn-identity's routes.
  (review 2026-11-01) Recorded in spec 10 as its X19 in the review PR, with the writer change
  of O2 (kn-identity's markers come from its own relay, not the shared outbox spec 10 names).
  Spec 10's other X items stay as its own review left them.

## 6. Test map

Black-box drafts are in `acceptance-drafts/p1-09b/` (none has run). `@contract` tests run on
today's Kelta first (`make contract-oracle`, twice, fresh stacks), then on Kelta Next. Every
other test runs on Kelta Next only: on 09a's test stack once 09b lands, and the edge checks
(the access token refused at the edge within the bound) once slice 10 lands.

(review 2026-11-01, finding 8) kn-acceptance's `identity/` reference suite
(`identity/tests/sign-in.spec.ts`, "`identity/`" below) already holds cases of this slice:

- Two `@contract` refresh cases. They gate R2 and R3; the drafts no longer copy them.
- Two cases quarantined in `quarantine/identity.md` as the security holes Kelta Next must close:
  `Refresh-token rotation › replaying a replaced refresh token revokes its successor too` (C1)
  and `Sign-out › after sign-out the session's refresh token is refused` (C5). A `@contract`
  case can only assert what today's Kelta already passes, so Kelta Next's gate for C1 and C5 is
  the `acceptance/identity/` cases named in those rows. The two reference cases stay quarantined until
  today's Kelta is fixed; a separate session is proposed for that fix. Once they pass there,
  they leave quarantine and may be tagged `@contract`, since both stacks then pass them.
- Two untagged sign-out cases that pin today's UI (R8, R11). They stay reference cases.

(spec 11 review 2026-11-01) On Kelta Next the seeded platform SPA is a cookie client (C19), so
the `@contract` refresh and end-session cases, the drafts' and `identity/`'s, run there with a
public test client that keeps refresh tokens in the body (the drafts' README, Fixtures).

| Rule | Test | Where |
|---|---|---|
| R1 | `api/oidc-sessions.spec.ts › discovery advertises refresh, revocation and end-session @contract` | `kn-acceptance` `@contract` |
| R2 | (review 2026-11-01, finding 8) `identity/` `Refresh-token rotation › a refresh returns a new refresh token and an access token the gateway accepts @contract` (rotation, the gateway accepts the new access token); `api/oidc-sessions.spec.ts › a refresh answer is a full token response with an ID token of the same user @contract` (the response's fields and headers, and R7, which the `identity/` case does not check) | `@contract` (`identity/`, `api/`) |
| R3 | (review 2026-11-01, finding 8) `identity/` `Refresh-token rotation › the replaced refresh token is refused with invalid_grant @contract` (the drafts' copy is dropped); `api/oidc-sessions.spec.ts › an unknown refresh token is refused @contract` | `@contract` (`identity/`, `api/`) |
| R4 | `identity_refresh::tests::core_timeout_is_503_and_spends_nothing`, `::no_transient_failure_answers_invalid_grant` | kn-identity unit |
| R5 | `api/oidc-sessions.spec.ts › a refresh without client_id is refused @contract`; `acceptance/identity/refresh.spec.ts › a client without refresh tokens cannot refresh`, (review 2026-11-01, finding 9) `› a refresh token sent with another client's id spends and revokes nothing`; `identity_refresh::tests::unknown_client_is_401`, `::repeated_client_id_is_invalid_request`, (finding 9) `::other_clients_token_is_invalid_grant_and_revokes_nothing`, (finding 11) `::dead_foreign_and_unknown_tokens_share_one_body` | `@contract`; Kelta Next suite; kn-identity unit |
| R6 | (review 2026-11-01, finding 8) `api/oidc-sessions.spec.ts › the CLI's code redemption returns no refresh token @contract`; `identity_settings::tests::seeded_clients_refresh_fields`, `::seeded_refresh_lifetimes`; `identity_refresh::tests::rotation_starts_a_new_idle_window`, `::idle_expired_token_is_invalid_grant` (test clock) | `@contract`; kn-identity unit |
| R7 | `api/oidc-sessions.spec.ts › a refresh answer is a full token response with an ID token of the same user @contract`; `acceptance/identity/refresh.spec.ts › a refreshed ID token keeps sid and auth_time and has no nonce`; OIDF `oidcc-refresh-token` | `@contract`; Kelta Next suite; kn-identity CI |
| R8, R9 | `api/oidc-sessions.spec.ts › end-session signs the browser out and returns to the client @contract`; (finding 8) `identity/` `Sign-out › sign-out returns to the UI and ends the kelta-auth session` (reference: it pins today's UI's post-logout URI) | `@contract`; reference |
| R10 | (P4) `api/oidc-sessions.spec.ts › end-session without id_token_hint is refused` is no longer `@contract`: it records today's Kelta, and Kelta Next asks instead (C20); `acceptance/identity/sign-out.spec.ts › end-session errors are pages, never redirects` (errors other than a missing hint); `identity_logout::tests::expired_hint_is_accepted`, `::modified_hint_is_refused`, `::access_token_hint_is_refused`; OIDF RP-Initiated Logout plan | `@contract`; Kelta Next suite; kn-identity unit and CI |
| R11 | `api/oidc-sessions.spec.ts › end-session refuses a post-logout URI on another origin @contract`; (finding 8) `identity/` `Sign-out › sign-out refuses a post-logout redirect outside the UI` (reference); `identity_logout::tests::redirect_origin_rule`, `::exact_rule`, `::refuses_userinfo_fragment_and_relative`, (finding 16) `::refuses_ambiguous_spellings`; `identity_settings::tests::post_logout_uris_are_validated` | `@contract`; reference; kn-identity unit |
| R12 | `acceptance/identity/refresh.spec.ts › refresh after deactivation is refused, and reactivation revives nothing`, `› a deactivation undone at once still ends the older grants`; `acceptance/identity/sign-out.spec.ts › deactivating a user ends their sessions`; `identity_sweeps::it::inval_for_inactive_user_ends_everything`, `::inval_for_unchanged_status_changes_nothing`, `::reactivated_before_the_event_still_ends_older_grants`, `::gap_sweep_catches_a_missed_deactivation`; `identity_refresh::tests::grant_older_than_status_change_is_revoked` | Kelta Next suite; kn-identity integration |
| R13 | `acceptance/identity/password-change.spec.ts › a user changes their password and keeps only this grant`, `› a new password that breaks a rule or repeats the current one is refused` | Kelta Next suite |
| R14 | `acceptance/identity/password-change.spec.ts › a flagged credential must be changed at sign-in, then continues to the client` (its account is a bootstrap admin); `acceptance/platform/identity-sessions.sh › a flagged credential gets credentials_expired at direct login`; 09a `identity-bootstrap.sh › the password variable sets a credential and is never printed` (the flag is set) | Kelta Next suite; `acceptance/platform/` |
| R15 | `acceptance/identity/refresh.spec.ts › a refresh may narrow the scope, never widen it` | Kelta Next suite |
| C1 | `acceptance/identity/refresh.spec.ts › reusing a rotated refresh token revokes the whole family`; (finding 8) `identity/` `Refresh-token rotation › replaying a replaced refresh token revokes its successor too` (quarantined until today's Kelta is fixed); `identity_refresh::it::concurrent_rotation_one_wins_the_other_is_reuse`, `audit::it::reuse_ends_the_session_and_every_grant_bound_to_it` (spec p2/11), `::reuse_marks_every_live_access_token`, (finding 9) `::revoke_during_rotation_marks_the_new_token` | Kelta Next suite; reference; kn-identity integration |
| C2 | `identity_refresh::it::only_the_hash_is_stored`; `identity_store::tests::refresh_hash_has_no_serialize`, (finding 10) `::code_hash_has_no_serialize` (`static_assertions`) | kn-identity integration and unit |
| C3 | `identity_refresh::tests::absolute_limit_bounds_every_rotation`, `::tenant_value_applies_to_new_tokens_only`; (finding 19) `identity_settings::tests::tenant_lifetime_above_platform_is_refused`, `::grant_holder_cannot_lengthen_either`, `::reader_takes_the_smaller_value` | kn-identity unit |
| C4 | `acceptance/identity/refresh.spec.ts › refresh after deactivation is refused, and reactivation revives nothing`; `identity_refresh::tests::claims_come_from_current_data`, `::email_change_keeps_the_grant`, `::lookup_of_another_user_revokes` | Kelta Next suite; kn-identity unit |
| C5 | `acceptance/identity/sign-out.spec.ts › end-session revokes the session's refresh tokens`, `› end-session refuses the session's access tokens at the edge`, (finding 1) `› a code issued before end-session is refused after it`; (finding 8) `identity/` `Sign-out › after sign-out the session's refresh token is refused` (quarantined until today's Kelta is fixed); (finding 9, Q12) `identity_logout::it::purge_failure_is_503_and_a_retry_finishes`; (finding 7) `identity_logout::it::sign_out_wins_over_a_concurrent_touch` | Kelta Next suite; reference; kn-identity integration |
| C6 | `acceptance/identity/sign-out.spec.ts › end-session keeps the user's other sessions`, `› end-session works after the session has ended and twice with one hint`, (finding 12) `› end-session with another user's hint keeps this browser's session`; `identity_logout::tests::cookie_session_of_another_user_is_kept` (and no `Set-Cookie`) | Kelta Next suite; kn-identity unit |
| C7 | `acceptance/identity/sign-out.spec.ts › end-session without a post-logout URI shows the signed-out page and clears the cookie`, `› end-session errors are pages, never redirects`; (finding 9) `identity_pages::tests::new_pages_send_the_security_headers` (`form-action 'none'` on both sign-out pages, finding 15) | Kelta Next suite; kn-identity unit |
| C8 | `acceptance/identity/sign-out.spec.ts › a client without a post-logout rule is never redirected`; `identity_settings::tests::client_schema_post_logout_fields` | Kelta Next suite; kn-identity unit |
| C9 | (finding 8) `api/oidc-sessions.spec.ts › the revocation endpoint refuses a caller without client authentication @contract`; `acceptance/identity/revocation.spec.ts › revoking a refresh token ends its grant`, `› revoking an access token ends its grant`, `› an unknown or malformed token answers 200`, `› a refused revocation ends nothing`, (finding 11) `› a public client cannot revoke or probe another client's token`, (finding 9) `› revoking a rotated refresh token ends the live family`; (finding 11) `identity_revoke::tests::public_caller_learns_nothing_about_foreign_tokens`, `::confidential_caller_gets_400_for_a_foreign_token` | `@contract`; Kelta Next suite; kn-identity unit |
| C10 | `acceptance/identity/refresh.spec.ts › a revoked family's access token is refused at userinfo and at the edge`; `kn_revocation::it::marker_reaches_the_view_after_commit`, `::rollback_publishes_nothing`, `::view_replays_then_follows`, `::view_resumes_after_reconnect`, `::expired_marker_is_dropped_locally`, `::marker_ttl_is_exp_plus_margin`; (finding 3) `kn_revocation::tests::ttl_is_at_least_one_second`, `::max_age_covers_the_longest_access_token`, `::early_delete_keeps_the_entry_until_expires_at`, `kn_nats::tests::revocations_max_age_is_not_a_setting`; (finding 4) `kn::tests::missing_revocations_bucket_is_not_ready`; `identity_revocation::it::markers_cover_every_live_access_token`; slice 10's edge latency test (p99 under 1 s at R3) | Kelta Next suite; kn-sdk-rust unit and integration; kn-identity integration; kn-dev `kn`; kn-edge |
| C11 | 09a `acceptance/identity/oidc.spec.ts › reusing a code revokes its tokens at userinfo` (kept); `identity_oidc::it::code_reuse_revokes_refreshed_tokens_too`; `identity_userinfo::it::unknown_jti_is_401`, `::revoked_grant_is_401` ((finding 23) built with 09a, its §6) | Kelta Next suite; kn-identity integration |
| C12 | `acceptance/identity/refresh.spec.ts › refresh after deactivation is refused, and reactivation revives nothing`, `› a deactivation undone at once still ends the older grants`; `acceptance/identity/sign-out.spec.ts › deactivating a user ends their sessions`; `identity_sweeps::it::reactivated_before_the_event_still_ends_older_grants` | Kelta Next suite; kn-identity integration |
| C13 | `acceptance/identity/refresh.spec.ts › a tenant that leaves ACTIVE loses every grant` ((finding 9) after the reactivation, userinfo and the edge also refuse the older access token); `identity_sweeps::it::tenant_sweep_is_idempotent`, `::reloaded_applies_the_tenant_rule`, `::tenant_reactivated_before_the_event_still_loses_older_grants`, (finding 1) `::tenant_sweep_goes_user_by_user_under_the_lock` | Kelta Next suite; kn-identity integration |
| C14 | `identity_sessions::tests::idle_session_is_no_session`, `::touch_is_throttled_to_a_tenth_of_idle`, `::touch_never_passes_max_age`, `::revision_conflict_retries_once`, `::refresh_never_touches`, (finding 7) `::touch_never_recreates_a_purged_session`, (finding 22) `::idle_limit_is_read_at_use`, (finding 9, Q1) `::idle_expiry_keeps_the_grants` | kn-identity unit (test clock) |
| C15 | `acceptance/identity/password-change.spec.ts › a user changes their password and keeps only this grant`, `› a wrong current password is refused and counts toward lockout`, `› the call needs a signed-in user`, (finding 1) `› a code issued in another browser before the change is refused after it`; `identity_password::change::tests::bearer_checks_match_userinfo`, `::cookie_is_not_a_credential`, `::locked_and_missing_look_like_wrong`, `::equal_work`, `::grant_holder_changes_own`, (finding 13) `::caller_grant_survives_every_session_ends`, (finding 2) `::grant_older_than_status_change_is_401`; (findings 9 and 14) `identity_password::change::it::concurrent_changes_one_wins` (the loser gets `409` and counts nothing) | Kelta Next suite; kn-identity unit and integration |
| C16 | `acceptance/identity/password-change.spec.ts › a flagged credential must be changed at sign-in, then continues to the client`, (finding 9) `› a wrong current password on the change form counts toward lockout`; `identity_password::forced::tests::ticket_is_single_use`, `::ticket_is_bound_to_the_browser`, `::expired_ticket_restarts_the_request`, (finding 14) `::guard_miss_rerenders_and_counts_nothing`; (finding 15) `identity_pages::tests::change_form_allows_the_client_origin` | Kelta Next suite; kn-identity unit |
| C17 | `acceptance/platform/identity-sessions.sh › a flagged credential gets credentials_expired at direct login`; (finding 9, Q18) `identity_password::change::it::direct_login_grant_is_revoked` | `acceptance/platform/`; kn-identity integration |
| C18 | `identity_revocation::it::markers_are_enqueued_in_the_revoking_tx`; `kn::tests::identity_markers_are_relayed` (all-in-one); (finding 4) `kn_outbox::it::queue_tables_in_another_schema`, `identity_outbox::it::bucket_failure_stalls_only_the_identity_relay` (core's relay keeps publishing) | kn-identity integration; kn-dev `kn`; kn-sdk-rust integration |
| C19 | (spec 11 review 2026-11-01) `acceptance/identity/refresh-cookie.spec.ts › code redemption sets the cookie and leaves the token out of the body`, `› a refresh reads the cookie and rotates it`, `› a refresh token in the body is refused`, `› a request from an unlisted origin is refused and spends nothing`, `› only a listed origin gets CORS with credentials`, `› reuse clears the cookie`, `› revocation reads the cookie and clears it`, `› end-session clears the cookie`; `identity_cookie::tests::name_and_attributes` (`__Secure-` and `Secure` on https, `kn_rt` without `Secure` on an http loopback issuer, `Path`, `Max-Age`), `::cleared_on_every_invalid_grant`, `::end_session_clears_it_only_with_the_session_cookie`, `identity_settings::tests::cookie_flag_needs_refresh_tokens_and_a_public_client`, `identity_secrets::tests::refresh_cookie_is_not_logged` | Kelta Next suite; kn-identity unit |
| C20 | (P4) `acceptance/identity/sign-out.spec.ts › end-session without a hint asks and ends nothing`, `› the confirmation signs this browser out and shows the signed-out page`, `› the confirmation returns to a client's listed post-logout URI with state`, `› a post-logout URI without a hint needs client_id`, `› a confirmation posted from another site ends nothing`, `› a spent confirmation is refused`; `identity_logout::tests::confirmation_page_headers` (`form-action 'self'`, `frame-ancestors 'none'`), `::confirm_needs_the_browser_binding`, `::post_logout_uri_without_hint_needs_client_id`; `it::logout::confirm_ends_only_the_cookie_session`; `identity_secrets::tests::new_route_bodies_are_not_logged` covers `/connect/logout/confirm`; OIDF RP-Initiated Logout plan (`-no-params` and `-only-state` show the confirmation; their result is recorded in §9) | Kelta Next suite; kn-identity unit and integration; CI |
| User lock and code redemption (findings 1, 10) | `acceptance/identity/sign-out.spec.ts › a code issued before end-session is refused after it`; `acceptance/identity/password-change.spec.ts › a code issued in another browser before the change is refused after it`; `identity_oidc::it::code_from_an_ended_session_is_invalid_grant` (end-session, self-service change, forced change, deactivation), `::redemption_racing_sign_out_leaves_no_live_grant` (a barrier between the two transactions), `::concurrent_redemptions_one_wins_then_both_end`; `trybuild` `identity_store::ui::revoke_needs_a_user_lock` | Kelta Next suite; kn-identity integration and compile-fail |
| The `statusChangedAt` rule (findings 2, 21) | `identity_oidc::tests::session_older_than_status_change_gets_no_code`; `identity_userinfo::it::grant_older_than_status_change_is_401`; `identity_password::change::tests::grant_older_than_status_change_is_401`; `identity_sweeps::it::active_branch_skips_the_listing_for_an_old_change`; spec 10 `::token_issued_before_status_change_is_401` (X20); spec 06's trigger tests (X17) | kn-identity unit and integration; kn-edge; kn-core |
| Secrets (finding 6) | `identity_secrets::tests::new_route_bodies_are_not_logged` (a capture layer over one request to each route, with marker values); `identity_store::tests::passwords_and_ticket_have_no_serialize` | kn-identity unit |
| Tenant isolation (rule 4; finding 9) | `acceptance/identity/refresh.spec.ts › tokens of another tenant are refused everywhere`; `identity_store::it::grant_rows_are_tenant_isolated` | Kelta Next suite; kn-identity integration |
| `expires_at` (finding 20) | `identity_store::it::expires_at_covers_the_refresh_family` | kn-identity integration |
| The edge (X20; findings 2, 3, 5, 17) | slice 10's tests for the `iat` rule, the view's local expiry, the staleness gauge and its alert, `edge.revocation.max-stale-seconds`, and no query string in the access log; spec 10 X19 names them and slice 10's build adds them to its test map | kn-edge |
| Discovery (X9) | `acceptance/identity/refresh.spec.ts › discovery advertises exactly the 09b additions` | Kelta Next suite |
| Q17 | kn-identity CI `conformance` job: basic plan with `oidcc-refresh-token` PASSED; RP-Initiated Logout plan 0 FAILURE, 0 WARNING | kn-identity CI |
| P1, P3, ASVS | `asvs-map` CI check (09a Q15) with ASVS 5.0.0 rows V6.2.2, V6.2.3, V7.3.1, V7.3.2 ((review 2026-11-01, finding 19) mapped to both the browser session's and the refresh family's lifetimes), V7.4.1–V7.4.3, V7.5.1, V10.4.5, V10.4.8, V10.6.2 mapped to tests, and V7.4.5, V7.5.2, V10.4.9 planned (P3) | kn-identity CI |

## 7. Contracts touched

- `kn-protocol/openapi/identity/oidc.yaml` (external, 09a's): the refresh grant, its errors and
  `temporarily_unavailable`; `POST /oauth2/revoke`; `GET`/`POST /connect/logout`; the discovery
  additions. (spec 11 review 2026-11-01) The refresh cookie (C19): `refresh_expires_in` in the
  token answer, the cookie on the token and revocation endpoints, and their `Origin` rule. Not
  external contract: the answer without the flag is unchanged.
- `kn-protocol/openapi/identity/account.yaml` (new): `POST I/auth/password/change` (JSON:API
  document and error envelope).
- `kn-protocol/schemas/revocation/marker.schema.json` (new) and the key grammar of
  `KN_REVOCATIONS` (`j.<jti>`, `pat.<sha256>` reserved for Phase 2): the contract between the
  writers (kn-identity now, core in Phase 2) and the reader (kn-edge). `kn-revocation` in
  kn-sdk-rust is generated from it.
- The internal AsyncAPI document (spec 05): the `kv` family subject
  `$KV.KN_REVOCATIONS.j.<jti>` with its `Nats-TTL` header.
- `kn-protocol/schemas/identity/clients.schema.json`: `refreshTokens`, `postLogoutRedirectRule`,
  `postLogoutRedirectUris`; (spec 11 review 2026-11-01) and `refreshTokenCookie` (C19), with the
  platform SPA's seeded `true`. (review 2026-11-01, finding 23) Written by 09a's build, with the
  3600 s cap for a client with `refreshTokens` (finding 5) and the post-logout URI checks (finding
  16).
- `kn-protocol/packages/identity/platform/setting-definitions.json`: the three new keys;
  (review 2026-11-01) the `identity.outbox.relay.*` keys (finding 4), and the validator hook that
  refuses a tenant lifetime above the platform's (finding 19).
- `kn-protocol/openapi/internal/tenancy.yaml` (spec 06's): `statusChangedAt` on the principal
  and tenant answers (X17), (review 2026-11-01, finding 2) and on the lookup answer.
- (review 2026-11-01, finding 4) kn-identity's outbox tables: spec 05's queue DDL in schema
  `identity` (kn-sdk-rust `kn-outbox/docs/schema.md` names the schema parameter).
- (review 2026-11-01, finding 5) Spec 10's settings package: `edge.revocation.max-stale-seconds`
  (X20, slice 10's build).
- `kn-protocol/packages/system-modules/kn-identity.routes.json` (spec 10): no change; every new
  route lies under the public issuer route.
- `kn-nats`'s declaration list: `KN_REVOCATIONS` (X4), (review 2026-11-01, finding 3) with a
  fixed `max_age` and no setting.

## 8. Docs to update

- kn-identity `CLAUDE.md` and `.claude/docs/`: `refresh.md` (grants, rotation, reuse, the
  user check; (spec 11 review 2026-11-01) the refresh cookie, its `Origin` rule and when it is
  cleared), `sessions.md` (two lifetimes, idle and touch, ending), `revocation.md` (the revoke
  procedure, markers, the bound, the sweeps), `passwords.md` (self-service and forced change,
  `force_change`), `asvs.json` (the §6 rows; P1, P3), `conformance.md` (the
  RP-Initiated Logout plan).
- kn-sdk-rust: `kn-revocation`'s crate docs (key grammar, `RevocationView`, readiness and
  reconnect rules; (review 2026-11-01, finding 3) the local expiry at `expiresAtMs` and the TTL
  rounding); (review 2026-11-01, finding 4) `kn-outbox`'s docs: the queue schema parameter.
- kn-core `docs/schema.md`: `identity.grant` and `identity.grant_token` with their foreign keys.
  (review 2026-11-01, finding 23) Written by 09a's build, which creates them; this slice adds
  kn-identity's outbox tables.
- (review 2026-11-01) kn-identity `.claude/docs/`: `locking.md` (the user lock, who takes it,
  finding 1), `outbox.md` (its own outbox and relay, operations, finding 4), `secrets.md` (the
  new secrets, finding 6).
- kn-dev `CLAUDE.md` → Dev stack: first access by claim link (Q9, X10); the `KN_REVOCATIONS`
  and `KN_IDENTITY_TICKETS` buckets. (build 2026-11-01) Done in kelta-io/kn-dev#72: the test
  stack gives first access by claim link, the dev stack keeps its flagged dev password (§9 item
  15).
- `inventory/features.yaml`: `identity.refresh-rotation` (owns `/oauth2/revoke` from
  `identity.oidc-provider`; tests: the `@contract` rows), `identity.sessions-signout` (owns:
  `/connect/logout`; the not-ported routes noted), `identity.password-change` (owns:
  `POST I/change-password`, `POST I/auth/password/change`): status and tests when built.
  (review 2026-11-01, finding 20) `identity.authorization-retention`: today's retention sweep
  (`AY:124-133`) is deferred to Phase 5, not dropped, and keeps a family's rows until its
  refresh tokens expire.
- kn-acceptance `README.md`: the `identity/` suite row gets the refresh and end-session
  `@contract` tests; the logout journey's Kelta Next run. (review 2026-11-01, finding 8) Its
  inventory table maps `identity/tests/sign-in.spec.ts › Refresh-token rotation › *` and
  `› Sign-out › *` to this slice already; the `@contract` cases of `api/oidc-sessions.spec.ts`
  join `api/README.md`, and `quarantine/identity.md` keeps its two rows until today's Kelta is
  fixed (§6).
- Spec 04 (X1, X2), spec 05 (X3, X4), spec 06 (X11, X17), spec 09a (X6, X7, X10, X13, X14,
  X19), spec 10 (X12, X18): each by the PR that builds the change, as the X items say.
  (review 2026-11-01) Done in the review PR: spec 09a (X5, X8, X9 and the amendments of
  findings 1, 2, 5, 10 and 19), spec 10's X item (X20, spec 10 X19), and `specs/p1/README.md`
  (X16).
- This status line.

## 9. As built (build 2026-11-01)

What was built:

- kelta-io/kn-sdk-rust#14 (merged, tagged `v0.11.0`): `kn-outbox`'s queue schema parameter
  (X3): `QueueSchema::core()` / `named(..)` on `Outbox` (`in_schema`, `connect_in`), the relay,
  `dead::{list_in, replay_in, discard_in}`, the metrics attribute `outbox`, and
  `testing::{tables_sql_in, check_queue_tables_in, catalog_exceptions_in, depth_in}`. The SQL of
  each schema is rendered once from static text, so no statement is built at run time.
- kelta-io/kn-sdk-rust#15 (merged after Craig's review, tagged `v0.11.1`): `kn-revocation`'s
  writer, `enqueue_access_revoked` (subject `$KV.KN_REVOCATIONS.j.<jti>`, partition key
  `(KN_REVOCATIONS, j.<jti>)`, `Nats-TTL` max(1, ceil(exp + 120 s − now)) s), on the caller's
  outbox in the caller's `TenantTx`; `/crates/kn-revocation/` in CODEOWNERS.
- kelta-io/kn-protocol#13 (merged): `oidc.yaml` (the refresh grant, `/oauth2/revoke`,
  `/connect/logout`, `/change-password`, the discovery additions, the refresh cookie),
  `openapi/identity/account.yaml` (`password-changes`), the error codes
  `CURRENT_PASSWORD_INVALID` and `CONFLICT`, the marker schema and AsyncAPI operation, and the
  ten setting definitions.
- kelta-io/kn-core#16 (merged; `kn-core` `v0.14.1` on kn-sdk-rust `v0.11.3`, pin-only) and #23
  (merged): `docs/schema.md` lists kn-identity's outbox tables. kn-core#20 (another session)
  installs kn-identity's definitions with the `at-most-inherited` check, which is this spec's
  "a tenant may only shorten" (finding 19).
- kelta-io/kn-identity#5 (merged after Craig's review: the conformance seed test holds on both
  cores) and #6 (merged, pin-only; tagged `v0.1.2`: kn-sdk-rust `v0.11.3`, kn-core `v0.14.1`).
- kelta-io/kn-identity#7 (merged after Craig's review, 8ea0a23, tagged `v0.2.0`): the slice. Refresh grant and
  cookie, revocation endpoint, the revoke procedure, kn-identity's outbox (`0002`) and relay,
  browser-session idle and touch, end-session, the status sweeps and the consumer
  `kn-identity-tenant-sweep`, self-service and forced password change with
  `KN_IDENTITY_TICKETS`, direct login's `credentials_expired`, the counters, the docs, the ASVS
  rows and the two conformance plans.
- kelta-io/kn-acceptance#18 (merged, 1df1eeb): the drafts of `acceptance-drafts/p1-09b/` ported
  and gated on `KN_SLICES` listing `09b`. The `@contract` suite passes on today's Kelta (fresh
  stacks: 99/99 twice, then 109/110 twice after slice 10's cases joined; the one skip is slice
  10's `an expired token is 401` without `EXPIRED_TOKEN`), with all nine `oidc-sessions` cases.
  Today's Kelta answers a refresh with an unknown client `401` with an empty body, so those
  `@contract` cases assert the status only; `invalid_client` is checked on Kelta Next.
- kelta-io/kn-dev#72: `kn` on kn-identity `v0.2.0` (kn-core `v0.14.1` and kn-sdk-rust `v0.11.3`
  stay: kn-identity `v0.2.0` pins the same, so the binary has one copy of each). C10's
  `missing_revocations_bucket_is_not_ready` and C18's `identity_markers_are_relayed` run the real
  `kn` binary (item 14). The test stack gives first access by claim link (X10, item 15);
  `kn/tests/compose.rs` checks that its `kn-bootstrap` runs `--claim-link-out` with the password
  variable empty. `CLAUDE.md` names `KN_REVOCATIONS`, identity's four buckets, kn-identity's
  outbox and relay, and what `kn outbox dead` does not reach yet. Spec 09a §6 gets X10.
- kelta-io/kn-acceptance#20: `acceptance/platform/identity-first-access.sh`, the test stack's setup
  step (X10): it copies the claim link out of the exited `kn-bootstrap` container, redeems it with
  `OIDC_PASSWORD` and prints `OIDC_ISSUER` and `OIDC_USERNAME`; `TENANT_SLUG` makes a tenant admin
  who is not the platform admin. `acceptance/identity/README.md` → Fixtures uses it, and 09a's
  `oidc.spec.ts › discovery advertises exactly what is served` accepts 09b's additions (X9) when
  `KN_SLICES` lists `09b`. The Kelta Next suites' first run is in Follow-ups.
- (P4, C20) kelta-io/kn-identity#9 (open; Craig's review, never auto-merged; version `0.3.0`):
  the sign-out confirmation. End-session without a hint asks; `POST I/connect/logout/confirm`
  spends the `l.` ticket and ends the browser's own session through End-session's effect
  (`logout::end`, the revoke procedure, the KV purge under the user lock). Tests: C20's four
  kn-identity rows and the secrets test; the route-table snapshot, `docs/asvs.json` (V10.6.2,
  V3.5.1, V3.4.6, V7.4.1), `.claude/docs/` and the conformance expectations change with it.
- (P4) kelta-io/kn-protocol#20 (merged): `oidc.yaml`'s `id_token_hint` is optional, the
  confirmation answer, and `/{slug}/connect/logout/confirm` (not external contract).
- (P4) kelta-io/kn-acceptance#21 (auto-merge): C20's six cases in `acceptance/identity/sign-out.spec.ts`,
  gated on `KN_SLICES` listing `09b-p4`; R10's case leaves `@contract` (item 23).

Where the build differs from the text above:

1. **The marker schema keeps kn-protocol's internal path**
   `schemas/internal/revocation-marker.v1.schema.json` (with the key grammar in `$defs/key`),
   not `schemas/revocation/marker.schema.json` (§7).
2. **`kn-identity migrate` also provisions `KN_REVOCATIONS`** from kn-nats' declaration
   (idempotent), so kn-identity runs on its own; `serve` stays not ready without the bucket.
3. **Code reuse revokes by the code's hash** (`Selector::Code`): "the code's grant" of the
   revoke procedure.
4. **The self-service change authenticates before it reads the body**, the order of
   `account.yaml`; the table in Password change lists the body second.
5. **The forced change takes its ticket inside the change transaction, after the guarded
   write**, so a rehash-guard miss keeps the ticket for the retry (the text takes it first).
6. **Sign-in re-checks the credential hash under the user lock and writes the session before
   that transaction commits**; a changed hash fails like a wrong password and counts nothing.
   This closes a race the text left open: a sign-in that verified the old password could write
   its session after a password change had listed the user's sessions, and the session would
   survive the change. Direct login writes its grant in the same transaction.
7. **A session value without `touchedAt` is no session**: every live browser session ends once
   when 09b is deployed (sign-in only; tokens are untouched).
8. **Sweeps**: the tenant-wide session listing has its own bound (20 s, or
   `identity.kv.timeout-ms` when longer: a code constant, below the consumer's 30 s
   `ack_wait`); the tenant consumer sends progress acks per user; finding 21's listing skip
   also applies to the tenant rule's `ACTIVE` branch; a failed user or tenant is logged, counted
   (`identity_sweep_runs_total{outcome="failed"}`) and left for the next run, and the
   invalidation consumer runs beside the gap sweep, never after it.
9. **End-session**: an absent or unreadable session cookie gets no `Set-Cookie`; an unknown
   `client_id` refuses only when a post-logout URI is sent; any repeated parameter is refused.
10. **Session removal without the lock** is refused at run time (`KvStore::remove` and `take`
    refuse the sessions bucket); the compile-time guarantee is that `purge_session` and the
    revoke procedure need a `&UserLock`. The `trybuild` row of §6 is two `compile_fail` doc
    tests on `UserLock`.
11. **Test names**: a §6 row `identity_X::tests::name` is `<module>::tests::name`, or
    `it::<area>::name` when it needs the database (`it::refresh`, `it::revoke`, `it::logout`,
    `it::sessions`, `it::sweeps`, `it::password`, `it::secrets`, `it::store`, `it::outbox`).
12. **No CORS preflight yet** on `/oauth2/revoke` and `/auth/password/change` (nor on
    userinfo, spec 09a §9 item 4); kn-identity's preflight routes are one follow-up for all
    three. (follow-up 2026-11-01) Built in kelta-io/kn-identity#11 with the claim-link mint's
    (spec 11 X20); the answer is spec 09a §9 → Follow-ups → CORS preflights.
13. **Conformance**: `conformance/first_sign_in.py` replaces the flagged bootstrap password once
    before the plans. The basic plan passes `oidcc-refresh-token`; its gate still fails only on
    the four 09a claim warnings it had before (`scope-profile`, `scope-email`,
    `alternate-happy-flow`, `claims-essential`). The RP-Initiated Logout plan has 0 FAILURE and
    0 WARNING.
14. **`kn`'s two tests** are in `kn/tests/process.rs` (nextest `kn::process <name>`), with the
    real binary like the other `kn migrate` and `kn serve` tests, not unit tests `kn::tests::*`.
    C10's deletes `KN_REVOCATIONS` after `kn migrate`, starts `kn serve`, and waits until every
    other startup task is done and the `revocations bucket check` has failed twice naming `kn
    migrate`: readiness is `503`; after a second `kn migrate`, `200` without a restart. C18's
    bootstraps with `--claim-link-out`, redeems the link, signs in with the code flow through
    the listener (a test signer stands in for the edge's assertion), revokes the access token at
    `/oauth2/revoke`, and reads the marker at `j.<jti>` (spec 10's `expiresAtMs`, `revokedAtMs`)
    with `identity.outbox` and `identity.outbox_dead` empty.
15. **X10: only the test stack moves to the claim link.** The dev stack keeps
    `KN_DEV_ADMIN_PASSWORD`, stored flagged: a human signs in once, gets the change form and
    continues to the client (C16), and no step is needed to fetch a link. The test stack's
    `kn-bootstrap` runs `kn bootstrap --claim-link-out /tmp/kn-claim-link` with
    `KELTA_BOOTSTRAP_ADMIN_PASSWORD` empty (with both, bootstrap stores the password and writes
    no link: one way in). The file stays in the exited container, not a mounted volume: the
    distroless image runs as `nonroot`, and the link lives only until `down`. The setup step
    copies it out with `docker compose … cp` and posts the claim form as the page does (the
    token from the fragment), without a browser.
16. **(P4) The confirmation's `form-action` adds the post-logout URI's origin** when the
    request has one: `'self' <origin>`. Chromium checks `form-action` on the redirect that
    answers a form post (finding 15), so `'self'` alone would block the return to the client.
    Without a post-logout URI it is `'self'`.
17. **(P4) Confirm errors are two fixed texts**, both `400` error pages that spend nothing: "The
    sign-out request expired or is not valid." (an unknown, used or expired ticket, an empty or
    repeated `logout_request`, another tenant's ticket) and "This sign-out request belongs to
    another browser." (a binding mismatch, a cross-site post included). Without a hint, a
    post-logout URI without `client_id` answers "A post-logout redirect URI without an
    id_token_hint needs a client_id."
18. **(P4) A KV failure while the page stores its ticket** answers `503` with End-session's
    "Sign-out did not finish. Try again." page, not the sign-in pages' "unavailable" page. A
    value over the bucket's size limit is a `400` error page.
19. **(P4) Cookies on the page**: a browser without a parseable session cookie gets a new
    anonymous id (as 09a's sign-in form); an existing anonymous id is kept and re-set for the
    ticket's TTL; a session cookie is left alone. An empty `id_token_hint` counts as missing.
20. **(P4) The confirm effect is `logout::end` with no hint `sid`**: the cookie session's user
    and `sid` only, so another session of the same user is never ended. An anonymous cookie ends
    nothing and still writes `end_session.completed` with `confirmed=true`, no user and 0 grants.
    The hint path now logs `confirmed=false`.
21. **(P4) Tests**: two test helpers, `Harness::call_with` (a call with headers) and
    `MemoryKv::set_failing_session_purges` (a purge failure in `KN_IDENTITY_SESSIONS` only, so
    the 503 case shows the ticket is spent while nothing ended). §6's
    `identity_secrets::tests::new_route_bodies_are_not_logged` is
    `it::secrets::new_route_bodies_are_not_logged` (item 11).
22. **(P4) kn-acceptance gate id `09b-p4`**: the C20 cases skip until `KN_SLICES` lists it, so a
    stack whose `kn` still pins kn-identity `v0.2.0` keeps running the rest of 09b.
23. **(P4) The R10 case stays in `api/oidc-sessions.spec.ts`**, in its own describe "OIDC
    end-session on today's Kelta" without `@contract` (the reference-only idiom of the apps-me
    case); its body is unchanged. 109 `@contract` cases remain.
24. **(P4) OIDF `-no-id-token-hint` still ends on the error page**: the suite sends a
    post-logout URI without a hint or `client_id`, which the confirmation's checks refuse.
    Local run of the RP-Initiated Logout plan (suite 5.3.4, kn-identity#9): 11 modules, 0
    FAILURE, 0 WARNING; PASSED 3, REVIEW 8. `oidcc-rp-initiated-logout-no-params` and
    `-only-state` are FINISHED, REVIEW: the browser confirms on "Do you want to sign out?", and
    `ExpectSuccessfulLogoutPage` matches "You are signed out." (screenshot for certification
    only).

Follow-ups:

- ~~kn-dev: `kn` on kn-identity `v0.2.0` with `kn::tests::missing_revocations_bucket_is_not_ready`
  and `kn::tests::identity_markers_are_relayed` (C10, C18); the dev and test stacks give first
  access by claim link instead of a bootstrap password (X10), and `CLAUDE.md` → Dev stack names
  `KN_REVOCATIONS` and `KN_IDENTITY_TICKETS`.~~ Done in kelta-io/kn-dev#72 (items 14, 15).
- ~~kn-core: `kn outbox dead` names no schema yet: kn-identity's dead rows
  (`identity.outbox_dead`) are reached through `kn_outbox::dead::*_in` until kn-core's
  `OutboxCommand`, which `kn` embeds, gains a `--schema` option.~~ Done in kelta-io/kn-core#25
  (`v0.17.0`) without a flag: `cli::outbox_with` takes the module outboxes the binary links,
  `list` shows them all with a `schema` column, and `replay` / `discard` take the id alone
  (kn-core `docs/runbooks/outbox.md`). `kn` passes `kn_identity::store::outbox_schema()` from
  kn-core `v0.17.0` and kn-identity `v0.3.1` on.
- ~~The Kelta Next suites (`acceptance/identity/`, `KN_SLICES` with `09b`) need their
  refresh client, a body-refresh test client in `identity.clients` (that README's Fixtures),
  which can be written once kn-core installs kn-identity's setting definitions (kn-core#20). Their
  first run on the test stack of kelta-io/kn-dev#72 (kelta-io/kn-acceptance#20): 10
  passed, 19 failed, 13 skipped; 18 failures are that missing client, one the CORS preflight
  below.~~ Done in kelta-io/kn-acceptance#22: `acceptance/platform/identity-refresh-client.sh` signs the
  stack's platform admin in with the CLI client, adds a copy of the SPA's entry with
  `refreshTokens: true`, `refreshTokenCookie: false` and `postLogoutRedirectRule:
  redirect-origin` through core's settings API (`PUT /api/admin/settings/identity.clients/platform`),
  and prints `OIDC_REFRESH_CLIENT_ID` and `OIDC_REFRESH_REDIRECT_URI`. No client is seeded or
  coded for the suites. Run on a fresh test stack (kn-identity `v0.2.0`): 28 passed, 1 failed (the
  CORS preflight below), 19 skipped (8 need `API_TOKEN`, 6 are `09b-p4`, one each slice 10's
  edge view, `FORCED_*`, `FORCED_LOCKOUT_*`, `PLATFORM_TOKEN`, `TENANT_B_*`).
- ~~**kn-core and kn-sdk-rust (stack finding, 2026-11-01): kn-identity can miss a platform
  settings write until the next one.** kn-identity's config handler (`kn_settings` `apply`)
  re-reads core's `GET /internal/settings/layers`, and core answers the platform layers from its
  in-memory registry (no database read), which its own handler updates. Nothing orders the two:
  on kn-dev's stack (all-in-one `kn`, kn-core `v0.14.1`, kn-sdk-rust `v0.11.3`) kn-identity
  receives the `KN_CONFIG` event and reads the layers before core's echo has applied the write,
  then skips core's later copy of the same event, so it keeps the old value. 8 of 9 client
  additions reached kn-identity only at the next platform write; core's layers listed the client
  while kn-identity's authorize answered `400`. Spec 09a C15's case
  (`oidc.spec.ts › a client added to the setting works without a restart`) fails on it, also with
  a 15 s window. A split install has the same race between pods (an identity or edge pod can
  read a core pod that has not applied the event yet). Recommendation: core answers the platform
  layers from the database. The event is published only after the commit (outbox), so a reader
  that reacts to it reads the write, in every topology; the registry stays for core's own reads,
  and rule 3 holds (each consumer still changes its registry only in its handler). The other
  sound fix, a platform revision in the layers answer that the consumer waits for, needs a
  revision in the event and a retry loop in every consumer. Until it lands,
  `identity-refresh-client.sh` writes the value a second time when kn-identity has not accepted
  the client after 5 s, and logs it.~~ Done in kelta-io/kn-core#29 (`v0.19.0`, spec 04 §9
  item 14): core answers `/internal/settings/layers` from the database (the platform layers in a
  `PlatformTx`, a tenant's layer in its `TenantTx`) under `api.request-timeout-seconds`, with the
  same answer shape, so kn-identity and kn-sdk-rust need no change. Tests:
  `kn_core::settings::it::internal_layers_answer_a_write_core_has_not_applied` and
  `::consumer_ahead_of_core_keeps_the_write` (this order: the consumer applies the event before
  core's registry, skips core's later copy, and keeps the write). Left: `kn` pins kn-core
  `v0.14.1`, so the stack gets the fix with its next kn-core bump; then
  `identity-refresh-client.sh` can drop its second write.
- ~~kn-identity: CORS preflight routes (`Routes::options`) for userinfo, revocation and the
  password change.~~ Built in kelta-io/kn-identity#11 (Craig's review), item 12.
- **P4 (Craig, 2026-11-01): sign-out confirmation.** OIDF's `oidcc-rp-initiated-logout-no-params`
  and `-only-state` ended on REVIEW because end-session without `id_token_hint` answered the
  "Sign-out error" page (R10). Craig chose the confirmation RP-Initiated Logout §2 asks for
  (End-session → Sign-out confirmation, C20): a kn-identity PR (Craig's review) and the
  kn-acceptance cases of §6's C20 row, with the R10 case no longer `@contract`. Built in
  kelta-io/kn-identity#9 (waiting for Craig's review), kelta-io/kn-protocol#20 and
  kelta-io/kn-acceptance#21 (items 16–24). Left: once #9 merges and is tagged, `kn` pins it and
  the C20 cases run with `KN_SLICES` listing `09b-p4` (they also need the refresh client
  above).
