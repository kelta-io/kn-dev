# P5.09 — Consent for third-party apps (security)

> **Status:** ✅ Built ([#680](https://github.com/kelta-io/kn-dev/pull/680); implementer session p5/09, 2026-11-19; spec reviewed by Craig,
> 2026-11-19: "continue the plan and approve everything for me", drafted 2026-11-18). Q1 and Q2
> are taken as recommended under that instruction (§5). Departures from this spec are in §10.
> **Security slice**: the reviewer bot reviewed this spec on its PR, and §9 answers each finding.
> Its code PR touches security paths and waits for Craig's review (CLAUDE.md rule 10): all of
> `kn-identity/` (the consent step, the consent routes, the token endpoint's consent check, the
> table); kn-core `crates/core-identity-data/` (the `requireConsent` field and its session rule,
> C2) and `crates/core-authz/` if the session hook moves; kn-shell `src/auth/issuerClient.ts`
> only if the account page needs a change to it (it should not). The PR body names the security
> paths it touches.
> **Repos:** kn-protocol, kn-core, kn-identity, kn-shell (one account page), kn-dev
> (`acceptance/auth/`) · **Extractor session:** p5/09 extraction, 2026-11-18 · **Implementer
> session:** p5/09 implementation, 2026-11-19
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02).
> **Amended by p8/07** ([kn-dev spec p8/07](../p8/07-mcp-oauth-discovery.md)): C1, C3, C4, C5–C8, C10, C11:
> - A URL client (its `client_id` is the `https` URL of its client ID metadata document) always consents, and a loopback one every time.
> - The consent row gains `resources` and `client_name`, and its `client_id` may be that URL.
> - The page shows the publisher's host and the resource.
> - `I/app-consents` 1.1.0 lists URL clients, with `clientName` and `resources`.
> - The revoke reasons gain `client-not-allowed` and `resource-gone` (C12, C13).
> - `consent.granted` (C13) gains `resource`. `added` stays scopes only, and an approval that adds a resource is never coalesced (p8/07 C15).

Reference prefixes: A = `kelta-auth/src/main/java/io/kelta/auth`, AT =
`kelta-auth/src/main/resources/templates`, M = `kelta-worker/src/main/resources/db/migration`.
Kelta Next prefixes: KI = `kn-identity/crates/kn-identity/src`, KIT =
`kn-identity/crates/kn-identity/templates`, I = a tenant issuer (`<issuer base>/<slug>`). Terms of
other slices are used as defined there: app, app grant, user token (spec p5/08); grant, the revoke
procedure, user lock, marker (spec p1/09b); pending request, code, session (spec p1/09a). This
spec extends [spec p5/08](08-connected-apps.md) (connected apps) and
[spec p5/02](02-sign-in-methods.md) (the sign-in pages) and changes nothing they do not name.

## 1. Scope

Inventory row: `identity.consent`.

A tenant registers a connected app that its users sign in to with the code flow (spec p5/08 C16).
Until this slice every such app gets a user's code without asking the user. That is safe only for
the tenant's own apps. This slice lets an app built by somebody else act for a user only after the
user agreed:

- **The consent screen.** In the code flow, after sign-in and before a code, an app that requires
  consent shows the user a page: the app, the tenant, who is signed in, the scopes asked for, and
  where the browser goes back to. The user approves or denies.
- **Stored consent.** An approval is stored per tenant, user and app, with its scopes. A later
  request within those scopes asks nothing. A request for a scope not yet approved asks again.
- **The user's list.** A user lists the apps they approved and withdraws one. A withdrawal ends
  that app's tokens for the user at once, and the next sign-in to the app asks again.
- **The admin's switch.** `requireConsent` on the app, on by default. The tenant turns it off for
  its own first-party apps.

It moves no earlier gate suite. Its black-box cases are `acceptance/auth/tests/consent.spec.ts`
(`forSlice('p5/09')`, 27 cases), which the Phase 5 gate runs (slice 23).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | In the code flow, an app that requires consent shows a consent page after sign-in and before a code is issued. The page names the app and the signed-in user, and lists the requested scopes with a description of each. | `A/config/AuthorizationServerConfig.java:106-108`; `A/controller/ConsentController.java:54-104`; `AT/consent.html` |
| R2 | The user approves (a code is issued) or denies (no code; the app gets an error at its redirect URI). | `AT/consent.html` (`consent_action` `approve`/`deny`); Spring Authorization Server's `access_denied` |
| R3 | Consent is stored per app and user, with the approved scopes. A later request whose scopes were all approved asks nothing. | `M/../migration-archive/V101__add_kelta_auth_tables.sql:83-89` (`oauth2_authorization_consent`, PK client and principal); `AuthorizationServerConfig.java:362-366` |
| R4 | A request with a scope not yet approved asks again. The page shows the new scopes apart from the ones approved before. | `ConsentController.java:63-90` |
| R5 | Platform clients (the SPA, the CLI, internal clients) never ask. | `A/config/ConnectedAppRegistrar.java:97`, `:165`, `:213`; `A/config/InternalClientRegistrar.java:106` |
| R6 | Each app has a consent flag, on by default. | `M/V1__baseline.sql:427`; `A/service/ConnectedAppRegisteredClientRepository.java:161`, `:216` |
| R7 | A consent page for an unknown client shows an error, never a form. | `ConsentController.java:59-62`; `ConsentControllerTest.java:118-130` |

## 3. Deliberate changes

### The app's setting

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`connected-apps` gains `requireConsent`** (boolean, default `true`, `x-kn-access`), in kn-protocol `schemas/config/types/connected-apps.v1.schema.json` and kn-core `metadata/system/collections/connected-apps.json` (column `require_consent boolean NOT NULL DEFAULT true`; the migration sets every existing row to `true`). It matters only for an app with `authorization_code`; the validator does not refuse it on a machine app. Core's internal row `schemas/internal/connected-app.v1` gains `requireConsent` (required), and kn-identity's registry maps it onto the client (`consent: bool`, spec p5/08 C9). Every `identity.clients` entry has `consent: false`; the `identity.clients` validator has no field for it. | yes | R5, R6. The safe default: a tenant that registers an app built by somebody else gets consent without knowing to ask for it. Its own apps turn it off |
| C2 | **Turning consent off widens the app.** An update that sets `requireConsent: false`, and a create with it `false`, joins spec p5/08 C3a's list: it needs `amr` `oidc`, else `403` `CONNECTED_APP_NEEDS_SESSION`, on the resource routes and in a config apply alike. Setting it `true` narrows the app, so a PAT may. | yes | Without consent, the app gets every user's code silently: the same exposure as a new redirect URI, which C3a already guards |

### The consent step

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **When the step runs.** The consent step is the only function that issues a code: it alone writes `Bucket::Codes`, and `oidc::authorize::issue_code` becomes private to it. Every path that ends in a code calls it: the authorize endpoint's session branch and every sign-in completion (password, federation, magic link, the forced change, spec p5/05's MFA step), and any code path a later slice adds (slice 11's headless portal). Its inputs: the tenant, the resolved client, the checked `Grant`, `prompt.none`, `prompt.consent`, `max_age`, the session, its key and the session cookie value. `Prompt` gains `consent`, and `Pending` gains `prompt_consent` (`serde(default)`), so `prompt=consent` survives sign-in as `prompt_login` does. For a client with `consent: true`, the step reads the user's consent row for (tenant, user, client id) and asks when: there is no row; the requested scope holds a scope the row lacks; the request had `prompt=consent`; or the client cannot prove who it is: a `public` app whose redirect URI is not `https` (loopback `http` or a private-use scheme; RFC 8252 §8.6, RFC 6749 §10.2). For such an app a stored consent never skips the page; its scopes show as approved before, one click. Otherwise the step issues the code as today. It runs after the user check and every sign-in step, so it is the last page before the code. A client with `consent: false` never asks, and `prompt=consent` is ignored for it, as today (KI `oidc/authorize.rs:231`). | yes | R1, R3, R4, R5. One place, so no sign-in method can skip it. Any local process can send a native app's `client_id` with its own PKCE verifier and a loopback port, so for that app only the user's click proves the request is wanted |
| C4 | **`prompt=none`** with a step that would ask answers the redirect URI with `error=consent_required` (OIDC Core §3.1.2.6), `state` and `iss`, and shows no page. | yes | A silent request can never show a page |
| C5 | **The consent request.** The step stores a consent request in the `KN_IDENTITY_PENDING` bucket under `c.<sha256(id)>`, `id` a random token (spec p1/09a's `random_token`), with the TTL `identity.authorize.pending-ttl-seconds`. It holds: the tenant, the user, the session key and its `public_sid`, `auth_time` and `max_age`, the browser binding, the checked `Grant` (client, redirect URI, scope, state, nonce, PKCE challenge, `acr`), the scopes already approved, and `expires_at`. The binding is `session::binding` of the **session cookie value** `{user}.{id}`: the one the request presented, or, at a sign-in completion, the one set on that same `303` (KI `oidc/signin.rs:803-807`). It is never the pre-sign-in pending cookie. The request holds no token and no code. The step answers `303` to `I/consent?request=<id>`. The id is in a query string: the edge records no query (kn-edge `crates/kn-edge-core/src/audit.rs:145`), kn-identity's request logs record the path only, and the id alone is useless without the bound session (C6). | yes | The decision is a second request; the grant must reach it unchanged and only in this browser and session |
| C6 | **`GET I/consent?request=<id>`** reads the request without taking it. It answers the page only when every check holds: the request exists and is unexpired; it is for this tenant; this browser's session cookie has the request's binding, and the session it names has the request's session key and `public_sid` (another session of the same user, or another user's, fails); the session still reads (spec p1/09b's idle and absolute limits); `max_age`, if set, still holds for the session's `auth_time`; the client still resolves (spec p5/08 C9) with `consent: true`, every requested scope is still in its `scopes`, and `clients::redirect_allowed(client, slug, grant.redirect_uri)` still holds. Anything else answers spec p1/09a's "Sign-in error" page, `400`, with no form (R7). | yes | R7. A link to the page that leaks (history, a screenshot) is useless in another browser or session. A redirect URI an admin removed meanwhile never gets the code |
| C7 | **The page** (`KIT/consent.html`, spec p5/02's tenant theme and copy, autoescaped, the page security headers of KI `pages.rs`: `frame-ancestors 'none'`, `no-store`, `no-referrer`, `nosniff`; the CSP's `form-action` is `FormAction::SelfAnd(<origin of the redirect URI>)`, as the sign-in page's is, since the decision's `303` goes there and Chromium applies `form-action` to a form's redirects). It shows: the app's `displayName` (else `name`) and `description`; the tenant's display name; "Signed in as" with the user's email; where the browser goes back to: for `https`, the scheme and the ASCII (punycode) host; for loopback `http`, "an app on this device"; for a private-use scheme, "an app on this device" and the scheme; and one `<li data-scope="<scope>" data-new="true|false">` per requested scope, its text the `ui-messages` entry `module.kn-identity.consent.scope.<scope>` (seeded for `openid`, `profile`, `email` and `api`), new scopes first and marked as new. A form `method="post"` to `I/consent` carries the hidden `request` and two buttons `name="decision"`, `value="approve"` and `value="deny"`. Every text is a `ui-messages` key under `module.kn-identity.consent.*`. The page offers no per-scope checkbox (Q1). | yes | R1, R4. A consent page in a frame is a clickjacking target. Where the access goes is shown as a host a homograph cannot fake. Copy is data (rule 1) |
| C8 | **`POST I/consent`** (form body: `request`, `decision`). In order: (1) the request is from the page: `Sec-Fetch-Site` is `same-origin`, or, when that header is absent, `Origin` equals the issuer's origin; anything else (`same-site`, `cross-site`, `none`, `Origin: null`, neither header) answers the `400` page. `SameSite=Lax` alone is not enough: it lets a sibling subdomain post. (2) It reads the request and runs every C6 check; a failure answers the `400` page and leaves the request as it is, so another browser's post cannot destroy it. (3) It takes the request at the revision it read (KV delete with that revision, as KI `oidc/signin.rs:673` takes a pending request), so two posts give one outcome; a lost race answers the `400` page. (4) **approve** opens a `TenantTx`, takes the user lock, re-reads the principal (`user_check`, spec p1/09a finding 3; an ended user answers the `400` page), upserts the consent row with the union of its scopes and the requested ones, stages `consent.granted`, commits, and only then issues the code with the stored session, answering `303` to the redirect URI with `code`, `state` and `iss`. **deny** stores nothing, stages `consent.denied` in its own transaction, and answers `303` to the redirect URI with `error=access_denied`, `error_description`, `state` and `iss`. A `decision` other than these two answers the `400` page. | yes | R2, R3. The row is written before the code exists, so a code never outlives a failed write |

### Consent at the token endpoint

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **Code redemption and refresh re-check consent.** For a client with `consent: true` (as resolved now), the token endpoint's code redemption (spec p1/09a, under the user lock) and the refresh grant (spec p1/09b step 9, under the user lock) read the user's consent row in their transaction and answer `invalid_grant` unless it holds every scope of the code or grant. A refused refresh revokes its grant (reason `consent-missing`) by the revoke procedure. So a code that went around the step (C3) is refused at redemption too. | yes | A withdrawal takes the same user lock, so a code issued just before a withdrawal cannot be redeemed after it, and a refresh family cannot outlive the consent. It also makes turning `requireConsent` on effective for grants issued while it was off: their next refresh needs a consent, so the user is asked. One indexed row read per redemption and refresh |

### The user's consents

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **`identity.app_consent`** (migration head + 1, `<n>_app_consent.sql`; another slice may land a migration first): `id uuid` (UUIDv7) primary key, `tenant_id`, `user_id uuid`, `client_id text`, `scopes text[]` (1–4 distinct of `openid`, `profile`, `email`, `api`, a `CHECK`), `granted_at`, `updated_at`, `UNIQUE (tenant_id, user_id, client_id)`, indexes `(tenant_id, client_id)` and `(tenant_id, user_id, updated_at DESC, id DESC)`; tenant table conventions (`tenant_isolation`, RLS forced). The same migration drops and re-adds `grant_revoke_reason_check` with `consent-withdrawn` and `consent-missing` (as `0007` and `0008` did). An upsert and a withdrawal run in a `TenantTx` under the user lock. The bulk deletes of C12 take no user lock: a delete only ends access, and the token endpoint's re-check (C9) refuses anything a racing approve could leave. | no | Operational state of kn-identity (README design call 1), beside the grants it decides |
| C11 | **`GET I/app-consents`** and **`GET I/app-consents/{id}`** (kn-identity, JSON:API, `get_api` with kn-jsonapi's `Policy` for a read-only collection, joins `routes::JSON_API_PATHS`; `CREDENTIALS` lists both as `Credential::OidcAssertion` and their `OPTIONS` routes as `NoBearer`, with `preflight` answering `GET` and `DELETE`, since the shell calls them from the app origin): the caller's own consents. Order `-updatedAt` (ties by `-id`); `sort=-updatedAt` is accepted, any other `sort` answers `400`. Keyset pages on (`updated_at`, `id`): `page[size]` 1–100 (default 25), `page[after]`, `links.next`; a row approved again while a client pages may show twice. `include` answers `400` (`connectedApp` is core's resource); `fields[app-consents]` is accepted. Resource `app-consents`: `clientId`, `appName` (the app's `displayName`, else `name`, from the registry's `app_by_client`, active or not, at read time), `scopes`, `grantedAt`, `updatedAt`; relationship `connectedApp` (`connected-apps`, the app's id). A row whose client id the registry does not know is not listed. The caller must be a user's code-flow token: `delivery::commands::code_flow_caller` (a subject, `amr` `oidc`, no `act`); a PAT, a machine token, an app's user token (`amr` `app`) and a delegated token answer `403`, no caller `401`. Another user's id, another tenant's or an unknown one answers `404`. | yes | The user's view of who acts for them. An app must not read or end another app's consent, and a PAT or a delegated token must not be a way to end a user's access silently |
| C12 | **`DELETE I/app-consents/{id}`** (same caller and credential rule): in one `TenantTx` under the user lock, deletes the row and revokes every live grant of that user for that client by the revoke procedure (`Selector::UserClient(client_id)`, a new selector; reason `consent-withdrawn`), so the edge refuses the app's access tokens within about 1 s (markers through kn-identity's outbox) and its refresh families end; stages `consent.withdrawn` with the number of grants revoked; answers `204`. A second delete answers `404`. The user's own browser session and every other client's grants are untouched. **The app's reconcile** (spec p5/08 C10) also deletes the app's consent rows, one `TenantTx` per tenant in bounded batches, when the app is deleted and when it is set inactive: an admin who deactivates and reactivates an app has every user asked again. Rows of a tenant the reconcile skips (not routable) stay until that tenant's data is removed; they grant nothing, since the tenant's issuer serves no flow. **A user who is gone**: the user rule (KI `sweeps.rs`), in its `CoreError::NotFound` and anonymize branch, runs `DELETE FROM identity.app_consent` for the user beside its federation-link delete. | yes | The slice's job: a withdrawal ends what the consent allowed. The admin's lever to ask everyone again is the one spec p5/08 already gives for ending an app's tokens. Rows of a deleted app or user would otherwise stay for ever |

### Audit, UI, settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **Audit** (rows of core's `event-types`, `producers: ["kn-identity"]`, `category` `connected-app`, `since: "p5/09"`, `audit: true`, enqueued in the transaction of the change): `consent.granted` (info; `user` the user; target the app; details `appId`, `clientId`, `scope` (the stored set), `added` (the scopes this approval added), `prompted` (bool, `prompt=consent`)); `consent.denied` (info; details `appId`, `clientId`, `scope` (requested)); `consent.withdrawn` (info, lane `containment`; details `appId`, `clientId`, `scope`, `grantsRevoked` (int)). None holds a token, a code or the request id. `consent.denied`, and `consent.granted` when `added` is empty, are coalesced per (app, user) over `identity.connected-apps.audit-window-seconds` with `repeats` (spec p5/08 C22's windows), so a loop of denials or of repeat approvals cannot flood the log. An approval that adds a scope is never coalesced. | yes | Spec p2/11: every decision about access is an audit entry; the admin sees who approved which app |
| C14 | **The account page** (kn-shell `src/account/AppConsents.tsx`, route `core.account.apps` in kn-core `metadata/system/records/ui-routes.json`, a user-menu row in `ui-menus.json` beside `core.account.tokens`): "Connected apps" lists the caller's consents (app name, scopes as their `ui-messages` text, approved date) through the shell's issuer client (`src/auth/issuerClient.ts`, as `VerifyEmail.tsx` calls `I/email-verifications`), and "Withdraw" after a confirmation that says the app's sign-ins end. An empty list says no app has access. The menu row shows for every signed-in user. Copy is `ui-messages` rows (`shell.appConsents.*`) in the page's lazy chunk, as `API_TOKEN_MESSAGES` is. | yes | The slice's job ("a user lists and withdraws their consents"). A user page, not an admin screen, so it follows the account pages, not the generated editors |
| C15 | **No new setting.** The request's TTL is `identity.authorize.pending-ttl-seconds`; the denial window is `identity.connected-apps.audit-window-seconds`. Consent does not expire (Q2). Per-app behaviour is `requireConsent` (data), copy is `ui-messages` (data). | no | Rule 1 is met by data that already exists |
| C16 | **Revoke reasons** (`store::revoke::Reason`): `ConsentWithdrawn` (`consent-withdrawn`, C12, with `Selector::UserClient`) and `ConsentMissing` (`consent-missing`, C9, with `Selector::Grant`), each under the user lock. | no | The revoke procedure names why each grant ended (spec p1/09b) |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| Per-scope checkboxes on the page | All or nothing (Q1). Unticking a scope in the reference sends a narrower grant the app did not ask for and usually cannot handle. An app asks for fewer scopes to ask for less | `AT/consent.html` (`scope` checkboxes) |
| The scope catalog `read:records`, `write:records`, `delete:records`, `read:reports`, `read:dashboards`, `admin` | No such scope exists or is enforced; Kelta Next's scopes are spec p5/08 C15's closed four | `ConsentController.java:35-45`; spec p5/08 D6 |
| `oauth2_authorization_consent` keyed by `principal_name` | The row is keyed by user id and tenant (C10): an email can change and is not unique across tenants | `V101__add_kelta_auth_tables.sql:84-89` |
| A consent with no way for the user to see or withdraw it | Reference gap: no list, no withdrawal, no revocation; the slice adds them (C11, C12) | no route in `A/controller/`; `GET /oauth2/consent` only renders |
| `consent_required` and `require_pkce` columns on `connected_app` as they are | `requireConsent` is the config field (C1); PKCE is always required (spec p5/08 C9) | `M/V1__baseline.sql:427-428` |

Prod usage: 0 consents (inventory `usage.rowCount: 0`). Nothing is migrated; `kn-migrate-from-kelta`
imports no consent rows (each user is asked once on Kelta Next).

## 5. Open questions

### Design calls (recommended; no decision needed unless Craig disagrees)

- **D1. Consent lives in kn-identity** (C10), not as a core collection. kn-identity decides it on
  every code and refresh under the user lock, and it is per-user operational state, like grants
  and sessions (README design call 1). The user reaches it through kn-identity's JSON:API routes
  on the issuer base, as `I/connected-app-grants` and `I/mfa-factors` do.
- **D2. One step before every code** (C3). The step sits where codes are issued, not on each
  sign-in method, so federation, magic links and MFA cannot skip it.
- **D3. The consent request is a KV record bound to the browser** (C5, C6), in the bucket and TTL
  the pending request already has. No new bucket, no new setting.
- **D4. The token endpoint re-checks consent** (C9) instead of the app registry's reconcile
  revoking grants when `requireConsent` turns on or a consent is withdrawn. One rule covers the
  withdrawal race, turning consent on, and a family that predates the consent, at the cost of one
  indexed read per redemption and refresh.
- **D5. Default on** (C1, R6). Turning it off needs a session (C2), as every widening of an app
  does.
- **D6. The user's page is a shell account page** (C14), beside API tokens and the password
  change. The admin's view of an app's access stays spec p5/08's grants list; an admin who wants
  every user asked again sets the app inactive and active, which revokes its grants (spec p5/08
  C10) and deletes its consents (C12).
- **D7. A native public app asks every time** (C3). A loopback or private-use redirect proves
  nothing about who sent the request, so a stored consent skips the page only for a confidential
  app or an `https` redirect, which only the app's own origin receives.

### Questions for Craig

- **Q1. Per-scope choices on the consent page?** The reference let a user untick scopes.
  *Recommendation:* all or nothing. With four scopes, unticking `openid` breaks the sign-in and
  unticking `api` gives the app a token it cannot use; an app that wants less asks for less, and
  widening asks again (R4). A per-scope choice can come with finer scopes, if they ever exist.
  **Decision (Craig, 2026-11-19: "continue the plan and approve everything for me"):** as
  recommended; all or nothing.
- **Q2. Should consent expire?** *Recommendation:* no. A consent lasts until the user withdraws
  it, the app is deleted, or the user is gone, as in the reference and in common providers. The
  app's tokens still end on their own lifetimes and on every revocation rule of spec p1/09b. A
  `max-age` setting can come with a tenant that needs it.
  **Decision (Craig, 2026-11-19: "continue the plan and approve everything for me"):** as
  recommended; no expiry.

## 6. Test map

### Black-box (`acceptance/auth/tests/consent.spec.ts`, `forSlice('p5/09')`)

| Rule | Test |
|---|---|
| C1, R6 | `consent.spec.ts › an app asks for consent by default` |
| C2 | `› turning requireConsent off needs a signed-in session` |
| R1, C3, C5, C7 | `› an app that requires consent shows the consent screen before any code` |
| C7 | `› the consent screen cannot be framed or cached and may post back to the app` |
| C7 | `› the consent screen escapes the app's name` |
| R2, R3, C8, C11 | `› approving issues the code and records the consent` |
| R3, C3 | `› a later authorization within the consented scopes asks nothing` |
| R4, C3, C7, C8 | `› a wider scope asks again and marks only the new scope` |
| R2, C8 | `› denying answers access_denied and records nothing` |
| C4 | `› prompt=none without consent answers consent_required` |
| C3 | `› prompt=consent asks even when consented` |
| C1, C3 | `› an app with requireConsent false asks nothing` |
| C3 | `› a public app with a loopback redirect asks every time` |
| C8 | `› a cross-site decision is refused` |
| R5, C1 | `› a platform client never asks` |
| R7, C6, C8 | `› a consent request is bound to its browser` |
| C8 | `› a consent request is answered once` |
| C9 | `› a code issued before a withdrawal is refused after it` |
| C9 | `› turning requireConsent on refuses a refresh without consent` |
| C12 | `› withdrawing a consent ends that app's tokens and asks again` |
| C12 | `› withdrawing one app's consent leaves another app's tokens` |
| C11, C12 | `› a user lists only their own consents` |
| C11, C12 | `› a PAT or an app token cannot list or withdraw consents` |
| C11, C12 | `› another tenant cannot see or withdraw a consent` |
| C12 | `› deactivating and reactivating an app asks every user again` |
| C11 | `› a consent links its app` |
| C13 | `› decisions and withdrawals are audited` |

`support/issuer.ts`'s `authorize` approves a consent screen by default only for a connected app
(`kca_…`), so spec p5/08's code-flow cases pass once apps ask for consent; for any other client a
consent page stops the flow and the case fails. The cases' apps are confidential
(`support/consent.ts`), since a public loopback app asks every time.

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | `core_identity_data::connected_apps::tests::require_consent_defaults_true`; `kn_identity::connected_apps::registry::tests::maps_require_consent`, `::platform_clients_never_consent` | kn-core, kn-identity |
| C2 | `kn_core::authz_it::connected_apps::widening_needs_a_session` (gains `requireConsent: false` by PAT refused, `true` allowed), `::apply_turning_consent_off_needs_a_session` (the config-apply path) | kn-core integration |
| C3 | `kn_identity::consent::tests::asks_when_missing_wider_or_prompted`, `::never_for_consent_false`, `::public_non_https_always_asks`; `kn_identity::it::consent::every_code_path_passes_the_step` (session branch, password, federation, magic link, forced change, MFA), `::prompt_consent_survives_sign_in`; nothing outside `consent` writes `Bucket::Codes` (`issue_code` is private to it) | kn-identity |
| C4 | `kn_identity::it::consent::prompt_none_answers_consent_required` | kn-identity |
| C5, C6 | `kn_identity::consent::tests::request_holds_no_token`; `kn_identity::it::consent::page_needs_binding_session_and_app` (each failed check `400`, no form: no cookie, another session of the same user, another user's session, a removed redirect URI, a narrowed scope, `max_age` passed), `::binding_is_the_session_cookie_set_at_completion`, `::expired_request_is_refused` | kn-identity |
| C7 | `kn_identity::pages::tests::consent_page_headers_and_escaping` (`form-action` names the redirect origin), `::redirect_shown_as_ascii_host_or_this_device`, `::consent_scopes_new_first_with_data_attributes`, `::consent_copy_keys_are_seeded` | kn-identity |
| C8 | `kn_identity::it::consent::approve_writes_before_the_code`, `::double_post_gives_one_code`, `::ended_user_gets_no_code`, `::deny_stores_nothing`, `::unknown_decision_is_refused`, `::cross_origin_post_is_refused` (`Sec-Fetch-Site`, `Origin`, `Origin: null`, neither), `::refused_post_keeps_the_request` | kn-identity |
| C9 | `kn_identity::it::consent::redemption_rechecks_under_the_lock`, `::refresh_without_consent_revokes_consent_missing`, `::withdraw_racing_a_redemption_never_leaves_a_grant` | kn-identity |
| C10 | `kn_identity::it::consent::rls_forced_and_scopes_checked`, `::upsert_unions_scopes`, `::migrate_reason_check_admits_consent_reasons` | kn-identity |
| C11 | `kn_identity::it::consent::list_is_own_paged_and_newest_first`, `::caller_must_be_code_flow`, `::other_user_and_tenant_are_404`, `::sort_include_and_fields`, `::paused_app_is_still_listed`; `kn_identity::routes::tests::route_table` (snapshot), `::api_routes_have_a_policy`, `::no_bearer_route_admits_delegated` | kn-identity |
| C12 | `kn_identity::it::consent::withdraw_revokes_only_that_client` (the user's session and other clients' grants stay), `::app_delete_and_deactivate_delete_consents`, `::gone_user_loses_consents` | kn-identity |
| C13 | `kn_identity::consent::audit::tests::no_secret_in_any_entry`, `::denials_and_empty_approvals_coalesce_per_app_and_user`; `kn_core` `event_types` seed check | kn-identity, kn-core |
| C14 | kn-shell `src/account/appConsents.test.tsx` (`lists consents with scope text`, `withdraws only after the confirm`, `shows the empty state`, `shows a refusal's detail`) | kn-shell |
| C16 | `kn_identity::store::revoke::tests::reason_strings` | kn-identity |

## 7. Contracts touched

kn-protocol:

- `schemas/config/types/connected-apps.v1.schema.json`: `requireConsent` (C1).
- `schemas/internal/connected-app.v1.schema.json` and `openapi/internal/connected-apps.yaml`:
  `requireConsent` (C1).
- `openapi/identity/`: a new `app-consents.yaml` (`GET I/app-consents`, `GET`/`DELETE
  I/app-consents/{id}`, the `app-consents` resource), `GET`/`POST I/consent` (HTML), and
  `consent_required` and `access_denied` among the authorize endpoint's errors.
- `modules/kn-identity/package/`: the `ui-messages` rows `module.kn-identity.consent.*` (C7).
- kn-core's seeds re-vendored as usual: `event-types` (C13), `ui-routes` and `ui-menus` (C14),
  the `shell.appConsents.*` copy.

## 8. Docs to update

- kn-identity `CLAUDE.md`: a `consent` row in the package map (the step, the request, the routes,
  the table, the re-check); `.claude/docs/connected-apps.md` (consent and its operations: how a
  user withdraws, how an admin forces everyone to be asked again); `.claude/docs/secrets.md`
  (the consent request id: bound to a session, carried in `I/consent`'s query, which the edge
  does not record; kn-identity logs the path only);
  `docs/asvs.json` (V10 OAuth consent entries move from `planned` to these tests).
- kn-core `CLAUDE.md`: `requireConsent` in the `connected-apps` type and the session rule.
- kn-shell `CLAUDE.md`: the account page `core.account.apps`.
- kn-dev: this spec's status line; `specs/p5/README.md` row 09; `inventory/features.yaml`
  `identity.consent` turned green with these tests; `acceptance/auth/README.md`.
- Spec p5/08 (done in this spec's PR): C3a's and C16's "until slice 09" sentences point to this
  spec.
- kn-identity `conformance/`: the OIDF plans use platform clients, which never ask (C1); run
  `conformance/run.sh` once to confirm nothing changed.

## 9. Review

### Reviewer bot (2026-11-18)

The reviewer bot read this spec, `acceptance/auth/tests/consent.spec.ts`, `support/consent.ts` and
the `support/issuer.ts` change against CLAUDE.md, specs p5/08, p5/05, p5/10, p1/09a and p1/09b, and
kn-identity's `oidc/authorize.rs`, `oidc/signin.rs`, `oidc/token.rs`, `oidc/mod.rs`,
`store/revoke.rs`, `delivery/commands.rs`, `routes.rs`, `pages.rs`, `magic_link.rs`,
`connected_apps/registry.rs`, `sweeps.rs`, `audit/coalesce.rs` and the migrations. It raised 1
blocker, 9 majors and 13 minors. Every finding is accepted unless the disposition says otherwise.
None changes Q1 or Q2.

| # | Severity | Finding | Disposition |
|---|---|---|---|
| 1 | blocker | A case title broke the file: an apostrophe in a single-quoted string | Fixed: double quotes; `tsc --noEmit` is clean and `--list` shows 27 cases |
| 2 | major | A stored consent lets any local process that sends a native public app's `client_id` get a code silently (RFC 8252 §8.6) | Fixed: C3 and D7. A `public` app whose redirect URI is not `https` asks every time; new case `a public app with a loopback redirect asks every time`. The cases' apps are confidential so the other cases test the stored-consent path |
| 3 | major | `prompt=consent` is lost after sign-in: neither `Prompt` nor `Pending` carries it | Fixed: C3 adds `Prompt::consent` and `Pending::prompt_consent` and states the step's inputs |
| 4 | major | The binding was ambiguous and, read as the pending cookie, always fails after sign-in | Fixed: C5 binds the session cookie value `{user}.{id}` (the one set on the completion's `303`); C6 also compares the session key and `public_sid` |
| 5 | major | No `form-action` for the redirect origin, so browsers block the decision's `303` | Fixed: C7 uses `FormAction::SelfAnd(<redirect origin>)`; the header case checks it, `no-referrer` and `nosniff` |
| 6 | major | "Checks `Origin` as the sign-in form does" names a check that does not exist; `SameSite=Lax` admits sibling subdomains | Fixed: C8 (1) requires `Sec-Fetch-Site: same-origin`, else `Origin` equal to the issuer's (`no-referrer` makes a browser send `Origin: null`, so `Sec-Fetch-Site` comes first); new case `a cross-site decision is refused` |
| 7 | major | Inactive then active does not ask users again: consent rows stay | Fixed: C12, the reconcile deletes an app's consents when it is set inactive, as on delete; D6 corrected; the vacuous delete case is replaced by `deactivating and reactivating an app asks every user again` |
| 8 | major | The `requireConsent`-on refresh case could pass on refresh-token reuse | Fixed: the case waits for the consent page, refreshes once, and checks `revokeReason` `consent-missing` in the app's grants |
| 9 | major | The redirect URI is not checked again between authorize and approve | Fixed: C6 (so also C8) runs `clients::redirect_allowed`. The same gap at sign-in completion is spec p1/09a's, outside this slice; the consent step covers it for apps that ask |
| 10 | major | The status quote's date and the "reviewed" mark before review | Not changed: the quote is the one the Phase 5 orchestrator relayed for this slice (Craig, 2026-11-19 UTC; this session's clock said 2026-11-18). Phase 5 specs are marked reviewed under that instruction, and this section holds the bot's dispositions before the PR merges, as for specs p5/05 and p5/10 |
| 11 | minor | `session-only` is not a credential kind | Fixed: C11 names `Credential::OidcAssertion`, the `NoBearer` `OPTIONS` routes and the preflight's methods |
| 12 | minor | Taking the request before the checks lets another browser destroy it | Fixed: C8 reads, checks, then takes at the revision read; the cross-site case checks that the request survives |
| 13 | minor | The reason check constraint, a `(user, client)` selector, the migration number | Fixed: C10 (the constraint, head + 1), C12 and C16 (`Selector::UserClient`) |
| 14 | minor | The app-delete case is vacuous | Fixed: replaced (finding 7); deletion stays an internal test |
| 15 | minor | "A row whose app is gone" was imprecise | Fixed: C11 reads `app_by_client`, active or not; internal test `::paused_app_is_still_listed` |
| 16 | minor | Locking of bulk deletes, a racing approve's orphan row, non-routable tenants | Fixed: C10 (bulk deletes take no lock; C9 refuses anything a racing approve leaves) and C12 (non-routable tenants' rows stay until the tenant's data goes and grant nothing) |
| 17 | minor | "Deleted with their other state" does not match `sweeps.rs` | Fixed: C12 names the `NotFound`/anonymize branch and the explicit delete |
| 18 | minor | JSON:API: `sort`, `include`, `fields`, the cursor, the `Policy` | Fixed: C11 |
| 19 | minor | The redirect host display: custom schemes, IDN, loopback | Fixed: C7 (punycode host; "an app on this device") |
| 20 | minor | `consent.granted` not coalesced under a `prompt=consent` loop | Fixed: C13 coalesces approvals that add nothing |
| 21 | minor | Test gaps; the default auto-approve hides regressions | Partly: `state` and `iss` on `consent_required`, the description, auto-approve only for `kca_` clients (a platform client's page fails its case), and internal tests for another session of the same user, another user's session, the config-apply path and the user's session surviving a withdrawal. The tenant's display name has no environment value in the suite, so it stays an internal page test. `a platform client never asks` keeps its skip without `OIDC_CLIENT_ID`; the gate sets it |
| 22 | minor | Code paths added later could skip the step; p5/08's "until slice 09" sentences | Fixed: C3 makes the step the only writer of `Bucket::Codes`, C9 refuses at redemption any code that went around it, and p5/08 C3a and C16 are amended in this PR |
| 23 | minor | `max_age` at the POST; the request id in a query | Fixed: C5 and C6 carry and re-check `max_age`; C5 states why the id in the query is not logged (the edge records no query) and is useless alone |

## 10. Departures (implementation)

What the build does that this spec did not say, or says differently. Each is the smaller design
the implementer chose; none changes a rule of §3.

| # | Where | Departure | Why |
|---|---|---|---|
| D1 | C1, C7 | Core's internal row `connected-app.v1` also carries `description` (string or null, at most 1000), so the page shows it from the registry | The page shows the app's description (C7); the registry is the only place kn-identity reads an app from |
| D2 | C7 | For a loopback `http` redirect the page shows "an app on this device" and the origin (`http://127.0.0.1:<port>`); for a private-use scheme, the scheme | The port tells a user which local app asks; it is ASCII and cannot be a homograph |
| D3 | C11, C12 | The edge routes `identity.app-consents` and `identity.app-consent` (kn-identity's package `routes.json`) carry the `session-only` tag, so the edge already refuses a PAT (`403`); kn-identity's own caller check stays | Two checks for the one rule, as spec p5/08's secrets and grants routes |
| D4 | C11, C12 | A consent whose client id the registry does not know is `404` to `GET` and `DELETE` by id, as it is left out of the list | One answer for "not served"; the reconcile deletes such rows (C12) |
| D5 | C12 | The user rule deletes the user's consents when core answers `404` and when the user is anonymized; the federated identities stay deleted only on anonymization (spec p5/06) | C12 names both branches; spec p5/06 keeps its own rule (`sweeps::Gone`) |
| D6 | C14 | The account page's scope texts are kn-shell copy (`shell.appConsents.scope.*`, in the page's lazy chunk), not kn-identity's `module.kn-identity.consent.scope.*` rows | The shell's app catalog does not carry identity-area rows (spec p5/02: area `identity` is never in the catalog) |
| D7 | §6 C3 | `it::consent::every_code_path_passes_the_step` drives the session branch, the password form and the forced change; federation and MFA are checked by their call of `finish_sign_in`, which calls the step, and the test scans the crate for any other writer of `Bucket::Codes` | Federation and MFA need their own harnesses (`it::federation`, `mfa::it`), whose code paths end in the same function |
| D8 | C12 | The reconcile's consent delete keeps the consents of the tenant's active apps (`delete_not_in` the active client ids), in batches of 1000, one `TenantTx` each | One statement shape covers delete and deactivation; the grant verdict already decides which apps are active |
| D9 | C10 | The first approval's column is `created_at`, not `granted_at` (kn-core `docs/schema.md` convention 6, checked by `it::outbox::identity_schema_follows_the_conventions`); the API attribute stays `grantedAt` | The schema convention every identity table follows |
| D10 | C1, C9 | A portal app (spec p5/11: active, the code flow and `signInLinks`) maps to a client with `consent: false`, whatever its `requireConsent`: its link-code grant asks none, and its refresh re-checks none. Kelta Next Phase 5 gate diagnostic 1 (`reports/phase5-gate-triage-2026-11-20.md` P3): the refresh revoked every portal family (`consent-missing`) | Spec p5/11 → Slices it builds on: a portal app is the tenant's own (first-party), so its link-code asks none. The flag lives where the client is mapped, so the code flow, the redemption and the refresh agree |

