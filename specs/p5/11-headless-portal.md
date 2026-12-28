# P5.11 — Headless portal and self-signup (security)

> **Status:** ✅ Built (2026-11-19, [#682](https://github.com/kelta-io/kn-dev/pull/682)). Spec reviewed (Craig, 2026-11-19: "continue the plan and approve everything for
> me"; drafted 2026-11-18). Q1 and Q2 are taken as recommended under that instruction (§5). §10 records
> the build's departures.
> **Security slice**: the reviewer bot reviews this spec on its PR, and §9 answers each finding. Its
> code PRs touch security paths (all of `kn-identity/`; kn-core's `crates/core-identity-data/` for
> the signup user and its activation, `crates/core-authz/` for the session rule of the new app
> fields) and wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-notify (one mail template), kn-dev
> (`acceptance/auth/`) · **Extractor session:** p5/11 extraction, 2026-11-18 · **Implementer
> session:** p5/11 implementation, 2026-11-19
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
- **Bot challenge.** Signup and headless link requests carry a proof-of-work solution. It adds a
  cost to every request (a solve takes milliseconds at the default difficulty) and one solution
  works once; the pre-authentication admission and the per-address and per-tenant caps are what
  bound the volume.

How (README design call 4): **the frontend is a connected app** (p5/08) with the new flag
`signInLinks`. Its magic link is an **authorization code**: the mail links to one of the app's
registered redirect URIs with `#code=…&state=…&iss=…`, and the app redeems that code at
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
| `signInLinks` | boolean | `false` | `true` needs `authorization_code` in `grantTypes` (`SIGN_IN_LINKS_NEED_CODE`) and at least one `https` redirect URI or literal-loopback `http` one (`SIGN_IN_LINKS_NEED_WEB_REDIRECT`; a private-use scheme cannot be a mail link). A redirect URI whose query holds `code`, `state` or `iss` is refused (`SIGN_IN_LINKS_NEED_WEB_REDIRECT`). A mailed link matches its redirect URI exactly, port included (headless step 2). |
| `selfSignup` | boolean | `false` | `true` needs `signInLinks` (`SIGNUP_NEEDS_SIGN_IN_LINKS`). |
| `signupProfile` | string (a `profiles` name), nullable | null (the built-in `Portal User`) | Names an existing profile that is not `servicePrincipal` and holds no setup-grade permission (spec p4/01 C18's meaning): `SIGNUP_PROFILE_INVALID`. Set only with `selfSignup` (`SIGNUP_PROFILE_NEEDS_SIGNUP`). |
| `initiateLoginUri` | string (URI ≤ 2000), nullable | null | `https`, or `http` on a literal loopback IP, no fragment, no userinfo, and its origin is the origin of one of the app's `redirectUris` (`INITIATE_LOGIN_URI`). OIDC Registration's `initiate_login_uri`. |

- Both type values may set `signInLinks`: a public app is a browser or mobile frontend; a
  confidential one is a frontend with its own server. PKCE is required of both (p5/08 C9).
- All four declare `x-kn-access`, and C3a's session rule covers them: a create or update that sets
  `signInLinks` or `selfSignup` to `true`, or changes `signupProfile` or `initiateLoginUri`, needs
  `amr` `oidc` (`403` `CONNECTED_APP_NEEDS_SESSION`). Setting either flag to `false` admits a PAT,
  like `active: false` (a kill switch).
- A config apply writes the app after the profiles (`applyAfter`, spec p2/08), so one apply may create
  both. The name stays no `x-kn-ref`: the delete rule below hides the app from a caller who may not
  read it.
- A profile delete that `signupProfile` names is refused `409` `PROFILE_IN_USE` (`meta.connectedApp`
  the app's name), as for a profile users hold.
- **The internal row** (`schemas/internal/connected-app.v1`, minor version `v1.1`) gains `signInLinks`,
  `selfSignup` and `signupProfileId` (the profile's id, or the built-in `Portal User`'s when null),
  and `initiateLoginUri`. kn-identity's registry (p5/08 C9) carries them; a change reaches it through
  `ConfigChanged` like every app change (rule 3). Turning `signInLinks` off revokes the app's open
  link-codes, and turning `selfSignup` off its open `PORTAL_SIGNUP` links (`revoke_reason`
  `ineligible`), in C10's reconciliation; grants already issued stay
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

1. **Shape.** A `Content-Type` other than `application/vnd.api+json` answers `415` (so no simple
   cross-origin form post reaches the route; review finding 12). A wrong `type` answers `409`
   `TYPE_CONFLICT`. Each attribute is checked at its pointer,
   `400` `INVALID_PAYLOAD`: `email` trimmed and lower-cased as p5/10 request step 3 (empty, over 320
   characters or no `@`); `codeChallenge` exactly 43 base64url characters; `codeChallengeMethod`
   `S256` (absent means `S256`; `plain` is refused); `state` and `nonce` optional, each at most
   `identity.authorize.max-parameter-bytes` and printable ASCII; `scope` required, space-separated.
   The body is capped at `identity.authorize.max-request-bytes` (`413`).
2. **The app.** `clientId` resolves at this issuer (p5/08 C9: an active app of this tenant; a platform
   client never) and has `signInLinks`; `redirectUri` equals one of its `redirectUris` byte for byte,
   port included (p5/08 C9's any-port rule for a public app's loopback URI does not apply to a
   mailed link; review finding 11); `scope` is a subset of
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
     `identity.sign-in-links.ttl-seconds`) with the headless request stored on the link row (C3), and its
     `user.magic_link` intent committed in the same transaction (p2/17 R10). It supersedes the user's
     open credential-class link (p5/03 C6). `claim-link.created` records `purpose` `MAGIC_LINK`,
     `clientId`.
6. No refusal reason reaches the answer, a log line at `INFO` or above, or a metric label.

**The mailed link** is the headless request's `redirectUri` with a fragment (OAuth 2.0 Multiple
Response Type Encoding Practices, `response_mode=fragment`): `#code=<link-code>&state=<state>&iss=<I>`
(`state` only when the request had one; `iss` per RFC 9207). The fragment never reaches the
frontend's server, its CDN or its access logs (review finding 6). It is the `actionUrl` of
`user.magic_link` (p5/10's template, unchanged). The URL is built from the stored request, never
from a header. The token never appears in a subject.

**What the frontend must do** (the runbook's rules for a portal app, §8): read the fragment on its
callback page, remove it at once (`history.replaceState`), send `Referrer-Policy: no-referrer` on
that page, load no third-party script before the code is redeemed, and keep the PKCE verifier in
the tab's storage only. **The residual risk**, stated: anyone may post a headless request for any
address with a verifier of their own, so the mailed link of such a request is redeemable by its
requester. A link that leaks from the recipient (forwarded mail, a mail gateway that rewrites and
logs URLs) is therefore a sign-in for whoever asked for it. The link's own TTL
(`identity.sign-in-links.ttl-seconds`, default 600 s, shorter than a hosted magic link's), its one
use, the fragment, and the mail's copy ("If you did not ask to sign in, ignore this mail; someone
may have typed your address.") bound it. It is the same risk p5/10's hosted magic link has
(another browser confirms the account, p5/10 redeem step 4), and the reason a grant holder or an
MFA user never gets a link-code (C12).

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
   redeemed link-code presented again** answers `invalid_grant`; it also revokes the grant it issued
   (`Selector::Code` of its hash, reason `code-reuse`, p1/09b C13; RFC 6749 §4.1.2) **only when the
   presenter is the request's `clientId` and sends its `redirect_uri`**, so a stranger who sees a
   spent link cannot end the user's tokens with another portal client (review finding 10).
3. The stored request is checked as a KV code is (`check_code`): the client is the request's
   `clientId`; `redirect_uri` equals the request's `redirectUri`; `BASE64URL(SHA-256(code_verifier))`
   equals `codeChallenge` (RFC 7636, the verifier's format checked first). A failure answers
   `invalid_grant` **and leaves the link open**: a mail scanner, or the app's page opened on another
   device, holds no verifier and spends nothing (C4, Q1).
4. For a `PORTAL_SIGNUP` link: core's activation (Self-signup, below) runs now, before the
   transaction, with the link's `clientId` and its mint-time subject generation as preconditions.
   `200` answers the user's new subject generation (activation changes `status`, which moves the
   generation, p2/17 R13), and step 5 compares against that one instead of the mint's. `404` or
   `409` revokes the link (`ineligible`) and answers `invalid_grant`; core unreachable answers `503`
   `temporarily_unavailable` and leaves the link open (review finding 1).
5. In one `TenantTx` under the user's `UserLock`: the link is re-read and redeemed by a conditional
   update (`WHERE redeemed_at IS NULL AND revoked_at IS NULL`; zero rows answers `invalid_grant`,
   which a parallel redemption won); the user is checked: `ACTIVE`, unchanged since the mint (the
   subject generation and email, as p5/10 redeem step 3; for `PORTAL_SIGNUP`, the generation step 4
   received), still eligible, no MFA rule. A failure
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
characters, trimmed; control characters refused). Steps 1–3 decide on the request alone:

1. **Shape** as the headless request, step 1 (`415`, `TYPE_CONFLICT`, `INVALID_PAYLOAD`, `413`).
2. **The app** as step 2 (`INVALID_CLIENT`; an app without `signInLinks` answers like an unknown
   one).
3. **The challenge is always required** (no setting turns it off), **before** signup is known to be
   on: as step 3. An app without `selfSignup` therefore answers a missing or wrong solution with the
   same `400` as an app with it (R6; review finding 5).
4. **The answer** is step 4's `202`, same bytes, sent at the floor (`identity.sign-in.min-failure-ms`
   after the post arrived) **whatever the work below has done by then**: the work runs as a
   detached task with its own deadline (`identity.portal-signup.work-timeout-ms`), on a bounded
   pool (`identity.portal-signup.max-concurrent` per replica; a full pool drops the work with reason
   `unavailable`). The answer's time therefore never depends on the outcome, whichever of core's
   paths the work takes (review finding 4). A crash loses the work: the person asks again.

The work, in order; the first that holds decides:

5. The app has no `selfSignup`: reason `signup-off`, nothing else.
6. **Read-only pre-checks** (one `TenantTx`, no lock): the `PORTAL_SIGNUP` links minted for this
   address (`login`) in the last `identity.magic-link.window-seconds` number
   `identity.magic-link.max-links` or more, or the tenant's `PORTAL_SIGNUP` links of the last hour
   number `identity.portal-signup.tenant-max-per-hour` or more: reason `throttled`. These run
   **before** core is called, so a script that re-posts addresses cannot keep extending them past
   the window (review finding 2). Then the user is looked up by email:
   - a `PORTAL` user that is `ACTIVE`: the request goes on as a sign-in, step 5 of
     `POST I/sign-in-links` (same refusals, a `MAGIC_LINK` link-code mailed with `user.magic_link`),
     so a person who forgot they signed up gets a sign-in link;
   - an `INTERNAL` user: reason `staff-account`, nothing mailed;
   - any other user that is not a signup user (`INACTIVE`, `LOCKED`, an admin's
     `PENDING_ACTIVATION`): reason `inactive-user`;
   - the `magic-link` method is not offered to `PORTAL` users of the app's signup profile: reason
     `method-not-offered` (the account could never sign in).
7. Otherwise (no user, or a signup user): **core's signup route** (below) with `clientId`, the
   email, the names and `expiresAt` = now + `identity.portal-signup.ttl-seconds`, under
   `identity.core-call.timeout-ms`. No kn-identity transaction or lock is open during the call. `201`
   (created) or `200` (an existing signup user, reset to this request) answers `{userId,
   subjectGeneration}` and goes on; `409` `QUOTA_EXCEEDED` is reason `seat-limit`,
   `PORTAL_SIGNUP_PENDING_LIMIT` `pending-limit`, `PORTAL_SIGNUP_EMAIL_TAKEN` (a race with another
   create) `email-taken`, `PORTAL_SIGNUP_OFF` `signup-off`; unreachable or late is `unavailable` (a
   `WARN`).
8. **The mint** (one `TenantTx`): under the tenant-wide signup lock (`pg_advisory_xact_lock` on the
   tenant and `portal-signup`) the tenant's hourly count is taken again, and under the user's
   `UserLock` the address's window again, both authoritative now (`throttled`; a user core just
   created or extended without a link then simply expires, review finding 9). Otherwise a
   `PORTAL_SIGNUP` link-code is minted against core's `subjectGeneration` (TTL
   `identity.portal-signup.ttl-seconds`, equal to the user's `signupPendingUntil`) with the headless
   request, its `user.portal_signup` intent committed in the same transaction, superseding the user's
   open credential-class link. `claim-link.created` records it with `purpose` `PORTAL_SIGNUP` and
   `clientId`. Commit.
9. No refusal reason reaches a log line at `INFO` or above or a metric label.
   `portal-signup.refused` coalesces like `sign-in.failed` (p2/11 → Coalescing).

**The fences admit a signup user for `PORTAL_SIGNUP` only** (review finding 1). p2/17's mint
(`claim::mint`) and delivery fences (`delivery/fence.rs`, `delivery/dispatch.rs`) require an
`ACTIVE` user. For the purpose `PORTAL_SIGNUP`, and only for it, they require instead a signup
user: `PORTAL`, `PENDING_ACTIVATION`, `signupPendingUntil` set and in the future, the subject
generation unchanged since the mint. Every other purpose keeps `ACTIVE`, and a `PORTAL_SIGNUP` link
of a user who is no longer a signup user is revoked (`user-changed`) and its intent cancelled.

**Core's signup route** `POST /internal/tenants/{tenantId}/portal-signups` (kn-core,
`KN_INTERNAL_TOKEN` and a `Kn-System-Call` assertion with `sub` `kn-identity`, as p5/03's
verification write; any other caller `403`). Body `{clientId, email, firstName?, lastName?,
expiresAt}` (`schemas/internal/portal-signup.v1`). In one `TenantTx`, as
`PlatformWriter::PORTAL_SIGNUP` through the `users` pipeline (validation, history, audit, actor
`system`):

1. The app is active and has `selfSignup`, read from core's own row (kn-identity cannot choose a
   profile, as p5/07's route): else `409` `PORTAL_SIGNUP_OFF`. **The signup profile is re-checked
   here**: it exists, is not `servicePrincipal` and holds no setup-grade permission now; otherwise
   `409` `PORTAL_SIGNUP_OFF`, a `WARN` and `core_portal_signup_profile_refused_total` (review
   finding 3). `expiresAt` must be within 24 hours of now (`400`).
2. Up to 100 expired signups of the tenant are anonymized first (as the cleanup below).
3. A user with the email: a signup user is **reset to this request**: `signupPendingUntil` =
   `expiresAt`, but never later than its `createdAt` + `identity.portal-signup.max-pending-seconds`
   (an absolute bound, so no number of repeats keeps a seat held for longer); its names are this
   request's (absent ones cleared); its profile is this app's `signupProfile`. `200`. So a victim
   who signs up after an attacker pre-created their address gets this request's profile and names,
   and its link supersedes the attacker's (review finding 8). Any other user answers `409`
   `PORTAL_SIGNUP_EMAIL_TAKEN`.
4. Otherwise: the tenant's unexpired signups number `identity.portal-signup.max-pending` or more:
   `409` `PORTAL_SIGNUP_PENDING_LIMIT` (review finding 2). Then core's quota stage for
   `quota.max-portal-users` (p2/06; `409` `QUOTA_EXCEEDED`), then the create: `userType` `PORTAL`,
   status `PENDING_ACTIVATION`, the profile `signupProfile` (or the built-in `Portal User`), the
   names, `signupPendingUntil` = `expiresAt`, `emailVerifiedAt` null. The automatic invite on create
   (p2/17 R7) does not fire for it: it is not `ACTIVE`. `201`.
5. Both answers carry `{userId, subjectGeneration}` (p2/17's tuple after the write).

**The seat count** (amends spec p2/06 C3): an expired signup does not count toward
`quota.max-portal-users`, so squatted signups free their seats when their link expires, before any
cleanup runs. Unexpired signups count, and `identity.portal-signup.max-pending` (at most the portal
quota) bounds how many there can be, so admin-created portal users always keep the rest.

**Activation** `POST /internal/tenants/{tenantId}/portal-signups/{userId}/activation` (the same
caller rule), body `{email, clientId, subjectGeneration}`, in one `TenantTx` as
`PlatformWriter::PORTAL_SIGNUP`: the app `clientId` is active with `selfSignup` (signup turned off
under abuse stops open links from activating: `409` `PORTAL_SIGNUP_OFF`); the user is a signup user
with that email whose subject generation equals `subjectGeneration` → `status` `ACTIVE`,
`emailVerifiedAt` now, `signupPendingUntil` null, one write with history and the record-change
event; `200` with the new `subjectGeneration`. Already activated by this route (`ACTIVE`, the same
email, `emailVerifiedAt` set, `signupPendingUntil` null, and the last write the activation, so its
generation is the one that write produced): `200` with that generation, nothing written (a retry
after a crash between activation and redemption). Missing or anonymized: `404`. Anything else
(another email, another generation, expired, another status): `409` `PORTAL_SIGNUP_NOT_PENDING`.
`portal-signup.completed` (actor `system`, target the user, `clientId`) is recorded on the first
`200`.

**Cleanup** (review finding 2). p5/10's hourly `sign-in link cleanup`, which already visits every
tenant, calls core's `POST /internal/tenants/{tenantId}/portal-signups/expired` (the same caller
rule) once per tenant. Core anonymizes up to `identity.portal-signup.cleanup-batch` of the tenant's
expired signups, oldest first: status `ANONYMIZED`, the email and names cleared (the anonymization
feature's write, as `PlatformWriter::PORTAL_SIGNUP`). It answers `{anonymized, more}`, and the task
repeats while `more`, within its run. An unverified address therefore lingers at most about an hour
past its link, whether or not signup is still used.

**Turning `selfSignup` off** revokes the app's open `PORTAL_SIGNUP` links in C10's reconciliation
(`ineligible`), and activation refuses them as well (above). Their users expire and are cleaned up.

**`users.signupPendingUntil`** (`DATETIME`, nullable, `systemMaintained`, spec p1/06 C15: an API value
answers `400` `systemMaintained`; readable wherever the user is). Only the routes above write it.
An admin who activates a signup user through `PATCH /api/users` (status `ACTIVE`) clears it in the
same write (a trigger, as `emailVerifiedAt`'s): the user is then an ordinary portal user.

**A profile named as a signup profile stays harmless** (review finding 3): a write that would give a
profile named by an active `selfSignup` app's `signupProfile` a setup-grade permission answers `409`
`PROFILE_USED_BY_SIGNUP` (`meta.connectedApp` the app's name). The admin first points the app at
another profile or turns signup off.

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
its `OPTIONS` preflight (`preflight.rs`). **Credentials are decided per origin, not per path**
(review finding 12): a portal app's origin never gets `Access-Control-Allow-Credentials`, on the
token and revocation endpoints too, since a portal app keeps its refresh token in the body (p5/08
C9: `refreshTokenCookie` `false`); an origin listed in `identity.cors.allowed-origins` keeps today's
answer (credentials on the token and revocation endpoints), also when it is a portal app's origin as
well. The token endpoint's cookie client rule (`origin_allowed`) is unchanged: a portal origin is
not a cookie origin. The set is rebuilt in the registry's `ConfigChanged` handler (rule 3).

The tenant API's own CORS stays the edge's `edge.cors.allowed-origin-patterns`, a tenant setting the
tenant sets for its frontend's origin (spec p1/10 → CORS): the edge holds no app registry (D6).

### Mail

`user.portal_signup` (`actionUrl`, `expiresAt`, `tenant.brand`; **no names**: the names are the
requester's text, and a signup mail must not carry it to an inbox the requester chose, review
finding 7) is packaged in
kn-notify's package with the other identity templates (p5/02 D5), `transactional: true`. Subject
"Confirm your email for {{ tenant.name }}"; the button "Confirm and sign in"; "If you did not sign
up, ignore this mail; someone may have typed your address. No account is created until you
confirm." It holds no other variable. A signup for an existing portal user mails `user.magic_link`
with that user's stored name (p5/10), never the request's. The delivery purpose `PORTAL_SIGNUP`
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
| `identity.portal-signup.max-pending` | P T (a tenant value may only lower the platform's; core also caps it at the portal quota) | integer 1–100000 | 200 |
| `identity.portal-signup.max-pending-seconds` | P | integer 900–604800 | 86400 |
| `identity.portal-signup.cleanup-batch` | P | integer 10–10000 | 500 |
| `identity.portal-signup.work-timeout-ms` | P | integer 1000–30000 | 10000 |
| `identity.portal-signup.max-concurrent` | P | integer 1–1000 | 32 |
| `identity.sign-in-links.ttl-seconds` | P T | integer 120–900 | 600 |
| `identity.bot-challenge.max-number` | P T | integer 10000–10000000 | 100000 |
| `identity.bot-challenge.ttl-seconds` | P | integer 60–3600 | 600 |
| `identity.bot-challenge.sign-in-links` | P T | boolean | true |
| `identity.portal.landing-app` | T | string (a `connected-apps` name) or null | null |

Each is a guard setting (spec p2/31 R49): no PAT, machine token or app user token changes it.
Core reads `identity.portal-signup.max-pending` and `.max-pending-seconds` through the settings
service like any setting.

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
| C5 | **The link is `#code=&state=&iss=` on the redirect URI**, an authorization response in fragment mode (OAuth 2.0 Multiple Response Type Encoding Practices; RFC 9207's `iss`), not `?token=`. | yes | The code never reaches the frontend's server, CDN or access logs; `iss` lets the app check the issuer (review finding 6). |
| C6 | **Signup creates the user `PENDING_ACTIVATION` and activates it at redemption**, verified (`emailVerifiedAt`, p5/03); an expired signup holds no seat and is anonymized within the hour; unexpired signups are capped per tenant and per user lifetime. Today signup creates an `ACTIVE` user at once and mails it an invite. | yes | Email-verified signup (README row 11): an account that never proved its address cannot sign in, and a script with spoofed addresses cannot fill the tenant's seats for longer than one link TTL. |
| C7 | **The signup profile is the app's `signupProfile`** (default `Portal User`), which may hold no setup-grade permission. Today the profile is fixed. | yes | Rule 1: two portals of one tenant may give different profiles. A public door must never hand out an admin profile. |
| C8 | **The challenge key is derived from `KN_IDENTITY_HASH_KEY`**, the replay set is NATS KV, the challenge is bound to the tenant, and signup always requires it. Today the key is a separate property, the challenge is opt-in per deployment (off by default), and a challenge of one tenant works at another. | yes | No new secret (rule 6), one replay arbiter for every replica (R8), and signup is never unprotected by accident. |
| C9 | **Invites land through OIDC third-party initiated login** (`initiateLoginUri`, `identity.portal.landing-app`). Today the invite token itself lands on `inviteRedirectUri` as `?token=`. | yes | An invite has no PKCE verifier, so it cannot be a link-code; the app starts a standard code flow that the redemption's session answers. |
| C10 | **CORS for portal apps' origins** on kn-identity's public routes, without credentials. | yes | p5/08 C16 left browser public apps to this slice. |
| C11 | **Audit as structured entries** (p2/11): `sign-in.failed` gains `mfa-required` and `clientId`; `claim-link.*` gain `clientId`; new `portal-signup.refused` (`signup-off`, `staff-account`, `inactive-user`, `method-not-offered`, `seat-limit`, `pending-limit`, `email-taken`, `throttled`, `unavailable`), `portal-signup.completed` and `bot-challenge.failed` (`missing`, `invalid`, `expired`, `replayed`). The address is only `actor.login`. Today these are `security.audit` log lines. | yes (audit API) | README → Definition of done. |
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
  the expiry frees its seat at once, the pending cap and the lifetime bound keep repeats from
  holding seats, and the hourly cleanup removes the unverified address.
- **D4. Invites are not link-codes** (C9): nobody holds a verifier for them; OIDC's third-party
  initiated login is the standard way back into the app.
- **D5. The code is in the fragment** (C5). A logged code is not useless when the attacker started
  the request with a verifier of their own (§1 → The residual risk), so the code must not reach
  server or CDN logs. The cost is a callback that reads the fragment, which every browser frontend
  can.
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
| C5 | `headless › request › the mail links to the redirect URI with code, state and iss in the fragment` | black-box |
| C1 (finding 11) | `headless › request › another port of the registered loopback URI is refused` | black-box |
| finding 12 | `headless › request › a form-encoded post is refused`; `kn_identity::preflight::tests::portal_origins_never_get_credentials` | black-box; kn-identity unit |
| R3, C2 | `headless › token › the link-code redeems for a portal user's app token with PKCE` | black-box |
| C2 | `headless › token › portal tokens refresh and the refresh rotates`; `› revoking the refresh token ends the access token` | black-box |
| R3 | `headless › token › a link-code works once and a second use revokes its grant` | black-box |
| C3 | `headless › token › another client or redirect URI cannot redeem the link-code` | black-box |
| C4 | `headless › token › a wrong verifier leaves the link open` | black-box |
| R3 | `headless › token › another tenant's link-code is unknown here` (tenant B's own portal app redeems tenant A's link-code at B's issuer) | black-box |
| finding 10 | `kn_identity::it::headless::reuse_by_another_client_revokes_nothing` | kn-identity |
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
| C6, C7, findings 3, 8 | `headless › signup › a repeat signup takes the new request's names`; `kn_core::portal_signups::it::a_repeat_signup_takes_the_new_apps_profile_and_names`, `::the_signup_profile_is_rechecked_at_create`; `kn_core::authz_it::profiles::a_setup_grade_grant_on_a_signup_profile_is_refused` | black-box; kn-core |
| finding 1 | `kn_identity::it::headless::signup_mint_dispatch_and_redeem_end_to_end` (the fences admit only a signup user, activation's generation is the one compared) | kn-identity |
| finding 2 | `kn_core::portal_signups::it::repeats_never_extend_past_the_lifetime_bound`, `::the_pending_limit_refuses`; `kn_identity::it::headless::the_address_window_runs_before_core`, `::the_cleanup_anonymizes_expired_signups` | kn-core; kn-identity |
| finding 4 | `kn_identity::it::headless::signup_answers_at_the_floor_whatever_core_does` (created, extended, staff, seat limit and core down fall in one interval) | kn-identity |
| finding 5 | `headless › signup › a missing solution is refused whether or not signup is on` | black-box |
| finding 7 | `headless › signup › the signup mail carries no name` | black-box |
| finding 8 | `kn_identity::it::headless::turning_signup_off_stops_open_signup_links` | kn-identity |
| R6, finding 9 | `kn_identity::it::headless::the_tenant_signup_cap_throttles` (parallel signups mint at most the cap) | kn-identity |
| R8, C8 | `headless › challenge › a challenge is issued in the ALTCHA format`; `› a solved challenge passes once` | black-box |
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
  `openapi/internal/core.yaml`: the three `portal-signups` routes;
- kn-core's generated schema for `connected-apps` and `users` (`signupPendingUntil`), and the
  `event-types` rows `portal-signup.refused`, `portal-signup.completed`, `bot-challenge.failed`, and
  the new attributes of `sign-in.*` and `claim-link.*`;
- `modules/kn-identity/package/platform/setting-definitions.json` (the six settings), `kn-module.json`;
- `modules/kn-notify/package/records/message-templates.json` (`user.portal_signup`), its
  `kn-module.json`;
- the error codes `SIGN_IN_LINKS_NEED_CODE`, `SIGN_IN_LINKS_NEED_WEB_REDIRECT`,
  `SIGNUP_NEEDS_SIGN_IN_LINKS`, `SIGNUP_PROFILE_INVALID`, `SIGNUP_PROFILE_NEEDS_SIGNUP`,
  `INITIATE_LOGIN_URI`, `PROFILE_IN_USE` (kn-core); `INVALID_CLIENT`, `BOT_CHALLENGE_FAILED`
  (kn-identity); `PORTAL_SIGNUP_OFF`, `PORTAL_SIGNUP_EMAIL_TAKEN`, `PORTAL_SIGNUP_NOT_PENDING`,
  `PORTAL_SIGNUP_PENDING_LIMIT` (kn-core internal); `PROFILE_USED_BY_SIGNUP` (kn-core);
  `openapi/internal/core.yaml` also gains `POST /internal/tenants/{tenantId}/portal-signups/expired`.

kn-core: the four app fields, their validator and C3a hook, the internal row; `users.signupPendingUntil`
and its trigger; the profile guard; the three internal routes as `PlatformWriter::PORTAL_SIGNUP`; the quota count's
exclusion. kn-identity: the three routes and their route-table snapshot, the link-code path of the
token endpoint, the purpose and the link columns (migration `0013`), the KV bucket, the challenge,
the CORS set, the landing app in `magic_link::redeem`, the `PORTAL_SIGNUP` exception of the mint and
delivery fences, the detached signup work, the cleanup's call. kn-notify: the template.

## 8. Docs to update

- kn-identity `CLAUDE.md` (the package map: `headless`, `bot_challenge`; the KV bucket) and
  `.claude/docs/` (`claim-links.md`: link-codes and `PORTAL_SIGNUP`; the token endpoint's two code
  kinds); `docs/asvs.json`; a runbook entry "a tenant's headless portal" (the app, its fields, the
  edge CORS setting, the landing app, and the frontend's rules: read and drop the fragment,
`Referrer-Policy: no-referrer`, no third-party script before the redemption).
- kn-core `docs/config-types.md` (`connected-apps`' four fields), `CLAUDE.md`
  (`PlatformWriter::PORTAL_SIGNUP`, the signup routes, the seat count).
- kn-dev: this status line; `specs/p5/README.md` row 11; `specs/p5/08-connected-apps.md` C16 and C17
  (pointers: browser apps' CORS and the realtime socket are settled here);
  `specs/p5/10-portal-sign-in.md` redeem step 6 (pointer: the landing app) and §4;
  `specs/p2/06-quotas-tiers.md` C3 (pointer: expired signups); `acceptance/auth/README.md`; the three
  inventory rows' notes.

## 9. Review dispositions

An independent reviewer read the spec and its cases on PR #676 (2026-11-19). Its findings are on the
PR as a comment. Each finding and what changed:

| Finding | Disposition |
|---|---|
| 1. Blocker: the landed fences stop a `PENDING_ACTIVATION` signup user at the mint and at dispatch, and activation bumps the subject generation before the redemption compares it | Accepted. Self-signup → The fences: `PORTAL_SIGNUP` is the one purpose `claim::mint` and dispatch admit for a signup user with an unexpired `signupPendingUntil`. Activation takes the link's mint-time `subjectGeneration` as a precondition and answers the new one; token step 5 compares against that. Test `signup_mint_dispatch_and_redeem_end_to_end`. |
| 2. Re-posted addresses keep signup seats held forever | Accepted. Signup step 6 checks the address window and the tenant cap **before** core is called; core never extends a signup past `createdAt` + `identity.portal-signup.max-pending-seconds`; `identity.portal-signup.max-pending` caps the tenant's unexpired signups (`PORTAL_SIGNUP_PENDING_LIMIT`); the hourly cleanup (`POST …/portal-signups/expired`) anonymizes expired signups whether or not signup is on. Tests in §6. |
| 3. A later grant can make the signup profile setup-grade | Accepted. Core's signup route re-checks the profile in its create transaction (`409` `PORTAL_SIGNUP_OFF`), and a grant write that would give a profile named by a `selfSignup` app a setup-grade permission is refused (`PROFILE_USED_BY_SIGNUP`). |
| 4. The signup's extra work overruns the floor and reveals which path ran | Accepted, first option. Signup step 4: the `202` goes out at the floor and the work runs in a detached task with its own deadline (`identity.portal-signup.work-timeout-ms`, at most `identity.portal-signup.max-concurrent` at once; over that, reason `unavailable`). Test `signup_answers_at_the_floor_whatever_core_does`. |
| 5. A missing challenge tells whether signup is on | Accepted. Signup step 3: the challenge is always checked, before signup is known to be on. Case `a missing solution is refused whether or not signup is on`. |
| 6. A leaked link with the attacker's own verifier is a takeover | Accepted. The link carries `code`, `state` and `iss` in the fragment (C5, D5), so it reaches no server or CDN log or `Referer`. Headless links have their own TTL `identity.sign-in-links.ttl-seconds` (600, 120–900). The runbook's frontend rules require reading and removing the fragment at once, `Referrer-Policy: no-referrer` and no third-party script before redemption. The mail says to ignore it when the reader did not ask. The residual risk (a leak from the reader's own mailbox or browser) is stated under The mailed link; D5 no longer claims PKCE alone protects a logged code. |
| 7. Attacker-written names in tenant-branded mail | Accepted. `user.portal_signup` carries no names. Case `the signup mail carries no name`. |
| 8. A repeat signup keeps the first request's profile and names; activation ignores `selfSignup` turned off | Accepted. A repeat signup resets the names and the profile from the new request's app (bounded by finding 2's lifetime). Activation requires the app to still have `selfSignup`. Turning `selfSignup` off revokes the app's open `PORTAL_SIGNUP` links in C10's reconciliation. |
| 9. Where the signup lock is held | Accepted, another fix. Signup steps 6–8 name the boundaries: read-only pre-checks with no lock, the core call with no transaction open, then the mint under the tenant signup lock and the `UserLock`, which re-take both counts authoritatively. A user core created for a refused mint holds no link and expires; `max-pending` bounds how many can exist. No slot row is reserved, so no release path can leak. Test `the_tenant_signup_cap_throttles` runs parallel signups. |
| 10. Reuse revokes the grant before checking who presents the code | Accepted. Token step 2: reuse revokes only when the presenter is the request's client with its `redirect_uri` (RFC 9700 allows it with PKCE). Test `reuse_by_another_client_revokes_nothing`. |
| 11. Loopback any-port and colliding query names | Accepted. A portal app's redirect URIs match exactly, port included; a registered URI whose query holds `code`, `state` or `iss` is refused (`SIGN_IN_LINKS_NEED_WEB_REDIRECT`). Case `another port of the registered loopback URI is refused`. |
| 12. CORS credentials are per path; no `415` | Accepted. CORS decides credentials per origin: a portal origin never gets `Access-Control-Allow-Credentials`; an origin in both sets keeps the platform rule. The new POST routes answer `415` to any `Content-Type` other than `application/vnd.api+json`. Case `a form-encoded post is refused`. |
| 13. Two cases always fail through `portalApp` | Accepted. The non-portal apps are made with `createApp`. |
| 14. `toEqual` compares `meta.requestId` | Accepted. The cases compare `errors` only. |
| 15. The cross-tenant case stops at client authentication | Accepted. Tenant B's own portal app redeems tenant A's link-code at B's issuer (`invalid_grant`), and A then redeems it. |
| 16. A listed case does not exist; findings 2, 3, 7 and 8 untested | Accepted. §6 names only cases in the file, and adds a black-box case or kn-core/kn-identity test for each. |
| 17. `appKnown` mints signups on every poll; "no mail" checks lean on a wait | Accepted. `appKnown` probes with `POST I/sign-in-links` only. The no-mail cases also assert the audit reason. |
| 18. The status date is in the future; "at scale" overstates the challenge | The date stands: the review ran on 2026-11-19 (UTC), the day of Craig's quote. Scope now says the challenge only adds cost to each request, and admission and the caps do the limiting. |

## 10. Build notes

What the build settled that the spec left open, and where it departs:

- **Modules.** kn-identity `headless` (the shared steps 1–3, the request, the shared mint, the
  link-code SQL in `headless::store`, core's signup routes behind the `SignupCore` seam in
  `headless::core`), `headless::signup`, `headless::token` (the token step, entered from
  `oidc::token` for any code with the `ksl_` prefix after client authentication), and
  `bot_challenge`. `Identity` gains `signups` (`HttpSignups` over a second system-call client of
  core's internal base; tests run a stand-in) and `signup_work`, the per-replica in-flight count
  that bounds the detached signup work.
- **The internal app row carries the signup profile's name** (`signupProfile`, next to its id),
  so the offer check of Self-signup step 6 (`magic-link` offered to `PORTAL` users of that
  profile) needs no profile read.
- **Activation answers `activated`** (`true` when this call wrote the activation, `false` on the
  idempotent retry). kn-identity records `portal-signup.completed` on `true` only, in its own audit
  queue, so a retry after a crash records it once. Core does not record it.
- **An admin's `PENDING_ACTIVATION` portal user** is not told apart from a signup user before the
  call: Self-signup step 6 sends every `PENDING_ACTIVATION` portal address to core, which refuses a
  non-signup user `PORTAL_SIGNUP_EMAIL_TAKEN`, so the refusal reason is `email-taken`, not
  `inactive-user`. The answer is the same `202` either way.
- **`PORTAL_SIGNUP` links are not revoked by the principal-event rule or the gap sweep**
  (`store::sql::revoke_open_links`, `users_with_open_links`). A signup user is
  `PENDING_ACTIVATION`, and activation itself emits a principal event before the redemption reads
  the link, so those rules would revoke every signup link they saw. Core's activation (signup user,
  email, generation) and the dispatch fence validate a `PORTAL_SIGNUP` link instead, and the
  redemption checks the user again under the lock.
- **The dispatch fence** admitted `PASSWORD_RESET`, `EMAIL_VERIFICATION`, `MAGIC_LINK` and
  `PORTAL_INVITE` only for an active own-password user, so it cancelled a portal user's mail. It
  now admits each purpose as `fence::Current::admits` does at mint (The fences).
- **Link-code mint and redeem audit names the app**: `claim-link.created` and `.redeemed` carry
  `clientId`; `sign-in.succeeded` has `method` `magic-link`, `clientId` and `headless: true`.
  `sign-in.failed` of a headless request targets the portal app.
- **The KV bucket `KN_IDENTITY_CHALLENGES`** (the replay set, keys `bc.<challenge>`, max age one
  hour, above `identity.bot-challenge.ttl-seconds`'s ceiling) is sized by a new platform setting,
  `identity.stream.kn-identity-challenges.max-bytes` (64 MiB), as the other buckets are.
- **The challenge's HMAC message** is the tenant id in its hyphenated form, then the challenge.
- **A meta-only JSON:API document.** The headless `202` has no primary data, so
  `schemas/jsonapi/document.schema.json` gains `metaDocument` (JSON:API 1.1 allows a top-level
  `meta` without `data`), and the JSON:API lint accepts it for a `202` only. The routes take no
  credential, so the lint's `x-kn-caller` gains `public`; the contract is
  `openapi/identity/headless.yaml`.
- **The token step's MFA rule**: a user whose MFA rule asks for a factor gets no grant
  (`invalid_grant`) and the link stays open for a hosted sign-in; the request route already refuses
  such a user (`mfa-required`).
- **The signup mint compares core's generation** with the locked target's: a mismatch (another
  request reset the user meanwhile) mints nothing, reason `unavailable`.
- **The cleanup** calls core's expired route at most 20 times per tenant per run (the sign-in link
  cleanup's batch bound), each a routable tenant.
- **Core's half** (kn-core `internal::portal_signups`, `openapi/internal/portal-signups.yaml`):
  migration `0105_portal_signup` adds `platform_user.signup_pending_until`; a trigger clears it
  when an admin sets the user `ACTIVE`, so an admin-activated signup is an ordinary portal user. An
  anonymized signup has no email: the `platform_user_service_email` check now admits a null email
  on an `ANONYMIZED` non-`SERVICE` user.
- **The seat count is quota metadata**: `quota.max-portal-users` names
  `expires: signupPendingUntil`, so the generic quota stage (8b) leaves an expired signup out; no
  special case in the quota code.
- **A profile rename is not guarded**: `PROFILE_USED_BY_SIGNUP` and `PROFILE_IN_USE` guard a
  setup-grade grant and a delete; after a rename the app's signup answers `PORTAL_SIGNUP_OFF`
  (reason `signup-off`) until its `signupProfile` is fixed, which fails closed.
- **Activation keeps no history**: `users` has none, so a replayed activation is recognised by
  `emailVerifiedAt` equal to `statusChangedAt` (both the transaction's `now()`), and answers
  `activated: false`.
- **Where things live**: core's signup routes are `openapi/internal/portal-signups.yaml` (there is
  no `core.yaml`), and their tests are kn-core `authz_it::portal_signups`, not
  `kn_core::portal_signups::it`. The signup answer carries no `signupPendingUntil`: kn-identity
  reads it through the target projection.
