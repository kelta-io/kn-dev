# P5.11 — Headless portal and self-signup (security)

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-19: "continue the plan and approve everything for
> me"; drafted 2026-11-18). Q1 and Q2 are taken as recommended under that instruction (§5).
> **Security slice**: the reviewer bot reviews this spec on its PR, and §9 answers each finding. Its
> code PRs touch security paths (all of `kn-identity/`; kn-core's `crates/core-identity-data/` for
> the signup user and its activation, `crates/core-authz/` for the session rule of the new app
> fields) and wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-notify (one mail template), kn-dev
> (`acceptance/auth/`) · **Extractor session:** p5/11 extraction, 2026-11-18 · **Implementer
> session:** —
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02).

Reference prefixes: A = `kelta-auth/src/main/java/io/kelta/auth`, W =
`kelta-worker/src/main/java/io/kelta/worker`, D = `.claude/docs/specs/_archive`. Kelta Next
prefixes: KI = `kn-identity/crates/kn-identity/src`, I = a tenant issuer (`<issuer base>/<slug>`).
This spec extends [spec p5/08](08-connected-apps.md) (connected apps and their code flow),
[spec p5/10](10-portal-sign-in.md) (portal users, the `magic-link` method and sign-in links) and
[spec p5/03](03-password-recovery.md) (`emailVerifiedAt`, mailed links), and changes nothing they do
not name. Their terms are used as defined there: app, user token, `app` authentication method
(p5/08); portal user, sign-in link, offered, eligible (p5/10); mailed link, verified (p5/03); grant,
grant token, the revoke procedure, user lock (spec p1/09b).

## 1. Scope

Inventory rows: `identity.headless-portal-auth`, `identity.portal-signup`, `identity.bot-challenge`.

A tenant that runs its own frontend for outside people (a portal site, a member app) signs its portal
users in without sending them to Kelta's pages, and lets new people sign themselves up. Today one
tenant does this (80 requests in 30 days on the headless API, 4 on signup). The slice makes these jobs
work:

- **Headless sign-in.** The frontend shows its own email field. Kelta mails the user a link that
  opens the frontend's own page, and the frontend turns the link into tokens. The tokens act as the
  portal user on the tenant's API, refresh, and end when revoked, like every other token.
- **The allowlist.** A link only ever lands on a URI the tenant registered for that frontend.
- **Invites land on the frontend.** A portal user an admin invites ends up signed in on the
  tenant's frontend, not on the shell.
- **Self-signup.** A tenant may let anyone create a portal account from its frontend. It is off by
  default, answers the same whatever the address, stays within the tenant's portal seat limit, and
  creates a working account only once the person proved they read mail at the address.
- **Bot challenge.** Signup and headless link requests carry a proof-of-work solution, so a script
  cannot use them to mail arbitrary inboxes at scale.

How (README design call 4): **the frontend is a connected app** (p5/08) with the new flag
`signInLinks`. Its magic link is an **authorization code**: the mail links to one of the app's
registered redirect URIs with `?code=…&state=…&iss=…`, and the app redeems that code at
`POST I/oauth2/token` with `grant_type=authorization_code` and the PKCE verifier it kept when it asked.
Every token, refresh and revocation rule of p1/09a, p1/09b and p5/08 then applies unchanged. There
is no second token minter.

The slice adds:

- connected-apps fields `signInLinks`, `selfSignup`, `signupProfile`, `initiateLoginUri` (kn-core);
- kn-identity's JSON:API commands `POST I/sign-in-links`, `POST I/portal-signups` and
  `POST I/bot-challenges`;
- link-codes at the token endpoint: a sign-in link minted with an authorization request, redeemed by
  the `authorization_code` grant;
- the claim link purpose `PORTAL_SIGNUP` and the mail template `user.portal_signup`;
- core's internal routes `POST /internal/tenants/{tenantId}/portal-signups` and
  `POST /internal/tenants/{tenantId}/portal-signups/{userId}/activation`, and the users field
  `signupPendingUntil`;
- CORS on kn-identity's public routes for the origins of `signInLinks` apps' redirect URIs (p5/08 C16
  left this to this slice);
- the setting `identity.portal.landing-app`, where p5/10's redemption sends a portal user that has no
  pending request to resume.

It moves no gate suite. Its cases are `acceptance/auth/tests/headless-portal.spec.ts`
(`forSlice('p5/11')`), with the disposable Mailpit sink of the Phase 2 stacks.

### Terms

| Term | Meaning |
|---|---|
| portal app | A connected app with `signInLinks: true`. |
| headless request | The authorization request a portal app sends with `POST I/sign-in-links` or `POST I/portal-signups`: `clientId`, `redirectUri`, `scope`, `state`, `nonce`, `codeChallenge`. |
| link-code | A sign-in link minted with a headless request. Its token is `ksl_` and 43 base64url characters (32 CSPRNG bytes); only its SHA-256 is stored. It is redeemed only at the token endpoint. |
| signup user | A `PORTAL` user that `POST /internal/tenants/{tenantId}/portal-signups` created: `PENDING_ACTIVATION` with `signupPendingUntil` set, until its link-code is redeemed. |
| expired signup | A signup user whose `signupPendingUntil` is in the past. |

### The connected app (extends spec p5/08 C1, C3, C3a, C4)

`connected-apps` (kn-core `metadata/system/collections/connected-apps.json`) gains four fields:

| Field | Type | Default | Rule (each failure `400` at its pointer) |
|---|---|---|---|
| `signInLinks` | boolean | `false` | `true` needs `authorization_code` in `grantTypes` (`SIGN_IN_LINKS_NEED_CODE`) and at least one `https` redirect URI or literal-loopback `http` one (`SIGN_IN_LINKS_NEED_WEB_REDIRECT`; a private-use scheme cannot be a mail link). |
| `selfSignup` | boolean | `false` | `true` needs `signInLinks` (`SIGNUP_NEEDS_SIGN_IN_LINKS`). |
| `signupProfile` | string (a `profiles` name), nullable | null (the built-in `Portal User`) | Names an existing profile that is not `servicePrincipal` and holds no setup-grade permission (spec p4/01 C18's meaning): `SIGNUP_PROFILE_INVALID`. Set only with `selfSignup` (`SIGNUP_PROFILE_NEEDS_SIGNUP`). |
| `initiateLoginUri` | string (URI ≤ 2000), nullable | null | `https`, or `http` on a literal loopback IP, no fragment, no userinfo, and its origin is the origin of one of the app's `redirectUris` (`INITIATE_LOGIN_URI`). OIDC Registration's `initiate_login_uri`. |

- Both type values may set `signInLinks`: a public app is a browser or mobile frontend; a
  confidential one is a frontend with its own server. PKCE is required of both (p5/08 C9).
- All four declare `x-kn-access`, and C3a's session rule covers them: a create or update that sets
  `signInLinks` or `selfSignup` to `true`, or changes `signupProfile` or `initiateLoginUri`, needs
  `amr` `oidc` (`403` `CONNECTED_APP_NEEDS_SESSION`). Setting either flag to `false` admits a PAT,
  like `active: false` (a kill switch).
- A profile delete that `signupProfile` names is refused `409` `PROFILE_IN_USE` (`meta.connectedApp`
  the app's name), as for a profile users hold.
- **The internal row** (`schemas/internal/connected-app.v1`, minor version `v1.1`) gains `signInLinks`,
  `selfSignup` and `signupProfileId` (the profile's id, or the built-in `Portal User`'s when null),
  and `initiateLoginUri`. kn-identity's registry (p5/08 C9) carries them; a change reaches it through
  `ConfigChanged` like every app change (rule 3). Turning `signInLinks` off revokes the app's open
  link-codes (`revoke_reason` `ineligible`) in C10's reconciliation; grants already issued stay
  (they are ordinary user tokens of the app, ended by the app's deactivation as before).

### The headless request (`POST I/sign-in-links`)

JSON:API (kn-identity `post_api`, CORS as below, `OPTIONS` preflight), unauthenticated, under p2/11's
pre-authentication admission (the client address's permit, its `Retry-After`). Body:

```json
{"data": {"type": "sign-in-links", "attributes": {
  "email": "pat@example.com",
  "clientId": "kca_…", "redirectUri": "https://portal.example.com/auth/callback",
  "scope": "openid email api", "state": "…", "nonce": "…",
  "codeChallenge": "<43 base64url>", "codeChallengeMethod": "S256",
  "botChallenge": "<the solution, base64>"
}}}
```

Steps, in order. Steps 1–4 decide on the request alone and look up no user, so their answers carry
no account signal:

1. **Shape.** A wrong `type` answers `409` `TYPE_CONFLICT`. Each attribute is checked at its pointer,
   `400` `INVALID_PAYLOAD`: `email` trimmed and lower-cased as p5/10 request step 3 (empty, over 320
   characters or no `@`); `codeChallenge` exactly 43 base64url characters; `codeChallengeMethod`
   `S256` (absent means `S256`; `plain` is refused); `state` and `nonce` optional, each at most
   `identity.authorize.max-parameter-bytes` and printable ASCII; `scope` required, space-separated.
   The body is capped at `identity.authorize.max-request-bytes` (`413`).
2. **The app.** `clientId` resolves at this issuer (p5/08 C9: an active app of this tenant; a platform
   client never) and has `signInLinks`; `redirectUri` equals one of its `redirectUris` byte for byte
   (an `http` loopback URI on any port only for a `public` app, p5/08 C9); `scope` is a subset of
   its scopes (`openid`, `profile`, `email`, `api`). Any failure answers `400` `INVALID_CLIENT` at
   `/data/attributes/clientId`, `/data/attributes/redirectUri` or `/data/attributes/scope`. An
   unknown client, an inactive one and one without `signInLinks` answer the same bytes.
3. **The challenge**, when `identity.bot-challenge.sign-in-links` is true for the tenant: the
   solution verifies (Bot challenge, below). Otherwise `400` `BOT_CHALLENGE_FAILED` at
   `/data/attributes/botChallenge`, and `bot-challenge.failed` records its reason (coalesced).
4. **The answer is the same for every address** from here on: `202` with exactly
   `{"jsonapi":{"version":"1.1"},"meta":{"status":"accepted"}}`, `Cache-Control: no-store`, no
   cookie, sent no sooner than `identity.sign-in.min-failure-ms` after the post arrived, under
   p5/10's floor rule (the documented minimum exceeds the mint path's p99; an overrun is counted as
   `identity_magic_link_floor_overrun_total`, which this route shares).
5. In one `TenantTx` of the issuer path's tenant, the user is looked up by email (`signin::by_email`).
   Then p5/10 request step 5, the first that holds decides, and only the last one mints:
   - no user: `sign-in.failed` reason `unknown-login`, `actor.login` the address, user `null`;
   - not `ACTIVE`: `inactive-user`;
   - not eligible (p5/10: a `magic-link` method offered to the user's type and profile, not a grant
     holder): `method-not-offered`;
   - the user's MFA rule (slice 05) requires a factor: `mfa-required` (headless sign-in has no MFA
     step; → How later slices extend);
   - under the user's `UserLock`, p5/10's window (`identity.magic-link.max-links` `MAGIC_LINK` links
     in `identity.magic-link.window-seconds`, hosted and headless together): `throttled`;
   - otherwise, under that lock: a `MAGIC_LINK` link-code is minted (`claim::mint`, TTL
     `identity.magic-link.ttl-seconds`) with the headless request stored on the link row (C3), and its
     `user.magic_link` intent committed in the same transaction (p2/17 R10). It supersedes the user's
     open credential-class link (p5/03 C6). `claim-link.created` records `purpose` `MAGIC_LINK`,
     `clientId`.
6. No refusal reason reaches the answer, a log line at `INFO` or above, or a metric label.

**The mailed link** is the headless request's `redirectUri` with three query parameters appended
(`&` when the URI already has a query, else `?`): `code=<link-code>`, `state=<state>` when the
request had one, and `iss=<I>` (RFC 9207). It is the `actionUrl` of `user.magic_link` (p5/10's
template, unchanged). The URL is built from the stored request, never from a header. The token
never appears in a subject.

### The link-code at the token endpoint (extends spec p1/09a → Token endpoint)

`POST I/oauth2/token` with `grant_type=authorization_code`, `code`, `redirect_uri`, `code_verifier`
and the app's client authentication (`client_id` alone for a public app; p5/08 C9's methods for a
confidential one):

1. Client authentication as today (`checked_client`). Then a `code` that starts with `ksl_` is a
   link-code; any other code takes the existing path (KV codes) unchanged. A link-code presented by a
   client that is not a portal app answers `invalid_grant`.
2. The link is looked up by the code's SHA-256 **in the `TenantTx` of the issuer path's tenant**
   (another tenant's link-code is unknown here: RLS). Unknown, expired, revoked, a purpose other than
   `MAGIC_LINK` or `PORTAL_SIGNUP`, or a link without a headless request: `invalid_grant`. **A
   redeemed link-code presented again** revokes the grant it issued (`Selector::Code` of its hash,
   reason `code-reuse`, p1/09b C13) and answers `invalid_grant` (RFC 6749 §4.1.2).
3. The stored request is checked as a KV code is (`check_code`): the client is the request's
   `clientId`; `redirect_uri` equals the request's `redirectUri`; `BASE64URL(SHA-256(code_verifier))`
   equals `codeChallenge` (RFC 7636, the verifier's format checked first). A failure answers
   `invalid_grant` **and leaves the link open**: a mail scanner, or the app's page opened on another
   device, holds no verifier and spends nothing (C4, Q1).
4. For a `PORTAL_SIGNUP` link: core's activation (Self-signup, below) runs now, before the
   transaction. `204` goes on. `404` or `409` revokes the link (`ineligible`) and answers
   `invalid_grant`; core unreachable answers `503` `temporarily_unavailable` and leaves the link open.
5. In one `TenantTx` under the user's `UserLock`: the link is re-read and redeemed by a conditional
   update (`WHERE redeemed_at IS NULL AND revoked_at IS NULL`; zero rows answers `invalid_grant`,
   which a parallel redemption won); the user is checked: `ACTIVE`, unchanged since the mint (the
   subject generation and email, as p5/10 redeem step 3), still eligible, no MFA rule. A failure
   revokes the link (`ineligible` or `user-changed`), records `sign-in.failed` with its reason, and
   answers `invalid_grant`. Then: the user's other open credential-class links are revoked
   (`superseded`); a grant is inserted with `client_id` the app, `grant_type` `authorization_code`,
   **`session_sid` null**, `code_hash` the link's hash, the request's `scope`, `auth_time` now, and a
   refresh family when the app lists `refresh_token`; `POST /internal/users/{userId}/logins` stamps
   the sign-in; `sign-in.succeeded` records `method` `magic-link`, `authMethod` the method's name,
   `purpose`, `clientId` and `headless: true`; p5/08 C22's issue audit; `claim-link.redeemed`.
   Commit.
6. The link is a mailed link (p5/03 Terms), so the email is stamped verified after the commit
   (p5/03 → Which links verify; a failure is a `WARN` and
   `identity_email_verification_stamp_failed_total`, the sign-in still succeeded).
7. **The answer** is RFC 6749 §5.1 through p5/08's `token_answer`: `access_token` (p5/08 C17's user
   token: `auth_method` `app`, `client_id` the app, `aud` from the `api` scope, p5/08 C15),
   `token_type`, `expires_in` (the app's `accessTokenTtlSeconds`), `scope`, `refresh_token` when the
   app lists `refresh_token`, and `id_token` when the scope holds `openid` (with the request's
   `nonce`, `auth_time` the redemption, no `sid`). `Cache-Control: no-store`.

After that the tokens are ordinary: the refresh grant rotates them (p1/09b; a grant without a
session refreshes as `refresh::grant` already allows), `POST I/oauth2/revoke` ends them (a public app
sends `client_id`, p5/08 C18), and every revocation p1/09b and p5/08 name applies (the user's
deactivation, the app's deactivation or narrowing,
`DELETE I/connected-app-grants/{id}`). The edge accepts them as `app` tokens of a `PORTAL` user
(p5/08 C17). Discovery changes nothing: the grant type is `authorization_code`.

### Self-signup (`POST I/portal-signups`)

JSON:API, unauthenticated, under p2/11's pre-authentication admission. The body is the headless
request's (type `portal-signups`) plus `firstName` and `lastName` (each optional, at most 100
characters, trimmed; control characters refused). Steps:

1. **Shape** as the headless request, step 1 (`TYPE_CONFLICT`, `INVALID_PAYLOAD`, `413`).
2. **The app** as step 2. It must also have `selfSignup`; an app without it answers the same `202` as
   below and does nothing else (`portal-signup.refused` reason `signup-off`), so a tenant that has not
   opened signup looks like one that has (R6).
3. **The challenge is always required** (no setting turns it off): as step 3.
4. **The answer** is step 4's `202`, same bytes, same floor.
5. Under a tenant-wide transaction lock for signups (`pg_advisory_xact_lock` on the tenant and
   `portal-signup`), the tenant's `PORTAL_SIGNUP` links created in the last hour number
   `identity.portal-signup.tenant-max-per-hour` or more: reason `throttled`.
6. The user is looked up by email. The first that holds decides:
   - a `PORTAL` user that is `ACTIVE`: the headless request goes on as a sign-in, step 5 of
     `POST I/sign-in-links` (same refusals, a `MAGIC_LINK` link-code mailed with `user.magic_link`),
     so a person who forgot they signed up gets a sign-in link;
   - an `INTERNAL` user: reason `staff-account`, nothing mailed;
   - any other user that is not a signup user (`INACTIVE`, `LOCKED`, an admin's
     `PENDING_ACTIVATION`): reason `inactive-user`;
   - the `magic-link` method is not offered to `PORTAL` users of the app's signup profile: reason
     `method-not-offered` (the account could never sign in);
   - otherwise (no user, or a signup user): **core's signup route** (below) with `clientId`, the
     email, the names and `expiresAt` = now + `identity.portal-signup.ttl-seconds`. `201` (created) or
     `200` (an existing signup user, its expiry extended) goes on; `409` `QUOTA_EXCEEDED` is reason
     `seat-limit`, `409` `PORTAL_SIGNUP_EMAIL_TAKEN` (a race with another create) `email-taken`, `409`
     `PORTAL_SIGNUP_OFF` `signup-off`; unreachable is reason `unavailable` (the answer is still the
     `202`, and a `WARN`).
7. Under the user's `UserLock`, p5/10's window applies to `PORTAL_SIGNUP` links of the user too
   (`throttled`); otherwise a `PORTAL_SIGNUP` link-code is minted (TTL
   `identity.portal-signup.ttl-seconds`, which equals the user's `signupPendingUntil`) with the
   headless request, its `user.portal_signup` intent committed in the same transaction, superseding
   the user's open credential-class link. `claim-link.created` records it with `purpose`
   `PORTAL_SIGNUP` and `clientId`.
8. No refusal reason reaches the answer, a log line at `INFO` or above, or a metric label.
   `portal-signup.refused` coalesces like `sign-in.failed` (p2/11 → Coalescing).

**Core's signup route** `POST /internal/tenants/{tenantId}/portal-signups` (kn-core,
`KN_INTERNAL_TOKEN` and a `Kn-System-Call` assertion with `sub` `kn-identity`, as p5/03's
verification write; any other caller `403`). Body `{clientId, email, firstName?, lastName?,
expiresAt}` (`schemas/internal/portal-signup.v1`). In one `TenantTx`, as
`PlatformWriter::PORTAL_SIGNUP` through the `users` pipeline (validation, history, audit, actor
`system`):

1. The app is active and has `selfSignup`, read from core's own row (kn-identity cannot choose a
   profile, as p5/07's route): else `409` `PORTAL_SIGNUP_OFF`. `expiresAt` must be within 24 hours
   of now (`400`).
2. Up to 100 expired signups of the tenant are anonymized first (the anonymization feature's write:
   status `ANONYMIZED`, the email and names cleared; bounded, oldest first), so dead signups never
   hold an address or linger as unverified personal data while signup is used.
3. A user with the email: a signup user gets `signupPendingUntil` = `expiresAt` (`200`, nothing else
   changes); any other user answers `409` `PORTAL_SIGNUP_EMAIL_TAKEN`.
4. Otherwise core's quota stage for `quota.max-portal-users` (p2/06; `409` `QUOTA_EXCEEDED`), then
   the create: `userType` `PORTAL`, status `PENDING_ACTIVATION`, the profile `signupProfile` (or the
   built-in `Portal User`), the names, `signupPendingUntil` = `expiresAt`, `emailVerifiedAt` null.
   The automatic invite on create (p2/17 R7) does not fire for it: it is not `ACTIVE`. `201` with
   `{userId}`.

**The seat count** (amends spec p2/06 C3): an expired signup does not count toward
`quota.max-portal-users`, so squatted signups free their seats when their link expires, before any
cleanup runs.

**Activation** `POST /internal/tenants/{tenantId}/portal-signups/{userId}/activation` (the same
caller rule), body `{email}`, in one `TenantTx` as `PlatformWriter::PORTAL_SIGNUP`: the user is a
signup user (`PORTAL`, `PENDING_ACTIVATION`, `signupPendingUntil` set and in the future) with that
email → `status` `ACTIVE`, `emailVerifiedAt` now, `signupPendingUntil` null, one write with history
and the record-change event; `204`. Already activated by this route (`ACTIVE`, the same email,
`emailVerifiedAt` set, `signupPendingUntil` null, the last write by `PORTAL_SIGNUP`): `204`, nothing
written (a retry after a crash between activation and redemption). Missing or anonymized: `404`.
Anything else (another email, expired, another status): `409` `PORTAL_SIGNUP_NOT_PENDING`.
`portal-signup.completed` (actor `system`, target the user, `clientId`) is recorded on the first
`204`.

**`users.signupPendingUntil`** (`DATETIME`, nullable, `systemMaintained`, spec p1/06 C15: an API value
answers `400` `systemMaintained`; readable wherever the user is). Only the two routes above write it.
An admin who activates a signup user through `PATCH /api/users` (status `ACTIVE`) clears it in the
same write (a trigger, as `emailVerifiedAt`'s): the user is then an ordinary portal user.

### Invites land on the frontend (extends spec p5/10 redeem step 6)

p5/10's redemption sends a browser that has no pending request to resume (an invite, another
browser) to the shell's sign-in. This slice adds one step before that: **when the redeemed user is
`PORTAL` and the tenant setting `identity.portal.landing-app` names an active app with
`initiateLoginUri`**, the `303` goes to that URI with `iss=<I>` appended (OIDC Core §4, "Initiating
Login from a Third Party"; no `login_hint`, so no address reaches a URL). The app starts its own
code flow with PKCE at `I/authorize` (with `prompt=none` if it likes); the browser now has the
session the redemption created, so authorize answers the app's redirect URI with a code and no page
(p1/09a). The setting holds the app's `name` (its natural key, the same in every environment), not
its `clientId`. Unset, unknown, inactive or without `initiateLoginUri`: the shell, as p5/10.

An invite therefore never becomes a link-code: nobody holds a PKCE verifier for a link an admin's
invite mailed (D4).

### Bot challenge (`POST I/bot-challenges`)

A self-hosted proof-of-work challenge in the ALTCHA format, so a frontend can use the open-source
ALTCHA widget (its `challengejson`), and nothing calls a third party.

**Issue.** `POST I/bot-challenges` (JSON:API, unauthenticated, empty body or
`{"data":{"type":"bot-challenges"}}`, under p2/11's pre-authentication admission) answers `201`,
`Cache-Control: no-store`:

```json
{"data": {"type": "bot-challenges", "id": "<challenge>", "attributes": {
  "algorithm": "SHA-256", "challenge": "<64 hex>", "maxnumber": 100000,
  "salt": "<24 hex>?expires=<unix seconds>", "signature": "<64 hex>"}}}
```

`salt` is 12 CSPRNG bytes in hex plus the expiry (now + `identity.bot-challenge.ttl-seconds`);
`number` is uniform in `0..=maxnumber` (`identity.bot-challenge.max-number`, read for the tenant);
`challenge` = hex(SHA-256(`salt` ‖ decimal `number`)); `signature` = hex(HMAC-SHA-256(key, tenant id
‖ `challenge`)), where the key is HKDF-SHA-256 of `KN_IDENTITY_HASH_KEY` with info
`kn-identity bot-challenge v1` (no new secret; every replica derives the same key). The route keeps
no state.

**Verify** (the `botChallenge` attribute: base64 of the widget's JSON `{algorithm, challenge,
number, salt, signature}`), in order, each failure one reason of `bot-challenge.failed`:
missing or not decodable (`missing`, `invalid`); `algorithm` not `SHA-256` (`invalid`); the
signature differs, compared in constant time, for this tenant (`invalid`: a challenge issued for
another tenant fails here); the salt's expiry is missing, unparsable or past (`expired`);
hex(SHA-256(`salt` ‖ `number`)) differs, constant time (`invalid`); and **the challenge is claimed
once**: a create-if-absent of the key `bc.<challenge>` in the new KV bucket
`KN_IDENTITY_CHALLENGES` (`max_age` the setting's maximum), so one solution passes once across every
replica (`replayed`). The KV unreachable **fails closed**: the request answers `503`
`temporarily_unavailable` (a JSON:API error), nothing else is read. The verify runs before any user
lookup (steps 3), so its answers carry no account signal.

`bot-challenge.failed` (reason, `clientId`, the route) coalesces per p2/11; no entry holds the
solution. `identity_bot_challenge_total{route, outcome}` counts issues and outcomes (closed label
sets).

### CORS (extends spec p1/09a R24 and p5/08 C16)

kn-identity's CORS for these routes allows, per tenant, the origins of the `redirectUris` of the
tenant's active portal apps (`https` origins, and literal-loopback `http` origins), besides
`identity.cors.allowed-origins`: `POST I/oauth2/token`, `POST I/oauth2/revoke`, `GET`/`POST
I/userinfo`, `POST I/sign-in-links`, `POST I/portal-signups` and `POST I/bot-challenges`, each with
its `OPTIONS` preflight (`preflight.rs`). These origins never get `Access-Control-Allow-Credentials`:
a portal app keeps its refresh token in the body (p5/08 C9: `refreshTokenCookie` `false`), and the
token endpoint's cookie client rule (`origin_allowed`) is unchanged. The set is rebuilt in the
registry's `ConfigChanged` handler (rule 3).

The tenant API's own CORS stays the edge's `edge.cors.allowed-origin-patterns`, a tenant setting the
tenant sets for its frontend's origin (spec p1/10 → CORS): the edge holds no app registry (D6).

### Mail

`user.portal_signup` (`firstName?`, `actionUrl`, `expiresAt`, `tenant.brand`) is packaged in
kn-notify's package with the other identity templates (p5/02 D5), `transactional: true`. Subject
"Confirm your email for {{ tenant.name }}"; the button "Confirm and sign in"; "If you did not sign
up, ignore this mail. No account is created until you confirm." The delivery purpose `PORTAL_SIGNUP`
is a link purpose with that fixed template (KI `delivery/crypto.rs` `Purpose`; the intent's AAD
binds the purpose, p2/17 R11).

### Sign-in links (the claim link machinery, extends p5/10 and p5/03)

- `identity.claim_link.purpose` and `identity.delivery_intent.purpose` gain `PORTAL_SIGNUP`, a
  credential-class purpose (p5/03 C6: one open credential link per user).
- `identity.claim_link` gains the headless request, all null for a link minted without one:
  `client_id text`, `redirect_uri text`, `scope text[]`, `state text`, `nonce text`,
  `code_challenge text`; a `CHECK` that they are all set or all null, that `PORTAL_SIGNUP` always has
  them, and that only `MAGIC_LINK` and `PORTAL_SIGNUP` may. A link with them is redeemed only at the
  token endpoint: the hosted landing `POST I/magic-link/redeem` and the claim page refuse it as an
  expired link, neither spending nor revoking it.
- `claim::mint` takes the token's prefix from the purpose and the request: `ksl_` for a link-code,
  none otherwise (p5/10's 43-character token is unchanged).
- **Retention.** p5/10's `sign-in link cleanup` deletes ended `PORTAL_SIGNUP` links with their final
  intents, as it does sign-in links.

### Settings

kn-identity's (`identity` namespace, read live; P = platform, T = tenant):

| Key | Scopes | Schema | Default |
|---|---|---|---|
| `identity.portal-signup.ttl-seconds` | P T | integer 900–86400 | 3600 |
| `identity.portal-signup.tenant-max-per-hour` | P T (a tenant value may only lower the platform's) | integer 1–100000 | 100 |
| `identity.bot-challenge.max-number` | P T | integer 10000–10000000 | 100000 |
| `identity.bot-challenge.ttl-seconds` | P | integer 60–3600 | 600 |
| `identity.bot-challenge.sign-in-links` | P T | boolean | true |
| `identity.portal.landing-app` | T | string (a `connected-apps` name) or null | null |

Each is a guard setting (spec p2/31 R49): no PAT, machine token or app user token changes it.

### How later slices extend this one

| Slice | Adds | Changes nothing of |
|---|---|---|
| 05 MFA | until a headless MFA step exists, a user whose MFA rule requires a factor gets no link-code (`mfa-required`); a later slice may add one (a challenge resource the app answers before redemption) | the link-code, the token endpoint |
| 09 Consent | per-user consent for third-party apps; a portal app is the tenant's own (first-party), so its link-code asks none | the headless request |
| later (hosted signup) | a signup form on kn-identity's own pages, on the same core route and challenge (Q2) | the core route, the challenge |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant's own frontend asks for a sign-in link for an email; the answer is `202` whatever the address. | `A/controller/PortalAuthApiController.java:88-145`; `D/telehealth/8-portal-auth-headless.md:17-33` |
| R2 | The mailed link lands only on a URI in the tenant's allowlist, matched exactly; an unlisted URI is refused before any user lookup, and an unknown tenant answers the same refusal. | `PortalAuthApiController.java:120-131`; `W/controller/PortalAuthSettingsController.java:150-160` |
| R3 | The frontend turns the clicked link into a bearer token that acts as the portal user (`user_type` `PORTAL`); a used, expired or unknown link is refused. | `PortalAuthApiController.java:147-191` |
| R4 | The link machinery's rules hold for the headless flow: one use, 15 minutes, only the hash stored, at most 3 links per user per 15 minutes, only `ACTIVE` `PORTAL` users. | `PortalAuthApiController.java:36-43`; spec p5/10 R7, R8 |
| R5 | An admin manages the allowlist: at most 10 absolute `https` URIs (loopback `http` for development), no fragment; only with `MANAGE_USERS`-grade authority; changes are audited. | `PortalAuthSettingsController.java:97-160` |
| R6 | Self-signup is off by default per tenant, answers `202` whatever happens (created, exists, staff address, seat limit, disabled), and a disabled tenant looks like an enabled one. | `A/controller/PortalSignupController.java:20-37`, `:81-148`; `W/controller/InternalPortalSignupController.java:24-26` |
| R7 | Signup creates a `PORTAL` user with the Portal User profile within the `maxPortalUsers` seat cap, and mails a link; an existing portal user gets a new link; a staff address gets no portal account. | `InternalPortalSignupController.java:62-101`; `W/service/PortalUserService.java:79-117` |
| R8 | Signup and the link request carry a proof-of-work solution: a server-issued, HMAC-signed, expiring challenge, verified in constant time and accepted once across every replica; the replay check fails closed; no third party is called. | `A/service/botchallenge/AltchaBotChallengeVerifier.java:23-52`, `:128-202`; `A/controller/BotChallengeController.java:27-33` |
| R9 | A failed challenge is refused before any account lookup and is a security audit entry; the address in the entry is sanitized. | `PortalSignupController.java:98-111`; `PortalAuthApiController.java:106-113` |
| R10 | An invite can land on the tenant's frontend. | `PortalUserService.java:145-160`; `D/telehealth/8-portal-auth-headless.md:62-68` |
| R11 | The public endpoints are rate limited per client address. | `A/filter/PortalPublicRateLimitFilter.java:101` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The frontend is a connected app** with `signInLinks`; its `redirectUris` are the allowlist. `tenant.settings.portalAuth` and `GET`/`PUT /api/admin/tenant/portal-auth-settings` go. | yes | README design calls 1 and 4: a config type has plan/apply, history, the generated editor and C3a's session rule; one allowlist per frontend instead of one per tenant; p5/08 C3's URI rules (no `localhost`, literal loopback only) replace the prefix check. |
| C2 | **The link is an authorization code redeemed at `/oauth2/token` with PKCE**, and the answer is a standard token response (access, refresh, ID token). `POST /portal/api/login/request` and `/verify` go. | yes | README design call 4. Today's 8-hour JWT cannot refresh or be revoked (D `8-portal-auth-headless.md` → Out of scope); here rotation, revocation, `KN_REVOCATIONS` markers, the grants list and audit come with the grant. |
| C3 | **The headless request is stored on the link row** and the link-code is redeemed only by the client, redirect URI and verifier it names. Today any holder of the token gets a JWT. | yes | A stolen link (mail forwarding, a log, a scanner) is useless without the verifier, which never leaves the browser that asked. |
| C4 | **A failed PKCE check leaves the link open.** | yes | Mail scanners and link previews open the page; spending the link there would make headless sign-in fail at random. The verifier has 256 bits, so guessing is not a concern. |
| C5 | **The link is `?code=&state=&iss=` on the redirect URI**, the shape of an authorization response (RFC 6749 §4.1.2, RFC 9207), not `?token=`. | yes | The app's one callback handles a hosted code flow and a mailed link alike; `iss` lets it check the issuer. |
| C6 | **Signup creates the user `PENDING_ACTIVATION` and activates it at redemption**, verified (`emailVerifiedAt`, p5/03); an expired signup holds no seat and is anonymized by the next signup. Today signup creates an `ACTIVE` user at once and mails it an invite. | yes | Email-verified signup (README row 11): an account that never proved its address cannot sign in, and a script with spoofed addresses cannot fill the tenant's seats for longer than one link TTL. |
| C7 | **The signup profile is the app's `signupProfile`** (default `Portal User`), which may hold no setup-grade permission. Today the profile is fixed. | yes | Rule 1: two portals of one tenant may give different profiles. A public door must never hand out an admin profile. |
| C8 | **The challenge key is derived from `KN_IDENTITY_HASH_KEY`**, the replay set is NATS KV, the challenge is bound to the tenant, and signup always requires it. Today the key is a separate property, the challenge is opt-in per deployment (off by default), and a challenge of one tenant works at another. | yes | No new secret (rule 6), one replay arbiter for every replica (R8), and signup is never unprotected by accident. |
| C9 | **Invites land through OIDC third-party initiated login** (`initiateLoginUri`, `identity.portal.landing-app`). Today the invite token itself lands on `inviteRedirectUri` as `?token=`. | yes | An invite has no PKCE verifier, so it cannot be a link-code; the app starts a standard code flow that the redemption's session answers. |
| C10 | **CORS for portal apps' origins** on kn-identity's public routes, without credentials. | yes | p5/08 C16 left browser public apps to this slice. |
| C11 | **Audit as structured entries** (p2/11): `sign-in.failed` gains `mfa-required` and `clientId`; `claim-link.*` gain `clientId`; new `portal-signup.refused` (`signup-off`, `staff-account`, `inactive-user`, `method-not-offered`, `seat-limit`, `email-taken`, `throttled`, `unavailable`), `portal-signup.completed` and `bot-challenge.failed` (`missing`, `invalid`, `expired`, `replayed`). The address is only `actor.login`. Today these are `security.audit` log lines. | yes (audit API) | README → Definition of done. |
| C12 | **Grant holders and MFA users get no link-code.** | yes | p5/10 C11; a headless flow has no MFA step. |
| C13 | **No `tenant` parameter**: the tenant is the issuer path's. Today the body's `tenant` (slug or id) or the custom-domain `Host` picks it. | yes | p5/10 §4: every route knows its tenant (09a Topology 3). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The honeypot field `website` | A field only the frontend can hide; kn-identity cannot know it. The challenge and the admission do the job. | `PortalSignupController.java:89-96` |
| A headless request without `redirectUri` (the link lands on Kelta's verify page) | That is p5/10's hosted magic link. | `PortalAuthApiController.java:133-140` |
| `GET /portal/api/challenge` answering `404` when disabled | Issuing is always on; whether a route requires a solution is the route's rule (signup always; links per `identity.bot-challenge.sign-in-links`). | `BotChallengeController.java:14-16` |
| `kelta.auth.bot-challenge.enabled`, `.hmac-key` properties | C8. | `AltchaBotChallengeVerifier.java:69-97` |
| `PortalPublicRateLimitFilter`'s per-path budgets | p2/11's pre-authentication admission bounds each client address on every public route. | `PortalPublicRateLimitFilter.java:84-102` |
| The `REINVITED` and `SEAT_LIMIT_REACHED` outcomes of an internal call | Core's route answers statuses kn-identity maps to audit reasons (§1). | `InternalPortalSignupController.java:44-52` |
| Telehealth visit links landing on `inviteRedirectUri` | Telehealth is a Phase 6 module (p5/10 §4). | `W/controller/TelehealthController.java:190-210` |
| The realtime socket for portal app tokens | p5/08 C17 refuses `app` tokens there; no portal frontend uses it (no request in 30 days). | inventory `usage` |

## 5. Open questions

### Product decisions (taken as recommended under "continue the plan and approve everything for me")

- **Q1. A headless link opened on another device.** With PKCE the link works only in the browser
  (or app) that asked for it, since only that one holds the verifier. Today the token works
  anywhere. *Recommendation:* keep PKCE's rule. The frontend's callback, when it holds no verifier,
  says "Open this link on the device where you asked for it" and offers to send a new link from here.
  A cross-device link would make a forwarded or leaked mail a sign-in, which is exactly what PKCE
  prevents. If Craig wants cross-device, the alternative is a link that lands on Kelta's own page
  (p5/10's hosted flow, with its confirm step) and then returns to the app through C9.
- **Q2. A hosted signup page.** Today signup exists only as the JSON API for a tenant's frontend.
  *Recommendation:* not in this slice; no tenant has asked for one. It can reuse the core route and
  the challenge later (→ How later slices extend).

### Design calls (recommended; no decision needed unless Craig disagrees)

- **D1. The link-code is a claim link, redeemed by the `authorization_code` grant** (C2, C3). One
  token table (README design call 3), one token minter (design call 4). The `ksl_` prefix picks the
  lookup, so a KV code and a link-code never share a path or a timing.
- **D2. Portal configuration lives on the connected app** (C1, C7), not in tenant settings: each
  frontend has its own allowlist, signup switch and profile, under C3a's session rule and the
  config history. Only the landing app for invites is a tenant setting, since an invite is the
  tenant's, not an app's.
- **D3. Pending until verified** (C6): the user row exists while the link is open, because every
  link and mail intent is user-bound (p2/17's fences); `PENDING_ACTIVATION` keeps it from signing in,
  the expiry frees its seat at once, and anonymization removes the unverified address.
- **D4. Invites are not link-codes** (C9): nobody holds a verifier for them; OIDC's third-party
  initiated login is the standard way back into the app.
- **D5. The code is in the query** (C5), as every authorization response is; PKCE (C3) makes a
  logged code useless. A fragment would need a second callback shape.
- **D6. kn-identity derives its CORS from portal apps; the edge keeps its setting** (C10). kn-identity
  has the app registry; the edge does not, and the API's CORS is already a tenant setting.
- **D7. ALTCHA's format, self-hosted** (C8): an open-source widget exists for it, the server keeps no
  state until a solution arrives, and the replay set has one arbiter.

## 6. Test map

`headless` = `acceptance/auth/tests/headless-portal.spec.ts` (`forSlice('p5/11')`): the cases under
`P5.11 headless portal › <app|request|token|signup|challenge|invite|cors> ›`. They typecheck and list;
none has run against a stack.

| Rule | Test | Where |
|---|---|---|
| R5, C1 | `headless › app › signInLinks needs the code flow and a web redirect URI`; `› selfSignup needs signInLinks and signupProfile needs selfSignup`; `› initiateLoginUri must share a redirect URI's origin` | black-box |
| C7 | `headless › app › a signup profile with a setup-grade permission is refused` | black-box |
| R5, C1 | `headless › app › enabling sign-in links needs a signed-in session`; `kn_core::authz_it::connected_apps::portal_fields_need_a_session` | black-box; kn-core |
| R1, R4 | `headless › request › the answer is the same 202 for every address`; `kn_identity::it::headless::request_answers_after_the_floor_whatever_the_outcome` | black-box; kn-identity |
| R2 | `headless › request › an unregistered redirect URI is refused before any lookup`; `› an app without signInLinks answers like an unknown client` | black-box |
| R2 | `headless › request › a plain code challenge is refused` | black-box |
| C5 | `headless › request › the mail links to the redirect URI with code, state and iss` | black-box |
| R3, C2 | `headless › token › the link-code redeems for a portal user's app token with PKCE` | black-box |
| C2 | `headless › token › portal tokens refresh and the refresh rotates`; `› revoking the refresh token ends the access token` | black-box |
| R3 | `headless › token › a link-code works once and a second use revokes its grant` | black-box |
| C3 | `headless › token › another client or redirect URI cannot redeem the link-code` | black-box |
| C4 | `headless › token › a wrong verifier leaves the link open` | black-box |
| R3 | `headless › token › another tenant's link-code is unknown here` | black-box |
| R4 | `headless › token › a link-code is refused once the user is deactivated`; `kn_identity::it::headless::parallel_redemptions_issue_one_grant` | black-box; kn-identity |
| R4 | `headless › request › only an eligible portal user gets a link-code`; `kn_identity::it::headless::a_grant_holder_gets_no_link_code` | black-box; kn-identity |
| C12 | `kn_identity::it::headless::an_mfa_user_gets_no_link_code` | kn-identity |
| C1 | `headless › token › the hosted landing refuses a link-code`; `kn_identity::claim::tests::link_codes_carry_the_prefix_and_store_only_the_hash` | black-box; kn-identity unit |
| C1 | `kn_identity::it::headless::turning_sign_in_links_off_revokes_open_link_codes` | kn-identity |
| R6 | `headless › signup › signup off answers the same 202 and creates nobody` | black-box |
| R7, C6 | `headless › signup › signup creates a pending portal user and its link activates it verified` | black-box |
| R7 | `headless › signup › an existing portal user gets a sign-in link`; `› a staff address gets nothing` | black-box |
| R7 | `headless › signup › at the portal seat limit nobody is created` | black-box |
| C6 | `kn_core::portal_signups::it::an_expired_signup_holds_no_seat`, `::the_next_signup_anonymizes_expired_signups`, `::activation_is_idempotent_and_refuses_expired`, `::only_kn_identity_may_call` | kn-core |
| C6 | `headless › signup › the signup profile is the app's` | black-box |
| R6 | `kn_identity::it::headless::the_tenant_signup_cap_throttles` | kn-identity |
| R8, C8 | `headless › challenge › a challenge is issued in the ALTCHA format`; `› signup without a solution is refused`; `› a solved challenge passes once` | black-box |
| R8, C8 | `headless › challenge › another tenant's challenge is refused`; `kn_identity::bot_challenge::tests::rfc_vectors_and_constant_time`, `::expiry_is_inside_the_signed_salt`, `::kv_down_fails_closed` | black-box; kn-identity unit |
| R8 | `headless › challenge › the link request needs a solution unless the tenant turns it off` | black-box |
| R9, C11 | `headless › challenge › a failed challenge is an audit entry`; `headless › signup › refusals are audit entries`; `kn_identity::it::headless::no_reason_reaches_the_answer_or_a_log_line` | black-box; kn-identity |
| R10, C9 | `headless › invite › an invite lands on the landing app's initiate-login URI`; `› without a landing app the invite lands on the shell` | black-box |
| C10 | `headless › cors › a portal app's origin gets CORS on the token endpoint without credentials`; `› another origin gets none` | black-box |
| R11 | spec p2/11's pre-authentication admission cases, which cover every unauthenticated issuer route | black-box (existing) |
| C13 | the routes have no `tenant` input: `kn_identity::routes::tests::route_table` snapshot | kn-identity |

kn-identity's `docs/asvs.json`: V6.3.1 gains `request_answers_after_the_floor_whatever_the_outcome`;
V10.4.x (OAuth code and PKCE) gains the token cases; V2.4.x (anti-automation) gains the challenge
cases.

## 7. Contracts touched

kn-protocol (first, rule 9):

- `openapi/identity.yaml`: `POST I/sign-in-links`, `POST I/portal-signups`, `POST I/bot-challenges`
  and their preflights; the token endpoint's link-code (`ksl_`) under `authorization_code`;
- `schemas/internal/connected-app.v1` → `v1.1` (`signInLinks`, `selfSignup`, `signupProfileId`,
  `initiateLoginUri`); `schemas/internal/portal-signup.v1` (new);
  `openapi/internal/core.yaml`: the two `portal-signups` routes;
- kn-core's generated schema for `connected-apps` and `users` (`signupPendingUntil`), and the
  `event-types` rows `portal-signup.refused`, `portal-signup.completed`, `bot-challenge.failed`, and
  the new attributes of `sign-in.*` and `claim-link.*`;
- `modules/kn-identity/package/platform/setting-definitions.json` (the six settings), `kn-module.json`;
- `modules/kn-notify/package/records/message-templates.json` (`user.portal_signup`), its
  `kn-module.json`;
- the error codes `SIGN_IN_LINKS_NEED_CODE`, `SIGN_IN_LINKS_NEED_WEB_REDIRECT`,
  `SIGNUP_NEEDS_SIGN_IN_LINKS`, `SIGNUP_PROFILE_INVALID`, `SIGNUP_PROFILE_NEEDS_SIGNUP`,
  `INITIATE_LOGIN_URI`, `PROFILE_IN_USE` (kn-core); `INVALID_CLIENT`, `BOT_CHALLENGE_FAILED`
  (kn-identity); `PORTAL_SIGNUP_OFF`, `PORTAL_SIGNUP_EMAIL_TAKEN`, `PORTAL_SIGNUP_NOT_PENDING`
  (kn-core internal).

kn-core: the four app fields, their validator and C3a hook, the internal row; `users.signupPendingUntil`
and its trigger; the two internal routes as `PlatformWriter::PORTAL_SIGNUP`; the quota count's
exclusion. kn-identity: the three routes and their route-table snapshot, the link-code path of the
token endpoint, the purpose and the link columns (migration `0013`), the KV bucket, the challenge,
the CORS set, the landing app in `magic_link::redeem`. kn-notify: the template.

## 8. Docs to update

- kn-identity `CLAUDE.md` (the package map: `headless`, `bot_challenge`; the KV bucket) and
  `.claude/docs/` (`claim-links.md`: link-codes and `PORTAL_SIGNUP`; the token endpoint's two code
  kinds); `docs/asvs.json`; a runbook entry "a tenant's headless portal" (the app, its fields, the
  edge CORS setting, the landing app).
- kn-core `docs/config-types.md` (`connected-apps`' four fields), `CLAUDE.md`
  (`PlatformWriter::PORTAL_SIGNUP`, the signup routes, the seat count).
- kn-dev: this status line; `specs/p5/README.md` row 11; `specs/p5/08-connected-apps.md` C16 and C17
  (pointers: browser apps' CORS and the realtime socket are settled here);
  `specs/p5/10-portal-sign-in.md` redeem step 6 (pointer: the landing app) and §4;
  `specs/p2/06-quotas-tiers.md` C3 (pointer: expired signups); `acceptance/auth/README.md`; the three
  inventory rows' notes.

## 9. Review dispositions

(Filled in from the reviewer bot's findings on this spec's PR.)
