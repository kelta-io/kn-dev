# P1.09b — Identity sessions: refresh rotation, sign-out and revocation, password change

> **Status:** ⚪ Draft
> Security slice: the implementation PRs get CODEOWNERS review and are never auto-merged; this
> spec gets the reviewer bot. It builds on spec 09a as reviewed (#42, 🟡 Spec reviewed) and carries spec 06's
> review decisions that bind 09b (R17, findings 1 and 23). Where this spec changes 09a or another
> merged spec, §5 "Mismatches" names the section; the other spec is not edited here.
> **Repos:** kn-identity; kn-sdk-rust (`kn-revocation`); kn-protocol; kn-dev (the test and dev
> stacks' first access, X10) · **Extractor session:** subagent of kn-dev orchestrator session, 2026-11-01 · **Implementer session:** —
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
(their `RESULT.md`).

## 1. Scope

Inventory rows: `identity.refresh-rotation`, `identity.sessions-signout`,
`identity.password-change`.

09a lets a person sign in. This slice makes a sign-in last as long as it should and end when it
must. It delivers:

- **Refresh** (kn-identity): the `refresh_token` grant with rotation on every use, reuse
  detection that revokes the whole family, idle and absolute lifetimes as settings, and a
  re-check of the user and tenant on every refresh.
- **Grants** (kn-identity): every token kn-identity issues is recorded with the grant it belongs
  to, so any grant can be revoked exactly, together with its live access tokens.
- **Revocation at the edge** (kn-identity, kn-sdk-rust): a revoked grant's access tokens are
  written as markers to the NATS KV bucket `KN_REVOCATIONS` through the outbox; the edge
  (slice 10) refuses a marked token within 1 s.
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
  get").
- **Slice 11:** kn-shell's refresh (cross-tab lock, adopting a token another tab rotated), its
  sign-out button, and a password-change page (P2).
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
`specs/p1/README.md` lists only 09a and spike h (X16).

### Terms

| Term | Meaning |
|---|---|
| browser session | 09a's session: the cookie, the KV key `u.<tenantId>.<userId>.<sha256(id)>` and its public `sid`. It lets the authorization endpoint answer without the password form (SSO). Short-lived. |
| grant | One authorization of one client for one user: the row of `identity.grant` made when a code is redeemed or a direct login succeeds. A **family** is a grant's chain of refresh tokens. |
| grant token | One issue of tokens for a grant: an access token (its `jti`) and, for a client with refresh tokens, a refresh token (its SHA-256). A row of `identity.grant_token`. Generation 0 is the code redemption; each refresh adds the next. |
| rotate | Spend a refresh token: mark its row rotated and issue the next generation. |
| reuse | Presenting a refresh token that was already rotated. It revokes the whole grant (C1). |
| revoke a grant | Set `revoked_at` on the grant and write a marker for each of its live access tokens, in one `TenantTx` (the revoke procedure below). Its refresh tokens then answer `invalid_grant`. |
| end a session | Purge a browser session's KV key and revoke the grants bound to its `sid`. |
| marker | A KV entry `j.<jti>` in `KN_REVOCATIONS`: "this access token is revoked". It lives until the token's expiry plus 120 s. |
| revocation view | The edge's in-memory set of markers, fed by a KV watch (spike h §3). |
| flagged credential | A credential with `force_change = true`: its owner must set a new password before a sign-in completes. |
| change ticket | A single-use id that binds the forced-change form to the sign-in that showed it. |

### Two lifetimes

A browser session and a grant are separate things with separate lifetimes (Q1):

| | Browser session | Grant (refresh family) |
|---|---|---|
| Lets the user | sign in again without the password (SSO), and be signed out by end-session | keep calling APIs from one client (refresh) |
| Stored | NATS KV `KN_IDENTITY_SESSIONS` (09a) | Postgres `identity.grant`, `identity.grant_token` |
| Idle limit | `identity.session.idle-timeout-seconds` (1800, Q8) | `identity.refresh.idle-timeout-seconds` (2592000 = 30 days, today's value) |
| Absolute limit | `identity.session.max-age-seconds` (28800, 09a) | `identity.refresh.max-age-seconds` (7776000 = 90 days, P1) |
| Kept alive by | the authorization endpoint using it (throttled touch) | each refresh (the new token gets a fresh idle window, never past the absolute limit) |
| Ends when | a limit passes, end-session, password change, the user or tenant leaves `ACTIVE` | a limit passes, its session is **ended** (not when it idles out), reuse, `/oauth2/revoke`, password change, the user or tenant leaves `ACTIVE`, code reuse |

A grant made in a browser session records the session's public `sid` (`session_sid`). Ending
the session revokes every grant bound to that `sid`. A session that simply runs out does not
revoke its grants: the SPA keeps working on its refresh token, as today (refresh never needed
the HTTP session, `A/config/ConnectedAppRegistrar.java:113-125`).

### OIDC contract additions (external; ROADMAP Guiding rule 1)

Paths are relative to the tenant issuer `I` (09a C1).

| Method | Path | Does |
|---|---|---|
| POST | `I/oauth2/token` | adds `grant_type=refresh_token` (below). |
| POST | `I/oauth2/revoke` | RFC 7009 revocation (below). `Cache-Control: no-store`. CORS like the token endpoint. |
| GET, POST | `I/connect/logout` | RP-Initiated Logout 1.0 (below). |
| POST | `I/change-password` | The forced-change form's post (below). Not external contract. |
| POST | `I/auth/password/change` | Self-service password change with a bearer access token that kn-identity verifies itself, as at userinfo (below). CORS like userinfo. Not external contract. |

**Discovery** gains exactly: `refresh_token` in `grant_types_supported` (now
`[authorization_code, refresh_token]`); `revocation_endpoint` = `I/oauth2/revoke`;
`revocation_endpoint_auth_methods_supported` = `[client_secret_basic, client_secret_post,
none]`; `end_session_endpoint` = `I/connect/logout`. Everything else stays as 09a lists it
(X9).

**Code redemption** (09a's token endpoint) now also, in one `TenantTx` of the code's tenant:
inserts the grant (client, user, `session_sid` from the code, scope, `auth_time`, `acr`) and
its generation-0 grant token (the access token's `jti` and expiry; for a client with
`refreshTokens`, a new refresh token's hash and expiry), then marks the code redeemed with the
grant id in its KV value. The response adds `refresh_token` for such a client. A second use of
the code revokes the grant (reason `code-reuse`), which covers every token refreshed from it
too (C11; 09a C13 marked only the code's own tokens).

**Refresh grant** (`grant_type=refresh_token`). Checks run in this order:

1. Client authentication, as 09a's token endpoint: a public client sends `client_id` and no
   secret; a confidential one authenticates with its secret. No `client_id` and no credentials,
   or an unknown client → `401` `invalid_client`; a repeated `client_id` → `400`
   `invalid_request` (R5).
2. The client has no `refreshTokens` → `400` `unauthorized_client`.
3. `refresh_token` missing or empty → `400` `invalid_request`.
4. Find the grant token by the SHA-256 of the presented value, in the request tenant's
   `TenantTx`, without a lock. None → `400` `invalid_grant`, nothing else.
5. The grant belongs to another client → `400` `invalid_grant`; `security` line
   `refresh.client_mismatch`; nothing revoked.
6. The grant is revoked → `400` `invalid_grant`; `security` line
   `refresh.revoked_grant_presented`. The token is rotated → **reuse**: revoke the grant (reason
   `refresh-reuse`), `security` line `refresh.reuse_detected`, `400` `invalid_grant`. The token's
   or the grant's refresh expiry has passed → `400` `invalid_grant`.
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
9. One `TenantTx`: `SELECT … FOR UPDATE` the grant token and its grant; re-check steps 6 (a
   concurrent rotation is now a reuse) and the revocation; insert the next generation (new
   access `jti`; new refresh token; its expiry = the earlier of now +
   `identity.refresh.idle-timeout-seconds` and the grant's `refresh_expires_at`); set the
   presented token's `rotated_at`; commit.
10. `200` with `access_token`, `token_type` `Bearer`, `expires_in`, `refresh_token`, `scope`
    and, when the access token's scope holds `openid`, `id_token`; `Cache-Control: no-store`,
    `Pragma: no-cache`.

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
a token works exactly once (Q5).

**Revocation endpoint** (`POST I/oauth2/revoke`, form `token`, optional `token_type_hint`):

1. Client authentication as at the token endpoint; a public client sends `client_id`. Missing
   or unknown client → `401` `invalid_client`.
2. `token` missing → `400` `invalid_request`.
3. A value of three dot-separated parts is read as an access token: header `typ` `at+jwt` (an
   ID token has none; 09a review decision 1, spec 10 R5), RS256 with a published key, `iss` =
   `I`, expiry ignored; its grant token is found by `jti`. Any other value is read as a refresh
   token and found by its SHA-256.
   `token_type_hint` is ignored: the two shapes cannot be confused.
4. Not found, unverifiable, an ID token, or already revoked → `200`, empty body (RFC 7009 §2.2).
5. Issued to another client → `400` `invalid_request` ("token was issued to another client"),
   nothing revoked, `security` line `revocation.foreign_client` (Q7).
6. Otherwise revoke the whole grant (reason `client-revoke`) → `200`, empty body (Q6).

**End-session** (`GET` or `POST I/connect/logout`; parameters `id_token_hint`, `client_id`,
`post_logout_redirect_uri`, `state`; `ui_locales` and `logout_hint` are accepted and ignored).
Every check runs before any effect:

1. A repeated parameter → error page.
2. `id_token_hint` missing → error page (R10).
3. The hint must verify with the tenant's published keys, have `iss` = `I`, and not have the
   header `typ` `at+jwt` (an access token is not a hint). Expiry is ignored and a hint whose grant is
   revoked is accepted (OIDC RP-Initiated Logout §2: the OP need not refuse an expired hint).
   Otherwise → error page.
4. `client_id`, when sent, must be in the hint's `aud`. The client is `client_id`, else the
   hint's `azp`.
5. `post_logout_redirect_uri`, when sent, must pass that client's post-logout rule (Clients
   below); a client with no rule refuses every URI. Otherwise → error page.

Then the effect, in one `TenantTx` of the issuer's tenant:

- the sessions to end: the hint's `sid` session of the hint's `sub` (found by listing the user's
  KV keys, spike h decision 4), and the browser's own cookie session when it belongs to the
  same `sub` (the cookie names the user, 09a Sessions). The hint's session is found without the
  cookie, so a cross-site `POST`, which a `SameSite=Lax` cookie does not join, still ends it;
- revoke every grant whose `session_sid` is one of those sessions' `sid`s (reason `sign-out`);
- purge the KV keys of those sessions;
- commit, clear the tenant's session cookie (09a's name and attributes, `Max-Age=0`), `security` line
  `end_session.completed` (tenant, user, `sid`s, number of grants).

A KV purge or the commit that fails answers `503` with the error page ("Sign-out did not finish.
Try again."); a retry with the same hint finishes it (Q12). Success: with a
`post_logout_redirect_uri`, `302` to it with `state` added to its query when sent; without one,
`200` with the "Signed out" page (title "Signed out — Kelta Platform", text "You are signed
out."). The error page is `400`, title "Sign-out error", `p#error`, and never redirects (R11). A
browser session of another user than the hint's `sub` is left alone. Every page carries 09a's
security headers.

### The revoke procedure

One function, used by every path that ends access: `revoke_grants(&mut TenantTx, selector,
reason) -> Revoked`.

1. `UPDATE identity.grant SET revoked_at = now(), revoke_reason = $reason WHERE <selector> AND
   revoked_at IS NULL RETURNING id`. Selectors: one grant; the grants of a `session_sid`; the
   grants of a user; the grants of a user except one; the grants of the tenant (in batches of
   500, one transaction each).
2. `SELECT access_jti, access_expires_at FROM identity.grant_token WHERE grant_id = ANY($ids)
   AND access_expires_at > now() - interval '120 seconds'`.
3. For each row, `kn_revocation::enqueue_access_revoked(&mut tx, jti, exp)`: one outbox row of
   the `kv` family (spec 05) with subject `$KV.KN_REVOCATIONS.j.<jti>`, body
   `{"revokedAtMs": <now>, "expiresAtMs": <exp + 120 s>}` (milliseconds; spec 10's marker value),
   header `Nats-TTL: <exp + 120 - now>s`, partition key `(KN_REVOCATIONS, j.<jti>)`.
4. The caller commits through `kn_outbox::commit`. After commit, one `security` line
   `grant.revoked` per grant (tenant, user, client, grant id, reason, markers written).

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
  list and created by `kn migrate` (spec 05 Streams contract).
- **Keys:** `j.<jti>` for a revoked access token (this slice); `pat.<sha256>` for a revoked PAT
  (Phase 2, core). The key grammar, the marker schema and the enqueue helpers are
  `kn-revocation` (kn-sdk-rust), generated from kn-protocol (§7).
- **Writers:** only the outbox relay. kn-identity enqueues markers on the shared outbox in the
  revoking `TenantTx`, and core's relay publishes them (Q4). kn-identity never publishes to
  `$KV.KN_REVOCATIONS.>`.
- **Readers:** kn-edge, through `kn_revocation::RevocationView`: `watch_with_history` replay of
  every key, then live changes; the watch is recreated from the last revision on every reconnect
  (spike h §3); a marker is dropped locally at its `expiresAtMs` even if no delete arrives
  (spec 10 "Revocation view").
- **Bound.** While Postgres, NATS and core's relay are up, every edge replica refuses a revoked
  access token within 1 s of the revoking commit, p99 (relay wake or 100 ms poll, then a
  JetStream publish and the watch fan-out, measured at 0.44 ms p99 in spike h). During a NATS or
  relay outage the markers wait in the outbox and arrive within 1 s of recovery. The backstop is
  the access token's own lifetime (SPA 1 h, CLI 15 min). The same check runs without delay at
  userinfo, which reads the grant in Postgres (C11).
- **What the edge does with it** is slice 10's, and spec 10 as merged does it: refuse a token
  whose `jti` is marked like an invalid token (Access tokens step 11); stay not ready until the
  replay finished; keep enforcing the markers it holds while NATS is down. One limit comes from
  here: the edge's clock skew on `exp` must stay at most 60 s, inside the markers' 120 s margin
  (X18).

### Browser sessions (09a's, extended)

- **Value.** 09a's `{publicSid, authTime, acr, userType, createdAt, expiresAt}` gains
  `touchedAt`. `expiresAt` stays the absolute end (`createdAt` + `identity.session.max-age-seconds`).
- **Idle and absolute.** A session is valid while `now < touchedAt + idle` and `now <
  expiresAt` (idle read from the tenant's effective value when the session is read). The read
  path checks both, as 09a's KV rules require ("expiry is in the value"); the KV TTL, min(idle,
  `expiresAt` − now), is cleanup only.
- **Touch.** Only the authorization endpoint uses a session, and it touches it: when
  `now − touchedAt ≥ idle / 10`, a raw JetStream publish of the new value with
  `Nats-Expected-Last-Subject-Sequence` (the revision read) and `Nats-TTL`, as 09a's code
  redemption does (the KV client's `update` takes no TTL); on a wrong-sequence answer re-read
  and retry once, then give up (the touch is best effort; spike h decision 3). Refresh,
  userinfo and the token endpoint never touch a session.
- **Listing.** "The sessions of user U" is a headers-only listing of `u.<tenantId>.<U>.>` plus
  a read of each value (spike h decision 4). It is used only by end-session, password change and
  the two sweeps, never on a hot path.
- **Ending** a session purges its key inside the transaction that revokes its grants, before
  the commit (Q12).

### Ending access: who ends what

| Trigger | Sessions ended | Grants revoked (reason) | Where |
|---|---|---|---|
| End-session | the hint's `sid` session, and the browser's own session of the same user | grants bound to those `sid`s (`sign-out`) | `I/connect/logout` |
| `/oauth2/revoke` | none | the token's grant (`client-revoke`) | revocation endpoint |
| Refresh reuse | none | the grant (`refresh-reuse`) | refresh step 6 or 9 |
| Code reuse | none | the code's grant (`code-reuse`) | token endpoint |
| Self-service password change | every session of the user except the caller's | every grant of the user except the caller's (`password-change`) | below |
| Forced change completed | every session of the user | every grant of the user (`password-change`) | below |
| User leaves `ACTIVE` (or is gone), or changed status since | every session of the user (created before the change) | every grant of the user (created before the change) (`user-inactive`) | `kn.inval.principal.<userId>` |
| Tenant leaves `ACTIVE` (or is gone), or changed status since | every session of the tenant (created before the change) | every grant of the tenant (created before the change) (`tenant-inactive`) | `kn.config.tenants.>` |
| Refresh finds the user or tenant inactive, or changed in status since the grant | none | the grant (`user-inactive` or `tenant-inactive`) | refresh step 8 |

**The rule.** A grant or browser session created before its user's or its tenant's last status
change is dead. Core stamps `statusChangedAt` in the write that changes a user's or a tenant's
status and returns it with the principal and the tenant (X17). No grant or session can be
created while the user or tenant is inactive (09a refuses the sign-in), so everything created
before the last change predates an inactive period, even when the user or tenant is `ACTIVE`
again by the time kn-identity looks. This makes the handlers below exact without reading the
status at the moment of the event, and closes the race of a deactivation undone before the
event is handled.

**User status.** 09a's durable work consumer on `kn.inval.principal.>` (one replica handles each
event) reads `/internal/principals/{tenantId}/{userId}` (tenant from the event's `X-Tenant-Id`).
`404` or not `ACTIVE`: revoke every grant of the user and purge every session key of the user.
`ACTIVE`: revoke the grants and purge the sessions created before `statusChangedAt` (usually
none). Commit, then revoke the user's claim links when 09a's rule says so, then ack. A failure
naks the event for redelivery. Reactivation revives nothing: the grants stay revoked and the
markers outlive every token they name (C12, X11).

**Tenant status.** A new durable work consumer `kn-identity-tenant-sweep` on
`kn.config.tenants.>` (one replica handles each event; the registry's broadcast consumer from
09a is unchanged, rule 3) reads `/internal/tenants/{id}`. `404` or not `ACTIVE`: revoke all the
tenant's grants in batches and purge every key under `u.<tenantId>.>`. `ACTIVE`: the same for
what was created before `statusChangedAt`. Running it twice changes nothing.

**Missed events.** `KN_INVAL` keeps 5 min and `KN_CONFIG` 24 h (spec 05). 09a's sweep, run on
start, on reconnect and on a consumer sequence gap, is extended: for each tenant of the
registry, one `TenantTx` each (rule 4), apply the tenant rule from the registry's values; then
list the users with an unrevoked grant whose `expires_at` is ahead, plus the users of the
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
| Principal `404` or not `ACTIVE`; lookup `404` | `401` |
| Current password wrong, the account locked, or no credential (one check with 09a's equal work and equal timing; a wrong password counts toward lockout, a locked account is not counted) | `400` `CURRENT_PASSWORD_INVALID`, pointer `/data/attributes/currentPassword`, detail "Current password is incorrect." — the same answer for all three |
| `newPassword` equals `currentPassword` | `400`, pointer `/data/attributes/newPassword`, detail "Password was recently used" |
| A password rule fails (09a's rules and messages, with the user's email and display name) | `400`, one error per failed rule, pointer `/data/attributes/newPassword` |
| Core unreachable or over `identity.core-call.timeout-ms`; 09a's hashing queue full | `503` (`Retry-After: 1` for the queue) |
| The hash changed since it was read (a concurrent change or claim) | `400` `CURRENT_PASSWORD_INVALID`, as above |
| Success | `204` |

On success, in one `TenantTx`: write the new `{argon2}` hash with 09a's rehash guard
(`WHERE password_hash = <the hash read>`; zero rows is the row above), `password_set_at = now()`,
`failed_attempts = 0`, `locked_until = NULL`, `force_change = false`; revoke every grant of the
user except the caller's (reason `password-change`); purge every session key of the user except
the one whose `publicSid` is the caller grant's `session_sid`; commit; `security` line
`password.changed`. The caller keeps working; every other device signs in again. A grant holder
may change their own password: the user starts it (spec 06 finding 1). No admin can set another
user's password in Phase 1.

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
  `.alert-error`.
- **`POST I/change-password`.** A ticket that is unknown, used or expired restarts
  `authorize_url` like 09a's expired sign-in form (R9 there), or shows the "Sign-in error" page
  when that URL fails 09a's check. A browser whose cookie does not hash to the ticket's binding
  → "Sign-in error", `400`, nothing checked. Then, re-rendering the form with the same ticket on
  any failure: `newPassword` ≠ `confirmPassword` → "New passwords do not match."; the current
  password check (09a's equal work, equal timing with `identity.sign-in.min-failure-ms`, and
  lockout; wrong, locked and missing look alike) → "Current password is incorrect."; new equals
  current → "Password was recently used"; a rule fails →
  today's messages joined with "; ".
- **Success.** Take the ticket with a purge at the revision read; in one `TenantTx` write the
  credential as the self-service change does, revoke every grant of the user and purge every
  session key of the user (reason `password-change`); commit. Then finish the sign-in as 09a
  does: record the login, start a new session, issue the code, redirect to the client (C16).
- **Direct login** with the correct password of a flagged credential → `403`
  `{"error":"credentials_expired","error_description":"Password must be changed before this
  account can authenticate"}`, no tokens, not counted as a failure (C17).

### Bootstrap (09a's rule, enforced here)

09a stores every password `kn bootstrap` sets with `force_change = true` and leaves the
enforcement to this slice ("a rule for 09b, not a decision left to it", 09a Bootstrap; today's
rule, `AY:137-140`). This slice enforces it with the forced change above; there is no opt-out.
A password set through a claim link is the user's own choice and is never flagged. A rerun
leaves an existing credential and its flag alone (09a step 5). Stacks that need a known
password, such as CI and 09a's test stack, give first access by claim link (Q9, X10).

### Clients (`identity.clients`, 09a)

New fields (X8):

| Field | Meaning |
|---|---|
| `refreshTokens` | boolean, default `false`. The code grant also returns a refresh token, and the client may use the refresh grant. |
| `postLogoutRedirectRule` | absent (no post-logout redirect), `exact` (equal to one of `postLogoutRedirectUris`), or `redirect-origin` (any path and query on the origin of one of `redirectUris` or `postLogoutRedirectUris`; today's platform rule, R11). Either way the URI is absolute `http` or `https`, with no userinfo and no fragment. |
| `postLogoutRedirectUris` | the URIs of `exact`, or extra origins of `redirect-origin`. `exact` needs at least one. |

Seeded values: the platform SPA gets `refreshTokens: true` and `postLogoutRedirectRule:
redirect-origin`; the CLI gets neither (today: no refresh token, `A/config/ConnectedAppRegistrar.java:133-146`).
kn-identity CI's conformance clients use `refreshTokens: true` and `exact` (Q17).

### Storage

New and changed tables in kn-identity's schema `identity` (09a Storage; migrations in
`kn migrate`, history `_kn_migrations_identity`):

| Table | Kind | Columns |
|---|---|---|
| `identity.grant` | tenant | `id uuid` (UUIDv7), `tenant_id`, `user_id`, `client_id text NOT NULL`, `session_sid uuid` (null for direct login), `scope text[] NOT NULL`, `auth_time timestamptz NOT NULL`, `acr text`, `refresh_expires_at timestamptz` (the family's absolute end; null when the client has no refresh tokens), `expires_at timestamptz NOT NULL` (when no token of the grant can still be valid: raised to the newest access token's expiry on each rotation), `revoked_at timestamptz`, `revoke_reason text CHECK (…the reasons above…)`, `created_at`, `updated_at`; `UNIQUE (tenant_id, id)`; `FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT`; indexes `(tenant_id, user_id) WHERE revoked_at IS NULL`, `(tenant_id, session_sid) WHERE revoked_at IS NULL`, `(expires_at)` |
| `identity.grant_token` | tenant | `id uuid`, `tenant_id`, `grant_id uuid NOT NULL`, `generation integer NOT NULL`, `access_jti uuid NOT NULL UNIQUE`, `access_expires_at timestamptz NOT NULL`, `refresh_hash bytea UNIQUE CHECK (refresh_hash IS NULL OR octet_length(refresh_hash) = 32)` (`Secret`), `refresh_expires_at timestamptz`, `rotated_at timestamptz`, `created_at`; `CHECK ((refresh_hash IS NULL) = (refresh_expires_at IS NULL))`; `UNIQUE (grant_id, generation)`; `FOREIGN KEY (tenant_id, grant_id) REFERENCES identity.grant (tenant_id, id) ON DELETE CASCADE` |
| `identity.password_credential` | tenant | unchanged: 09a's review added `force_change`, which this slice reads and clears |

Both new tables have spec 02's tenant RLS policy and pass `check_catalog`. Rows are never
deleted in Phase 1 (Q15).

NATS KV changes (09a's KV rules apply to every new bucket and value: expiry in the value, purge
for single use, a bucket `max_age`, a timeout on every call, `503` on failure):

| Bucket | Key | Value | TTL | Bucket `max_age` |
|---|---|---|---|---|
| `KN_IDENTITY_CODES` | `c.<sha256(code)>` | 09a's code value; on redemption the issued `jti`s are replaced by the `grantId` | 09a's | 09a's |
| `KN_IDENTITY_TICKETS` (new) | `t.<sha256(ticket)>` | change ticket (above) | `identity.authorize.pending-ttl-seconds` | 3600 s |
| `KN_IDENTITY_REVOKED` | `j.<jti>` | **bucket removed**: 09a's local markers become grant revocations and `KN_REVOCATIONS` markers (X5) | — | — |
| `KN_IDENTITY_SESSIONS` | `u.<tenantId>.<userId>.<sha256(id)>` | adds `touchedAt` | min(idle, `expiresAt` − now) | 09a's |
| `KN_REVOCATIONS` (new, spec 05's list) | `j.<jti>` | `{"revokedAtMs": <ms>, "expiresAtMs": <exp + 120 s, ms>}` | `exp + 120 s − now` | 86520 s |

`KN_IDENTITY_TICKETS` gets 09a's size setting pattern (`identity.stream.kn-identity-tickets.max-bytes`,
default 64 MiB).

### NATS use (09a's list, changed)

- **Publishes:** only its own KV buckets, directly (09a's, minus `KN_IDENTITY_REVOKED`, plus
  `KN_IDENTITY_TICKETS`). Markers are outbox rows, which core's relay publishes.
- **Consumes:** 09a's list, plus the durable work consumer `kn-identity-tenant-sweep` on
  `kn.config.tenants.>`.
- **Writes** the shared outbox's tenant queue through `kn_outbox::enqueue` in its own
  `TenantTx`, and runs no relay (Q4, X3, X7).

### Internal calls

No new route. kn-identity now also calls, with 09a's timeout setting:
`/internal/principals/{tenantId}/{userId}` (refresh step 8, password change, the user sweep,
`kn.inval.principal`), `/internal/users/lookup` (refresh step 8, password change), and
`/internal/tenants/{id}` (the tenant sweep). Spec 06 names kn-identity as a caller of all three.
The principal and the tenant answers (and `/internal/tenants`) gain `statusChangedAt` (X17).

### Settings (spec 04 definitions, owner `module:kn-identity`)

Exposure `admin`; a tenant value needs `MANAGE_USERS` (09a Settings).

| Key | Type, bounds | Default | Scopes | Read by |
|---|---|---|---|---|
| `identity.session.idle-timeout-seconds` | integer 300–86400 | 1800 | P T N | sessions (Q8, X1) |
| `identity.refresh.idle-timeout-seconds` | integer 300–7776000 | 2592000 (30 days; today `A/config/ConnectedAppRegistrar.java:30`) | P T N | refresh (P1) |
| `identity.refresh.max-age-seconds` | integer 3600–31536000 | 7776000 (90 days) | P T N | refresh (P1) |

Each value is read when a token or session is issued or touched; a change applies to tokens
issued afterwards. `identity.revocation.retention-seconds` (spec 04) is not created (X2).

### Logs and metrics

`security` lines (INFO; tenant id, user id, client id, grant id where they apply; never a token,
password or hash): `refresh.reuse_detected` (WARN), `refresh.revoked_grant_presented`,
`refresh.client_mismatch`, `grant.revoked`, `session.ended`, `end_session.completed`,
`revocation.foreign_client`, `password.changed`, `password.change_refused` (reason class only),
`password.forced_change_completed`. Metrics: `identity_refresh_total{outcome}`,
`identity_grants_revoked_total{reason}`, `identity_sessions_ended_total{reason}`,
`identity_revocation_markers_total`, `identity_sweep_runs_total{kind,outcome}`.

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
- **Slice 11 (shell):** refresh under a cross-tab lock (Web Locks) and adopt a token another
  tab already rotated (today `UI/context/AuthContext.tsx:280`, `:366-381`, `:466-481`); with
  strict rotation two tabs presenting one token end the family. Treat only `401` and `400`
  `invalid_grant` as final (R4). Store the `id_token` of every refresh and sign out through
  `end_session_endpoint` with it as `id_token_hint`. A password-change page calls
  `POST I/auth/password/change` (P2).
- **Slice 06 / kn-core:** stamp `statusChangedAt` (database `now()`) in every write that changes
  a user's or a tenant's `status`, and return it from `/internal/principals/…`,
  `/internal/tenants` and `/internal/tenants/{id}` (X17).
- **kn-core / Phase 2:** PAT revocation writes `pat.<sha256>` markers with `kn-revocation`'s
  enqueue helper in core's own transaction. Admin password reset (a claim link for a user who
  has a credential) revokes the user's grants and sessions through kn-identity's revoke
  procedure, reason `admin-reset`. The password-changed email is kn-notify's.
- **Phase 5:** the cleanup job deletes grants whose `expires_at` passed long ago
  (`identity.authorization-retention`); password history replaces the "equals current" rule.
- **kn-acceptance:** the logout journey (`ui/tests/auth/logout.spec.ts`) runs on Kelta Next once
  10 and 11 land; `acceptance-drafts/p1-09b/support.ts` adds refresh, end-session and revoke
  helpers to 09a's driver.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Discovery lists `refresh_token` in `grant_types_supported`, `revocation_endpoint` = `{issuer}/oauth2/revoke` and `end_session_endpoint` = `{issuer}/connect/logout`. | Spring Authorization Server defaults; `A/config/AuthorizationServerConfig.java:94-96` (OIDC logout on); `UI/context/AuthContext.tsx:771-776` (the UI reads `end_session_endpoint`) |
| R2 | A public client refreshes with `grant_type=refresh_token`, `client_id` and `refresh_token`, no secret, and gets `200` with a new `access_token`, a new `refresh_token`, an `id_token`, `token_type` `Bearer`, `expires_in` and `Cache-Control: no-store`. The SPA's code redemption returns a `refresh_token`. | `A/config/PublicClientRefreshTokenAuthenticationConverter.java:40-69`; `A/config/PublicClientRefreshTokenAuthenticationProvider.java:58-73`; `A/config/ConnectedAppRegistrar.java:88-89`, `:113-125` (`reuseRefreshTokens(false)`); `UI/context/AuthContext.tsx:403-419`, `:437-446` |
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
| R13 | Changing a password needs the current password and passes the password rules; afterwards every other browser session of the user ends and the one that made the change stays signed in (today every OAuth grant ends too, the caller's included: C15). | `A/controller/PasswordController.java:75-124`; `A/session/UserSessionRevoker.java:78-92` |
| R14 | A flagged credential cannot finish a sign-in: the browser gets the change form (title "Change Password — Kelta Platform", fields `currentPassword`, `newPassword`, `confirmPassword`, texts "You must change your password before continuing.", "New passwords do not match.", "Current password is incorrect.", "Password was recently used"); direct login answers `403` `credentials_expired`. A bootstrap password is flagged. | `A/config/LoginFailureHandler.java:28-32`; `A/controller/ForcePasswordChangeController.java:112-182`; `AT/change-password.html:6`, `:133-160`; `A/controller/DirectLoginController.java:100-112`; `A/config/BaselineAdminPasswordInitializer.java:85-89`; `AY:137-140`; `A/service/PasswordPolicyService.java:222-241`; kn-acceptance `stack/kelta-ref/admin-first-sign-in.sh` |
| R15 | A refresh may narrow the scope (the new access token only) and may not widen it (`invalid_scope`). | RFC 6749 §6; Spring Authorization Server refresh provider; spike e §1.4 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Reuse revokes the family.** A rotated refresh token presented again revokes the whole grant: every refresh token of it and every live access token. Today it answers `invalid_grant` and the newer token keeps working (spike e §5). | yes: a reuse also kills the newer token | RFC 9700 §4.14.2; ASVS 5.0 V10.4.5; spike e decision 11. Rotation without family revocation detects theft and does nothing about it |
| C2 | Refresh tokens are 32 random bytes (today 96, `A/config/PublicClientRefreshTokenGenerator.java:35-62`) and only their SHA-256 is stored; today the authorization row stores token values. | Token length only (opaque) | Rule 5; spike e §6 |
| C3 | Refresh gets an absolute limit, `identity.refresh.max-age-seconds`, and both refresh limits are tenant settings. Today 30 days idle in code, no absolute limit (`A/config/ConnectedAppRegistrar.java:113-125`). | yes, after 90 days | ASVS 5.0 V10.4.8; rule 1 (P1) |
| C4 | Every refresh re-reads the user: a user who is not `ACTIVE` gets `invalid_grant` and the grant is revoked; claims come from current data, so an email change does not end the grant. Today refresh trusts that the deactivation hook removed the authorization (`A/session/UserSessionRevoker.java:105-126`), best effort after commit (`W/listener/UserSessionRevocationHook.java:112-132`). | yes: claims follow changes | No refresh may outlive a missed or failed deactivation call |
| C5 | **Sign-out revokes.** End-session revokes the grants bound to the session: their refresh tokens stop at once and their access tokens at the edge within 1 s. Today end-session ends only the HTTP session (`A/config/AuthorizationServerConfig.java:94-96`, Spring's provider; no authorization is removed) and the UI only drops its copy (`UI/context/AuthContext.tsx:748-759`). | yes | ASVS 5.0 V7.4.1: a sign-out must end what it signed in |
| C6 | End-session needs no live session and never compares `sid`s: a valid hint ends the hint's session (if it still exists) and the browser's own session of the same user, and revokes their grants. Today Spring refuses a hint whose `sid` differs from the browser's session and needs the stored authorization of exactly that ID token. | yes: fewer refusals | An idle-expired session must not block revoking its grants; a newer sign-in in the same browser ends too |
| C7 | End-session without `post_logout_redirect_uri` shows a "Signed out" page; errors are a `400` page, never a redirect. | yes | Spring's defaults are not a page the user can read |
| C8 | Post-logout URIs are client data (`postLogoutRedirectRule`, `postLogoutRedirectUris`); the CLI has none. Today a Java validator per client and custom domains (`A/config/PlatformPostLogoutRedirectUriValidator.java:55-101`). | Operators: yes | Rule 1; custom domains are `later` (09a §4) |
| C9 | `/oauth2/revoke` serves public clients (`client_id`, method `none`), and revoking either token revokes the whole grant. Today a public client gets `401` there (spike e §5). | yes | The CLI and the SPA can end their own grant; RFC 7009 §2.1 |
| C10 | **Revocation reaches the edge.** A revoked grant's live access tokens are marked in `KN_REVOCATIONS` through the outbox, and the edge refuses them within 1 s. Today only a deactivation reaches the gateway (`user:revoked:<tenant>:<user>`, `iat` rule, best-effort write, 2 h TTL, `W/service/UserAccessRevocationMarker.java`), and nothing at all for sign-out, password change or reuse. | yes | Spike h decision 6; spec 05 C21 |
| C11 | Every access token kn-identity issues is recorded with its grant; userinfo refuses a token whose grant is revoked or unknown, from Postgres; code reuse revokes the whole grant, refreshed tokens included. 09a used local `j.<jti>` KV markers for the code's own tokens. | yes (code reuse) | One revocation model; spike e §6 (`access` by `jti`) |
| C12 | Reactivating a user revives no token: the grants stay revoked and the markers outlive the tokens, even when the reactivation lands before kn-identity handled the deactivation (the `statusChangedAt` rule). Today the `iat` marker has the same effect for 2 h. | no | Spec 06 "What other slices get → 09b" asks for the decision; this keeps today's outcome without a per-user marker |
| C13 | A tenant that leaves `ACTIVE` loses every grant and session (spec 06 finding 23). Today suspension touches no session (spec 06 C3). | yes | Spec 06 finding 23 |
| C14 | The browser session has an idle limit (`identity.session.idle-timeout-seconds`, 1800) and an absolute limit (`identity.session.max-age-seconds`, 28800, 09a), both enforced by the KV TTL with a throttled touch. Today a signed-in session has an 8 h **idle** limit and no absolute limit (`AY:108-110`, `A/session/SignedInSessionTimeoutFilter.java:17-29`). | yes: SSO without the password lasts 30 min after the last use, 8 h at most | ASVS 5.0 V7.3.1, V7.3.2 for the session (Q8, X1) |
| C15 | Self-service change is `POST I/auth/password/change` with an OIDC access token (verified by kn-identity as at userinfo, its grant found by `jti`), a JSON:API body, `204`, JSON:API errors; a wrong current password counts toward lockout and a locked account answers the same; the caller's grant and session are kept exactly; new equal to current is refused. Today `/auth/password/change` is authenticated by kelta-auth's HTTP session, answers `{"status":"ok"}` or `{"error":…}`, counts nothing, and revokes every authorization of the user including the caller's (`A/controller/PasswordController.java:75-124`, `A/session/UserSessionRevoker.java:78-92`). | yes (no caller today) | ASVS 5.0 V6.2.2, V6.2.3, V7.5.1; no password oracle without lockout (P2) |
| C16 | A forced change continues the authorization request: after it the user is signed in and the client gets its code. Today it redirects to `/login?passwordChanged` and the user signs in again (`A/controller/ForcePasswordChangeController.java:180-181`). The form is bound to the sign-in by a single-use ticket instead of the HTTP session. | yes | The user just proved the old and set a new password; a second sign-in adds nothing (Q10) |
| C17 | Direct login on a flagged credential answers `403` `credentials_expired` without `force_change_url` (today `A/controller/DirectLoginController.java:103-111`): the change form exists only inside a browser sign-in. | yes | No such URL exists outside a sign-in |
| C18 | kn-identity enqueues its markers on the shared outbox in its own `TenantTx`; core's relay publishes them. | no | Spec 05 Q4 and Q5 (Q4) |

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
| A "sign out everywhere" call made by the worker on SCIM and delegated-admin changes | SCIM is Phase 5; delegated admin changes go through spec 06's user writes, which emit `kn.inval.principal` | `W/scim/service/ScimUserService.java:40-46`; `W/controller/DelegatedUserAdminController.java:81-90` |

## 5. Open questions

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
- **Q5. No reuse grace window.** *Recommendation:* strict: a second use is always reuse. A lost
  refresh response then signs the user in again, which is also today's outcome (the old token is
  dead either way, R3). kn-shell keeps today's cross-tab lock and adoption so tabs never race.
- **Q6. Revoking one token revokes the grant.** *Recommendation:* yes, either token type (RFC 7009
  §2.1 allows it for access tokens and asks it for refresh tokens). A grant is one sign-in of one
  client; there is no use for half of it.
- **Q7. Another client's token at `/oauth2/revoke`.** RFC 7009 §2.1 says to refuse it and tell
  the client. *Recommendation:* `400` `invalid_request`, nothing revoked, a `security` line. A
  `200` would let a client believe it revoked a token it did not.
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
- **Q13. Ending access on status changes.** *Recommendation:* the rule "a grant or session
  created before its user's or tenant's last status change is dead" (§1 Ending access), with
  core's `statusChangedAt` (X17). Reading only the current status would let a deactivation
  that is undone before the event is handled revive every token, the same race as a status
  read at the edge. The tenant handler runs on a durable work consumer (once per event, not
  once per replica); the user sweep extends 09a's claim-link sweep; both are idempotent and
  catch events `KN_INVAL`'s 5-minute retention dropped. If spec 06 declines the field, the
  fallback is a durable consumer of the `users` and `tenants` record-change events, whose
  `previousData` and `changedFields` show the status change (spec 05 R6).
- **Q14. How the password-change call names its grant.** The call must keep the caller's grant
  and session, so kn-identity must know which access token made it. Options: (a) the edge's
  assertion carries the token's `jti` (a new claim in spec 06's contract and spec 10's signer);
  (b) kn-identity verifies the forwarded bearer token itself, as userinfo already does (spec 10
  forwards `Authorization` on kn-identity's issuer route); (c) end everything, caller included
  (today's actual effect on OAuth grants). *Recommendation:* (b): no other spec changes, the
  issuer checks its own token the way userinfo does, and the grant is read from Postgres, so a
  token revoked a moment ago is refused at once rather than within the edge's bound.
- **Q15. No cleanup in Phase 1.** *Recommendation:* grant rows stay until the Phase 5 job. One
  grant per sign-in and one grant token per refresh is about 10 rows per active user per day;
  200 users make about 0.7 million rows a year, which the `(expires_at)` and partial indexes keep
  cheap.
- **Q16. Marker lifetime.** *Recommendation:* each marker's TTL is its token's remaining life plus
  120 s, the bucket's `max_age` is the longest allowed access-token lifetime plus 120 s, and
  the edge's clock skew stays at most 60 s (X18). No setting:
  the right value follows from the token. Spec 04's `identity.revocation.retention-seconds`
  existed for today's per-user marker and is dropped (X2).
- **Q17. Conformance.** *Recommendation:* the OIDF basic plan's `oidcc-refresh-token` module
  passes (09a's CI plan), and kn-identity CI also runs the OIDF RP-Initiated Logout plan with
  `exact` post-logout clients, gating on FAILURE and WARNING like 09a Q2.
- **Q18. Direct login and grants.** *Recommendation:* direct login keeps no refresh token (09a
  C17) but records a grant without a session, so its access token is revoked like any other
  (password change, deactivation).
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
- **X4. Spec 05 Streams contract.** The row "KV bucket streams, owner slice 09b" becomes the
  declaration of `KN_REVOCATIONS` (per-key TTL, delete markers on expiry, history 1, `max_age`
  86520 s, duplicate window 2 min); the `kv` family's first user is this slice.
- **X5. Spec 09a C13 and Storage.** The bucket `KN_IDENTITY_REVOKED` and its `j.<jti>` markers
  are removed; code reuse revokes the grant; userinfo checks the grant in Postgres; the code
  value in `KN_IDENTITY_CODES` holds the `grantId`.
- **X6. Spec 09a "What other slices get → 09b"** says kn-identity's outbox is "its own schema and
  relay". *Recommendation:* O1 instead (Q4).
- **X7. Spec 09a "NATS use" and C21** ("writes no core table and no outbox row"). kn-identity
  now writes outbox rows on the shared outbox, still reads core data only through the internal
  API, and consumes `kn.config.tenants.>` with a second, durable consumer.
- **X8. Spec 09a Clients.** New fields `refreshTokens`, `postLogoutRedirectRule`,
  `postLogoutRedirectUris`, and their seeded values (§1 Clients).
- **X9. Spec 09a discovery and C9.** Discovery adds `refresh_token`, `revocation_endpoint`,
  `revocation_endpoint_auth_methods_supported` and `end_session_endpoint` (09a named only the
  first two).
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
  05 and 06.
- **X17. Spec 06 Internal tenancy API.** The principal answer, `/internal/tenants` and
  `/internal/tenants/{id}` gain `statusChangedAt`: core sets it to the database's `now()` in the
  same write that changes `status` (and at creation), so it shares a clock with kn-identity's
  `created_at` columns (Q13). Spec 06 C16 and Q5 stay: `kn.inval.principal` is still the trigger
  and kn-identity still reads the principal. *Recommendation:* add the field (spec 06 and
  `openapi/internal/tenancy.yaml`).
- **X18. Spec 10 Settings, `edge.jwt.clock-skew-seconds` (0–300, default 30).** A skew above
  120 s lets the edge accept a revoked access token after its marker expired (`exp` + 120 s).
  *Recommendation:* the range becomes 0–60, and spec 10 names the markers' margin as the reason.
  Raising the margin instead would make every marker live longer for a value no clock needs.

## 6. Test map

Black-box drafts are in `acceptance-drafts/p1-09b/` (none has run). `@contract` tests run on
today's Kelta first (`make contract-oracle`, twice, fresh stacks), then on Kelta Next. Every
other test runs on Kelta Next only: on 09a's test stack once 09b lands, and the edge checks
(the access token refused at the edge within the bound) once slice 10 lands.

| Rule | Test | Where |
|---|---|---|
| R1 | `api/oidc-sessions.spec.ts › discovery advertises refresh, revocation and end-session @contract` | `kn-acceptance` `@contract` |
| R2 | `api/oidc-sessions.spec.ts › a refresh returns new tokens and rotates the refresh token @contract` | `@contract` |
| R3 | `api/oidc-sessions.spec.ts › a rotated refresh token is refused @contract`, `› an unknown refresh token is refused @contract` | `@contract` |
| R4 | `identity_refresh::tests::core_timeout_is_503_and_spends_nothing`, `::no_transient_failure_answers_invalid_grant` | kn-identity unit |
| R5 | `api/oidc-sessions.spec.ts › a refresh without client_id is refused @contract`; `kn/identity/refresh.spec.ts › a client without refresh tokens gets none and cannot refresh`; `identity_refresh::tests::unknown_client_is_401`, `::repeated_client_id_is_invalid_request` | `@contract`; Kelta Next suite; kn-identity unit |
| R6 | `identity_settings::tests::seeded_clients_refresh_fields`, `::seeded_refresh_lifetimes`; `identity_refresh::tests::rotation_starts_a_new_idle_window`, `::idle_expired_token_is_invalid_grant` (test clock) | kn-identity unit |
| R7 | `api/oidc-sessions.spec.ts › a refresh returns new tokens and rotates the refresh token @contract`; `kn/identity/refresh.spec.ts › a refreshed ID token keeps sid and auth_time and has no nonce`; OIDF `oidcc-refresh-token` | `@contract`; Kelta Next suite; kn-identity CI |
| R8, R9 | `api/oidc-sessions.spec.ts › end-session signs the browser out and returns to the client @contract` | `@contract` |
| R10 | `api/oidc-sessions.spec.ts › end-session without id_token_hint is refused @contract`; `kn/identity/sign-out.spec.ts › end-session errors are pages, never redirects`; `identity_logout::tests::expired_hint_is_accepted`, `::modified_hint_is_refused`, `::access_token_hint_is_refused`; OIDF RP-Initiated Logout plan | `@contract`; Kelta Next suite; kn-identity unit and CI |
| R11 | `api/oidc-sessions.spec.ts › end-session refuses a post-logout URI on another origin @contract`; `identity_logout::tests::redirect_origin_rule`, `::exact_rule`, `::refuses_userinfo_fragment_and_relative` | `@contract`; kn-identity unit |
| R12 | `kn/identity/refresh.spec.ts › refresh after deactivation is refused, and reactivation revives nothing`, `› a deactivation undone at once still ends the older grants`; `kn/identity/sign-out.spec.ts › deactivating a user ends their sessions`; `identity_sweeps::it::inval_for_inactive_user_ends_everything`, `::inval_for_unchanged_status_changes_nothing`, `::reactivated_before_the_event_still_ends_older_grants`, `::gap_sweep_catches_a_missed_deactivation`; `identity_refresh::tests::grant_older_than_status_change_is_revoked` | Kelta Next suite; kn-identity integration |
| R13 | `kn/identity/password-change.spec.ts › a user changes their password and keeps only this session`, `› a new password that breaks a rule or repeats the current one is refused` | Kelta Next suite |
| R14 | `kn/identity/password-change.spec.ts › a flagged credential must be changed at sign-in, then continues to the client` (its account is a bootstrap admin); `kn/platform/identity-sessions.sh › a flagged credential gets credentials_expired at direct login`; 09a `identity-bootstrap.sh › the password variable sets a credential and is never printed` (the flag is set) | Kelta Next suite; `kn/platform/` |
| R15 | `kn/identity/refresh.spec.ts › a refresh may narrow the scope, never widen it` | Kelta Next suite |
| C1 | `kn/identity/refresh.spec.ts › reusing a rotated refresh token revokes the whole family`; `identity_refresh::it::concurrent_rotation_one_wins_the_other_is_reuse`, `::reuse_marks_every_live_access_token` | Kelta Next suite; kn-identity integration |
| C2 | `identity_refresh::it::only_the_hash_is_stored`; `identity_store::tests::refresh_hash_has_no_serialize` (`static_assertions`) | kn-identity integration and unit |
| C3 | `identity_refresh::tests::absolute_limit_bounds_every_rotation`, `::tenant_value_applies_to_new_tokens_only` | kn-identity unit |
| C4 | `kn/identity/refresh.spec.ts › refresh after deactivation is refused, and reactivation revives nothing`; `identity_refresh::tests::claims_come_from_current_data`, `::email_change_keeps_the_grant`, `::lookup_of_another_user_revokes` | Kelta Next suite; kn-identity unit |
| C5 | `kn/identity/sign-out.spec.ts › end-session revokes the session's refresh tokens`, `› end-session refuses the session's access tokens at the edge` | Kelta Next suite |
| C6 | `kn/identity/sign-out.spec.ts › end-session keeps the user's other sessions`, `› end-session works after the session has ended and twice with one hint`; `identity_logout::tests::cookie_session_of_another_user_is_kept` | Kelta Next suite; kn-identity unit |
| C7 | `kn/identity/sign-out.spec.ts › end-session without a post-logout URI shows the signed-out page and clears the cookie`, `› end-session errors are pages, never redirects` | Kelta Next suite |
| C8 | `kn/identity/sign-out.spec.ts › a client without a post-logout rule is never redirected`; `identity_settings::tests::client_schema_post_logout_fields` | Kelta Next suite; kn-identity unit |
| C9 | `kn/identity/revocation.spec.ts › revoking a refresh token ends its grant`, `› revoking an access token ends its grant`, `› an unknown or malformed token answers 200`, `› a public client must send client_id`, `› a token of another client is refused and stays valid` | Kelta Next suite |
| C10 | `kn/identity/refresh.spec.ts › a revoked family's access token is refused at userinfo and at the edge`; `kn_revocation::it::marker_reaches_the_view_after_commit`, `::rollback_publishes_nothing`, `::view_replays_then_follows`, `::view_resumes_after_reconnect`, `::expired_marker_is_dropped_locally`, `::marker_ttl_is_exp_plus_margin`; `identity_revocation::it::markers_cover_every_live_access_token`; slice 10's edge latency test (p99 under 1 s at R3) | Kelta Next suite; kn-sdk-rust integration; kn-identity integration; kn-edge |
| C11 | 09a `kn/identity/oidc.spec.ts › reusing a code revokes its tokens at userinfo` (kept); `identity_oidc::it::code_reuse_revokes_refreshed_tokens_too`; `identity_userinfo::it::unknown_jti_is_401`, `::revoked_grant_is_401` | Kelta Next suite; kn-identity integration |
| C12 | `kn/identity/refresh.spec.ts › refresh after deactivation is refused, and reactivation revives nothing`, `› a deactivation undone at once still ends the older grants`; `kn/identity/sign-out.spec.ts › deactivating a user ends their sessions`; `identity_sweeps::it::reactivated_before_the_event_still_ends_older_grants` | Kelta Next suite; kn-identity integration |
| C13 | `kn/identity/refresh.spec.ts › a tenant that leaves ACTIVE loses every grant`; `identity_sweeps::it::tenant_sweep_is_idempotent`, `::reloaded_applies_the_tenant_rule`, `::tenant_reactivated_before_the_event_still_loses_older_grants`, `::tenant_sweep_batches_large_tenants` | Kelta Next suite; kn-identity integration |
| C14 | `identity_sessions::tests::idle_session_is_no_session`, `::touch_is_throttled_to_a_tenth_of_idle`, `::touch_never_passes_max_age`, `::revision_conflict_retries_once`, `::refresh_never_touches` | kn-identity unit (test clock) |
| C15 | `kn/identity/password-change.spec.ts › a user changes their password and keeps only this session`, `› a wrong current password is refused and counts toward lockout`, `› the call needs a signed-in user`; `identity_password::change::tests::bearer_checks_match_userinfo`, `::cookie_is_not_a_credential`, `::locked_and_missing_look_like_wrong`, `::equal_work`, `::grant_holder_changes_own`, `::caller_grant_and_session_survive` | Kelta Next suite; kn-identity unit |
| C16 | `kn/identity/password-change.spec.ts › a flagged credential must be changed at sign-in, then continues to the client`; `identity_password::forced::tests::ticket_is_single_use`, `::ticket_is_bound_to_the_browser`, `::expired_ticket_restarts_the_request` | Kelta Next suite; kn-identity unit |
| C17 | `kn/platform/identity-sessions.sh › a flagged credential gets credentials_expired at direct login` | `kn/platform/` |
| C18 | `identity_revocation::it::markers_are_enqueued_in_the_revoking_tx`; `kn::tests::identity_markers_are_relayed` (all-in-one) | kn-identity integration; kn-dev `kn` |
| Discovery (X9) | `kn/identity/refresh.spec.ts › discovery advertises exactly the 09b additions` | Kelta Next suite |
| Q17 | kn-identity CI `conformance` job: basic plan with `oidcc-refresh-token` PASSED; RP-Initiated Logout plan 0 FAILURE, 0 WARNING | kn-identity CI |
| P1, P3, ASVS | `asvs-map` CI check (09a Q15) with ASVS 5.0.0 rows V6.2.2, V6.2.3, V7.3.1, V7.3.2, V7.4.1–V7.4.3, V7.5.1, V10.4.5, V10.4.8, V10.6.2 mapped to tests, and V7.4.5, V7.5.2, V10.4.9 planned (P3) | kn-identity CI |

## 7. Contracts touched

- `kn-protocol/openapi/identity/oidc.yaml` (external, 09a's): the refresh grant, its errors and
  `temporarily_unavailable`; `POST /oauth2/revoke`; `GET`/`POST /connect/logout`; the discovery
  additions.
- `kn-protocol/openapi/identity/account.yaml` (new): `POST I/auth/password/change` (JSON:API
  document and error envelope).
- `kn-protocol/schemas/revocation/marker.schema.json` (new) and the key grammar of
  `KN_REVOCATIONS` (`j.<jti>`, `pat.<sha256>` reserved for Phase 2): the contract between the
  writers (kn-identity now, core in Phase 2) and the reader (kn-edge). `kn-revocation` in
  kn-sdk-rust is generated from it.
- The internal AsyncAPI document (spec 05): the `kv` family subject
  `$KV.KN_REVOCATIONS.j.<jti>` with its `Nats-TTL` header.
- `kn-protocol/schemas/identity/clients.schema.json`: `refreshTokens`,
  `postLogoutRedirectRule`, `postLogoutRedirectUris`.
- `kn-protocol/packages/identity/platform/setting-definitions.json`: the three new keys.
- `kn-protocol/openapi/internal/tenancy.yaml` (spec 06's): `statusChangedAt` on the principal
  and tenant answers (X17).
- `kn-protocol/packages/system-modules/kn-identity.routes.json` (spec 10): no change; every new
  route lies under the public issuer route.
- `kn-nats`'s declaration list: `KN_REVOCATIONS` (X4).

## 8. Docs to update

- kn-identity `CLAUDE.md` and `.claude/docs/`: `refresh.md` (grants, rotation, reuse, the
  user check), `sessions.md` (two lifetimes, idle and touch, ending), `revocation.md` (the revoke
  procedure, markers, the bound, the sweeps), `passwords.md` (self-service and forced change,
  `force_change`), `asvs.json` (the §6 rows; P1, P3), `conformance.md` (the
  RP-Initiated Logout plan).
- kn-sdk-rust: `kn-revocation`'s crate docs (key grammar, `RevocationView`, readiness and
  reconnect rules).
- kn-core `docs/schema.md`: `identity.grant` and `identity.grant_token` with their foreign keys.
- kn-dev `CLAUDE.md` → Dev stack: first access by claim link (Q9, X10); the `KN_REVOCATIONS`
  and `KN_IDENTITY_TICKETS` buckets.
- `inventory/features.yaml`: `identity.refresh-rotation` (owns `/oauth2/revoke` from
  `identity.oidc-provider`; tests: the `@contract` rows), `identity.sessions-signout` (owns:
  `/connect/logout`; the not-ported routes noted), `identity.password-change` (owns:
  `POST I/change-password`, `POST I/auth/password/change`): status and tests when built.
- kn-acceptance `README.md`: the `identity/` suite row gets the refresh and end-session
  `@contract` tests; the logout journey's Kelta Next run.
- Spec 04 (X1, X2), spec 05 (X3, X4), spec 06 (X11, X17), spec 09a (X5–X10, X13, X14), spec 10 (X12, X18),
  `specs/p1/README.md` (X16): each by the PR that builds the change, as the X items say.
- This status line.
