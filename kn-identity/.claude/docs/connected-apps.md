# Connected apps (kn-dev spec p5/08)

A connected app is a tenant's OAuth client, kept as a `connected-apps` record in kn-core (the
config type, spec p5/08 C1–C4). kn-identity holds what core must not: the app's client secrets (as
verifiers), its grants and tokens, and the token endpoint's `client_credentials` grant. Paths are
relative to `crates/kn-identity/src/`.

| Module | Owns | Spec |
|---|---|---|
| `connected_apps::registry` | the per-tenant app map (core's `GET /internal/connected-apps`), changed only in the `connected-apps` config handler (`wiring::connected_apps_handler`) and the startup task `connected apps`; `client()` maps an active app onto `clients::Client` (platform clients win); `reconcile` / `reconcile_after` | C9, C10 |
| `connected_apps::secret` | the secret format (`kcs_` + 43 base64url), the hint, the verifier (HMAC-SHA-256 with `KN_IDENTITY_HASH_KEY`; a migrated `{bcrypt}` row is verified on the hashing pool and rehashed at its first good check), `check` (equal work for an unknown client), `last_used_at` stamped at most hourly | C5, C8, C23 |
| `connected_apps::routes` | the JSON:API routes `I/connected-app-secrets` and `I/connected-app-grants` (session only, `MANAGE_CONNECTED_APPS` from core's principal, the app read from core at the mint); the grants list pages by cursor (`page[after]` from `links.next`, `page[size]` 1–100, newest first by `createdAt` then id; `page[number]` is `400`) | C6, C7, C20, C21 |
| `connected_apps::token` | `grant_type=client_credentials`: the check order, the machine token, one grant per issue, the live-grant cap | C11, C12 |
| `connected_apps::audit` | the `connected-app.*` audit entries, their coalescing windows (`identity.connected-apps.audit-window-seconds`) and `commit_user_issue` (a user token of an app is audited, a platform client's is not) | C22 |
| `retention` | the native job `authorization.retention` core calls on kn-identity's internal listener: `JobCalls` (core's module-call keys, refetched on `module-signing-keys`), the bounded sweep of expired grants | C24 |

Consent (kn-dev spec p5/09) is below: [Consent](#consent).

Migration `0007_connected_apps.sql` adds `identity.connected_app_secret` and
`identity.grant.grant_type` (backfilled from the existing rows).

## Client resolution

`oidc::token::authenticated_client` looks up `identity.clients` first, then, for a `kca_` id, the
registry. A public app authenticates with no secret. A confidential app authenticates with one of
its live secrets by a method it lists; an unknown app, an inactive one and a wrong secret all run
one secret check and answer `401` `invalid_client`. `authorize` resolves the same way
(`check_with`). A refresh re-checks the app: a missing or inactive app is `invalid_client` at
client authentication, and a grant whose scope is no longer a subset of the app's is revoked
(`client-changed`) and answers `invalid_grant`.

## `client_credentials`

Checks in order: client authentication, `unauthorized_client` (no `client_credentials` in the
app's grant types), the scope (absent means `api`; identity scopes and scopes outside the app's
are `invalid_scope`), the app principal (`ACTIVE`, read from core). The mint runs under the
principal's user lock: one grant (`grant_type` `client_credentials`) and one grant token per
issue, `expires_at` the token's `exp` (floored to the second). The token is the p4/02 principal
token: `auth_method` `service`, `user_type` `SERVICE`, `aud` `I/api`, the app's `client_id` and
lifetime. Past `identity.connected-apps.max-live-machine-grants` live grants the oldest are
revoked (`grant-limit`) in the same transaction.

**Grant-limit coalescing.** The first eviction of an app in an audit window is written at once;
later evictions in that window are folded into the window, and the window closer writes one
`connected-app.grants-revoked` entry with the count. So an app that fetches a token per call
writes at most two eviction entries per window.

A user token of an app (the code flow and its refreshes) carries `auth_method` `app`; userinfo
admits it (`verify_bearer_of(.., true)`), every other bearer check does not.

## Reconcile

Each `connected-apps` delivery reloads the named tenant (or every tenant on `reloaded`), then
reconciles every reloaded tenant that is routable: grants of an inactive app are revoked
(`client-inactive`), grants wider than the app's scopes (`client-changed`), grants of a deleted
app (`client-deleted`), and a deleted app's secrets go. The consents of every app that is not
active (deleted or set inactive) are deleted too, in batches of 1000, one `TenantTx` each
(`Reconciled.consents_deleted`), so a reactivated app asks every user again (spec p5/09 C12). A secret whose app core does not list is
deleted only after core's one-row read answers `404`. The startup task does the same for every
tenant, so a change made while kn-identity was down takes effect at start.

## Portal apps (kn-dev spec p5/11)

An app with `signInLinks` and `authorization_code` is a **portal app**: a tenant's own frontend
that signs portal users in with a mailed link-code (`headless`, `claim-links.md` → Link-codes).
The registry carries `signInLinks`, `selfSignup`, `signupProfileId` and `initiateLoginUri` from
core's internal row (`connected-app.v1.1`).

- **CORS.** `web::portal_cors`: on `POST I/oauth2/token`, `POST I/oauth2/revoke`, userinfo and the
  headless routes (`sign-in-links`, `portal-signups`, `bot-challenges`), an active portal app's
  redirect-URI origins get CORS, never `Access-Control-Allow-Credentials`, preflight included.
  An origin in `identity.cors.allowed-origins` keeps the platform rule.
- **Reconcile.** Besides the grants (below), turning `signInLinks` off revokes the app's open
  link-codes, and turning `selfSignup` off its open `PORTAL_SIGNUP` links (`ineligible`); grants
  already issued stay.
- **Landing app.** `identity.portal.landing-app` names an active app with `initiateLoginUri`. A
  hosted magic link or invite of a `PORTAL` user with no pending request redirects there (`303`,
  `iss` appended; `magic_link::landing_app`), and the app starts a standard code flow.

### Runbook: a tenant's headless portal

1. **The app.** Create a `connected-apps` record (session with `amr` `oidc`): `grantTypes`
   `[authorization_code]` (plus `refresh_token` if wanted), an `https` redirect URI on the
   frontend's callback page (no `code`, `state` or `iss` in its query), `signInLinks: true`. For
   self-signup add `selfSignup: true` and optionally `signupProfile` (not a service principal, no
   setup-grade permission). For invites add `initiateLoginUri` on a redirect URI's origin.
2. **The tenant's settings.** `identity.sign-in-links.ttl-seconds` (120–900),
   `identity.bot-challenge.sign-in-links`, `identity.portal-signup.*` (the TTL, the per-hour cap,
   the pending cap), `identity.portal.landing-app` for invites. Offer the `magic-link` method to
   `PORTAL` users (spec p5/10).
3. **The API's CORS** is the edge's: set `edge.cors.allowed-origin-patterns` to the frontend's
   origin (spec p1/10). kn-identity's routes need nothing: their CORS comes from the app.
4. **The frontend's rules.** On the callback page read `code`, `state` and `iss` from the
   fragment and remove it at once (`history.replaceState`); check `state` and `iss`; send
   `Referrer-Policy: no-referrer`; load no third-party script before the redemption; redeem at
   `POST I/oauth2/token` with `client_id`, `redirect_uri` and the `code_verifier`. Every headless
   request answers the same `202`: show "check your mail" whatever happened.
5. **Turning it off.** `signInLinks: false` (a PAT may) revokes open link-codes at once;
   `active: false` also revokes the app's grants.
6. **Why no mail arrived.** The answer never says. Read the audit log: `sign-in.failed` or
   `portal-signup.refused` with the reason (throttled, staff-account, inactive-user,
   method-not-offered, seat-limit, pending-limit, email-taken, unavailable), and
   `bot-challenge.failed`. `identity_portal_signup_work_dropped_total` counts signups dropped by a
   full work pool.

## Retention

Core's scheduler calls `POST /modules/kn-identity/jobs/authorization.retention` on the internal
listener with a module call signed by its module-call key (`kn_jose::call`, issuer
`{platform.public-base-url}/api/modules`, base `kn-native://kn-identity`, a 30 s window, replay
refused). The tenant must be routable and its slug the claim's. The sweep deletes grants whose
`expires_at` is before now less `identity.grant-retention.max-age-days`, oldest first, at most
`retention.max-batches` batches of `retention.batch-size` (`remaining: true` when the bound is
reached). `identity.grant-retention.dry-run` counts and deletes nothing. A live grant is never
deleted, whatever its age.

## Consent

Spec p5/09. Paths relative to `crates/kn-identity/src/`.

| Module | Owns | Spec |
|---|---|---|
| `consent` | the step (`step`: the only function that issues a code; it reads the user's row for an app with `consent: true` and asks when there is none, the request widens it, `prompt=consent` was asked, or the app is public with a non-`https` redirect URI; `prompt=none` answers `consent_required`), the consent request (`c.<sha256(id)>` in `KN_IDENTITY_PENDING`, bound to the session cookie value, no token or code), `GET I/consent` (every check again, the page) and `POST I/consent` (from the page: `Sec-Fetch-Site: same-origin`, else `Origin` the issuer's; checks, take at the revision read; approve upserts under the user lock before the code, deny stores nothing), `consented` (the token endpoint's re-check) | C3–C9 |
| `consent::api` | `GET I/app-consents` (own rows, `-updatedAt`, cursor `<µs>.<id>`), `GET`/`DELETE I/app-consents/{id}` (the withdrawal: row deleted and `Selector::UserClient` revoked with `consent-withdrawn` in one `TenantTx` under the user lock); only a user's code-flow token | C11, C12 |
| `consent::audit` | `consent.granted` (coalesced when it adds nothing), `consent.denied` (coalesced), `consent.withdrawn` (containment lane) | C13 |
| `store::sql::consent` | `identity.app_consent` (migration `0014_app_consent.sql`, also the revoke reasons `consent-withdrawn`, `consent-missing`) | C10 |

The token endpoint (`oidc::token`, code redemption) and the refresh grant (`oidc::refresh`, step
9b) re-check the consent in their transaction under the user lock for a client with `consent:
true` now: a code is `invalid_grant`, a refresh revokes its grant (`consent-missing`). The user
rule (`sweeps`) deletes a gone or anonymized user's consents.

Operations:

- **A user withdraws an app.** The shell's account page Connected apps (`core.account.apps`), or
  `DELETE I/app-consents/{id}` with the user's session token. The app's tokens of that user stop
  within about 1 s; the next authorization asks again.
- **Ask every user again.** Set the app `active: false`, then `true` (core): the reconcile deletes
  its consents and revokes its grants (`client-inactive`). Turning `requireConsent` on for an app
  that had it off makes each grant's next refresh need a consent, so users are asked.
- **Turn consent off** (a first-party app): only a signed-in admin (`CONNECTED_APP_NEEDS_SESSION`
  for a PAT, spec p5/09 C2). A portal app (`signInLinks` with the code flow) asks none whatever
  its `requireConsent` (spec p5/09 D10): its client maps to `consent: false`.

## Settings

`identity.connected-apps.secret-default-days`, `.secret-max-days`, `.max-live-machine-grants`,
`.audit-window-seconds`, `identity.grant-retention.max-age-days`, `.dry-run`. A tenant may only
narrow `secret-max-days` and `max-live-machine-grants` (`settings::SHORTEN_ONLY`). Setting them
needs `MANAGE_CONNECTED_APPS`.

## Operations

- **Rotate an app's secret.** Mint a second secret (`POST I/connected-app-secrets`; at most two
  live), move the client to it, then `DELETE` the old one. The token endpoint refuses the deleted
  secret at once; tokens already issued stay valid until they expire.
- **Revoke an app's tokens.** `DELETE I/connected-app-grants/{id}` per grant (`admin-revoke`),
  or set the app `active: false` in core (a PAT may), which revokes every grant of the app
  (`client-inactive`). The edge refuses revoked access tokens within about 1 s.
- **Rotating `KN_IDENTITY_HASH_KEY` invalidates every app secret.** The verifiers are HMACs
  under that key, and there is no second key: after a rotation every confidential app answers
  `invalid_client` until an admin mints it a new secret. Plan a rotation with each app's owner,
  or mint new secrets right after the restart. Migrated bcrypt rows are not affected until their
  first good check rehashes them.
