# P8.03 — Native sign-in: the native public client, DPoP-bound refresh, device sessions and the watch hand-over

> **Status:** 🟢 Built, 2026-11-30. PR 1 (server and web: kn-identity, kn-protocol, kn-shell, the
> acceptance suites; kelta-io/kn-dev#885), PR 2 (the Apple app: KeltaKit `Auth/`, `KeltaKitTesting`,
> the menu actions, the hygiene rules, the XCUITest flows; kelta-io/kn-dev#887) and PR 3 (the
> watch, §2.H, with p8/02 PR 4 in kelta-io/kn-dev#898) are merged, each after Craig's review; what
> PR 3 moved is under §9. The app's unit and UI tests run in the `Apple` CI job. The black-box cases
> tagged `forSlice('p8/03')` pass on a local test stack (2026-11-30, p8/02 §7 → The black-box run):
> the identity suite's 34 (`native-client.spec.ts`, `device-grant.spec.ts`,
> `device-sessions.spec.ts`, the P8.03 cases of `refresh.spec.ts` and `revocation.spec.ts`) and
> `acceptance/ui/tests/end-user/device-sessions.spec.ts`. The run corrected one case: `› a password
> change revokes the native family` changed the password with the native family's own token, which
> the change keeps (`UserExcept`, R11); it now changes it from a web sign-in. No stack runs at
> `KN_PHASE=8` yet, so no CI run repeats them. §5 answered by Craig (2026-11-28), each as recommended. Security
> slice (rule 10): every PR waits for Craig, and the spec gets the reviewer bot.
> **Repos:** kn-dev (`kn-identity/`, `kn-protocol/`, `kn-apple/`, `kn-shell/`, `acceptance/`,
> `scripts/`) · **Extractor session:** the session that adds this file · **Implementer session:**
> a different session (CLAUDE.md → Spec workflow)
> **Reference:** `kelta-io/kelta` at `0e1bb42b5ef207dc379b4ac95e8a5a190177e12c`, for the user's
> jobs only. Today's Kelta has no native client: its Capacitor shell signs in through the same
> SPA flow in a WebView (`kelta-ui/app/src/push/deviceRegistration.ts` is the only native hook).
> This spec keeps the job (sign in on a phone, stay signed in, sign out, see where you are signed
> in) and none of the shapes. Every claim about kn-dev was checked at `c32fe85d`.

## 0. Where this sits

This is workstream **W7** of the "one UI from metadata on every host" plan (spec
ops/ui-portability → Scope, H8). Spec p8/02 (the apple renderer) is its consumer and lists what it
needs in its §9 paragraph on native auth; §2 below covers each bullet (the map is at the end of
§2). The other hard dependency of p8/02, the shared UI core (`p2/46-ui-core`, W3), is being written
in parallel and is not on `main` at `c32fe85d`. This slice does not depend on the core: the Auth
port is a host port (p8/02 C2), called by the core through a uniffi foreign trait whose Swift
shape p8/02 PR 1a already declares (`kn-apple/Sources/KeltaKit/Ports/AuthPort.swift`). §2.F
defines the port contract here; p2/46 binds it to uniffi unchanged.

**What already exists, and is reused as it is**

| Piece | Where | Used here for |
|---|---|---|
| Authorization code with PKCE `S256`, required for public clients | `oidc/authorize`, `oidc/token`; `clients::problems` | the native code flow |
| The `iss` authorization response parameter (RFC 9207) | `oidc/mod.rs` discovery: `authorization_response_iss_parameter_supported: true` | mix-up defence across workspaces |
| Refresh tokens in the token answer's body, rotation under the user lock, reuse revoking the family, `invalid_grant` vs `503` | `oidc/refresh` (p1/09b; p5/19 C11 for the CLI) | the native family |
| The tenant's `identity.refresh.idle-timeout-seconds` (30 d) and `max-age-seconds` (90 d), shortened only | `refresh::lifetimes` | the native family's limits (§5 Q1) |
| RFC 7009 revocation, the whole grant revoked | `oidc/revocation` | sign-out |
| A grant with no browser session | p5/11's link-code grants | the native and device grants (R11) |
| The caller's own resources on the issuer base as JSON:API, user code-flow token only | `I/app-consents` (p5/09) | `I/device-sessions` (§2.C) |
| The revoke procedure, `KN_REVOCATIONS` markers, the audit queue and its lanes | `store/revoke`, `audit` (p2/11) | every new way a grant ends |
| The CLI's client-side rules: issuer from platform config, issuer pinning, a refresh lost in flight never retried blind, a failed write revokes | p5/19 C1, C2, C16, C17 | the app's Auth port (§2.G) |
| `native.apple.app-ids` (p8/02 R51) | defined by p8/02 PR 2 or by this slice, whichever lands first (§7) | the redirect scheme (R3) |

### Terms

| Term | Meaning |
|---|---|
| native client | the seeded public client `kelta-native` (R1): the Apple app now, the Android app later, the watch through the device grant. |
| app scheme | the private-use URI scheme of one native app build: its bundle id (Apple) or package name (Android), lower-cased (R3, RFC 8252 §7.1). |
| DPoP key | a P-256 key pair made on the device in secure hardware, one per workspace, never exported (R30). Its JWK thumbprint (RFC 7638) is the `jkt`. |
| bound family | a refresh family whose grant records a `jkt`: every use of its refresh tokens needs a DPoP proof (RFC 9449) by that key. |
| device session | one live grant with refresh tokens of a first-party client, as the user sees it in the account pages (§2.C). |
| workspace key | `https://<host>/<slug>` as `parseBaseUrl` spells it (p8/02 R57). |

## 1. Scope

Inventory rows: `identity.native-auth` (new), `identity.device-sessions` (new),
`identity.refresh-rotation` (the bound family's retry, R9), `identity.sessions-signout` (new
revoke reasons), `shell.native-apple` (sign-in, sign-out, switch workspace), `shell.pwa-native`
(note only).

The slice makes a signed-in native session work on every Kelta Next deployment, with no deploy
and no per-tenant code:

- **kn-identity:** a native public client profile (R1–R15): a private-use redirect derived from
  the platform's app-id settings, PKCE `S256`, refresh tokens in the body bound to a device key
  with DPoP, a safe retry of a lost rotation, and grants not tied to a browser session. Also the
  device authorization grant (RFC 8628) for the watch (R16–R20), the caller's device sessions with
  revoke and "sign out everywhere", an admin's revoke (R21–R25), and their audit events.
- **kn-apple:** sign-in in the system browser session (`ASWebAuthenticationSession`), the keychain
  record and Secure Enclave key per workspace, the Auth port with single-flight refresh, sign-out
  with revocation, multi-workspace and multi-window sessions, the watch hand-over, and a test
  double (R26–R47).
- **kn-shell:** the account page `core.account.devices`: device sessions, "Sign out everywhere"
  and the device approval form; the admin's "Sign out everywhere" on a user (R51–R53).

No gate suite moves. The slice adds `acceptance/identity` cases (the token endpoint, DPoP, the
redirect allow-list, the device grant, device sessions), kn-identity unit and integration tests,
KeltaKit unit tests and XCUITest flows, and an OpenID conformance re-run.

**Not in scope:** the Android and desktop apps (their slices use this contract, R29); DPoP on
resource requests at the edge (C3, later); passkeys as a sign-in method (p5 Q3: a later
`auth-methods` kind; R28 says how they will reach native sign-in for free).

## 2. Behavior to keep (the contract this slice builds)

Paths: `I` is a tenant's issuer, `{issuerBase}/{slug}`. kn-identity code paths are under
`kn-identity/crates/kn-identity/src/`; app paths under `kn-apple/`.

### A. The native client (kn-identity)

| # | Rule | Source |
|---|---|---|
| R1 | **The client is data.** The seed of `identity.clients` gains `kelta-native`: `type: public`, `redirectRule: native-app-scheme`, `redirectUris: []`, scopes `openid profile email`, `requirePkce: true`, `accessTokenTtlSeconds: 900`, `idTokenTtlSeconds: 1800`, `apiAccess: true`, `refreshTokens: true`, `refreshTokenCookie: false`, `firstParty: true`, and three new fields: `requireDpop: true`, `deviceGrant: true`, `browserSessionBound: false` (R11). No post-logout redirect. An install whose stored `identity.clients` overrides the seed adds the entry with `kn config` (runbook line in `kn-identity/.claude/docs/native.md`); the client id the app uses comes from `shell-config.v1`'s new optional `nativeClientId` (default `kelta-native`, R26), so an operator may rename it. | rules 0, 1; p5/19 C11 |
| R2 | **The validator** (`clients::problems`) adds: `native-app-scheme` needs a public client with `requireDpop`, `refreshTokens`, no `refreshTokenCookie` and empty `redirectUris`; `deviceGrant` needs a public client with `requireDpop` and `refreshTokens`; `requireDpop` needs a public client; `browserSessionBound: false` needs `requireDpop`. Existing clients default to `requireDpop: false`, `deviceGrant: false`, `browserSessionBound: true`, so nothing seeded today changes. `clients.v1.schema.json` gains the fields and the rule value. | p1/09a → Clients |
| R3 | **The redirect is the app scheme, nothing else.** Under `native-app-scheme` a `redirect_uri` is allowed only when it is exactly `<scheme>:/<slug>/auth/callback` (one slash, no authority, no query, no fragment; RFC 8252 §7.1), where `<scheme>` is: <ul><li>for each `<TEAMID>.<bundle id>` of the platform setting `native.apple.app-ids`, the bundle id lower-cased;</li><li>for each package name of the platform setting `native.android.app-ids` (new, unique array, seeded `[]`, scope platform, visibility `server`), the package lower-cased.</li></ul> A scheme must match `^[a-z][a-z0-9.+-]*$` and hold a `.` (a reverse domain name), else that entry is skipped with an ERROR line. `<slug>` is the issuer's tenant. The match is on the raw string, as `exact` does. kn-identity reads both settings from its settings registry, changed only in its `ConfigChanged` handler (rule 3), so an operator who builds their own app adds its id and it signs in with no deploy. An unlisted scheme, an `https` URI, a loopback URI or any other spelling is the authorization endpoint's `400` page, never a redirect. | RFC 8252 §7.1; rules 1, 3; p8/02 R51 |
| R4 | **The authorization request** of a `requireDpop` client must carry `dpop_jkt` (RFC 9449 §10): a base64url SHA-256 thumbprint, 43 characters. Missing or malformed is `invalid_request` to the (now checked) redirect URI. The pending request stores it, and the code inherits it. PKCE is `S256` only (unchanged: `plain` is refused for every client). | RFC 9449 §10; p1/09a |
| R5 | **The authorization response** carries `iss` (RFC 9207, today's behaviour) and `state`. Nothing new; the app checks both (R27). | RFC 9207 |
| R6 | **Code redemption** for a `requireDpop` client needs a valid DPoP proof (R7) whose key's thumbprint equals the code's `dpop_jkt`, else `400` `invalid_dpop_proof` (no proof, a bad proof) or `invalid_grant` (another key; the code is spent and its grant revoked as `code-reuse`, as a second redemption is today). The grant records `dpop_jkt`. The answer is today's body for a refresh client: `access_token`, `token_type: "Bearer"`, `expires_in`, `scope`, `id_token`, `refresh_token`. The access token stays a bearer token (C3); only the refresh family is bound (RFC 9449 §5 allows a `Bearer` access token with a bound refresh token for a public client). | RFC 9449 §5 |
| R7 | **The DPoP proof check** (`oidc/dpop`, new; RFC 9449 §4.3), in this order, each failure `400` `invalid_dpop_proof` with one generic description: exactly one `DPoP` header; a compact JWS with header `typ: dpop+jwt`, `alg: ES256` (the only value; discovery's `dpop_signing_alg_values_supported: ["ES256"]`), and `jwk` a public P-256 key with no private member; the signature verifies with that key (kn-jose, `aws-lc-rs`); claims `htm` = `POST`, `htu` = the endpoint's public URL (the issuer's own spelling, no query or fragment), `iat` no more than `identity.dpop.proof-max-age-seconds` (platform, default 60, 10–300) in the past and 5 s in the future on the service clock, `jti` 16–64 characters; no `ath` at the token endpoint. Then the `jti` is taken once: `KN_IDENTITY_CHALLENGES` key `p.<sha256(jti)>`, TTL twice the max age, created with an expected-absent write; a replay is `invalid_dpop_proof`; a KV failure is `503` `temporarily_unavailable` and spends nothing. No server nonce (`DPoP-Nonce`) is sent: the one-use `jti` and the 60 s window are the replay bound (C4). | RFC 9449 §4.3, §11.1 |
| R8 | **The refresh grant of a bound family** needs a proof (R7) by the family's key. No proof or a bad proof is `invalid_dpop_proof` and spends nothing. A valid proof by **another key** on a live, unspent token means the token left its device: the grant is revoked (`dpop-mismatch`) under the user lock like a reuse, with `token.dpop-mismatch` on the audit queue (`containment` lane) and WARN `refresh.dpop_key_mismatch`; the answer is the dead `invalid_grant` body. This check runs at step 6 of the refresh grant (`.claude/docs/refresh.md`), before the user check; step 9 re-checks nothing new, since the key is the grant's. A family without `dpop_jkt` behaves exactly as today. | RFC 9449 §5; p1/09b C1 |
| R9 | **A lost rotation is retried safely, for a bound family only.** When a spent token is presented with a valid proof by the family's key, its successor generation has never been presented (its `rotated_at` is null), and the successor was issued less than `identity.refresh.retry-window-seconds` ago (platform, default 300, 0–3600; 0 turns the retry off): the successor is marked superseded (`superseded_at`, spent, never accepted again) and the grant rotates again from it, under the user lock, to generation + 1. The answer is a normal rotation; `identity_refresh_total{outcome="retried"}` counts it, with no audit event. In every other case a spent token is reuse, as today (R8 of p1/09b: the family is revoked). Only the device that holds the key can trigger a retry, and only until its successor is used, so a copied token still revokes the family. | RFC 9700 §4.14.2 (rotation and lost answers); p5/19 C17 |
| R10 | **Lifetimes.** The native family follows the tenant's `identity.refresh.idle-timeout-seconds` and `max-age-seconds` with the shortening rule (`refresh::lifetimes`, unchanged), and the client's `accessTokenTtlSeconds` (900). No new lifetime setting (§5 Q1, Craig 2026-11-28: the tenant's existing limits). | p1/09b C3 |
| R11 | **Not bound to a browser session.** A grant of a client with `browserSessionBound: false` records no `session_sid`, even though the code came from a browser session. So signing out of the web in the system browser (end-session) does not end the app's session, and a reuse in the app does not end the browser session. Everything else ends it, through the revoke procedure under the user lock: the idle or absolute limit, `/oauth2/revoke`, reuse, `dpop-mismatch`, a password change (the change's `UserExcept`/`User` selectors), the user or tenant leaving `ACTIVE`, a device-session delete (R22) and "sign out everywhere" (R23). The browser session itself is unaffected by the code redemption. | p1/09b → Ends when; p5/11 (grants without a session) |
| R12 | **What a grant records for its listing.** Code redemption and the device grant's redemption store, on the grant: `user_agent` (the request's `User-Agent`, at most 256 bytes cut at a character boundary, control characters replaced by U+FFFD; the app's is p8/02 R20's app, version and OS, with no device id) and `last_used_at` (the redemption, then each rotation, on the database clock). Neither is in a token, a log line or an event payload beyond the audit event's existing `client.userAgent`. Migration `0016_native_auth.sql` adds `grant.dpop_jkt`, `grant.user_agent`, `grant.last_used_at`, `grant_token.superseded_at`, the grant type `device_code` and the revoke reasons `dpop-mismatch`, `user-revoke`, `admin-revoke`, `signed-out-everywhere`, `device-code-reuse`. Existing grants get `last_used_at` = their newest generation's `created_at`. | rule 4 (tenant tables, RLS) |
| R13 | **Revocation** (`POST I/oauth2/revoke`, RFC 7009) is unchanged: the native client sends `token` (its refresh token, live or spent) with `client_id`; no DPoP proof is needed (revoking a stolen token harms only its thief); the whole grant ends (`client-revoke`); the answer is `200`. | RFC 7009; p1/09b C9 |
| R14 | **Discovery** adds `dpop_signing_alg_values_supported: ["ES256"]` and `device_authorization_endpoint` (`I/oauth2/device_authorization`), and `grant_types_supported` adds `urn:ietf:params:oauth:grant-type:device_code`. The OpenID conformance job runs again (`kn-identity/CLAUDE.md` → Keep the conformance job true). | RFC 8414; RFC 8628 §4 |
| R15 | **No CORS change.** Native requests are not browser requests: no `Origin` rule applies to a client without `refreshTokenCookie`, and no origin is added to `identity.cors.allowed-origins`. | p1/09b C19 |

### B. The device authorization grant, for the watch (kn-identity)

| # | Rule | Source |
|---|---|---|
| R16 | **`POST I/oauth2/device_authorization`** (RFC 8628 §3.1, form-encoded, `Cache-Control: no-store`): `client_id` of a client with `deviceGrant` (else `401` `invalid_client`), `scope` (a subset of the client's, else `invalid_scope`), and `dpop_jkt` (R4's rule, required by `requireDpop`). The answer (§3.2): `device_code` (32 bytes of OS randomness, base64url), `user_code` (8 characters of `BCDFGHJKLMNPQRSTVWXZ`, shown `XXXX-XXXX`, §6.1), `verification_uri` (`{platform.ui-base-url}/{slug}/account/devices/approve`, R53), `verification_uri_complete` (the same with `?code=XXXX-XXXX`), `expires_in` (`identity.device-code.ttl-seconds`, platform and tenant, shortened only, default 600, 60–1800) and `interval` (`identity.device-code.interval-seconds`, platform, default 5, 1–60). Both codes are stored only as SHA-256 (`KN_IDENTITY_PENDING` keys `dc.<sha256(device_code)>` and `uc.<sha256(normalized user code)>`, TTL `expires_in`), with the client, scope, `dpop_jkt` and state `pending`. A user-code collision draws again. The edge's rate admission covers the route like the token endpoint. | RFC 8628 §3.1–3.2, §6.1 |
| R17 | **Approval is a JSON:API command**, `POST I/device-approvals` (rule 2; `type: device-approvals`, attributes `userCode`, `decision` `approve` \| `deny`), on a user's code-flow access token of a `firstParty` client (the shell's or the native app's: `amr` not `delegated`, no `act`; anything else is `403` `FORBIDDEN`). The user code is normalized (upper-case, the dash and spaces dropped). An unknown, expired or already decided code is `404` `DEVICE_CODE_NOT_FOUND`. Failures count per user: more than `identity.device-code.max-failed-approvals` (default 5) in `identity.device-code.failure-window-seconds` (default 600) answers `429` `RATE_LIMIT_EXCEEDED` with `Retry-After`. A decision moves the KV entry from `pending` to `approved` (with the user id, tenant and the caller's grant's `auth_time` and `amr`) or `denied`, by compare-and-swap. The answer is `201` with a `device-approvals` resource: `clientName`, `decision`, `decidedAt`, never a code. `device-authorization.approved` or `.denied` goes on the audit queue. | RFC 8628 §3.3 (the user interaction is the server's choice); p5/09 (the caller rule) |
| R18 | **The token endpoint's device grant** (`grant_type=urn:ietf:params:oauth:grant-type:device_code`, `client_id`, `device_code`, a DPoP proof by the authorization's key, R7): `authorization_pending` while pending; `slow_down` when polled sooner than `interval` after the last poll (the interval then grows by 5 s for that code, §3.5); `access_denied` after a deny; `expired_token` after `expires_in`; `invalid_grant` for an unknown code or another client's; `invalid_dpop_proof` for a missing or bad proof, `invalid_grant` for another key. After an approval: one redemption by compare-and-swap (`approved` → `redeemed`); the user check against core (the user `ACTIVE`, the tenant routable); then, under the user lock, a new grant (`grant_type` `device_code`, no `session_sid`, `dpop_jkt`, R12's fields, `auth_time` and `amr` from the approval) and today's token answer. A second redemption is `invalid_grant` and revokes the grant (`device-code-reuse`). | RFC 8628 §3.4–3.5 |
| R19 | The device grant is only for clients with `deviceGrant`. No other client may use `device_code`, and the public token endpoint's other grants are unchanged (`unsupported_grant_type` for anything else). | p5/08 C11 |
| R20 | A device grant is a device session like any other (R21): listed, revoked and ended by the same events (R11). | — |

### C. Device sessions (kn-identity)

| # | Rule | Source |
|---|---|---|
| R21 | **`GET I/device-sessions`** (JSON:API, `x-kn-caller: member`, `Cache-Control: no-store`): the caller's live grants that have refresh tokens, of `firstParty` clients (the web shell, the CLI, the native app and the watch: §5 Q4, Craig 2026-11-28; connected apps stay in `I/app-consents` and `I/connected-app-grants`). Attributes: `clientId`, `clientName`, `userAgent`, `createdAt`, `lastUsedAt`, `expiresAt` (the family's end), `current` (true for the grant of the caller's own token). Sort `-lastUsedAt` only (ties `-id`); pages by cursor (`page[after]`, `page[size]` 1–100, default 25), as `I/app-consents`. Caller: a user's code-flow token (`403` otherwise). `filter[user]=<id>`: another user of the tenant needs `MANAGE_USERS` (core's admission, as `I/account-unlocks`), else `404` for the whole list (no enumeration). `GET I/device-sessions/{id}`: one, same rules. | p5/09 C11, C12 (`app-consents.yaml`) |
| R22 | **`DELETE I/device-sessions/{id}`** ends one: in one `TenantTx` under the owner's user lock, the revoke procedure on `Grant(id)` (`user-revoke`, or `admin-revoke` when the caller is not the owner). For a grant with a `session_sid` (the web shell's), that browser session ends too: `Session(sid)` and its purge, as end-session does, so the shell cannot silently mint a new grant from it. `204`. The caller's own current grant may be deleted (it signs that client out). Another user's without `MANAGE_USERS`, another tenant's, an unknown or an ended one: `404`. | p1/09b → revoke procedure |
| R23 | **`POST I/user-sign-outs`** ("sign out everywhere", JSON:API, `type: user-sign-outs`, attribute `userId`): the caller's own id, or another user's with `MANAGE_USERS` (else `404`). Under the user lock: every grant of the user (`User` selector, reason `signed-out-everywhere`), every browser session purged. Self-service keeps the caller's current grant (`UserExcept`, like a password change) unless `includeCurrent: true`. `201` with `grantsRevoked` and `sessionsEnded`. | reference job: `POST /internal/tenants/{tenantId}/users/{userId}/revoke-sessions` (not ported by p1/09b; this is its user-facing job) |
| R24 | **Audit events** through kn-identity's audit queue and outbox (rule 8; p2/11): `device-session.revoked` (`ordinary`; target `grant`; details `clientId`, `reason` `user`\|`admin`), `user.signed-out-everywhere` (`ordinary`; target `user`; details `grantsRevoked`, `sessionsEnded`, `byAdmin`), `device-authorization.approved` and `.denied` (`ordinary`; target `oauth-client`), `token.dpop-mismatch` (`containment`, warning; details `clientId`, `grantsRevoked`). Each gets an `event-types.v1.yaml` entry with `readPermission: MANAGE_USERS` and an example. No event holds a token, a code, a thumbprint or a proof. | p2/11 |
| R25 | **Metrics:** `identity_refresh_total{outcome}` gains `retried` and `dpop_mismatch`; new `identity_dpop_proofs_total{outcome}` (`ok`, `invalid`, `replayed`), `identity_device_codes_total{outcome}` (`issued`, `approved`, `denied`, `expired`, `redeemed`). No label holds a user, client secret or code. | p1/09b → Logs and metrics |

### D. Sign-in in the app (kn-apple)

| # | Rule | Source |
|---|---|---|
| R26 | **Before the browser opens:** after R57 of p8/02 (the workspace URL and `shell-config.v1`), the app reads `<issuer>/.well-known/openid-configuration` with a 10 s timeout and refuses (`shell.native.signIn.issuerMismatch`) a document whose `issuer` differs from `{issuerBase}/{slug}`, whose endpoints are not `https` (loopback `http` in Debug only, R20 there), or whose `dpop_signing_alg_values_supported` lacks `ES256`. The client id is `shell-config.v1`'s `nativeClientId`, else `kelta-native`. | p5/19 C2 |
| R27 | **The code flow.** The app makes the workspace's DPoP key (R30), a PKCE verifier (32 bytes from `SecRandomCopyBytes`, `S256` challenge), a `state` and a `nonce` (16 bytes each), all in memory. It opens `ASWebAuthenticationSession` at the authorization endpoint with `client_id`, `response_type=code`, `scope=openid profile email`, `redirect_uri=<app scheme>:/<slug>/auth/callback`, `code_challenge`, `code_challenge_method=S256`, `state`, `nonce` and `dpop_jkt`. Its callback is `.customScheme(<app scheme>)`, so only this session receives the redirect. On the callback the app requires `state` equal and `iss` equal to the issuer (RFC 9207), then redeems the code (R6) with a proof and a 10 s timeout. It checks the ID token's `iss`, `aud` (its client id), `nonce`, `exp` and `iat` (received over TLS from the token endpoint, OIDC Core §3.1.3.7 lets it skip the signature; it still verifies it against `jwks_uri` when the key set is already cached). An `error` callback shows the issuer's message key, never the raw description. Cancel returns to the workspace screen. | RFC 8252 §6, §7.1, §8.1; RFC 9207 |
| R28 | **SSO, MFA, federation and passkeys are the issuer's.** The app never draws a sign-in form and never sees a password, a TOTP code or a passkey assertion. Every method of the tenant's sign-in data (p5/02), the MFA step (p5/05), OIDC federation (p5/06) and magic links (p5/10) run in the browser session exactly as on the web. A later passkey kind (p5 Q3) works there with no app change, because the browser handles WebAuthn for the issuer origin. The session is **not ephemeral** (`prefersEphemeralWebBrowserSession = false`, §5 Q2, Craig 2026-11-28: a shared browser session), so an existing issuer or IdP session in the system browser signs in with one tap. "Sign in as someone else" adds `prompt=login`. The `webcredentials` entry of the association file (p8/02 R51) is not needed for this flow; it stays for a later native passkey UI. | p5/02, p5/05, p5/06, p5/10 |
| R29 | **Android, at contract level** (so its slice needs no server work): Custom Tabs (the AndroidX Auth Tab where available) instead of `ASWebAuthenticationSession`, redirect `<package>:/<slug>/auth/callback` registered through `native.android.app-ids` (R3; no App Links and no `assetlinks.json` are needed for sign-in), the DPoP key in the Android Keystore (StrongBox when present), the refresh token in an item encrypted by a Keystore key with `setUserAuthenticationRequired(false)` and no backup (`android:allowBackup` excludes it). Every server rule of §2.A–C applies unchanged. A desktop app (Windows, Linux) is RFC 8252 §7.3 loopback, which needs its own client (`loopback-tenant-callback` plus `requireDpop`); its slice adds that seed entry, as data. | RFC 8252 §7.1, §7.3 |

### E. Storage on the device (kn-apple)

| # | Rule | Source |
|---|---|---|
| R30 | **The DPoP key** is a `SecureEnclave.P256.Signing.PrivateKey` (CryptoKit), one per workspace (two workspaces never share a key, so they are unlinkable by key), made at sign-in and deleted with the record. Its `dataRepresentation` (an enclave-wrapped blob, useless on any other device) is kept in the workspace's keychain record. Without a Secure Enclave (only the Simulator, since every Mac that runs macOS 26 has one) Debug builds use a software P-256 key in the same record; Release builds refuse to sign in (`shell.native.signIn.noSecureHardware`). | RFC 9449 §2; rule 5's intent |
| R31 | **One keychain record per workspace:** a generic password item, service `<bundle id>.session`, account the workspace key, data a JSON object `{v: 1, issuer, clientId, refreshToken, dpopKey, refreshExpiresAt}`. Attributes: `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, `kSecAttrSynchronizable` false, and on macOS `kSecUseDataProtectionKeychain` true. The item uses the app's own default access group and **no shared group**: the Notification Service Extension needs no token (p8/02 R53), and the watch has its own session (§2.I). | Apple keychain services |
| R32 | **The access token lives in memory only**, in the workspace's `WorkspaceAuth` actor (R35). Codes, verifiers, `state`, `nonce`, proofs and the ID token are in memory and dropped after use. No token or code is written to `UserDefaults`, a file, a cache, the pasteboard, a URL (the realtime socket's token is a header, p8/02 R48), a log, a crash annotation or an analytics event. The ID token's claims the app shows (name, email) come from the manifest's caller, not from a stored token. | p8/02 R21 |
| R33 | **Wipe.** The record and its key are deleted at sign-out (R34), at workspace removal, on `invalid_grant`, on `unauthorized()` (R37), and on a moved issuer (R43). **At the first launch after an install** (no `DeviceKey.installMarker` in the app's `UserDefaults` suite) the app deletes every item of its service before reading any, because iOS keeps keychain items after an app is deleted. | p5/19 C17 |
| R34 | **Sign-out** (`shell.sign-out`, p8/02 R17), in order: delete the push registration (`DELETE /api/push-devices/{id}`, p8/02 R54) with the current access token; `POST` the refresh token to `revocation_endpoint` (10 s timeout, R13); then wipe (R33), always, whatever the two calls answered. When the revocation could not be sent (no network, a timeout, a `5xx`), the app keeps one `revoke-pending` item (same attributes, data the refresh token and the issuer only) and sends it at the next launch or foreground with a network, deleting it after any `200` or `400`. It is never used to refresh. Sign-out closes the workspace's windows' sessions and shows the workspace screen. | RFC 7009; p8/02 R54 |

### F. The Auth port (kn-apple)

| # | Rule | Source |
|---|---|---|
| R35 | **`WorkspaceAuth`**, one actor per workspace key, implements `AuthPort` (p8/02 R21). Its contract, which p2/46 carries over uniffi as a foreign trait unchanged: <ul><li>`accessToken() async throws(AuthError) -> String`: the in-memory token when it expires more than the skew from now (60 s, or a quarter of its lifetime when that is shorter), else the result of a refresh;</li><li>`rejected(token:) async throws(AuthError) -> String` (new, called by the host's HTTP port on a `401`, R36): when `token` is still the current one, one forced refresh; when a newer token exists, that one;</li><li>`unauthorized() async`: the session ends (R37).</li></ul> `AuthError` gains `unavailable` (no network, a timeout, a `503`: the screen keeps its last answer, p8/02 R47) beside `signedOut`. | p8/02 R21; `@kn/sdk` http |
| R36 | **Single flight.** At most one refresh per workspace runs at a time: the actor holds the in-flight `Task`, and every caller (each window's sessions, the realtime socket, push registration) awaits that one. The refresh is one `POST` to the token endpoint, `grant_type=refresh_token`, with a proof (R7) and a 10 s timeout (rule 8), inside `beginBackgroundTask` on iOS so a backgrounded app does not lose the answer. Outcomes: <ul><li>`200`: the new refresh token is written to the keychain **before** the new access token is used. A failed write revokes the new refresh token (R13) and wipes (p5/19 C17).</li><li>`invalid_grant` or `invalid_client`: `signedOut`; wipe; sign-in shows in every window of the workspace.</li><li>`503`, a timeout or a lost connection: `unavailable`; the record stays. The next refresh presents the same token, which R9 accepts as a retry while its successor is unused.</li><li>`invalid_dpop_proof`: one new proof and one retry (a clock step), then `unavailable`.</li></ul> | p5/19 C16, C17; R9 |
| R37 | **A `401` after a refresh ends the session.** The HTTP port (`WorkspaceHttp`) answers a `401` by calling `rejected(token:)` with the token it sent and resending once with the result. A second `401` calls `unauthorized()`: the record is wiped (no revocation call, the token is already refused), every window of the workspace shows sign-in, and the core gets the `401` for its error state. The core itself retries nothing (p8/02 R21). The realtime socket's `4001` close (realtime.v1: re-authenticate) calls `rejected(token:)` and reconnects once; a second `4001` on the new token calls `unauthorized()`. | p8/02 R21, R48 |
| R38 | **The offline start** (p8/02 R47): with a record and no network the app starts on the last workspace, the chrome and the offline banner, and attempts no refresh until `NWPathMonitor` reports a path; then it refreshes once. A network error never deletes the record. A refresh token past `refreshExpiresAt` is wiped without a request. | p8/02 R47 |
| R39 | **No token in logs or URLs, enforced.** `scripts/apple_hygiene.py` (Guards) refuses, under `kn-apple/Sources/KeltaKit/Auth/`, any `print`, `debugPrint`, `dump`, `NSLog`, `os_log`, `Logger` or `import os`; and anywhere in `kn-apple/`, a `URLQueryItem` named `access_token`, `refresh_token` or `code_verifier`. R63 of p8/02 gains one exception: `JSONDecoder` and `JSONSerialization` are allowed in `Sources/KeltaKit/Auth/` (the OAuth and JOSE wire), as in `Wire/`. | p8/02 R63 |
| R40 | **Timeouts** (rule 8): discovery, token, revocation, device authorization and approval calls 10 s each; the device grant's poll follows `interval` and stops at `expires_in`; `ASWebAuthenticationSession` has no timeout of its own (the issuer's pending request expires, `identity.authorize.pending-ttl-seconds`). | rule 8 |
| R41 | **Test doubles**, in a new library target `KeltaKitTesting` (linked by `KeltaKitTests` and the `Kelta` app's Debug configuration only): <ul><li>`StubAuth`, an `AuthPort` with scripted tokens and outcomes that counts refreshes, rejections and `unauthorized()` (replacing `Tests/KeltaKitTests/Support.swift`'s fixed-token stand-in);</li><li>`FixtureIssuer`, a `URLProtocol` issuer that serves discovery, the token, revocation, device authorization and approval endpoints and **verifies** PKCE and DPoP proofs, so the real `WorkspaceAuth` is tested against it;</li><li>`InMemoryKeychain`, behind the `SessionStore` protocol the real keychain store implements.</li></ul> XCUITest launches the app with the environment `KN_UI_TEST_AUTH=fixture`, read only inside `#if DEBUG`, which wires `FixtureIssuer` and skips the browser. `apple_hygiene.py` refuses that name outside an `#if DEBUG` block, so a Release build cannot be put in test mode. | p8/02 R62 |

### G. Several workspaces and windows (kn-apple)

| # | Rule | Source |
|---|---|---|
| R42 | **Independent sessions per workspace.** Each workspace key has its own record, DPoP key, `WorkspaceAuth`, `URLSession` (p8/02 R20) and push registration (R54 there). Signing out of one, or one ending, leaves the others. Every window of one workspace (p8/02 R41) shares its one `WorkspaceAuth`, so one refresh serves them all, and a session that ends shows sign-in in each of them. A user may sign in to the same workspace on several devices; each is its own grant and device session. | p8/02 R41, R57 |
| R43 | **The issuer is pinned.** A record whose `issuer` or `clientId` differs from what the workspace's shell config and discovery now say is wiped, and the user signs in again (`shell.native.signIn.issuerMoved`), before any token is sent to the new issuer. | p5/19 C2 |
| R44 | **Switching** (`shell.switch-workspace`) never moves a token between workspaces; adding a workspace the user is already signed in to opens it. Removing a workspace is R33's wipe plus R34's calls. | p8/02 R57 |

### H. The watch (kn-apple, p8/02 §2.W)

| # | Rule | Source |
|---|---|---|
| R45 | **The watch gets its own grant through the device grant (§2.B); the phone never hands over a token.** The phone sends the watch, over Watch Connectivity's application context, only the list of signed-in workspaces (workspace key, issuer, display name). On "Sign in" the watch: makes its own Secure Enclave DPoP key; calls `device_authorization` itself (R16) with `dpop_jkt`; shows the user code; sends the phone `{workspace, userCode, clientName}` with `sendMessage` (falling back to `transferUserInfo`); and polls the token endpoint (R18). | p8/02 W4; RFC 8628 |
| R46 | **The phone approves** in a sheet that shows the workspace, the watch's user code (the same code the watch shows) and Approve and Deny. Approve first asks for device owner authentication (`LAContext`, `.deviceOwnerAuthentication`), then calls `POST I/device-approvals` (R17) with the phone's token. The sheet offers no field to type a code: only a code from the paired watch reaches it, which closes the phishing path of RFC 8628 §5.4 in the app. When the phone is not signed in to that workspace, the sheet signs in first (§2.D). | RFC 8628 §5.4 |
| R47 | **The watch's record** follows R30–R33 on watchOS (Secure Enclave, `AfterFirstUnlockThisDeviceOnly`, its own keychain), and its Auth port is R35–R38. Its session is independent of the phone's (§5 Q3, Craig 2026-11-28: the phone's sign-out does not sign the watch out): it is listed, revoked and ended on its own. The watch signs out with R34's revocation. | — |

### I. The web shell (kn-shell)

| # | Rule | Source |
|---|---|---|
| R48 | **`core.account.devices`** (a route page beside `core.account.apps`, `kn-shell/src/account/DeviceSessions.tsx`): lists `I/device-sessions` with the client's name, a platform read from `userAgent` (browser and OS, or the app's name and OS; the raw string on hover), "Signed in" and "Last active" dates and "This device" for `current`; each row has "Sign out" (`DELETE`, confirmed); the page has "Sign out everywhere else" (`POST I/user-sign-outs`, self). All copy is `shell.account.devices.*` message keys. A `current` row's sign-out signs the shell out. | p5/09 (`AppConsents.tsx`) |
| R49 | **The approval form** (`/{slug}/account/devices/approve`, the `verification_uri`, R16): a signed-in user enters or confirms the user code (prefilled from `?code=`), sees the client's name and a warning that only a device they are holding should be approved, and approves or denies through `POST I/device-approvals`. A signed-out visitor goes through sign-in first (the shell's normal return path). It is the same command as the phone's (R46), for devices with no phone app. | RFC 8628 §3.3 |
| R50 | **The admin's revoke.** The setup area's user record page gets "Sign out everywhere" (a record action, `MANAGE_USERS`, confirmed; `POST I/user-sign-outs` with the user's id) and a "Sessions" list (the R48 component with `filter[user]`, delete per row). The native app opens `core.account.devices` in the web (`openExternal`), like p8/02 C6's account pages. | p8/02 C6 |

### Map to p8/02 §9 (native auth)

| p8/02 §9 bullet | Here |
|---|---|
| a native public client profile: PKCE `S256`, a claimed https redirect or the app's scheme, refresh tokens in the body, rotation | R1–R10 (the app scheme, C1) |
| sign-in in the system browser (`ASWebAuthenticationSession`), SSO, MFA and passkeys as on the web | R26–R28 |
| storage: the keychain item per workspace, the access token in memory | R30–R33 |
| the `Auth` port: `accessToken()`, single-flight refresh, `unauthorized()`, sign-out revoking | R34–R40 |
| multi-workspace | R42–R44 |
| the watch hand-over | R45–R47 |
| a test double for `KeltaKitTests` and XCUITest | R41 |
| R41 (one sign-in per workspace across windows), R47 (offline start), R51 (AASA `webcredentials`), R54 (push per workspace), R57 (workspace via shell config and issuer) | R42, R38, R28, R34 and R42, R26 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The redirect is a private-use scheme from the app-id settings, not a claimed `https` link.** | yes | A claimed `https` redirect (an Associated Domains universal link, or an Android App Link) must name its host in the app's entitlements or manifest **at build time**. One generic App Store app (p8/02 R56) cannot list every self-hosted deployment's issuer host, so `https` would sign in only on the operator's own domains. `ASWebAuthenticationSession` and Custom Tabs deliver the scheme's callback to the session that started it, PKCE `S256` makes an intercepted code useless, and the DPoP-bound code (R6) makes it useless even with the verifier. RFC 8252 §7.1 allows exactly this. Deriving the scheme from `native.apple.app-ids` keeps one setting as the single registration of an app build (association file, push, sign-in). |
| C2 | **Refresh families of the native client are DPoP-bound** (RFC 9449), now. | yes | The refresh token is the long-lived credential on a device that can be lost. A copy (a jailbroken keychain dump, a debug log, a backup tool) is useless without the Secure Enclave key, which cannot leave the device. It costs only kn-identity's token endpoint: no edge change, because access tokens stay bearer (C3). It also makes R9's safe retry possible: without a key, a re-presented token cannot be told from a stolen one. |
| C3 | **Access tokens stay bearer tokens for now; DPoP at the edge is later.** | no | Binding access tokens means kn-edge checks a proof on every API request and on the realtime socket (an `ath` claim, a replay cache per replica, and later nonces). The access token lives 900 s, in memory only. The step is additive: the same keys and thumbprints carry over, and the client starts sending `DPoP` on resource requests when the edge advertises it. |
| C4 | **No DPoP server nonce.** | no | RFC 9449 §8 nonces bound pre-generated proofs. Here the one-use `jti` (R7) and the 60 s window already stop replay, and a key in secure hardware cannot be used to pre-sign proofs without the device. Nonces would add a round trip to every refresh. |
| C5 | **A lost rotation of a bound family is retried, not treated as theft** (R9). | yes | Spec p1/09b has no grace window, which is right for a bearer refresh token. On a phone, answers are lost often (backgrounding, a tunnel, a lift). Without R9, every lost answer would sign the user out. The key proves that the retry comes from the same device; the unused successor proves nothing else spent the family. |
| C6 | **Native grants are not bound to the browser session** (R11). | yes | The CLI's family is bound to its browser session (p5/19 C1). On a phone the system browser's session is a different thing to the user than the app: a web sign-out in Safari must not sign the app out, and a theft alarm in the app must not end the user's web session. |
| C7 | **The watch signs in with its own grant through RFC 8628, approved in the phone app** (R45–R47). | yes | Copying the phone's refresh token to the watch would put one family on two devices, so the first rotation on either would look like reuse and sign both out. It would also make the two indistinguishable in the device list. A device grant gives the watch its own bound family, listed and revoked on its own, and the same flow serves any later device with no phone app (R49). |
| C8 | **Device sessions and "sign out everywhere" are user-facing** (R21–R23, R48–R50). | yes | Today's Kelta revokes sessions only through an internal route. Native apps make "where am I signed in" a user job, and a lost phone needs a revoke the user can do from the web. |
| C9 | **`AuthPort` gains `rejected(token:)` and `AuthError.unavailable`** (R35). | no | The HTTP port must tell "refresh and resend once" from "end the session", and the screen must tell "offline" from "signed out". |

## 4. Not ported / out of this slice

| What | Why | Where it goes |
|---|---|---|
| Today's WebView sign-in inside Capacitor | No Capacitor (p8/02 C1); an embedded WebView sign-in is what RFC 8252 §8.12 forbids | — |
| DPoP on API requests and the realtime socket | C3 | a later kn-edge slice |
| A claimed `https` redirect | C1 | an operator who wants one can still add an `exact` client as data; the app does not use it |
| Native passkey UI (`ASAuthorizationPlatformPublicKeyCredentialProvider`) and native password AutoFill | Passkeys are not a sign-in method yet (p5 Q3); the browser session covers them when they are (R28) | the passkey slice |
| Biometric unlock of the app ("Face ID to open") | A new job no user has today; the keychain's `ThisDeviceOnly` and the device passcode already gate the record | later, by demand (a `kSecAccessControl` with `.userPresence` on the record) |
| The Android and desktop apps | Their own renderer slices; the server contract is ready (R29) | `p8/xx-renderer-android`, `p8/xx-renderer-desktop` |
| Listing connected apps' grants under device sessions | They have their own pages (p5/08, p5/09) | — |

## 5. Open questions (answered)

Craig answered on 2026-11-28: "Yes to all seven" (this spec's Q1–Q4 and p2/46's three), each as
recommended.

Design calls taken here, not questions: the app scheme as the redirect (C1); DPoP-bound refresh now
and edge DPoP later (C2, C3); no nonce (C4); the bound family's retry (C5); native grants not
bound to the browser session (C6); the device grant for the watch, approved in the phone app and on
the web (C7); a Secure Enclave key per workspace (R30); no shared keychain group (R31).

- **Q1. How long does a native sign-in last?** **Answer (Craig, 2026-11-28): keep the tenant's
  existing refresh limits** (R10): 30 days idle, 90 days absolute, shortened only by a tenant. So
  an app used daily asks for a sign-in every 90 days, under one rule for every family. Not taken:
  native defaults of their own (e.g. 90 days idle and 365 absolute, `identity.refresh.native.*`),
  which a lost unlocked phone would keep for a year.
- **Q2. Shared or private browser session at sign-in?** **Answer (Craig, 2026-11-28): shared**
  (R28, `prefersEphemeralWebBrowserSession = false`). An existing web or IdP session (SSO through
  a tenant's federation) signs in with one tap, and passkeys and saved passwords for the issuer
  work. The cost: iOS first shows "'Kelta' Wants to Use '<host>' to Sign In", and the sign-in
  leaves a browser session on the device. Not taken: private, which means typing the credentials
  every time and no SSO.
- **Q3. Does signing out on the phone also sign out the watch?** **Answer (Craig, 2026-11-28):
  no** (R47). They are separate sessions: the watch keeps working when the phone signs out of a
  workspace, and the user ends it from the watch or the device list. Not taken: ending the watch's
  grant with the phone's (a parent link on the grant), which would sign the watch out whenever the
  phone signs in again.
- **Q4. Which sessions does the device list show?** **Answer (Craig, 2026-11-28): every
  first-party family** (R21): web browsers, the CLI, the apps and the watch, so "sign out
  everywhere" and a lost-laptop revoke work from one page. Not taken: native devices only, which
  keeps the web's sessions invisible, as today.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `clients::tests::native_app_scheme_needs_dpop_refresh_and_no_uris`, `::device_grant_needs_a_public_dpop_client`, `::seeded_native_client`, `::existing_clients_keep_their_defaults`; `settings::tests::seeded_clients_refresh_fields` (the native entry) | kn-identity unit, negative on purpose |
| R3 | `acceptance/identity/tests/native-client.spec.ts` (new) `› the app scheme of a listed bundle id is accepted`, `› an unlisted scheme shows the 400 page and never redirects`, `› https, loopback, two slashes, a query or a fragment on the scheme are refused`, `› another tenant's slug in the path is refused`; the app id read from the settings registry, changed only in its `ConfigChanged` handler (the black-box case "an app id added without a restart" waits for a trusted-SQL fixture: PR 1 note in §7); `clients::tests::scheme_from_app_ids` (upper case lowered, a scheme without a dot skipped) | black-box; kn-identity unit |
| R4 | `native-client.spec.ts › authorize without dpop_jkt is invalid_request`, `› PKCE plain is refused` | black-box |
| R6 | `native-client.spec.ts › redemption without a proof is invalid_dpop_proof`, `› a proof by another key is invalid_grant and revokes`, `› the answer holds a refresh token and token_type Bearer` | black-box |
| R7 | `oidc::dpop::tests::*`: `wrong_typ`, `alg_none_and_hs256_refused`, `private_jwk_refused`, `htu_with_query_refused`, `htm_get_refused`, `iat_too_old_and_too_new`, `jti_length`; `it::dpop::replayed_jti_is_refused`, `::kv_failure_is_503_and_spends_nothing`; `native-client.spec.ts › a replayed proof is invalid_dpop_proof` | kn-identity unit, integration; black-box |
| R8 | `acceptance/identity/tests/refresh.spec.ts` `› a bound family refuses a refresh without a proof and spends nothing`, `› a proof by another key revokes the family`; `it::refresh::dpop_mismatch_writes_the_containment_event` | black-box; integration |
| R9 | `refresh.spec.ts › a spent token with the family's key is retried while its successor is unused`, `› once the successor is used, the spent token is reuse and revokes`, `› without the key a spent token is reuse`, `it::refresh::after_the_retry_window_it_is_reuse`, `::a_retry_window_of_zero_turns_it_off` (the window needs the test clock or a platform setting change: integration, not black-box), `::retry_supersedes_the_successor_under_the_lock`, `::concurrent_retry_and_rotation_one_wins` | black-box; integration |
| R10 | `it::refresh::native_family_follows_the_tenant_limits` | integration |
| R11 | `native-client.spec.ts › end-session in the browser leaves the native grant live`, `› a reuse on the native family leaves the browser session`, `› a password change revokes the native family` | black-box |
| R12 | `it::store::grant_records_user_agent_cut_and_cleaned`, `::last_used_at_moves_at_rotation`; migration test `it::store::migrate_0016_backfills_last_used_at` | integration |
| R13 | `acceptance/identity/tests/revocation.spec.ts › the native client revokes its family without a proof` | black-box |
| R14 | `oidc::tests::discovery_lists_dpop_and_the_device_endpoint`; `conformance/` run (Basic, Config OP plans stay green) | unit; conformance (nightly, by hand for this PR) |
| R15 | `it::refresh::native_client_has_no_origin_rule` | integration |
| R16 | `acceptance/identity/tests/device-grant.spec.ts` (new) `› device_authorization answers the RFC 8628 fields`, `› a client without deviceGrant is invalid_client`, `› the user code is 8 letters of the base-20 set`; `it::device::codes_are_stored_only_as_hashes` | black-box; integration |
| R17 | `device-grant.spec.ts › approve with the user's code-flow token`, `› a PAT or a delegated token is 403`, `› an unknown or expired code is 404`, `› the sixth failure in the window is 429`, `› a decided code cannot be decided again` | black-box |
| R18 | `device-grant.spec.ts › pending, slow_down, access_denied and expired_token`, `› an approved code redeems once and the second redemption revokes`, `› another key's proof is invalid_grant`, `› the grant has no session and is listed` | black-box |
| R19 | `device-grant.spec.ts › the device grant with kelta-platform is unauthorized_client` | black-box |
| R20–R22 | `acceptance/identity/tests/device-sessions.spec.ts` (new) `› lists the caller's first-party families with current marked`, `› a connected app's grant is not listed`, `› delete revokes the family and its refresh is invalid_grant`, `› deleting a web grant ends its browser session`, `› another user's session is 404 without MANAGE_USERS`, `› an admin with MANAGE_USERS lists and deletes`, `› the edge refuses the revoked access token within the bound` | black-box |
| R23 | `device-sessions.spec.ts › sign out everywhere keeps the current grant`, `› includeCurrent ends it too`, `› an admin signs another user out everywhere` | black-box |
| R24 | `kn-protocol/scripts/audit-contract.test.mjs` (the five new entries and examples); `it::audit::device_session_revoked_by_admin`, `::no_event_holds_a_token_code_or_thumbprint` | kn-protocol unit; integration |
| R25 | `oidc::token::tests::refusal_outcomes_are_the_error_names` (new labels); `metrics::tests::*` | unit |
| R26 | `KeltaKitTests/Auth/DiscoveryTests.swift › refuses another issuer`, `› refuses http endpoints off loopback`, `› refuses a provider without ES256` | unit |
| R27 | `SignInTests › the authorize URL holds S256, state, nonce and dpop_jkt`, `› a wrong state or iss is refused`, `› the ID token's nonce and aud are checked`, `› an error callback shows the message key only` (a fake `WebAuthenticationSession`); XCUITest `SignInTests › sign in through the fixture issuer` | unit; XCUITest |
| R28 | Covered by R3 and the existing sign-in, MFA and federation suites (the browser part is the web's); `SignInTests › sign in as someone else sends prompt=login` | unit |
| R29 | Contract only: the R3, R6–R9 and R16–R18 cases use an Android-shaped scheme too (`native-client.spec.ts › a listed Android package signs in`) | black-box |
| R30, R31 | `SessionStoreTests › the record has AfterFirstUnlockThisDeviceOnly, not synchronizable, data-protection keychain on macOS`, `› the key differs per workspace`, `› a Release build refuses without the Secure Enclave` (a fake capability) | unit (macOS keychain) |
| R32, R39 | `scripts/test_apple_hygiene.py › print in Sources/KeltaKit/Auth fails`, `› an access_token query item fails`, `› JSONDecoder in Auth passes`; XCUITest `SecretScanTests › nothing in the container, UserDefaults or caches holds the fixture's tokens after the flows` | unit (CI, Linux), negative on purpose; XCUITest |
| R33 | `SessionStoreTests › first launch after install deletes old items`, `› invalid_grant wipes`, `› workspace removal wipes` | unit |
| R34 | `SignOutTests › deletes the push device, revokes, then wipes`, `› offline keeps revoke-pending and sends it at the next foreground`, `› revoke-pending is never used to refresh` | unit (`FixtureIssuer`) |
| R35, R36 | `WorkspaceAuthTests › a token near expiry refreshes`, `› ten concurrent callers share one refresh`, `› the refresh token is stored before the access token is used`, `› a failed write revokes and wipes`, `› a timeout keeps the record and the retry presents the same token`, `› invalid_grant signs out every window` | unit (`FixtureIssuer` verifying proofs) |
| R37 | `HttpPortTests › a 401 refreshes once and resends once`, `› a second 401 calls unauthorized and the core gets the 401`, `› a 401 with an old token uses the newer token without a refresh` | unit |
| R38 | `WorkspaceAuthTests › offline start refreshes nothing until a path`, `› an expired family wipes without a request`; XCUITest `OfflineTests › the app starts offline on the last workspace` (p8/02 R47) | unit; XCUITest |
| R40 | `WorkspaceAuthTests › every issuer call has a 10 s deadline` | unit |
| R41 | `apple_hygiene.py › KN_UI_TEST_AUTH outside #if DEBUG fails`; the whole of `KeltaKitTests` and `KeltaUITests` run on these doubles | unit; CI |
| R42–R44 | `WorkspaceAuthTests › two workspaces keep separate records and keys`, `› signing out of one leaves the other`, `› two windows share one refresh`, `› a moved issuer wipes before sending a token` | unit |
| R45–R47 | `WatchAuthTests.noTokenCrossesTheLinkAndTheWatchKeyIsItsOwn` (`RecordingWatchLink` records every dictionary; none holds a token or code the fixture issuer minted), `.approveNeedsTheDeviceOwnerAndDenyDoesNot`, `.pendingPollsUntilApprovedAndRedeemsOnce`, `.slowDownAddsFiveSecondsToTheInterval`, `.aDeniedCodeStopsWithTheDeniedKey`, `.anUndecidedCodeStopsAtItsExpiry`, `.theWatchRefusesAListedIssuerItDidNotDiscover`, `.theLinkCarriesOneVersionedKeyAndRejectsOthers`; `WatchApprovalSheetTests.theSheetShowsTheCodeAndHasNoCodeField`; XCUITest `WatchSmokeTests.testSignInThroughThePhoneShowsTheHome`, `.testSignOutReturnsToTheList` (the fixture mode's paired link and auto-approval stand in for a paired phone simulator); `device-grant.spec.ts` covers the server | unit; XCUITest; black-box |
| R48–R50 | `kn-shell/src/account/deviceSessions.test.tsx › lists, signs out a row, signs out everywhere else`, `› current row signs the shell out`, `› approve form prefilled from ?code`; `acceptance/ui/tests/end-user/device-sessions.spec.ts › sign out a CLI session from the account page` | kn-shell unit; black-box |
| C1–C9 | Covered by R3, R6–R9, R11, R16–R18, R21–R23, R35 | — |

Every test runs on Kelta Next only. `kn-identity/docs/asvs.json` gains the new tests under V3
(session management) and V10 (OAuth), as `.claude/docs/asvs.md` requires.

## 7. Contracts touched

**kn-protocol, changed**
- `openapi/identity/oidc.yaml`: `authorize` gains `dpop_jkt`; `token` gains the `DPoP` header,
  `grant_type` `urn:ietf:params:oauth:grant-type:device_code` with `device_code`, the errors
  `invalid_dpop_proof`, `authorization_pending`, `slow_down`, `access_denied`, `expired_token`;
  discovery's new members (R14). New path `/{slug}/oauth2/device_authorization` (RFC 8628 §3.1).
  These follow their RFCs, not JSON:API (rule 2).
- `schemas/identity/clients.v1.schema.json`: `redirectRule` `native-app-scheme`, `requireDpop`,
  `deviceGrant`, `browserSessionBound`, and the R2 rules as `if`/`then`.
- `schemas/ui/shell-config.v1.schema.json`: optional `nativeClientId` (`KN_SHELL_NATIVE_CLIENT_ID`
  in kn-shell's entrypoint, default `kelta-native`).
- `schemas/events/event-types.v1.yaml` and `examples/`: the five events of R24.
- `modules/kn-identity/package/platform/setting-definitions.json`: the `kelta-native` seed;
  `identity.dpop.proof-max-age-seconds`, `identity.refresh.retry-window-seconds`,
  `identity.device-code.ttl-seconds`, `.interval-seconds`, `.max-failed-approvals`,
  `.failure-window-seconds`.
- `modules/kn-edge/package/platform/setting-definitions.json`: `native.apple.app-ids` (if p8/02's
  PR 2 has not added it; its definition is p8/02 R51's) and `native.android.app-ids` (new, the
  same shape: platform, `server`, unique array of package names, seeded `[]`).
- `errors.yaml`: `DEVICE_CODE_NOT_FOUND` (new); the `429` reuses `RATE_LIMIT_EXCEEDED`.

**kn-protocol, new**
- `openapi/identity/device-sessions.yaml`: `GET`/`DELETE /{slug}/device-sessions[/{id}]`,
  `POST /{slug}/user-sign-outs`, `POST /{slug}/device-approvals` (JSON:API 1.1, rule 2).
- `schemas/identity/dpop-proof-vectors.json`: valid and invalid proofs (every R7 case) shared by
  kn-identity's unit tests and KeltaKit's `FixtureIssuer`, so both sides check the same bytes.

**kn-identity:** routes `POST I/oauth2/device_authorization`, `GET`/`DELETE I/device-sessions`,
`POST I/user-sign-outs`, `POST I/device-approvals` (route-table snapshot; the three JSON:API routes
join `JSON_API_PATHS`); migration `0016_native_auth.sql`.

**kn-apple:** `Sources/KeltaKit/Auth/` (new: `WorkspaceAuth`, `SessionStore`, `DPoPSigner`,
`SignIn`, `Discovery`), `Sources/KeltaKitTesting/` (new target), `AuthPort.swift` (R35), the watch
target's auth files (with the watch, p8/02 PR 4).

**Security paths (rule 10).** No new entry is needed: `kn-identity/`, `kn-apple/` and
`kn-shell/src/auth/` are listed whole in `.github/security-paths.yaml`. One entry is added **in the
implementer's PR** that creates the file (the list's convention: an entry must match a file, or CI
fails): `/kn-shell/src/account/DeviceSessions.tsx` (spec p8/03; reason: it revokes grants and
approves devices). `kn-protocol/openapi/identity/` is not a security path today, like the rest of
kn-protocol; no change.

**As built (PR 1, server and web, 2026-11-28).** Where the build differs from or settles the
text above:
- The device code's redemption runs the user check against core before the compare-and-swap
  that spends the code, so a deactivated user's approved code stays unspent and answers
  `invalid_grant` (R18).
- `native.apple.app-ids` and `native.android.app-ids` are kn-edge's package settings (p8/02 PR 2
  had not landed); kn-identity reads them through its settings registry.
- The audit subjects add `kn.audit.*.device-session.>`, `kn.audit.*.device-authorization.>` and
  `kn.audit.*.user.>`; the last prefix is shared with core's user events.
- The approval form (R49) cannot show the client's name before the decision: there is no lookup
  of a user code (a lookup would let a code be probed). The name shows in the decision's outcome
  (`device-approvals`' `clientName`).
- R50's admin side is two setup record actions on the user page, `core.users.sessions` (the list
  and one sign-out per row) and `core.users.sign-out-everywhere`, through `@kn/shell-api`'s
  `listDeviceSessions`, `deleteDeviceSession`, `signOutEverywhere`. The bundle cannot import the
  shell's component, so the list is the dialog's own.
- R9's "after the window" and "window 0" cases are integration tests (the test clock, a platform
  setting), not black-box. R3's "an app id added without a restart" black-box case is not
  written: it needs a trusted-SQL setting fixture the suite does not have; the registry rule is
  covered by `clients::tests::scheme_from_app_ids` and the settings handler's tests.

**As built (PR 2, the Apple app, 2026-11-28).**
- kn-identity's token answer to a body client (the native client) carries no
  `refresh_expires_in` (only the cookie answer does), so `SessionRecord.refreshExpiresAt` is
  optional and the app learns the end of the refresh token from an `invalid_grant`. Adding the
  member for body clients is a possible kn-identity follow-up.
- A `revoke-pending` item keeps the client id as well as the issuer and the refresh token, so the
  revocation is sent with the client it was issued to.
- `KeltaKitTesting` is a library product the app links in Debug and Release (Xcode links a
  package product into every configuration). Each of its sources sits inside `#if DEBUG`, so a
  Release build compiles it empty; CI's `Apple` job builds Release and fails on any fixture
  symbol or string (R41).
- An unsigned Mac build has no data-protection keychain (it needs a team), so the fixture mode on
  macOS keeps the session in `InMemoryKeychain`; iOS uses the real keychain. The offline
  relaunch flow therefore runs on iOS only.
- The fixture mode is `KN_UI_TEST_AUTH=fixture` (the workspace `https://kelta.test/acme`), with
  `KN_UI_TEST_OFFLINE=1` (no network) and `KN_UI_TEST_KEEP_SESSION=1` (keep the record across a
  launch). It is read only in a Debug build. Its debug panel scans the container, the caches,
  `UserDefaults` and the pasteboard for every secret the fixture issued (R32, R39).
- The ID token's claims are checked (issuer, audience, nonce, expiry); its signature is not: the
  token comes straight from the token endpoint over TLS (OIDC Core 3.1.3.7, item 6).
- `FixtureIssuer`'s device endpoints come with PR 3 (the watch).

## 8. Docs to update

- `kn-identity/CLAUDE.md` (package map: `oidc/dpop`, `device`, `device_sessions`; the new
  settings) and `.claude/docs/`: `native.md` (new: the native client, the scheme rule, DPoP, the
  retry, the device grant, device sessions, the install runbook line of R1), `refresh.md` (step 6's
  key check, R9), `revocation.md` (the new reasons), `secrets.md` (proofs, device and user codes),
  `kv.md` (the new keys), `audit.md`, `conformance.md`.
- `kn-apple/CLAUDE.md` and `.claude/docs/architecture.md`: `Auth/`, `KeltaKitTesting`, the
  references to `p8/xx-native-auth` become p8/03 (also in `AuthPort.swift`, `App/AppModel.swift`,
  `Tests/KeltaKitTests/Support.swift`).
- `kn-shell/CLAUDE.md`: the account page.
- `specs/p8/02-renderer-apple.md`: W7, §4 and §9 point at p8/03 (this PR); R21's port gains
  `rejected(token:)` (with the implementer's PR).
- `specs/ops/ui-portability.md`: H8 points at p8/03 (this PR).
- Inventory: `identity.native-auth` and `identity.device-sessions` (new, this PR);
  `shell.native-apple`, `shell.pwa-native`, `identity.refresh-rotation`,
  `identity.sessions-signout` notes (this PR); each row's tests when §6 is green.
- This status line.

## 9. Dependencies and PR order

**Depends on:** nothing unbuilt for the server half. The app half needs p8/02 PR 1a (built) and,
for the sign-in screen inside the chrome, p8/02 PR 1b, which needs `p2/46-ui-core`. The Auth port
does not wait for the core: `WorkspaceAuth` is tested against `FixtureIssuer` alone.

**Suggested PR order** (fewer, larger PRs; each green alone; every one is a security PR):
1. **Server**: kn-identity §2.A–C, the kn-protocol contracts, the migration, the settings and
   events, the `acceptance/identity` suites, the conformance re-run, and kn-shell's account page
   and admin action (R48–R50, with its `security-paths.yaml` entry).
2. **The Apple app**: §2.D–G (KeltaKit `Auth/`, `KeltaKitTesting`, `shell.sign-out`,
   `shell.switch-workspace`, the hygiene rules, the XCUITest flows).
3. **The watch**: §2.H, with p8/02 PR 4 (built 2026-11-29).

**What PR 3 built** (implementer, 2026-11-29). KeltaKit `Auth/DeviceSignIn.swift` (R45: the
watch's own key, `device_authorization` with `dpop_jkt`, the poll honouring `interval`,
`slow_down`, `access_denied`, `expired_token` and the code's `expires_in`),
`Auth/WatchHandOver.swift` (the one versioned Watch Connectivity message of a closed shape, the
workspace list in the application context and the approval request by `sendMessage` with
`transferUserInfo` as the fallback; `DeviceApprovals`, R46's `POST I/device-approvals` behind
`LAContext`), `Auth/WatchSignIn.swift` (the watch's run and the phone's `PhoneWatchBridge`), and
the phone's approval sheet `Views/WatchApprovalSheet.swift`. The watch refuses a listed issuer
its own discovery did not find (R43). `FixtureIssuer` serves the device grant and
`device-approvals`.

**What PR 3 moved** (implementer, 2026-11-29).
- **R46's sign-in-first.** When the phone is not signed in to the workspace a watch asks about, the
  sheet opens that workspace's sign-in (§2.D) and says so; the watch asks again once the phone is
  signed in. Running the approval inside the same sheet after sign-in would need the sheet to
  outlive the browser session and the workspace switch, for a case the phone's list already
  avoids (the watch lists only workspaces the phone is signed in to).
- **Paired simulators.** `WatchSmokeTests` runs the watch alone in its fixture mode: a recorded
  link stands in for the phone, and the fixture issuer approves the code. A paired iPhone and
  watch simulator run needs Watch Connectivity between simulators, which CI's image cannot pair
  reliably; the hand-over's two ends are covered by `WatchAuthTests` instead. CI creates a new
  watch simulator for the run: on a paired one the pairing uninstalls the side-loaded watch app
  mid-run, because its phone has no companion installed.
