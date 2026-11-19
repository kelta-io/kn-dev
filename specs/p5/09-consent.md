# P5.09 — Consent for third-party apps (security)

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-19: "continue the plan and approve everything for
> me"; drafted 2026-11-18). Q1 and Q2 are taken as recommended under that instruction (§5).
> **Security slice**: the reviewer bot reviews this spec on its PR, and §9 answers each finding.
> Its code PR touches security paths and waits for Craig's review (CLAUDE.md rule 10): all of
> `kn-identity/` (the consent step, the consent routes, the token endpoint's consent check, the
> table); kn-core `crates/core-identity-data/` (the `requireConsent` field and its session rule,
> C2) and `crates/core-authz/` if the session hook moves; kn-shell `src/auth/issuerClient.ts`
> only if the account page needs a change to it (it should not). The PR body names the security
> paths it touches.
> **Repos:** kn-protocol, kn-core, kn-identity, kn-shell (one account page), kn-dev
> (`acceptance/auth/`) · **Extractor session:** p5/09 extraction, 2026-11-18 · **Implementer
> session:** —
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02).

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
(`forSlice('p5/09')`, 25 cases), which the Phase 5 gate runs (slice 23).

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
| C3 | **When the step runs.** Every path that issues a code goes through one function before the code (today `oidc::authorize::issue_code`: the authorize endpoint's session branch and every sign-in completion, including federation, magic link, the forced change and MFA, which end there). For a client with `consent: true`, the step reads the user's consent row for (tenant, user, client id). It asks when: there is no row; the requested scope holds a scope the row lacks; or the request had `prompt=consent`. Otherwise it issues the code as today. The step runs after the user check and every sign-in step (spec p5/05's MFA step included), so it is the last page before the code. A client with `consent: false` never asks, and `prompt=consent` is ignored for it, as today (KI `oidc/authorize.rs:231`). | yes | R1, R3, R4, R5. One place, so no sign-in method can skip it |
| C4 | **`prompt=none`** with a step that would ask answers the redirect URI with `error=consent_required` (OIDC Core §3.1.2.6), `state` and `iss`, and shows no page. | yes | A silent request can never show a page |
| C5 | **The consent request.** The step stores a consent request in the `KN_IDENTITY_PENDING` bucket under `c.<sha256(id)>`, `id` a random token (spec p1/09a's `random_token`), with the TTL `identity.authorize.pending-ttl-seconds`. It holds: the tenant, the user, the session key and its `public_sid`, the browser binding (`session::binding` of the session cookie, as the pending request has), the checked `Grant` (client, redirect URI, scope, state, nonce, PKCE challenge, `acr`), the scopes already approved, and `expires_at`. It holds no token and no code. The step answers `303` to `I/consent?request=<id>`. | yes | The decision is a second request; the grant must reach it unchanged and only in this browser |
| C6 | **`GET I/consent?request=<id>`** reads the request without taking it. It answers the page only when: the request exists and is unexpired; it is for this tenant; this browser's session cookie has the request's binding and names the request's user; the session still reads (spec p1/09b's idle and absolute limits); and the client still resolves with `consent: true` and every requested scope still in the app's `scopes`. Anything else answers spec p1/09a's "Sign-in error" page, `400`, with no form (R7). | yes | R7. A link to the page that leaks (history, a screenshot) is useless in another browser or after the session ends |
| C7 | **The page** (`KIT/consent.html`, spec p5/02's tenant theme and copy, autoescaped, the page security headers of KI `pages.rs`: `frame-ancestors 'none'`, `no-store`, `no-referrer`, `nosniff`). It shows: the app's `displayName` (else `name`) and `description`; the tenant's display name; "Signed in as" with the user's email; the host of the redirect URI ("After you choose, you go back to <host>"); and one `<li data-scope="<scope>" data-new="true|false">` per requested scope, its text the `ui-messages` entry `module.kn-identity.consent.scope.<scope>` (seeded for `openid`, `profile`, `email` and `api`), new scopes first and marked as new. A form `method="post"` to `I/consent` carries the hidden `request` and two buttons `name="decision"`, `value="approve"` and `value="deny"`. Every text is a `ui-messages` key under `module.kn-identity.consent.*`. The page offers no per-scope checkbox (Q1). | yes | R1, R4. A consent page in a frame is a clickjacking target. The redirect host tells the user where their access goes. Copy is data (rule 1) |
| C8 | **`POST I/consent`** (form body: `request`, `decision`). It takes the request once (KV delete with the revision read, so two posts give one outcome), then repeats C6's checks; a failed check answers the `400` page. Then: **approve** opens a `TenantTx`, takes the user lock, re-reads the principal (`user_check`, spec p1/09a finding 3; an ended user answers the `400` page), upserts the consent row with the union of its scopes and the requested ones, stages `consent.granted`, commits, and only then issues the code with the stored session (spec p1/09a `issue_code`), answering `303` to the redirect URI with `code`, `state` and `iss`. **deny** stores nothing, stages `consent.denied` in its own transaction, and answers `303` to the redirect URI with `error=access_denied`, `error_description`, `state` and `iss`. A `decision` other than these two answers the `400` page. The POST needs the session cookie (`SameSite`, spec p1/09a) and the request id from the page, and checks `Origin` as the sign-in form does. | yes | R2, R3. Taking the request first makes a replayed or double-clicked post harmless. The row is written before the code exists, so a code never outlives a failed write |

### Consent at the token endpoint

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **Code redemption and refresh re-check consent.** For a client with `consent: true` (as resolved now), the token endpoint's code redemption (spec p1/09a, under the user lock) and the refresh grant (spec p1/09b step 9, under the user lock) read the user's consent row in their transaction and answer `invalid_grant` unless it holds every scope of the code or grant. A refused refresh revokes its grant (reason `consent-missing`) by the revoke procedure. | yes | A withdrawal takes the same user lock, so a code issued just before a withdrawal cannot be redeemed after it, and a refresh family cannot outlive the consent. It also makes turning `requireConsent` on effective for grants issued while it was off: their next refresh needs a consent, so the user is asked. One indexed row read per redemption and refresh |

### The user's consents

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **`identity.app_consent`** (migration `0013_app_consent.sql`): `id uuid` (UUIDv7) primary key, `tenant_id`, `user_id uuid`, `client_id text`, `scopes text[]` (1–4 distinct of `openid`, `profile`, `email`, `api`, a `CHECK`), `granted_at`, `updated_at`, `UNIQUE (tenant_id, user_id, client_id)`, index `(tenant_id, client_id)`; tenant table conventions (`tenant_isolation`, RLS forced). Only kn-identity's own paths write it, each in a `TenantTx` under the user lock. | no | Operational state of kn-identity (README design call 1), beside the grants it decides |
| C11 | **`GET I/app-consents`** and **`GET I/app-consents/{id}`** (kn-identity, JSON:API, `get_api` with a kn-jsonapi `Policy`, joins `routes::JSON_API_PATHS`, and a `preflight` route since the shell calls it): the caller's own consents, newest `updatedAt` first, `page[size]` 1–100 (default 25), `page[after]`, `links.next`. Resource `app-consents`: `clientId`, `appName` (the app's `displayName`, else `name`, from the registry at read time), `scopes`, `grantedAt`, `updatedAt`; relationship `connectedApp` (`connected-apps`, the app's id). A row whose app is gone is not listed (C12 deletes it). The caller must be a user's code-flow token: `delivery::commands::code_flow_caller` (a subject, `amr` `oidc`, no `act`); a PAT, a machine token, an app's user token (`amr` `app`) and a delegated token answer `403`, no caller `401`. Another user's id, another tenant's or an unknown one answers `404`. | yes | The user's view of who acts for them. An app must not read or end another app's consent, and a PAT or a delegated token must not be a way to end a user's access silently |
| C12 | **`DELETE I/app-consents/{id}`** (same caller rule, `session-only` in `CREDENTIALS`): in one `TenantTx` under the user lock, deletes the row and revokes every live grant of that user for that client by the revoke procedure (reason `consent-withdrawn`), so the edge refuses the app's access tokens within about 1 s (markers) and its refresh families end; stages `consent.withdrawn` with the number of grants revoked; answers `204`. A second delete answers `404`. The user's own browser session and every other client's grants are untouched. **An app delete** (spec p5/08 C10's reconcile) also deletes that app's consent rows, one `TenantTx` per tenant, bounded batches. **A user who is gone** (the user rule's `404`, spec p1/09b → Ending access) has their consent rows deleted with their other state in the same sweep. | yes | The slice's job: a withdrawal ends what the consent allowed. Rows of a deleted app or user would otherwise stay for ever |

### Audit, UI, settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **Audit** (rows of core's `event-types`, `producers: ["kn-identity"]`, `category` `connected-app`, `since: "p5/09"`, `audit: true`, enqueued in the transaction of the change): `consent.granted` (info; `user` the user; target the app; details `appId`, `clientId`, `scope` (the stored set), `added` (the scopes this approval added), `prompted` (bool, `prompt=consent`)); `consent.denied` (info; details `appId`, `clientId`, `scope` (requested)); `consent.withdrawn` (info, lane `containment`; details `appId`, `clientId`, `scope`, `grantsRevoked` (int)). None holds a token, a code or the request id. `consent.denied` is coalesced per (app, user) over `identity.connected-apps.audit-window-seconds` with `repeats` (spec p5/08 C22's windows), so a loop of denials cannot flood the log. | yes | Spec p2/11: every decision about access is an audit entry; the admin sees who approved which app |
| C14 | **The account page** (kn-shell `src/account/AppConsents.tsx`, route `core.account.apps` in kn-core `metadata/system/records/ui-routes.json`, a user-menu row in `ui-menus.json` beside `core.account.tokens`): "Connected apps" lists the caller's consents (app name, scopes as their `ui-messages` text, approved date) through the shell's issuer client (`src/auth/issuerClient.ts`, as `VerifyEmail.tsx` calls `I/email-verifications`), and "Withdraw" after a confirmation that says the app's sign-ins end. An empty list says no app has access. The menu row shows for every signed-in user. Copy is `ui-messages` rows (`shell.appConsents.*`) in the page's lazy chunk, as `API_TOKEN_MESSAGES` is. | yes | The slice's job ("a user lists and withdraws their consents"). A user page, not an admin screen, so it follows the account pages, not the generated editors |
| C15 | **No new setting.** The request's TTL is `identity.authorize.pending-ttl-seconds`; the denial window is `identity.connected-apps.audit-window-seconds`. Consent does not expire (Q2). Per-app behaviour is `requireConsent` (data), copy is `ui-messages` (data). | no | Rule 1 is met by data that already exists |
| C16 | **Revoke reasons** (`store::revoke::Reason`): `ConsentWithdrawn` (`consent-withdrawn`, C12) and `ConsentMissing` (`consent-missing`, C9). Both are user-scoped selectors over one client id, under the user lock. | no | The revoke procedure names why each grant ended (spec p1/09b) |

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
  every user asked again sets the app inactive and active (spec p5/08 C21), and a user's consent
  is theirs to withdraw.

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
| C7 | `› the consent screen cannot be framed or cached` |
| C7 | `› the consent screen escapes the app's name` |
| R2, R3, C8, C11 | `› approving issues the code and records the consent` |
| R3, C3 | `› a later authorization within the consented scopes asks nothing` |
| R4, C3, C7, C8 | `› a wider scope asks again and marks only the new scope` |
| R2, C8 | `› denying answers access_denied and records nothing` |
| C4 | `› prompt=none without consent answers consent_required` |
| C3 | `› prompt=consent asks even when consented` |
| C1, C3 | `› an app with requireConsent false asks nothing` |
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
| C12 | `› deleting an app deletes its users' consents` |
| C11 | `› a consent links its app` |
| C13 | `› decisions and withdrawals are audited` |

`support/issuer.ts`'s `authorize` approves a consent screen by default (`consent: 'approve'`), so
spec p5/08's code-flow cases pass once apps ask for consent.

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | `core_identity_data::connected_apps::tests::require_consent_defaults_true`; `kn_identity::connected_apps::registry::tests::maps_require_consent`, `::platform_clients_never_consent` | kn-core, kn-identity |
| C2 | `kn_core::authz_it::connected_apps::widening_needs_a_session` (gains `requireConsent: false` by PAT refused, `true` allowed) | kn-core integration |
| C3 | `kn_identity::consent::tests::asks_when_missing_wider_or_prompted`, `::never_for_consent_false`; `kn_identity::it::consent::every_code_path_passes_the_step` (session branch, password, federation, magic link, forced change, MFA) | kn-identity |
| C4 | `kn_identity::it::consent::prompt_none_answers_consent_required` | kn-identity |
| C5, C6 | `kn_identity::consent::tests::request_holds_no_token`; `kn_identity::it::consent::page_needs_binding_session_and_app` (each failed check `400`, no form), `::expired_request_is_refused` | kn-identity |
| C7 | `kn_identity::pages::tests::consent_page_headers_and_escaping`, `::consent_scopes_new_first_with_data_attributes`, `::consent_copy_keys_are_seeded` | kn-identity |
| C8 | `kn_identity::it::consent::approve_writes_before_the_code`, `::double_post_gives_one_code`, `::ended_user_gets_no_code`, `::deny_stores_nothing`, `::unknown_decision_is_refused`, `::cross_origin_post_is_refused` | kn-identity |
| C9 | `kn_identity::it::consent::redemption_rechecks_under_the_lock`, `::refresh_without_consent_revokes_consent_missing`, `::withdraw_racing_a_redemption_never_leaves_a_grant` | kn-identity |
| C10 | `kn_identity::it::consent::rls_forced_and_scopes_checked`, `::upsert_unions_scopes` | kn-identity |
| C11 | `kn_identity::it::consent::list_is_own_paged_and_newest_first`, `::caller_must_be_code_flow`, `::other_user_and_tenant_are_404`; `kn_identity::routes::tests::route_table` (snapshot), `::api_routes_have_a_policy`, `::no_bearer_route_admits_delegated` | kn-identity |
| C12 | `kn_identity::it::consent::withdraw_revokes_only_that_client`, `::app_delete_deletes_consents`, `::gone_user_loses_consents` | kn-identity |
| C13 | `kn_identity::consent::audit::tests::no_secret_in_any_entry`, `::denials_coalesce_per_app_and_user`; `kn_core` `event_types` seed check | kn-identity, kn-core |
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
  (the consent request id is a bearer value of the browser: it never reaches a log);
  `docs/asvs.json` (V10 OAuth consent entries move from `planned` to these tests).
- kn-core `CLAUDE.md`: `requireConsent` in the `connected-apps` type and the session rule.
- kn-shell `CLAUDE.md`: the account page `core.account.apps`.
- kn-dev: this spec's status line; `specs/p5/README.md` row 09; `inventory/features.yaml`
  `identity.consent` turned green with these tests; `acceptance/auth/README.md`.
- kn-identity `conformance/`: the OIDF plans use platform clients, which never ask (C1); run
  `conformance/run.sh` once to confirm nothing changed.

## 9. Review

The reviewer bot reviews this spec on its PR; its findings and their dispositions follow here.
