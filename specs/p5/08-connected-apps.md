# P5.08 — Connected apps and `client_credentials`

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-14: "i will accept your recommendations"; drafted
> 2026-11-14). Q1 and Q2 are decided as recommended (§5). Not built. **Security slice**: the
> reviewer bot reviewed this spec, and §9 answers each finding. Its code PRs touch security paths and follow CLAUDE.md rule 10 as written (Craig's
> review, never auto-merge): all of kn-identity (the token endpoint, client resolution, the secret
> store, the grants routes); kn-edge (the `app` authentication method); kn-core
> `crates/core-identity-data/` (the app's `SERVICE` row and its profile), `crates/core-authz/`
> (the grant bound, the session rule, the `Amr::App` mapping), `crates/core-modules/` (the shared
> principal lifecycle, the native job call to kn-identity) and `crates/core-metadata/src/actor.rs`
> (a new `PlatformWriter`); kn-sdk-rust `crates/kn-service/src/assertion.rs` (`Amr::App`) and
> `crates/kn-module/` (kn-identity verifies core's job call); kn-shell `src/auth/**` only if the two record
> actions need it (they should not). Each PR body names the security paths it touches.
> **Repos:** kn-identity, kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-shell (two record-action
> components), kn-dev (`acceptance/auth/`, `acceptance/automation/support/retention.ts`) ·
> **Extractor session:** the p5/08 extractor session, 2026-11-14 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `A/` =
`kelta-auth/src/main/java/io/kelta/auth/`, `W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`, `UI/` = `kelta-ui/app/src/`. `ACC@<sha>` is a
retired reference suite in kn-acceptance's history. `I` is a tenant's issuer,
`{issuer base}/{slug}` (spec p1/09a C1). Other slices' terms are used as defined there: grant,
grant token, the revoke procedure, user lock, marker (spec p1/09b); service principal, service
profile, principal token, the `service` authentication method (spec p4/02); config type, item form,
`systemMaintained` (spec p2/08); retention type, retention output (spec p3/04). The README's
design calls 1, 4 and 5 and its Decisions apply.

## 1. Scope

Inventory rows: `core.identity-data.connected-apps`, `identity.connected-app-oauth`,
`identity.authorization-retention`.

A tenant registers an app that calls its API. A machine app gets tokens by `client_credentials` and
acts as itself, with grants the admin gave it. An app that acts for its users gets tokens by the
code flow with PKCE, and acts as the signed-in user. Today's Kelta meant to do both jobs and did
neither end to end: no app can be created through the API or the UI, a plain app's token has no
profile and is refused, and revoking a token or deactivating an app stops nothing (§4, reference
findings). Kelta Next does both jobs:

- **`connected-apps` is a tenant config type** (kn-core). An item says what the app is, which grant
  types and scopes it may use, where its users return, and what its principal may do. It has
  plan/apply, git, history and the generated admin editor, like every config type.
- **The secret is kn-identity's credential.** kn-identity generates it, shows it once, and keeps
  only its verifier. An app holds at most two live secrets, so it can rotate without downtime. A
  migrated bcrypt verifier still verifies (spec p1/09a).
- **kn-identity resolves connected apps beside `identity.clients`**, from core, and reloads a
  tenant's apps only in its `ConfigChanged` handler (rule 3).
- **`client_credentials`** issues a principal token for the app's own `SERVICE` principal (spec
  p4/02). The principal's grants are the app's `permissions`, bound by the admin who set them.
- **`scope` and `aud` gate what a token reaches.** Only the `api` scope gives a token the tenant
  API's audience (spec p1/10 check 6a, Q12). A user's token for an app carries the new
  authentication method `app`, which every rule that limits a PAT also limits.
- **Every token issued is a grant** the admin lists and revokes one by one. Each issue and each
  refusal is audited.
- **The expired-grant sweep** is a retention type (spec p3/04) owned by the `kn-identity` system
  module, which core's job engine calls as a native module job (spec p4/07).

Consent (slice 09) and the headless portal (slice 11) build on this slice. It moves no earlier gate
suite. Its black-box cases are `acceptance/auth/tests/connected-apps.spec.ts`
(`forSlice('p5/08')`), a new suite the Phase 5 gate runs (slice 23), plus one entry in
`acceptance/automation/support/retention.ts`, which makes spec p3/04's retention cases cover the new
type once the stack has built this slice.

### Terms

| Term | Meaning |
|---|---|
| app | One `connected-apps` item of one tenant. |
| app principal | The `SERVICE` user of an app that has `client_credentials` (C14). |
| machine token | A principal token issued by `client_credentials` (C10). |
| user token | An access token issued to an app by the code flow, for the signed-in user (C17). |
| secret | One client secret of an app: shown once, stored as its verifier (C5). |
| app grant | An `identity.grant` row whose `client_id` is an app's `clientId` (C20). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant registers connected apps. Each has a name unique in the tenant, a description and an active flag. Writes need `MANAGE_CONNECTED_APPS`. | `MIG/V1__baseline.sql:408-428`, `:4719`; `RC/model/system/IntegrationSystemCollections.java:23-56`; `G/service/RouteConfigService.java:362` |
| R2 | The server sets the app's `client_id`. It is unique across the platform and never changes. | `IntegrationSystemCollections.java:26`, `:31-33`; baseline `:3847` |
| R3 | The client secret is shown once, when it is made, and never served again. Only its hash is stored. | `UI/pages/ConnectedAppsPage/ConnectedAppsPage.tsx:247`, `:346-350`; `IntegrationSystemCollections.java:34-36`; `ACC@629234f:identity/tests/connected-apps.spec.ts:80-87` |
| R4 | `client_credentials` with `client_secret_basic` or `client_secret_post` issues an access token for the app. An unknown client, a wrong secret or an inactive app answers `401` `invalid_client`. | `A/service/ConnectedAppRegisteredClientRepository.java:66-76`, `:176-184`; `ACC@629234f:…/connected-apps.spec.ts:54-58`, `:117-126` |
| R5 | A client that is not a connected app with that grant type gets no `client_credentials` token. | `ACC@629234f:…/connected-apps.spec.ts:60-70` |
| R6 | An app may also use the authorization code flow with PKCE, and refresh. An app without a secret is a public client (method `none`). | `ConnectedAppRegisteredClientRepository.java:165-202`, `:176-184` |
| R7 | The code flow sends users back only to the app's registered redirect URIs. | `A/config/PlatformRedirectUriValidator.java:58-60`, `:90-96` |
| R8 | The app's settings take effect without a restart. | `ConnectedAppRegisteredClientRepository.java:61`, `:116-151` (30 s cache) |
| R9 | A machine token acts as a `SERVICE` principal with its own profile, and never as a person. | `A/service/KeltaTokenCustomizer.java:170-181`; `G/auth/UserIdentityResolutionFilter.java:91-110` |
| R10 | Every token issued is recorded with its scopes and expiry, and an admin lists an app's tokens and revokes one. A revoked token is refused at the API. | `A/service/ConnectedAppTokenRecorder.java:72-107`; `W/controller/ConnectedAppTokenController.java:55-133`; `ACC@629234f:…/connected-apps.spec.ts:89-98`, `:107-115` |
| R11 | Token issues and revocations are audited. | `ConnectedAppTokenRecorder.java:72-107`; `ConnectedAppTokenController.java:129-130` |
| R12 | An app of one tenant is never usable at another tenant's issuer. | `ConnectedAppRegisteredClientRepository.java:141-147` |
| R13 | A migrated secret hashed with bcrypt (`{bcrypt}$2a$…` or bare) still verifies. | `ConnectedAppRegisteredClientRepository.java:181-183`; `A/config/AuthorizationServerConfig.java:424-434`; spec p1/09a "Client-secret hash" |
| R14 | Expired authorizations are deleted in bounded batches some time after every token of them has expired. An authorization that is still live is never deleted. | `A/service/AuthorizationRetentionSweep.java:54-71`, `:111-126`; `kelta-auth/src/main/resources/application.yml:128-133` |

## 3. Deliberate changes

### The config type

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`connected-apps` is a config type** (kn-core `metadata/system/collections/connected-apps.json`, `kind: config`, `tenancy: tenant`, table `connected_app`). Natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`). Read and write `MANAGE_CONNECTED_APPS` (spec p1/08's row). Fields: `name`; `displayName` (≤ 200); `description` (≤ 1000); `type` (`confidential` \| `public`, required, immutable); `grantTypes` (1–3 distinct of `authorization_code`, `refresh_token`, `client_credentials`); `redirectUris` (0–10, C3); `scopes` (1–4 distinct of `openid`, `profile`, `email`, `api`); `accessTokenTtlSeconds` (300–3600, default 900); `active` (default `true`); `permissions` (C13, default `{}`). Two `systemMaintained` fields, `readOnly` in the schema and never in the item form (spec p2/08): `clientId` (C2) and `principalId` (C14). `type`, `grantTypes`, `redirectUris`, `scopes`, `active` and `permissions` declare `x-kn-access` (spec p2/31 R21, C10), so a plan shows a change to them in its access section. `MANAGE_CONNECTED_APPS` is setup-grade (spec p4/01 C18's meaning) and `serviceGrantable: false` (C13). The item never holds a secret or a secret's verifier, and the collection has no `serverOnly` field (spec p2/08 P10). | yes | R1, README design call 1. Plan/apply, git, history and the generated editor (spec p2/19) come with the type. Today's collection has a `serverOnly` hash field, which made create impossible (§4) |
| C2 | **`clientId`** is set by core at create: `kca_` and 26 lower-case Crockford base32 characters (128 random bits). `UNIQUE (client_id)` across the platform. A write that names it is refused `400` `systemMaintained` (the pipeline's code for every system-maintained field, spec p2/24 Q3). kn-identity's `identity.clients` validator refuses a platform client id that starts with `kca_`. Since it is outside the item form, an app applied to two environments from one config tree gets a different `clientId` in each, and an app's secret is minted per environment (C6). | yes | R2. A prefix that platform clients cannot use means an app can never shadow the SPA or the CLI. Per-environment ids match per-environment secrets |
| C3 | **Validation** (core's validator for the type; each failure `400` at its pointer). `public` forbids `client_credentials` (`PUBLIC_CLIENT_CREDENTIALS`). `refresh_token` needs `authorization_code` (`REFRESH_NEEDS_CODE`). `authorization_code` needs 1–10 `redirectUris`, and an app without it must have none (`REDIRECT_URIS`). `client_credentials` needs `api` in `scopes` (`MACHINE_NEEDS_API`). `openid`, `profile` and `email` need `authorization_code` (`OIDC_SCOPE_NEEDS_CODE`). A non-empty `permissions` needs `client_credentials` (`PERMISSIONS_NEED_MACHINE`). Each redirect URI is at most 2000 characters with no fragment and no userinfo, and is one of: `https`; `http` on a literal loopback IP (`127.0.0.1` or `[::1]`, never `localhost`: spec p1/09a finding 19); or, for a `public` app only, a private-use scheme of reverse-domain form (`^[a-z][a-z0-9+.-]*\.[a-z0-9+.-]+$`, RFC 8252 §7.1). Spec p1/09a's refusal list for redirect URIs applies (kn-identity `clients::uri_problem`, which kn-core vendors through kn-protocol's schema pattern and the same test vectors). | yes | Each rule closes a combination that cannot work or would widen a token: a public client cannot keep a secret, a machine token is useless without the API, and a principal that no token can use should not hold grants |
| C3a | **Only a signed-in admin widens an app.** A create, and an update that changes `type`, `grantTypes`, `redirectUris`, `scopes` or `permissions` or sets `active: true`, needs `amr` `oidc`. Core answers `403` `CONNECTED_APP_NEEDS_SESSION` otherwise, on the resource routes and in a config apply alike, whatever `config.apply.destructive-by-pat` says; a PAT, a machine token and an app's user token are all refused. `active: false` admits a PAT (a kill switch), and a delete keeps spec p2/31's `DeleteGuard` consent. Until slice 09 adds per-user consent, every app is a first-party app of the tenant, so its code flow asks no user (C16): this rule is what keeps that safe. | yes | The redirect URIs and grants of an app are consent the tenant gives on its users' behalf, as a module's apply is (spec p4/03 C4, `MODULE_CONSENT_NEEDS_SESSION`). A leaked PAT must not register a redirect that collects users' codes, widen a principal's grants, or revive an app an admin switched off. Spec p2/31 R50's approvals could later let CI apply a person's approved digest (as spec p4/03 D6) |
| C4 | **Core reports changes.** A create, update or delete of an app commits with `ConfigChanged` for `connected-apps` of the tenant through core's outbox (rule 3, rule 8). Core also serves kn-identity's read: `GET /internal/connected-apps` on its internal listener (`KN_INTERNAL_TOKEN`; `x-kn-caller` internal, spec p2/40), with `filter[tenant]` optional and `page[after]` (cursor) and `page[size]` (1–500). It loops tenants, one `TenantTx` each (rule 4), and answers `schemas/internal/connected-app.v1` rows: `tenantId`, `appId`, `clientId`, `name`, `displayName`, `type`, `grantTypes`, `redirectUris`, `scopes`, `accessTokenTtlSeconds`, `active`, `principalId`, `updatedAt`. It never answers a secret or `permissions`. `GET /internal/connected-apps/{tenantId}/{appId}?caller={userId}` answers one row, read in that tenant's `TenantTx`, plus `callerCovers`: whether that user holds every grant in the app's current `permissions` now, decided by core against the tenant's compiled Cedar bundle with C13's rule (`404` for an unknown app). kn-identity's calls to these routes and to `/internal/principals/…` take `identity.core-call.timeout-ms` as their deadline (spec p4/02 C20), with a 1 MiB cap on a page and 64 KiB on one row (rule 8). | no | kn-identity needs the app's shape, never its grants: grants are core's to enforce, and core answers the one yes-or-no C6 needs |

### Secrets

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **The secret** is `kcs_` and 43 base64url characters (32 random bytes, `aws-lc-rs`). kn-identity stores its HMAC-SHA-256 under `KN_IDENTITY_HASH_KEY` and checks it in constant time, as spec p1/09a does for platform clients. Table `identity.connected_app_secret` (tenant, RLS like `identity.grant`): `id uuid` (UUIDv7), `tenant_id`, `app_id uuid`, `client_id text`, `slot smallint CHECK (slot IN (1, 2))`, `scheme text CHECK (scheme IN ('hmac-sha256', 'bcrypt'))`, `verifier bytea` (read as `Secret<Vec<u8>>`; `CHECK` 32 bytes for `hmac-sha256`, 59–60 bytes for `bcrypt`), `hint text` (the secret's last 4 characters; null for a migrated row), `created_at`, `created_by uuid` (null for a migrated row), `expires_at timestamptz` (null only for a migrated row), `last_used_at`; `UNIQUE (tenant_id, client_id, slot)`. The prefix lets secret scanners find a leaked secret. The plaintext lives only as a `Secret<String>` (rule 5) from generation to C6's `201` serializer, the one place that exposes it. Rotating `KN_IDENTITY_HASH_KEY` invalidates every app secret, as it does platform client secrets (spec p1/09a); kn-identity's runbook says so (§8). | yes | README row 08 ("hashed and shown once"). A 256-bit secret needs no slow hash, and a slow hash would let an unauthenticated caller burn CPU at the token endpoint (spec p1/09a finding 6). The verifier is not a vault credential: the vault seals values that must be opened again (spec p3/05), and no one ever needs this secret back. README design call 1 ("client secrets are vault credentials") is refined here: a client secret is a verifier, and only provider secrets (slice 06) are vault credentials |
| C6 | **`POST I/connected-app-secrets`** (kn-identity, JSON:API on the issuer base like `I/claim-links`, spec p1/09a C19). Body: `type` `connected-app-secrets`, optional `expiresAt`, and the relationship `connectedApp` (`connected-apps`, the app's `id`). The caller is authorized from core's principals (spec p1/09a Q5): `MANAGE_CONNECTED_APPS` in the app's tenant, and the route is tagged `session-only` and `credential-issuance`, so only `amr` `oidc` reaches it (the edge's `pat-no-credential-issuance` policy, then kn-identity again). kn-identity reads the app from core at the mint (C4's one-row read, so a secret can be minted right after create), and answers `403` `CONSENT_EXCEEDS_CALLER` unless `callerCovers`: a secret acts with the app's grants, so only an admin who holds them all may mint one. An unknown app or another tenant's app answers `404`. A `public` app answers `409` `PUBLIC_CLIENT`. Two live secrets answer `409` `SECRET_LIMIT_REACHED`. `expiresAt` defaults to now + `identity.connected-apps.secret-default-days` and must be in the future and at most now + `identity.connected-apps.secret-max-days` (`400` at `/data/attributes/expiresAt`). Success is `201` with `Location`, `Cache-Control: no-store` and `Referrer-Policy: no-referrer`, and attributes `secret` (only in this answer), `hint`, `createdAt`, `expiresAt` and `lastUsedAt` (null). The `secret` is never logged, traced or audited. | yes | R3. A credential is issued only by a person in a browser session, as a PAT is (spec p4/02 C18): a PAT or a machine token that could mint an app secret would outlive its own revocation. Without the bound, a delegated admin could act with grants another admin gave the app |
| C7 | **`GET I/connected-app-secrets?filter[connectedApp]=<id>`** lists the app's secrets, oldest first, and **`GET I/connected-app-secrets/{id}`** shows one. Neither ever answers `secret` or the verifier. **`DELETE I/connected-app-secrets/{id}`** (`session-only`) answers `204`, and the token endpoint refuses that secret at once. A deleted secret ends no token already issued: revoking tokens is C21's job. An expired secret is refused at the token endpoint and listed until it is deleted. | yes | Rotation without downtime: add the new secret, move the app to it, delete the old one. Today there is no rotation at all (`kelta-web/packages/sdk/src/admin/AdminClient.ts:2094-2096`) |
| C8 | **A migrated bcrypt verifier still verifies** (R13). `scheme` `bcrypt` rows hold `$2a$`, `$2b$` or `$2y$` hashes, the `{bcrypt}` prefix stripped by the importer. kn-identity verifies them with bcrypt. On a successful check it replaces the row's `verifier` with the HMAC of the presented secret and sets `scheme` to `hmac-sha256` in the token request's transaction, so each migrated secret costs one bcrypt check. A bcrypt check runs only for a `client_id` that has a bcrypt row, on spec p1/09a's hashing pool and its bounded queue (a full queue answers `503` `temporarily_unavailable`), and the token endpoint's admission (spec p2/18) bounds how often. Only Phase 7's importer (`kn-migrate-from-kelta`) writes bcrypt rows: no API accepts a verifier. It imports only apps with no module install behind them (`tenant_module.connected_app_id` null, `run_as_user_id` null); a module's app becomes that module's install and principal (spec p4/02). | no | Spec p1/09a ("Bcrypt secrets of Phase 5's migrated connected apps keep their own verifier"). Migrated integrations keep working with no new secret, and the slow check stops after first use |

### Resolution

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **kn-identity's app registry.** The startup task `connected apps` reads every tenant's apps through C4's route, and readiness waits for it. kn-identity reloads one tenant's apps only in its `ConfigChanged` handler for `connected-apps` of that tenant, and every tenant's on a `reloaded` delivery (rule 3). Every load, the startup load included, is followed by C10's reconciliation. A create or change reaches a replica's token and authorize endpoints when its handler has run, normally within seconds; until then a new app is `invalid_client` there, and a client retries (C6's mint reads core and needs no wait). A failed reload keeps the apps it has and counts `kn_identity_connected_apps_reload_failed_total`. The token, authorize, revocation, userinfo and end-session paths resolve a `client_id` at the tenant's issuer from `identity.clients` first, then from the tenant's active apps (an inactive app is unknown: `invalid_client`). An app is resolved only at its own tenant's issuer (R12). It maps onto 09a's client definition: `type` as is; `tokenEndpointAuthMethods` both secret methods for `confidential`, `none` for `public`; `redirectRule` exact, except that a `public` app's loopback `http` URI with a literal IP matches on any port (RFC 8252 §7.3, which is for native public clients); `requirePkce` always `true`; `refreshTokens` when `refresh_token` is listed; `refreshTokenCookie` `false`; no post-logout redirect; the ID token's lifetime equals `accessTokenTtlSeconds`. | no | R8 without a per-request database read and without a cache that a missed event leaves stale for ever. PKCE is required of every app, confidential ones included (RFC 9700 §2.1.1); today it is a flag that defaults to off (`MIG/V1__baseline.sql:428`) |
| C10 | **Every load ends what the apps no longer allow.** After each load of a tenant's apps (C9: startup, `ConfigChanged`, `reloaded`), kn-identity reconciles from state, not from a diff. It revokes, by spec p1/09b's revoke procedure, under each user's lock and in batches, every live grant whose `client_id` starts `kca_` in that tenant and whose app is missing (`client-deleted`) or inactive (`client-inactive`); whose `scope` is not a subset of the app's `scopes`; or that is a refresh family of an app that no longer lists `refresh_token` and `authorization_code` (`client-changed`). It deletes the secrets of a missing app. The refresh grant checks the same at use: a refresh whose app is missing or inactive, or whose scope is no longer a subset of the app's scopes, answers `invalid_grant` and revokes its family. Every replica reconciles, so a token one replica issued before it reloaded is still revoked when its own handler runs, and a change made while kn-identity was down is caught at its startup. Reasons `client-deleted`, `client-inactive`, `client-changed`, `admin-revoke` (C21) and `grant-limit` (C12) join the `revoke_reason` `CHECK` list. | yes | Today deactivating an app only stops new tokens, after up to 30 s, and live tokens keep working (reference finding 4). A diff would miss a change no handler saw |

### `client_credentials`

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **The grant** at `POST I/oauth2/token` (RFC 6749 §4.4): `grant_type=client_credentials`, optional `scope`, with `client_secret_basic` or `client_secret_post` (one method only, spec p1/09a). Checks, in order, each answered as RFC 6749 §5.2 with no detail beyond the code: (1) client authentication against the app's live, unexpired secrets (`401` `invalid_client` with `WWW-Authenticate` for basic; an unknown, inactive or public client is `invalid_client` too, after one secret-row read and one HMAC like a known client's, so the answer's timing does not tell a valid `client_id`); (2) the app lists `client_credentials` (`400` `unauthorized_client`); (3) `scope`, absent or space-separated, is a subset of the app's scopes that are not `openid`, `profile` or `email` (`400` `invalid_scope`); absent means `api`; (4) the app principal is `ACTIVE` and not retired at `/internal/principals/{tenantId}/{principalId}` (`invalid_client`; `503` `temporarily_unavailable` when core cannot answer within C4's deadline). The mint is spec p4/02 C20 (10)'s transaction: under the principal's user lock, after reading the principal again, with `iat` and `created_at` from the database's `now()`. Discovery's `grant_types_supported` gains `client_credentials`, and its `scopes_supported` gains `api` (spec p1/09a C9). | yes | R4, R5. The principal check under the lock is the one p4/02 already proves race-free against a suspend |
| C12 | **The machine token** is spec p4/02 C21's principal token with these differences: `client_id` is the app's `clientId`; `scope` is the granted scope; its lifetime is the app's `accessTokenTtlSeconds`. So `sub` is the app principal, `aud` is `["I/api"]`, `user_type` `SERVICE`, `auth_method` `service`, and it has no `email` or `preferred_username`. The answer is RFC 6749 §4.4.3: `access_token`, `token_type` `Bearer`, `expires_in`, `scope`, `Cache-Control: no-store`, and no refresh or ID token. Each issue creates its own grant (`grant_type` `client_credentials`, `session_sid` and `code_hash` null) with one grant token, and `expires_at` the token's `exp`, so the admin can revoke one token without the others (C21). An issue that would give the app more than `identity.connected-apps.max-live-machine-grants` live machine grants revokes its oldest live one first (`grant-limit`, in C22's `grants-revoked`), so a client that fetches a token per call cannot grow the table without bound. | yes | R9, README design call 5: one issuer, one verification path at the edge (spec p1/10), one revocation model (spec p1/09b). The edge's `service` rule (a `SERVICE` user) already holds, and every rule that limits `amr=pat` already limits `amr=service` (spec p4/02 C18): no PAT, no `session-only` route, no realtime socket, no userinfo |
| C13 | **`permissions`** has the shape of the module manifest's (spec p4/02 C15a): `system` (permission names), `objects` (`{collection, actions}`) and `fields` (`{collection, field, visibility}`), closed, with the same bounds and no wildcards. Core checks it at every write and every config apply with spec p4/03 C9's rules, answered at the value's pointer: `PERMISSION_UNKNOWN`, `COLLECTION_UNKNOWN`, `FIELD_UNKNOWN` and `PERMISSION_NOT_GRANTABLE` (`400`, with `meta.reason` `catalog` or `system-write`); `SYSTEM_COLLECTION_WRITE` (`400`); and the bound, `403` `CONSENT_EXCEEDS_CALLER`, unless the writing caller holds each grant now (against the tenant's compiled Cedar bundle). Only changed grants are checked, so an admin who lacks a grant can still rename an app that holds it. `API_ACCESS` is implied and refused in the list (`400` `API_ACCESS_IMPLIED`). `MANAGE_CONNECTED_APPS` is `serviceGrantable: false` (spec p4/02 C15a), so no app can create or change apps. When a collection or field is deleted, core removes the entries naming it from every app's `permissions` in the same transaction (as `PlatformWriter::CONNECTED_APPS`, recorded in the item's history), so a later collection of the same name is never granted without the bound. | yes | README design call 5. One grant rule for every service principal, with the one bound p4/03 already has: an admin cannot act, through an app they configure, with grants they do not hold |
| C14 | **The app principal** is a service principal (spec p4/02 C14–C17) with its own owner. Core creates it in the transaction that first gives an app `client_credentials`, and stores its id as `principalId` (`connected_app.principal_id`, FK to `platform_user`, unique). Its profile is `connected-app-<app id>` (`servicePrincipal: true`), and its grants are `permissions` plus `API_ACCESS`. `displayName` is the app's `displayName` or `name`, cut and cleaned as p4/02 C14 says, and kept equal on rename; in audit and history the actor reads as the `ui-messages` entry `connected-app.actor` (`App: {name}`). The lifecycle runs in the app's write transaction, as the new `PlatformWriter::CONNECTED_APPS` (`core-metadata/src/actor.rs`), which the `ServiceUsers` validator admits beside `MODULE_HOST`: a `permissions` change is `set_grants`; `active: false` or losing `client_credentials` is `suspend`; `active: true` with `client_credentials` again is `resume`; delete is `retire`. A suspend or retire ends the machine tokens through spec p4/02 C24's chain (marker within about 1 s, and the `statusChangedAt` rule), and a resume revives none. The users API refuses an update or delete of an app principal, an assignment of its profile and any write to its grant rows with `403` `MANAGED_BY_CONNECTED_APP` (detail `Service principals are managed by their connected app`). This amends spec p4/02 C14 and C15: `MANAGED_BY_MODULE` stays the answer for a module's principal, and each writer writes only its own principals' rows and profiles (`MODULE_HOST` a module's, `CONNECTED_APPS` an app's). | yes | R9. Today a plain app has no principal, and a run-as app's principal is a user anyone with `MANAGE_USERS` can edit (`.claude/docs/concerns.md:548-550`) |

### Scope, audience and user tokens

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **`api` is the one scope that reaches the API.** A token's `aud` is `["I/api"]` exactly when its granted scope holds `api`; otherwise it is `["I/userinfo"]`, which the edge refuses on every API route (spec p1/10 check 6a). For an app, `api` replaces `identity.clients`' per-client `apiAccess`. `openid`, `profile` and `email` keep spec p1/09a's meaning (the ID token and userinfo). The scope set is closed: an unknown scope is refused at the item (`400` `enum`) and at authorize (`invalid_scope`). | yes | Spec p1/10 Q12 ("when connected apps arrive, `aud` or `scope` gates them"). A "Sign in with Kelta" app gets an identity without API access. Today `app_scopes` is stamped and never read (reference finding 5) |
| C16 | **The code flow for an app** is spec p1/09a's and p1/09b's, with C9's client: PKCE S256 always, exact redirect URIs, refresh rotation when `refresh_token` is listed. A requested scope outside the app's `scopes` answers `invalid_scope` at the redirect URI. Until slice 09 adds the consent screen, every app's code flow runs without consent, like `identity.clients`: an app is registered by the tenant's own admin, in a session (C3a). A public app here is a native or CLI client (RFC 8252): a browser app also needs its origin in CORS, which `identity.cors.allowed-origins` (platform-only) does not give it; slice 11 derives allowed origins from public apps' redirect URIs. | yes | R6, R7. Slice 09 adds per-app consent; nothing reaches a tenant before the Phase 5 gate, so no third-party app runs without it |
| C17 | **The `app` authentication method.** A user token carries `auth_method` `app` and `client_id` the app's `clientId`. The edge accepts `app` only for `user_type` `INTERNAL` or `PORTAL` (else `401`) and signs `Kn-Assertion` with `amr` `app` (kn-sdk-rust `kn_service::assertion::Amr::App`; kn-core metadata `Amr::App`). Every check written as `amr != Oidc` (spec p4/02 C18) therefore binds it: no PAT for anyone, no `session-only` route, no config-plan approval, no guard setting, no destructive config by consent, no realtime socket (slice 11 may admit it for portal apps). Spec p2/31's opt-in `config.apply.destructive-by-pat` never extends to `app`. The user's grants decide everything else, as for any of the user's tokens. Exhaustive matches decide `App` explicitly: kn-core `core-authz/src/records.rs` `invitation_initiator` and `core-authz/src/api.rs`'s tenant provisioning treat it as `Pat`; `records.rs`'s mapping to the metadata `Amr` maps it to `Amr::App`; `is_service` is `false` for it (a person acts). Rollout, in order: a kn-sdk-rust release with `Amr::App`; every `Kn-Assertion` consumer pinned on it (kn-core, kn-notify, kn-billing, and modules on kn-module; an older parser refuses the unknown value, which fails closed); kn-edge accepting and signing `app`; and only then kn-identity issuing `auth_method` `app`. | yes | An app acting for a user must not be able to mint the user a credential that outlives the app: today an app's user token is indistinguishable from the user's own session (`G/auth/PrincipalExtractor.java:61-72`). Fails closed: the method is new, so no rule admits it by accident |
| C18 | **Refresh and revocation for apps** are spec p1/09b's. An app's refresh is refused (`invalid_grant`) once its family was revoked by C10. `POST I/oauth2/revoke` authenticates an app like the token endpoint; a public app sends `client_id`. Revoking a machine token revokes its grant (`client-revoke`). | yes | One revocation model |

### Grants: list, revoke, record

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **`identity.grant` gains `grant_type`** (`text NOT NULL`, `CHECK` `authorization_code`, `password`, `jwt-bearer`, `client_credentials`). The migration backfills: `kn-module-host` grants `jwt-bearer`; grants with `code_hash` null and another client `password` (direct login); the rest `authorization_code`. New indexes: `(tenant_id, client_id, created_at DESC)` and `(tenant_id, client_id) WHERE revoked_at IS NULL`. | no | The list (C20) names how each grant was issued; the indexes serve the list and C10's revocations |
| C20 | **`GET I/connected-app-grants?filter[connectedApp]=<id>`** (kn-identity, JSON:API, `MANAGE_CONNECTED_APPS` from core's principals; the filter is required, `400` without it). Resources `connected-app-grants`: `grantType`, `scope` (array), `createdAt`, `lastIssuedAt` (the newest grant token's `created_at`), `expiresAt`, `revokedAt`, `revokeReason`, and relationships `connectedApp` and `user` (`users`: the app principal for a machine token, the person for a user token). Newest first (`sort=-createdAt`, the only sort). `filter[active]=true` keeps grants not revoked whose `expiresAt` is in the future. Cursor pages: `page[size]` 1–100 (default 25), `page[after]`, `links.next`. `GET I/connected-app-grants/{id}` shows one. No answer holds a token, a `jti` or a hash. A `filter[connectedApp]` that names no app of the caller's tenant answers `404`, and so does `GET` or `DELETE` of a grant whose `client_id` is not a `kca_` app of the caller's tenant: another tenant's grant, a platform client's (the SPA, the CLI) or `kn-module-host`'s. | yes | R10. Each issue is a row the admin can see until the sweep removes it (C24). Today's list is unpaged and never shows who the token acts for |
| C21 | **`DELETE I/connected-app-grants/{id}`** (`session-only`) revokes the grant by spec p1/09b's procedure (reason `admin-revoke`): its access tokens get markers, so the edge refuses them within about 1 s, and a refresh family ends. An already-revoked grant answers `204` too. To end every token of an app at once, the admin sets the app inactive (C10) and active again; that never revives a token (C14). | yes | R10. Today a revoke writes a Redis key nothing reads (reference finding 3) |
| C22 | **Audit** (spec p2/11, kn-identity's audit queue; new `event-types` rows in core's package, category `connected-app`). `connected-app.secret-created` and `connected-app.secret-deleted` (target the app; details the secret id, `hint` and `expiresAt`; the actor is the user). `connected-app.token-issued` (app, grant id, `jti`, `grantType`, `scope`, `exp`, the subject user), coalesced per (app, subject) over `identity.connected-apps.audit-window-seconds` with `repeats`, as spec p4/02 C25's service tokens are; the grant rows (C20) keep each issue. `connected-app.token-refused` (target the app; the error code and reason), written only when the `client_id` resolves to one of the tenant's apps and coalesced per (app, reason); a refusal for any other `client_id` writes no audit entry, only the metric and the `security` line (C23), so an unauthenticated caller cannot fill the audit log. `connected-app.grant-revoked` (grant, user, reason) for C21, and one `connected-app.grants-revoked` per C10 sweep (app, reason, count). Core audits `connected-app-principal.created`, `.grants-changed` (added and removed names), `.suspended`, `.resumed` and `.retired`; the item's own changes are its config history. No entry holds a secret, a verifier or a token. | yes (audit log) | R11, the README's Definition of done (each sign-in outcome is an audit entry). Today `performed_by` is always null and only two actions are written (reference finding 8) |
| C23 | **Metrics and logs.** `kn_identity_connected_app_tokens_total{grant_type,outcome}`, `kn_identity_connected_app_secret_checks_total{scheme,outcome}`, `kn_identity_connected_apps_reload_failed_total`, `kn_identity_connected_app_revocations_total{reason}`. `security` lines `connected_app.token_refused`, `connected_app.secret_rehashed`. A secret's `last_used_at` is stamped on a successful check at most once per hour. | no | Operations |

### The expired-grant sweep

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **`kn-identity.authorization.retention`**, a retention type (spec p3/04 C1–C7) of the `kn-identity` system module, run as spec p4/07 C21 runs kn-notify's. kn-identity's manifest (kn-protocol `modules/kn-identity/kn-module.json`) goes to `1.2.0` with `jobs: [{key: "authorization.retention", runtime: "native", timeoutMs: 600000}]`. The `job-types` row comes with kn-identity's package: `owner` `module:kn-identity`, `runsAs: system`, `timeoutSeconds` 600, no parameters and the retention output (`schemas/jobs/retention-output.v1`). The seeded `scheduled-jobs` row `authorization-retention` runs at `59 3 * * *`, `overlap: skip`, `missedRuns: once`, `active: true`, in every tenant. Core's job engine calls spec p4/04 C17's `POST /modules/kn-identity/jobs/authorization.retention` (`job-call.v1`, `Idempotency-Key` the run id) as a native call on the native address (`kn serve`'s loopback; a split stack's kn-identity internal listener), signed with the `module-call` ring; kn-identity verifies it as kn-notify does (kn-module, spec p4/07 C18) before it reads the body, and takes the tenant from the assertion. The answer and its mapping are spec p4/04 C17's. kn-identity deletes, oldest first and in spec p3/04 C4's bounded batches (`retention.batch-size`, `retention.max-batches`), each its own `TenantTx`, the grants of that tenant whose `expires_at` is before now − `identity.grant-retention.max-age-days`, revoked or not; their grant tokens go with them (`ON DELETE CASCADE`). A grant whose `expires_at` is in the future is never deleted, so a live refresh family and the rotated rows its reuse check reads stay (spec p1/09b finding 20). Dry-run selects the same way and deletes nothing. kn-module-host's own hourly `service token cleanup` (spec p4/02 C21) is unchanged. | yes | R14; spec p1/09b Q15 and finding 20; inventory row (`@Scheduled` → a visible, pausable job, dry-run a setting). kn-identity is already a system module (manifest `1.1.0`, spec p4/07 C19), so its job is a module job like kn-notify's: no new owner kind, no new call schema, and no inbound `KN_INTERNAL_TOKEN` call, which spec p4/07 C24 retired for jobs because the edge holds that token. The key follows spec p4/04 C1 (`<moduleId>.<key>`) and spec p3/04's `<area>.<log>.retention` |

### Settings and UI

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C25 | **Settings** (rule 1; spec p1/04 scopes; each a guard setting, spec p2/31 R49, so no PAT, machine token or user token of an app changes it): `identity.connected-apps.secret-default-days` (P T, 1–3650, 365), `identity.connected-apps.secret-max-days` (P T, 1–3650, 730; a tenant value may only lower the platform's), `identity.connected-apps.max-live-machine-grants` (P T, 1–10000, 100; a tenant value may only lower the platform's), `identity.connected-apps.audit-window-seconds` (P, 60–86400, 3600), `identity.grant-retention.max-age-days` (P T N, 1–3650, 30; category `retention`), `identity.grant-retention.dry-run` (P N, `true`; category `retention`). | yes | Rule 1 |
| C26 | **Admin UI** is metadata (spec p2/19, p2/41): the generated editor of `connected-apps` under the setup category `administration` ("Users and access"), with the `kn.grant-matrix` widget for `permissions`. Two new record-action components in kn-core's catalog and kn-shell, as `core.users.api-tokens` is (spec p2/01): `core.connected-apps.secrets` (lists, creates and deletes secrets; shows a new secret once with a copy button and the notice that it will not be shown again; never shows it after the dialog closes) and `core.connected-apps.grants` (lists grants, filters active ones, revokes one after confirmation). Their copy is `ui-messages` rows. The pinned kn-shell's `catalog/components.json` equals kn-core's again (`distribution.py check`). | yes | The reference's page (`UI/pages/ConnectedAppsPage/ConnectedAppsPage.tsx`) does these jobs; the editor and two actions do them without a hand-built page |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| `ip_restrictions`, `rate_limit_per_hour`, `kelta.connected-app.token-gen-rate-limit` | Stored and shown, never enforced. The principal's per-user rate limits (spec p2/18) and the token endpoint's admission apply. | reference finding 5; `ConnectedAppsPage.tsx:78` |
| `POST /api/connected-apps/{id}/tokens` (`410`) and `/rotate-secret` | A `410` stub and a route that never existed; C6 and C7 do the job | `ConnectedAppTokenController.java:81-101`; `AdminClient.ts:2094-2096` |
| `connected_app_audit` table, `GET /api/connected-apps/{id}/audit` | The audit log does it (C22), filterable by event type; today's rows cascade away with the app (reference finding 7) | `MIG/V1__baseline.sql:458-466`, `:6714` |
| `connected-app-tokens` system collection, `connected_app_token` | Grants are the token record (C19, C20) | `IntegrationSystemCollections.java:313-332` |
| `run_as_user_id`, `client_secret_enc` | Every machine app has its own principal (C14); the secret is never stored readable (C5) | `MIG/V220__module_service_principal.sql:89-103` |
| `requirePkce`, `consentRequired` flags | PKCE is always required (C9); consent is slice 09's | `MIG/V1__baseline.sql:428` |
| `auth_method` `api_key`, `app_scopes` and `connected_app_id` claims, `X-Connected-App-Id` | `service`/`app` and `client_id` say it (C12, C17) | `KeltaTokenCustomizer.java:106-162`; `G/filter/HeaderTransformationFilter.java:111-112` |
| A plain app token with no profile | Reference bug: refused `403` on every API route | reference finding 6 |
| `last_used_at` on the app, stamped at issue | Each secret's `lastUsedAt` and each grant's `lastIssuedAt` say it (C7, C20) | `ConnectedAppTokenRecorder.java:88-91` |
| `POST /oauth2/introspect` | No caller; resource servers verify against the JWKS (README → Rows moved out) | spec p1/09a §4 |
| Origin-and-path redirect match for apps with several URIs | Exact match only (C9); a looser rule is an open redirect class | `PlatformRedirectUriValidator.java:145-163` |
| Apps created by module installs | A module's install has its own principal (spec p4/02); the importer skips these rows (C8) | `MIG/V221__external_module_install.sql:18`; prod's 325 rows are almost all of this kind |

Reference bugs fixed, and therefore in §3: create was impossible (C1); rotation did not exist
(C7); revoke and deactivate ended nothing (C10, C21); scopes were never enforced (C15); a plain
app's token was refused (C12, C14); the audit had no actor (C22); `connected_app_token` was never
swept (C24).

## 5. Open questions

### Design calls (recommended; no decision needed unless Craig disagrees)

- **D1. The secret is kn-identity's, not core's vault's** (C5). kn-identity verifies it on every
  token request, owns `KN_IDENTITY_HASH_KEY` and already stores platform client secrets this way.
  The vault seals values that are opened again; this one never is.
- **D2. The secret routes live in kn-identity, on the issuer base** (C6, C7, C20, C21), as
  `I/claim-links` does and for its reason (spec p1/09a Q5): kn-identity owns the credential state,
  so the slot check and the insert are one transaction, and the secret never passes through core.
- **D3. Two secrets per app, each with an expiry** (C5–C7). The common rotation shape: add, switch,
  delete. Without an overlap every rotation is an outage.
- **D4. One grant per machine token** (C12). It lets the admin revoke one token and makes the sweep
  (C24) the only cleanup. Spec p4/02 keeps one grant per module principal, because the platform,
  not an admin, holds those tokens.
- **D5. A new `app` authentication method for user tokens** (C17). Reusing `oidc` would let any
  registered app mint the user a PAT. The checks are already written as `amr != Oidc`, so the method
  costs the edge one accepted value and kn-sdk-rust one enum member.
- **D6. Scopes are a closed set of four** (C15). Scopes are mechanism: each one needs code that
  enforces it. Slice 09 stores consent per scope over the same set.
- **D7. kn-identity runs its own retention type as a native module job** (C24), so the grant rows
  are deleted by their owner while the schedule, pause and runs stay in the one jobs view (spec
  p3/04). kn-identity is a system module already; its job is called and verified exactly as
  kn-notify's is (spec p4/07 C21), so nothing new is needed.
- **D8. Changes that take access away revoke at once** (C10): deactivate, delete, a narrower scope,
  a removed grant type. A wider change revokes nothing.
- **D9. kn-shell is in this slice** (C26) for the two record actions. The README row did not list
  it; without them no admin can mint a secret or revoke a grant from the UI.
- **D10. A secret acts with the app's grants, so minting one is bounded like granting them** (C6,
  C3a). An admin who could not give the app its grants cannot mint a secret for it, and every change
  that widens an app needs a session.

### Questions for Craig

- **Q1. A read-only API scope?** Some integrations only read. A scope such as `api.read` would need
  core to refuse every write for that token, on every route. Today no app uses scopes at all, and
  the principal's grants already decide what a machine app reads and writes. *Recommendation:* not
  in Phase 5. A machine app's grants (C13) do this job, and a read-only user token can come with
  the first tenant that needs it.
  **Decision (Craig, 2026-11-14: "i will accept your recommendations"):** as recommended; no
  read-only scope in Phase 5.
- **Q2. Secret lifetimes.** *Recommendation:* every new secret expires, by default after 365 days,
  at most after 730 (C25, tenant-adjustable within the platform's bounds). Migrated secrets keep no
  expiry until rotated. The alternative, secrets that never expire unless the admin sets a date, is
  what today's Kelta does; it leaves forgotten secrets valid for ever.
  **Decision (Craig, 2026-11-14: "i will accept your recommendations"):** as recommended; 365
  days by default, 730 at most, migrated secrets without expiry until rotated.

## 6. Test map

### Black-box (`acceptance/auth/tests/connected-apps.spec.ts`, `forSlice('p5/08')`)

| Rule | Test |
|---|---|
| C1 | `connected-apps.spec.ts › connected-apps is a config type whose clientId and principalId are read-only` |
| R1, R2, C1, C2 | `› creating an app answers a kca_ clientId and never a secret` |
| C2 | `› a write that names clientId is refused` |
| R1 | `› a member without MANAGE_CONNECTED_APPS cannot create an app` |
| C3 | `› impossible combinations are refused at their pointer` |
| C13 | `› permissions refuse a grant no service principal may hold` |
| C13 | `› permissions beyond the caller's grants are refused` |
| C3a | `› writes that widen an app need a signed-in session` |
| C14 | `› a machine app has a SERVICE principal the users API cannot change` |
| R3, C5, C6, C7 | `› a secret is shown once and never listed` |
| C6 | `› a third live secret is refused` |
| C6 | `› a public app has no secret` |
| C6 | `› a PAT cannot mint a secret` |
| C6 | `› a secret for an app with grants the caller lacks is refused` |
| C7 | `› a deleted secret is refused at once and the other still works` |
| C11 | `› discovery advertises client_credentials` |
| R4, R9, C11, C12 | `› client_credentials issues a principal token with client_secret_basic` |
| R4 | `› client_secret_post works too` |
| R4 | `› a wrong secret or an unknown client is invalid_client` |
| C11, C15 | `› a scope outside the app's machine scopes is invalid_scope` |
| R5 | `› an app without client_credentials is unauthorized_client` |
| R12 | `› an app is unknown at another tenant's issuer` |
| R9, C12, C13 | `› a machine token acts with exactly the app's grants` |
| C14 | `› a grant change applies to a live token` |
| C12 | `› a machine token cannot mint a PAT or read userinfo` |
| R10, C10, C14 | `› deactivating an app ends its tokens and reactivating revives none` |
| R10, C20 | `› each machine token is a grant the admin lists, newest first` |
| R10, C21 | `› revoking one grant ends its token only` |
| C10 | `› deleting an app ends its tokens and retires its principal` |
| R12, C6, C7, C20, C21 | `› another tenant cannot reach an app's secrets or grants` |
| R6, R7, C16, C17 | `› the code flow issues an app token for the user with auth_method app` |
| C9, C16 | `› the code flow needs PKCE and a registered redirect URI` |
| C15 | `› without the api scope a user token cannot reach the API` |
| C17 | `› an app's user token cannot mint a PAT` |
| C10 | `› deactivating a code-flow app ends its users' tokens and refresh families` |
| C10, C15 | `› narrowing an app's scopes ends its wider user tokens` |
| R6, C18 | `› a public app refreshes with client_id only` |
| R11, C22 | `› issues, refusals and secrets are audited without a secret` |
| C24, R14 | `acceptance/automation/tests/retention.spec.ts` (the `kn-identity.authorization.retention` entry of `support/retention.ts`, `needs: 'p5/08'`): `› the job-types catalog lists every retention type without parameters`, `› every tenant has one active retention job per type at its own time`, `› every retention type is dry-run by default`, `› each retention type runs to SUCCEEDED in dry-run with the shared output` |
| C1 | `acceptance/metadata-contract/` (every config type: schema, items, validator, round trip; spec p2/08, p2/31) |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C2 | `core_identity_data::connected_apps::tests::client_id_shape_and_uniqueness`; `kn_identity::clients::tests::kca_prefix_is_reserved` | kn-core, kn-identity |
| C3 | `core_identity_data::connected_apps::tests::validator_refusals` (one per code); `::redirect_uris_match_identitys_vectors` (kn-protocol's shared vectors) | kn-core |
| C3a | `kn_core::connected_apps_it::widening_needs_a_session` (each attribute, the resource route and an apply; `active: false` by PAT allowed) | kn-core integration |
| C4 | `kn_core::connected_apps_it::internal_read_loops_tenants_and_never_answers_permissions`; `::one_row_read_answers_caller_covers`; `::writes_enqueue_config_changed` | kn-core integration |
| C5 | `kn_identity::connected_apps::secret::tests::format_and_hint`, `::hmac_is_constant_time_compare`, `::slot_unique`; `kn_identity::store::tests::verifier_reads_as_secret` | kn-identity |
| C6 | `kn_identity::connected_apps::routes::tests::mint_needs_oidc_and_manage_connected_apps`, `::mint_refuses_when_caller_does_not_cover`, `::mint_reads_the_app_from_core`, `::expires_at_bounds`, `::no_store_headers`, `::secret_is_never_logged` (a capturing subscriber) | kn-identity |
| R13, C8 | `kn_identity::connected_apps::secret::tests::bcrypt_row_verifies_then_rehashes`, `::bcrypt_only_for_bcrypt_rows`, `::braced_and_bare_bcrypt_prefixes`, `::bcrypt_runs_on_the_hashing_pool_and_503s_when_full` | kn-identity |
| R8, C9 | `kn_identity::connected_apps::registry::tests::reload_only_in_handler`, `::reloaded_delivery_reloads_all`, `::failed_reload_keeps_apps`, `::platform_clients_first`, `::inactive_is_unknown`, `::maps_onto_client`, `::any_port_only_for_public_literal_loopback` | kn-identity |
| C10 | `kn_identity::it::connected_apps::deactivate_revokes_every_app_grant`, `::narrowed_scope_revokes_wider_grants`, `::lost_refresh_ends_families`, `::a_late_mint_is_revoked_by_its_own_replicas_handler`, `::startup_reconciles_a_change_made_while_down`, `::refresh_rechecks_scope_and_app` | kn-identity integration |
| C11 | `kn_identity::oidc::token::tests::client_credentials_check_order`, `::scope_defaults_to_api`, `::unknown_client_reads_and_hashes_like_a_known_one`; `kn_identity::it::connected_apps::a_mint_racing_a_suspend_never_outlives_it` | kn-identity |
| C12 | `kn_identity::connected_apps::token::tests::machine_token_claims`, `::one_grant_per_issue`, `::past_the_cap_the_oldest_live_grant_is_revoked` | kn-identity |
| C13 | `core_authz::it::connected_apps::bound_checks_only_changed_grants`, `::refusals_match_p4_03_codes`, `::manage_connected_apps_is_not_grantable`, `::dropping_a_collection_prunes_app_permissions` | kn-core integration |
| C14 | `kn_core::authz_it::connected_app_principals::lifecycle_follows_the_item`, `::only_connected_apps_writer_writes_its_rows`, `::users_api_refuses_managed_by_connected_app`, `::rename_updates_display_name`, `::each_writer_writes_only_its_own_principals` | kn-core integration |
| C15 | `kn_identity::oidc::claims::tests::aud_follows_the_api_scope`; `::unknown_scope_is_invalid_scope` | kn-identity |
| C17 | `kn_service::assertion::tests::amr_app_round_trips`, `::unknown_amr_fails_closed`; `kn_edge_core::jwt::tests::auth_method_app_needs_internal_or_portal`; `kn_core::authz_it::modules::amr_app_is_bound_by_every_pat_rule`, `::amr_app_at_each_exhaustive_match` | kn-sdk-rust, kn-edge, kn-core |
| C19 | `kn_identity::migrate::tests::grant_type_backfill` | kn-identity |
| C20, C21 | `kn_identity::connected_apps::routes::tests::grants_list_paging_and_filters`, `::revoke_is_idempotent_and_session_only`, `::other_tenant_is_404`, `::non_app_grants_are_404` | kn-identity |
| C22 | `kn_identity::connected_apps::audit::tests::issues_coalesce_with_repeats`, `::refusals_coalesce`, `::unknown_client_refusal_is_not_audited`, `::no_secret_in_any_entry` | kn-identity |
| C23 | `kn_identity::metrics::tests::connected_app_metrics_are_registered`; `kn_identity::connected_apps::secret::tests::last_used_at_at_most_hourly` | kn-identity |
| C24 | `kn_identity::retention::it::deletes_only_grants_past_the_window`, `::never_a_live_family`, `::dry_run_deletes_nothing`, `::batches_are_bounded`, `::an_unsigned_job_call_is_refused_before_the_body`; `kn/tests/identity.rs › core_runs_identity_retention_as_a_native_job` | kn-identity, kn |
| C25 | `core_settings::seed::tests::connected_app_settings_are_guards`, `::tenant_values_only_narrow` | kn-core |
| C26 | kn-shell `src/catalog/connected-apps.test.tsx` (the secret shown once; revoke confirms); `distribution.py check` (catalog skew) | kn-shell, kn-dev |

## 7. Contracts touched

kn-protocol:

- `schemas/internal/connected-app.v1.schema.json` and `openapi/internal/core.yaml`'s
  `GET /internal/connected-apps` and `GET /internal/connected-apps/{tenantId}/{appId}` (C4).
- `openapi/identity.yaml`: `connected-app-secrets` and `connected-app-grants` (C6, C7, C20, C21),
  `client_credentials` at the token endpoint (C11, C12), discovery's `grant_types_supported` and
  `scopes_supported`.
- `modules/kn-identity/kn-module.json` `1.2.0` with the `authorization.retention` job, and kn-identity's
  package with its `job-types` and `scheduled-jobs` rows (C24).
- kn-core's generated schema for `connected-apps` (spec p2/08) and its seeds (`event-types`, `setting-definitions`, `ui-messages`, `components`) land in
  kn-protocol first and are re-vendored (kn-protocol publish flow).
- The redirect-URI test vectors shared by kn-identity and kn-core (C3).
- `Amr` gains `app` wherever the assertion's `amr` enum is published (C17).

## 8. Docs to update

- kn-identity `CLAUDE.md`: the app registry and its reconciliation, the secret store, the grants
  routes, the module job; `docs/runbooks/`: rotating an app secret, revoking an app's tokens, and
  that rotating `KN_IDENTITY_HASH_KEY` invalidates every app secret.
- kn-core `CLAUDE.md`: the `connected-apps` type, the session rule (C3a),
  `PlatformWriter::CONNECTED_APPS`, the `Amr::App` mapping; `docs/jobs.md` (retention).
- kn-edge `CLAUDE.md`: the `app` method.
- kn-dev: this spec's status line; `specs/p5/README.md` row 08; the three inventory rows to
  green with their tests.
- `specs/p5/README.md` design call 1 (done in this spec's PR): a client secret is a verifier in
  kn-identity, and only provider secrets are vault credentials.
- Slice 23 (the Phase 5 gate) sets `MEMBER_TOKEN`, `DELEGATE_TOKEN`, `TENANT_B_ISSUER` and
  `TENANT_B_TOKEN` for `acceptance/auth/`, so no p5/08 case skips in the gate.

## 9. Review

### Reviewer bot (2026-11-14)

The reviewer bot read this spec and its cases against CLAUDE.md and specs p1/09a, p1/09b, p1/10,
p2/08, p3/04, p4/02, p4/03, p4/04 and p4/07. It raised 2 blockers, 10 majors and 8 minors. Every
finding is accepted except where the disposition says otherwise. None changes Craig's decisions
(Q1, Q2).

| # | Severity | Finding | Disposition |
|---|---|---|---|
| B1 | blocker | A delegated admin with `MANAGE_CONNECTED_APPS` could mint a secret for an app holding grants they lack, then act with them | Fixed: C6 reads the app from core and refuses `403` `CONSENT_EXCEEDS_CALLER` unless the caller covers its `permissions` (C4's `callerCovers`); D10; black-box case |
| B2 | blocker | A PAT or app token could add an attacker redirect URI; with no consent the code flow then leaks users' codes | Fixed: C3a (create and every widening change need `amr` `oidc`, `CONNECTED_APP_NEEDS_SESSION`), `x-kn-access` on the attributes, `MANAGE_CONNECTED_APPS` setup-grade (C1). The suggested interim per-user approval screen is not added: consent is slice 09's job, and with C3a every app is registered by a signed-in admin of the tenant, as `identity.clients` are by the operator |
| M3 | major | `permissions` and `active: true` lacked p4/03 C4's session rule | Fixed by C3a |
| M4 | major | Revocation from a diff misses changes made while kn-identity was down; refresh did not re-check scope | Fixed: C10 reconciles from state after every load, startup included, and the refresh grant re-checks |
| M5 | major | The grant routes could read or revoke non-app grants (SPA, CLI, `kn-module-host`) | Fixed: C20 answers `404` unless the grant's `client_id` is a `kca_` app of the caller's tenant |
| M6 | major | C24's `KN_INTERNAL_TOKEN` job call contradicted p4/07 C24 and C30; the type key broke p3/04's naming | Fixed differently than suggested: kn-identity is a system module already, so C24 is a native module job (`kn-identity.authorization.retention`, manifest `1.2.0`), called and verified as kn-notify's is. No new ring, owner kind or call schema |
| M7 | major | Registry-fed resolution against tests that mint right after create | Fixed: C6 reads the app from core; C9 states when a change takes effect; the cases wait (`machineToken`, `codeAppKnown`) |
| M8 | major | Unauthenticated refusals could flood the audit log | Fixed: C22 audits a refusal only for a `client_id` that resolves to an app; others are a metric and a `security` line |
| M9 | major | `amr != Oidc` claim incomplete: exhaustive matches and assertion consumers | Fixed: C17 names each match's mapping and the rollout order |
| M10 | major | The revoke case could pick the wrong grant; the ordering check used `>=` | Fixed: the cases wait 1.1 s between mints, pick by list position and compare strictly |
| M11 | major | C10 untested end to end | Fixed: two code-flow cases (deactivate; narrowed scopes), each checking the access token and the refresh family |
| M12 | major | No black-box case for the grant bound or cross-tenant `404`; key cases skip | Fixed: three cases (`DELEGATE_TOKEN`, `TENANT_B_TOKEN`); §8 has slice 23 set every optional variable so none skips in the gate |
| m13 | minor | Loopback any-port and `localhost` contradicted p1/09a finding 19 | Fixed: literal IPs only (C3); any port only for a `public` app (C9) |
| m14 | minor | C14 conflicted with p4/02 C14/C15; dropped collections left stale `permissions` entries | Fixed: C14 amends p4/02 explicitly; C13 prunes `permissions` on a collection or field delete |
| m15 | minor | Rotating `KN_IDENTITY_HASH_KEY` kills every app secret; tenant could exceed the max days | Partly: the key rotation is documented (C5, §8 runbook), as for platform client secrets, with no `key_id` column; C25's tenant value may only lower the platform's |
| m16 | minor | One grant per token grows without bound | Fixed: `identity.connected-apps.max-live-machine-grants` (C12, C25); past it the oldest live grant is revoked (`grant-limit`) |
| m17 | minor | Mint route not tagged `credential-issuance`; two weak assertions | Fixed: C6 tags it; the machine-token case drops the vacuous secret-mint check |
| m18 | minor | Timing tells valid client ids; bcrypt CPU | Fixed: C11 reads and hashes for an unknown client too; C8 runs bcrypt on p1/09a's pool with `503` when full |
| m19 | minor | `scopes_supported`, CORS for browser public apps, call deadlines, README design call 1 | Fixed: C11 (`scopes_supported`), C16 (browser apps are slice 11's), C4 (deadlines and caps), README design call 1 amended in this PR |
| m20 | minor | `Secret<String>` wording; audit target of secret entries | Fixed: C5, C22 |
