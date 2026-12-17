# P5.06 — OIDC federation (security)

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-17: "approve everything and continue on the plan";
> drafted 2026-11-17). ✅ Built (2026-11-17, [#644](https://github.com/kelta-io/kn-dev/pull/644), merged after Craig's review; §10 records the build's departures). **Security slice**: the reviewer bot reviews this spec on its PR,
> and §9 answers each finding. Its code PRs touch security paths (all of `kn-identity/`; kn-core's
> vault capability, `crates/core-authz/` and the sign-in data route; the discovery job
> `crates/kn-core/src/federation/` and the hook `crates/core-metadata/src/oidc_providers.rs`, which
> join `.github/security-paths.yaml` in the PR that adds them; the test CA bundle and
> `compose/keycloak/`, which joins the list too) and wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-dev (monorepo directories) ·
> **Extractor session:** p5/06 extraction, 2026-11-17 · **Implementer session:** p5/06 build, 2026-11-17
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc.
> **Extended by** [p9/09](../p9/09-customer-identity.md): R12–R15, R18–R22, R35: a provider and its `oidc` method may be bound to an org node; such a provider speaks only for the verified email domains of its subtree, its links carry its node, and the sign-in page adds home-realm discovery.

Reference prefixes: A = `kelta-auth/src/main/java/io/kelta/auth`, W =
`kelta-worker/src/main/java/io/kelta/worker`, M = `kelta-worker/src/main/resources/db`. Kelta Next
prefixes: KI = `kn-identity/crates/kn-identity/src`, I = a tenant issuer (`<issuer base>/<slug>`).

## 1. Scope

Inventory row: `identity.oidc-federation`.

A tenant admin connects an external OpenID Connect identity provider (Entra ID, Google Workspace,
Okta, Keycloak, …; one issuer per provider, so a multi-tenant issuer such as Entra's `common` is not
served) and offers it on the tenant's sign-in page. A user who signs in there is
signed in to Kelta as the user that identity is linked to. The slice adds:

- the config type `oidc-providers` (issuer, client id, link rule), whose client secret is a vault
  credential (spec p3/05) and whose endpoints come from OIDC Discovery, fetched through `kn-egress`
  after each save;
- the `auth-methods` kind `oidc` (spec p5/02 → How later slices extend this one), its button, and
  `idp_hint`;
- the broker flow in kn-identity: the authorization code flow with PKCE, `state` and `nonce` to
  the provider, the token exchange through `kn-egress`, and the ID token checks;
- **federated identities**: the link from (issuer, `sub`) to a user, made only on proof (a
  verified email and the provider's link rule, or the user's own password), listed and removed by
  an admin;
- p5/02's decided Q2: an `oidc` method may be a tenant's only internal method, and `profiles` on
  `auth-methods` restricts a method to some profiles (break-glass).

A first sign-in whose identity matches no user is refused here; slice p5/07 (JIT provisioning)
creates the user instead, by data on the provider. The slice moves no gate suite. Its cases are in
`acceptance/auth/` (README → Definition of done), which slice p5/23's gate list adds, with
Keycloak as the external IdP.

### Terms

| Term | Meaning |
|---|---|
| provider | One `oidc-providers` row: an external OpenID Provider and this tenant's client registration at it. |
| ready | A provider that has endpoints from a successful discovery of its current `issuer` (C4). |
| broker flow | kn-identity acting as an OIDC relying party of the provider, inside a pending authorization request of its own (spec p1/09a). |
| start | kn-identity's redirect of the browser to the provider's authorization endpoint, with a new federation state. |
| federation state | The server-side record of one start: tenant, method, provider, `state`, `nonce`, PKCE verifier, the pending request and the browser binding (C7). |
| federated identity | One row of `identity.federated_identity`: (tenant, issuer, subject) linked to one user. |
| link rule | The provider's `linkRule`: whether, and on what proof, an unlinked identity may be linked to an existing user (C11). |
| grant holder | A user with an effective platform-admin grant (spec p1/06 → finding 1). |

### The config type `oidc-providers`

A core collection (`packages/core/collections/oidc-providers.json` in kn-protocol, vendored by
kn-core like `auth-methods`), `kind: config`, table `oidc_provider`, natural key `name`, display
field `displayName`. History, provenance, `ConfigChanged`, a generated schema
(`schemas/config/types/oidc-providers.v1`), the tree round trip and the generated editor (spec
p2/08, p2/19, p2/31). Permissions as `auth-methods`: `readPermission` `VIEW_SETUP` or
`MANAGE_USERS`, `writePermission` `MANAGE_USERS`; no `moduleWrite`.

| Field | Type | Rules |
|---|---|---|
| `name` | `STRING`, natural key | required, 1–63, `^[a-z][a-z0-9-]*$`, immutable. An `auth-methods` row's `provider` names it. |
| `displayName` | `STRING` | required, 1–100, plain text. The admin's name for it; the button's label is the method's (p5/02). |
| `issuer` | `STRING` | required, ≤ 500. A WHATWG URL: `https`, a host, no userinfo, query or fragment. Stored as written and compared byte for byte (OIDC Core 3.1.3.7 step 2). Unique per tenant (`409` `OIDC_PROVIDER_DUPLICATE_ISSUER`, `meta.existing`). |
| `clientId` | `STRING` | required, 1–255, no control characters. |
| `credential` | `STRING` | required. The `name` of a tenant credential of type `oidc-client` (C3): `x-kn-ref {type: credentials, by: key, onDelete: restrict}`. A credential of another type is `400` `OIDC_PROVIDER_CREDENTIAL_TYPE` at `/data/attributes/credential`. |
| `scopes` | `JSON`, schema `oidc-provider-scopes.v1` | required, default `["openid","email","profile"]`: 1–20 unique RFC 6749 scope tokens, sorted on write, which hold `openid` (`400` `OIDC_PROVIDER_SCOPE_OPENID`). |
| `linkRule` | `STRING` | required, default `confirm-password`; `enum` `verified-email`, `confirm-password`, `never` (C11). |
| `emailTrust` | `STRING` | required, default `claim`; `enum` `claim` (the ID token's `email_verified` must be `true`), `asserted` (the admin states that this provider only issues addresses it verified, for IdPs that send no `email_verified`). |
| `discoveryStatus` | `STRING`, system-maintained | `pending`, `discovered` or `error`: the last attempt's outcome. |
| `discoveryError` | `STRING`, system-maintained | the last failed attempt's code (C4), else null. |
| `discoveredAt` | `DATETIME`, system-maintained | when the endpoints below were fetched; null while the provider is not ready. |
| `authorizationEndpoint`, `tokenEndpoint`, `jwksUri` | `STRING`, system-maintained | from the discovery document of the current `issuer`; null while not ready. |
| `tokenEndpointAuthMethod` | `STRING`, system-maintained | `client_secret_basic` or `client_secret_post` (C4). |
| `idTokenSigningAlgs` | `JSON`, system-maintained | the document's `id_token_signing_alg_values_supported` intersected with `RS256`, `PS256`, `ES256` (C9), in that order. |
| `issParameterSupported` | `BOOLEAN`, system-maintained | the document's `authorization_response_iss_parameter_supported` (RFC 9207), default `false`. |

- **System-maintained** fields are written only by `PlatformWriter::OIDC_DISCOVERY` (spec p2/24 Q3).
  The config tree leaves them out (spec p2/20), a plan never shows them, and an API write that names
  one is `400` at its pointer.
- **Computed attribute** `redirectUri` (a core record extension, spec p3/05 stage B):
  `I/federation/callback/<name>` of the row's tenant (one redirect URI per provider, RFC 9700 §4.4.2), built from the issuer base. The admin registers it at the provider.
- **Access attributes** (`x-kn-access`, spec p2/31 R18, R49): `issuer`, `clientId`, `credential`,
  `linkRule`, `emailTrust`. A plan that changes one, or creates or deletes a row, marks the step an
  access step; a PAT applies it only under `config.apply.destructive-by-pat`.
- **Validation** is core's hook `oidc-provider-rules` (the field rules, both `JSON` schemas, the
  issuer URL, uniqueness, the credential's type).
- **An issuer change** clears the endpoints, `discoveredAt` and `idTokenSigningAlgs`, sets
  `discoveryStatus` `pending` and enqueues a discovery (C4). The provider is not ready until it
  succeeds, and the credential's binding no longer matches (C3), so no sign-in can reach a new
  issuer with an old secret.
- **Seed:** none. Tenants add their own providers.
- **Setup page:** seeded `ui-routes` `core.oidc-providers`, `core.oidc-providers.new` and
  `core.oidc-providers.edit` (`/oidc-providers`, setup category `administration`, permission
  `MANAGE_USERS`) and `ui-views` of the same names, built like `core.auth-methods` from the generated
  editor's blocks (spec p2/19, p2/41). The edit view shows `redirectUri`, the discovery fields
  read-only, and a "Discover again" action that posts `oidc-provider-discoveries`. No block is new.

### The `oidc` method kind (extends spec p5/02)

- `auth-methods.kind` serves `oidc`. An `oidc` row requires `provider` (`400`
  `AUTH_METHOD_PROVIDER_REQUIRED` at `/data/attributes/provider`), and `provider` gains
  `x-kn-ref {type: oidc-providers, by: key, onDelete: restrict}` (p5/02 review finding 8: the type
  stays `STRING`). One row per (`oidc`, `provider`) (p5/02's `AUTH_METHOD_DUPLICATE`).
- `oidc` serves `userTypes` `INTERNAL` only in this slice. `PORTAL` is slice p5/10's (`400`
  `AUTH_METHOD_NOT_SERVED`).
- `auth-methods` gains the optional member `profiles` (schema `auth-method-profiles.v1`: 1–100
  unique profile names, sorted on write; absent or null means every profile), an access attribute.
  Each name must exist (`400` `AUTH_METHOD_PROFILE_UNKNOWN` at `/data/attributes/profiles/<i>`), and
  a profile a method names cannot be deleted (`409` `IN_USE`, `meta.dependants`).
- **The lockout guard** (p5/02 C3, amended by its decided Q2). At commit, the tenant has at least
  one *usable* method: enabled, `userTypes` holds `INTERNAL`, its kind needs no provider or its
  provider is ready and names a credential that is active and holds a secret, and `profiles` is
  absent or names a profile that holds `MANAGE_USERS` and that some `ACTIVE` `INTERNAL` user holds.
  Otherwise `409` `AUTH_METHODS_LOCKOUT`. It runs, as the commit-stage check p5/02 defined, on every
  transaction that writes `auth-methods`, an `oidc-providers` row's `issuer` or `credential`,
  `credentials`, `profiles`, profile grants, `permissions`, or a user's `profileId` or `status`. A
  plan checks its end state. The discovery job only makes a provider ready, never unready (C4), so
  it never trips the guard.
- **What the guard does not see.** Links live in kn-identity's schema (D3), so the guard cannot tell
  whether an admin can still *reach* an `oidc` method: an SSO-only tenant whose provider has
  `linkRule: confirm-password` and no usable password method can make no new link (C12). This is
  accepted: the admin page of `auth-methods` warns when the last usable password method is
  disabled while an `oidc` method's provider has `confirm-password`, and a platform admin restores a
  locked-out tenant by resetting its `password` method to the packaged row (the cross-tenant
  `…/admin/tenants/{id}/config/item-resets`, spec p2/41).
- **The page section** (KIT `signin.html`) for an `oidc` method is a form, so the start is a post
  bound to the pending request:

  ```html
  <section class="method" id="method-<name>" data-method-kind="oidc" aria-label="<label>">
    <form method="post" action="<I>/federation/start">
      <input type="hidden" name="auth_request" value="…">
      <input type="hidden" name="method" value="<name>">
      <button type="submit" id="method-<name>-submit" class="btn-secondary"><label></button>
    </form>
  </section>
  ```

  `label` is the method's label, else `module.kn-identity.sign-in.method.oidc` ("Continue with
  {provider}", `{provider}` the provider's `displayName`). A method whose provider is not ready is
  not sent by core (C5) and so not shown.
- **Notices.** After a failed federated sign-in the sign-in page shows `.alert-error`
  `#federation-failed` with `module.kn-identity.sign-in.federation-failed` ("Sign-in with
  {method} did not complete. Try again or use another method."), one text for every reason (R9).
- **`idp_hint`** on `I/oauth2/authorize` names a method by `name`. When that method is enabled,
  offered to `INTERNAL` and its provider is ready, kn-identity skips the page and starts that method directly
  (a `303` to the provider). Any other value is ignored and the page renders; it is never an error,
  and it is never echoed.

### Discovery (core)

- **When.** A discovery is enqueued (queue kind `core.oidc-discovery`, spec p3/01, in the write's
  transaction) when a provider is created, when its `issuer` changes, and on `POST
  /{slug}/api/oidc-provider-discoveries` with the relationship `provider` (`202 Accepted`, body
  `{"meta":{"discoveryStatus":"pending"}}`; a provider the caller cannot see is `404`; a second
  request within `federation.discovery.min-interval-seconds` is `429`
  `OIDC_DISCOVERY_TOO_SOON` with `Retry-After`). The write never waits for the network, so a
  config apply or a package load never holds row locks across an outbound call.
- **The fetch.** `GET <issuer without one trailing "/">/.well-known/openid-configuration` through
  `kn-egress` with the `net.egress.*` policy (spec p3/05 C18), `Accept: application/json`, no
  redirect, timeout `federation.discovery.timeout-ms`, cap `federation.discovery.max-bytes`.
- **The checks**, in order, each failing with a code:
  1. the fetch: `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED` (spec p3/05 C16's
     vocabulary); a status other than `200`, a body over the cap, or not a JSON object:
     `UNEXPECTED_ANSWER`;
  2. `issuer` is a string equal to the row's `issuer` byte for byte: `ISSUER_MISMATCH`;
  3. `authorization_endpoint`, `token_endpoint` and `jwks_uri` are absolute `https` URLs without
     userinfo or fragment, each ≤ 500 characters: `UNSUPPORTED`;
  4. `response_types_supported` holds `code`; `code_challenge_methods_supported`, when present,
     holds `S256`; `id_token_signing_alg_values_supported` meets `RS256`, `PS256` or `ES256`;
     `token_endpoint_auth_methods_supported`, when present, holds `client_secret_basic` or
     `client_secret_post` (chosen in that order; absent means `client_secret_basic`, as OIDC
     Discovery 3 defaults): `UNSUPPORTED`.
- **The result** is written through the pipeline as `PlatformWriter::OIDC_DISCOVERY` in the
  tenant's `TenantTx`, only if the row's `issuer` still equals the one fetched (a stale result is
  dropped, counted `outcome="stale"`). Success writes the endpoints, the chosen method, the algs,
  `issParameterSupported`, `discoveredAt`, `discoveryStatus` `discovered` and `discoveryError` null.
  A failure writes `discoveryStatus` `error` and the code and **keeps the last good endpoints of the
  same issuer**: a provider that was ready stays ready through an IdP's outage.
- **Retries.** `UNREACHABLE`, `TIMEOUT` and a `5xx` are retried twice with the queue's backoff
  before the failure is written; the others are written at once.
- **Metric** `kn.identity.oidc_discoveries{outcome}` (`discovered`, a code, `stale`), no tenant label.

### The client secret: a vault credential

- **Credential type `oidc-client`** (kn-identity's package, `records/credential-types.json`, owner
  `module:kn-identity`, scope `tenant`, `testable: false`): properties `issuer` and `clientId`, both
  `x-kn-secret-binding: true` (spec p3/05 C7); secret `{clientSecret}`, a string of 1–1024
  characters. Changing `issuer` or `clientId` without a new secret clears the secret (C7).
- **Capability `identity.oidc-client`** (kn-core `vault/oidc_client.rs`, a security path; spec p3/05
  C13's shape for a tenant credential, like `notify.relay`): kn-identity calls `POST
  /internal/vault/capabilities/identity.oidc-client/reads` with exactly `{"tenantId": "<uuid>",
  "provider": "<name>"}` (internal token, `identity.core-call.timeout-ms`). In one `TenantTx` of
  that tenant, core:
  1. refuses a tenant that is unknown or not `ACTIVE`;
  2. reads the provider row by `name` and refuses when it is missing or not ready;
  3. refuses unless some enabled `oidc` method names it (a provider no method offers is never
     opened);
  4. opens the credential the row's `credential` names, only if it is active, of type
     `oidc-client` and has a secret whose envelope opens;
  5. checks the credential's normalized `issuer` and `clientId` equal the row's.

  Steps 1–4 refuse `CREDENTIAL_UNAVAILABLE`, step 5 `CREDENTIAL_BINDING_MISMATCH`. The answer is
  p3/05 C14's (`credential`, `credentialType`, `properties`, `secret`), `Cache-Control: no-store`,
  never logged. A read sets `lastUsedAt` at most once a minute, counts
  `kn_vault_reads_total{capability="identity.oidc-client",outcome}` and is audited
  `vault-credential.read` through the tenant read window per credential, capability, consumer
  (`kn-identity`) and principal (`system`), closed by the tenant windows' closer (p3/05 C19).
- kn-identity reads it once per callback, right before the token request, deserializes it straight
  into `Secret<String>`, and drops it when the request is sent (p3/05 C20). It never caches it.

### Sign-in data (extends p5/02)

`GET /internal/identity/sign-in/{tenantId}` (schema `sign-in-data.v1` → `v1.1`, an added member):
each `oidc` method carries `provider`:

```json
{"name": "acme-sso", "kind": "oidc", "label": null, "position": 50, "userTypes": ["INTERNAL"],
 "profiles": null, "provider": "acme",
 "oidc": {"displayName": "Acme SSO", "issuer": "https://login.example.com/acme", "clientId": "kelta",
          "scopes": ["email", "openid", "profile"], "linkRule": "confirm-password", "emailTrust": "claim",
          "authorizationEndpoint": "https://login.example.com/acme/authorize",
          "tokenEndpoint": "https://login.example.com/acme/token", "jwksUri": "https://login.example.com/acme/jwks",
          "tokenEndpointAuthMethod": "client_secret_basic", "idTokenSigningAlgs": ["RS256"],
          "issParameterSupported": true}}
```

- An `oidc` method whose provider is not ready is left out of `methods` (C5).
- Every method gains `profiles` (null or the list). No secret is ever in this answer.
- The data is read per render and per step (p5/02 C7): the start, the callback and the
  confirmation each read it again, so a method disabled or a provider changed mid-flow takes effect
  at the next step on every replica.

### The broker flow (kn-identity)

All three routes are under `I`, served through the existing public route `identity.tenant`
(`/**`); the tenant comes only from the URL and the assertion (spec p1/09a Topology 3).

**1. Start** (`POST I/federation/start`, form `auth_request`, `method`; or `idp_hint` above):

1. The pending request is found and its browser binding matches (09a C5), else 09a's "Sign-in
   error" page (`400`); an expired or unknown `auth_request` restarts `authorize_url` as 09a does.
2. The sign-in data is read (fail closed: 09a's `503` page). The method must be enabled, of kind
   `oidc`, offered to `INTERNAL`, with a ready provider; otherwise the sign-in page re-renders with
   `#federation-failed` and `sign-in.failed` reason `method-not-offered` (user `null`).
3. kn-identity makes `state`, `nonce` and a PKCE verifier (32 bytes from the OS CSPRNG each,
   base64url) and a fresh binding value (32 bytes), and writes the federation state to
   `KN_IDENTITY_PENDING` under `f.<sha256(state)>`: tenant, method, provider `name`, `issuer`,
   `clientId`, the pending request's id, `sha256(binding)`, `nonce`, the verifier, `createdAt` and
   `expiresAt = min(pending request's expiry, now + identity.federation.state-ttl-seconds)`
   (09a's KV rules: expiry in the value, single use by purge at the read revision).
4. It sets the federation cookie: the session cookie's name plus `-fed` (on https
   `__Host-<name>-<tenant id>-fed`, p1/09a C30, so one per tenant), the binding value, `HttpOnly`,
   `Secure` on https, **`SameSite=Lax` always** (whatever `identity.session.cookie-same-site` says:
   the callback is a top-level navigation from the provider's site), **`Path=/`** and no `Domain`
   (RFC 6265bis requires both of a `__Host-` cookie, and a browser silently drops one that has
   another path), `Max-Age` the state's TTL. One start per browser and tenant: a second start
   replaces the cookie, so the first start's callback fails step 2 of the callback (a second tab
   abandons the first).
5. It answers `303` to `authorizationEndpoint` with its own query kept and `response_type=code`,
   `client_id`, `redirect_uri` (`I/federation/callback/<provider name>`), `scope` (the provider's,
   space-joined), `state`, `nonce`, `code_challenge` (S256 of the verifier),
   `code_challenge_method=S256`, `prompt=login` when the pending request has `prompt=login`, and
   `max_age` when it has one. The state records which of the two it sent (`freshAuthAfter`: the
   earliest acceptable `auth_time`). Nothing else of the pending request (no `login_hint`, no client
   id) is sent to the provider.

**2. Callback** (`GET I/federation/callback/<provider name>?code|error, state, iss`):

1. `state` is looked up by its hash. Missing, expired or already taken: the "Sign-in error" page
   (`400`), `sign-in.failed` reason `federation-state-invalid` (user `null`). Nothing else runs.
2. The state's tenant must be the URL's tenant, its provider the URL's provider name, and
   `sha256(federation cookie)` must equal its binding. Otherwise the "Sign-in error" page (`400`), reason `federation-state-invalid`, and
   **the state is not taken**: a forged callback in another browser or at another tenant cannot
   spend the user's real one.
3. The state is taken (single use). Every later outcome, success or failure, has spent it. The
   federation cookie stays only when the callback ends on the confirmation page (C12), which checks
   it again; every other outcome clears it.
4. `iss`: present, it must equal the provider's `issuer`; absent, it is refused when the state's
   provider has `issParameterSupported` (RFC 9207 §2.4). Reason `idp-mix-up`.
5. `error` present: no token request; reason `idp-error` with `idpError` the value when it is one
   of RFC 6749 §4.1.2.1's codes, else `other`. `error_description` is never read, shown or stored.
6. The sign-in data is read again; the method must still be enabled and offered and its provider
   still ready with the state's `issuer` and `clientId`. Reason `method-not-offered`.
7. The client secret is read (capability above); a refusal is reason `provider-unavailable`.
8. **Token request** through `kn-egress` (the `net.egress.*` policy): `POST tokenEndpoint`,
   `grant_type=authorization_code`, `code`, `redirect_uri`, `code_verifier`, the client
   authenticated by `tokenEndpointAuthMethod` (Basic: RFC 6749 §2.3.1's form-encoding of id and
   secret). Timeout `identity.federation.token-timeout-ms`, cap
   `identity.federation.max-response-bytes`, no redirect. A non-`200`, a body that is not a JSON
   object or has no string `id_token`, or `token_type` other than `Bearer` (case-insensitive):
   reason `idp-token-refused`. The provider's access and refresh tokens are discarded unread.
9. **ID token checks** (C9). A failure is reason `id-token-invalid` with `check` the first failed
   check's name.
10. **Link resolution** (C10–C13): the user the identity names, or a refusal.
11. **The offer check**, on the resolved user before any link is written or session opened: the
    user's `userType` is in the method's `userTypes` and its `profiles` is absent or holds the
    user's profile. Otherwise reason `method-not-offered` (user set). A refused sign-in writes no
    link.

No transaction or lock is held across the capability read, the token request or the JWKS fetch
(rule 8). Link resolution's reads, the link insert, `federated-identity.linked`, the session and
`lastSignInAt` are written in one `TenantTx` under the user's `UserLock` (09b), which re-reads the
link: an unlink that committed first wins, and `DELETE` takes the same lock.

Every refusal from step 4 on renders the sign-in page for the pending request, if it is still
open, with `#federation-failed` (status `200`), else the "Sign-in error" page (`400`); it waits
for `identity.sign-in.min-failure-ms` like a failed password, and writes `sign-in.failed` with its
reason, the provider, and the user when one was identified.

**Success** completes the pending request exactly as a successful password post does (09a, 09b):
a new session (its value gains `authMethod` and `federatedIdentity`, the link's id), the session
cookie, `POST /internal/users/{userId}/logins`, the code, and the `303` to the client. The
session's `auth_time` is the ID token's `auth_time` when it has one, never later than now, else
now. It does not
restart `authorize_url`, so a `SameSite=Strict` session cookie, which the browser withholds from a
cross-site redirect chain, cannot break it. `sign-in.succeeded` carries `method` `federation` and
`authMethod` the method's name (p5/02 C11) and `provider`. The link's `lastSignInAt` is stamped.

**3. Confirmation** (`POST I/federation/confirm`, form `link_request`, `password`; C12):

1. `link_request` is looked up by its hash; missing, expired or taken: the "Sign-in error" page
   (`400`), reason `federation-state-invalid`.
2. Its tenant must be the URL's and `sha256(federation cookie)` its binding, else the same `400`,
   and the request is not taken (as callback step 2).
3. The request is taken. The password is checked by the password path (C12).
4. A wrong password renders the confirmation page again with a new `link_request` (same identity,
   user, pending request and binding; the TTL is not extended past the first one's expiry) until
   the account locks; a locked account ends on the sign-in page with `#federation-failed`.
5. Success runs the offer check and the transaction above, clears the federation cookie and
   completes the sign-in.

### ID token checks (C9)

In this order, on the compact JWS from the token response (OIDC Core 3.1.3.7):

| Check name | Rule |
|---|---|
| `alg` | the protected header's `alg` is in the provider's `idTokenSigningAlgs`; never `none`, never an `HS*` (the client secret is never a verification key); `crit` absent. |
| `signature` | verifies under a key of the provider's JWKS whose `kid` matches the header's (or the only key of a matching `kty` when the header has no `kid`), `use` absent or `sig`, `alg` absent or equal. |
| `iss` | equals the state's `issuer` byte for byte. |
| `aud` | a string equal to `clientId`, or an array whose only member is `clientId` (another audience is refused: OIDC Core 3.1.3.7 step 3, the client trusts no other). |
| `azp` | when present, equals `clientId`. |
| `exp` | a number later than now minus `identity.federation.clock-skew-seconds`. |
| `iat` | a number, not later than now plus the skew, not earlier than now minus `identity.federation.max-id-token-age-seconds`. |
| `nonce` | a string equal to the state's nonce (constant-time compare). |
| `auth_time` | when the start sent `prompt=login` or `max_age`: present, a number, not earlier than the state's `freshAuthAfter` minus the skew (OIDC Core 3.1.2.1). |
| `sub` | a non-empty string of at most 255 ASCII characters (OIDC Core 2). |

**The JWKS** is fetched through `kn-egress` (timeout `identity.federation.token-timeout-ms`, cap
`identity.federation.max-response-bytes`) and kept per (tenant, `jwksUri`) for
`identity.federation.jwks-max-age-seconds`; a `kid` it lacks refetches it at most once per
`identity.federation.jwks-min-refetch-seconds` per (tenant, `jwksUri`). It is a cache of a remote
document keyed by its URL, not of configuration (rule 3 does not apply): a changed `jwksUri`
misses it. Only `RSA` keys of at least 2048 bits and `EC` `P-256` keys are kept.

Identity data is read from the verified ID token only. The userinfo endpoint is not called: its
answer is unsigned, and the ID token already holds `email` and `email_verified` for the scopes
asked.

### Federated identities (kn-identity)

`identity.federated_identity` (kn-identity migration, a tenant table, RLS like
`password_credential`): `id`, `tenant_id`, `user_id`, `provider` (the provider's `name`), `issuer`
(text ≤ 500), `subject` (text ≤ 255), `linked_via` (`verified-email`, `confirm-password`),
`email_at_link` (the email the link was made on), `created_at`, `last_sign_in_at`.
`UNIQUE (tenant_id, issuer, subject)`; `UNIQUE (tenant_id, issuer, user_id)`; `FOREIGN KEY
(tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT`. A user's
anonymization (spec p1/06) deletes their rows in the same transaction (a `users` effect that
kn-identity's schema owns, like the password credential's). A link is found by (`issuer`,
`subject`): deleting a provider keeps its links (the delete is restricted only by the methods that
name it), and a new provider of the same issuer, the same IdP, finds them again and rewrites
`provider` at the next sign-in. An admin removes links with the route below.

**Routes** (JSON:API 1.1, type `federated-identities`, on the issuer base like `claim-links`;
kn-protocol `openapi/identity/federated-identities.yaml`). A new kn-identity edge route
`identity.federated-identities` (`issuer`, tenant, `/federated-identities` and
`/federated-identities/*`, `GET`, `DELETE`, `OPTIONS`, `auth: required`):

- `GET I/federated-identities?filter[user]=<id>` — the caller's own identities, or any user's with
  `MANAGE_USERS`; `filter[user]` is required (`400`). Attributes: `provider`, `issuer`,
  `linkedVia`, `emailAtLink`, `createdAt`, `lastSignInAt`; relationship `user`. `subject` is not
  served (it is the IdP's identifier for the person, and nothing needs it).
- `DELETE I/federated-identities/{id}` — the caller's own, or with `MANAGE_USERS` another user's,
  except a grant holder's, which only that user or a platform admin may remove (spec p1/06 finding
  1; a grant holder's link signs nobody in, C13, but removing it is still theirs). `204`. It ends the sessions whose `federatedIdentity` is that row (09b's session end, with
  the edge's markers), and is audited `federated-identity.unlinked`.
- Another tenant's id, or one the caller may not see, is `404`. A PAT may read and delete; no route
  creates a link (links are made only by proof at sign-in), so none carries `credential-issuance`.

### Settings

kn-identity's (`identity` namespace, platform and tenant scopes unless noted, read live):

| Key | Schema | Default |
|---|---|---|
| `identity.federation.state-ttl-seconds` | integer 60–1800 | 600 |
| `identity.federation.link-confirm-ttl-seconds` | integer 60–900 | 300 |
| `identity.federation.token-timeout-ms` | integer 1000–30000 (platform) | 5000 |
| `identity.federation.max-response-bytes` | integer 4096–1048576 (platform) | 65536 |
| `identity.federation.jwks-max-age-seconds` | integer 60–86400 (platform) | 300 |
| `identity.federation.jwks-min-refetch-seconds` | integer 5–3600 (platform) | 30 |
| `identity.federation.clock-skew-seconds` | integer 0–300 (platform) | 60 |
| `identity.federation.max-id-token-age-seconds` | integer 60–3600 (platform) | 600 |

Core's (`federation` namespace, platform): `federation.discovery.timeout-ms` (1000–30000, 5000),
`federation.discovery.max-bytes` (4096–1048576, 262144), `federation.discovery.min-interval-seconds`
(0–3600, 10).

### The test IdP: Keycloak in the Phase 5 test stacks

Design call 11 (README): real software, pinned by digest, no case reaches the internet.

- **`compose/keycloak.yaml`** (`x-kn-phase: 5`, TEST ONLY: no dev or install stack includes it,
  `kn/tests/compose.rs`): `quay.io/keycloak/keycloak:26.x` by digest (`distribution.yaml`'s
  infrastructure on a Phase 5 pin), `start-dev`, HTTPS on 8443 with a committed test-only leaf for
  the one host `keycloak`, under a new test-only CA whose `nameConstraints` permit only
  `DNS:keycloak` (`compose/keycloak/gen-certs.sh`, as `compose/mailpit-relay/` does; its key is never
  written under the repo). `KC_HOSTNAME=https://keycloak:8443`, so every issuer and endpoint is
  `https://keycloak:8443/realms/<realm>/…` on the front and back channel. Health on the management
  port. Published on `127.0.0.1:${KN_DEV_KEYCLOAK_PORT:-8443}` only, for the suite.
- **Trust.** The CA becomes the fifth certificate of `compose/test-ca-bundle.test-only.pem` (a
  security path), which core's service already trusts in the Phase 4 and 5 test overlays
  (`KN_TLS_EXTRA_CA_FILE`). kn-identity reads the same variable through `kn-egress`'s `Roots`
  (`kn_egress::EXTRA_CA_VAR`): in `kn` it is one process; the split stack's new
  `compose/overlays/split.p5.test.yaml` (this slice adds it; p5/23 extends it) gives `kn-identity` and both
  `kn-core` replicas the bundle and includes `compose/keycloak.yaml`. `compose/overlays/p5.test.yaml`
  includes it for `kn`. `kn/tests/compose.rs` checks the bundle is exactly the five files and that
  only the Phase 5 test overlays include Keycloak.
- **Address.** `KN_PHASE=5` makes `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` add
  `keycloak:8443` to `net.egress.allowed-hosts` (exact host and port), keeping its entries.
- **Security path.** `compose/keycloak/` holds a CA that core and kn-identity trust in the test
  overlays: the PR that adds it lists it in `.github/security-paths.yaml`, beside
  `/compose/mailpit-relay/`.
- **The suite reaches Keycloak** at `KEYCLOAK_URL` (default `https://localhost:8443`): its admin
  API, and the browser leg of a sign-in, where the helper sends each `https://keycloak:8443/…` URL
  to `KEYCLOAK_URL` instead (the host cannot resolve `keycloak`; Keycloak's fixed hostname keeps
  every issued URL and token the same). It accepts Keycloak's test certificate only on those
  requests. The gate's runner joins the stack's network and sets `KEYCLOAK_URL` to
  `https://keycloak:8443` (slice p5/23 wires `gate.sh`).
- **Fixtures.** The cases make their own realm, confidential client (redirect URI the provider's
  `redirectUri`) and users through Keycloak's admin API (`KEYCLOAK_ADMIN`,
  `KEYCLOAK_ADMIN_PASSWORD`, local-only literals of the overlay).

### How later slices extend this one

| Slice | Adds | Changes nothing of |
|---|---|---|
| 07 JIT provisioning ([spec](07-jit-provisioning.md)) | mapping rules as data on the provider (claims to profile, groups, status); a first sign-in with no matching user creates one instead of `no-account`; re-applying the mapping at sign-in | the link table, the link rules, the ID token checks |
| 05 MFA | the MFA rule after an `oidc` method; what it reads from the ID token (`amr`, `acr`) to accept the IdP's own MFA | the broker flow up to link resolution |
| 10 Portal sign-in | `oidc` for `PORTAL`, if a tenant needs it | the kind |
| 23 Gate | Keycloak in the gate stacks, `KEYCLOAK_URL` for the runner | the overlays' shape |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant admin adds an OIDC provider with a name, an issuer, a client id and a client secret, and can mark it active or not. | `W/…/IntegrationSystemCollections` `oidcProviders` (inventory `system-collection:oidc-providers`); `M/migration-archive/V103__add_oidc_federation_fields.sql` |
| R2 | The client secret is write-only: no read answers it, and it is never stored in plaintext. | `W/listener/OidcProviderSecretHook.java:1-97` |
| R3 | Saving a provider discovers its endpoints from `<issuer>/.well-known/openid-configuration`; the document's `issuer` must match; the fetch is guarded against private addresses, never follows a redirect, is bounded in time and size. | `W/listener/OidcDiscoveryHook.java:45-230` |
| R4 | A failed discovery never blocks the save; the status records why. | `W/listener/OidcDiscoveryHook.java:52-60` |
| R5 | The sign-in page shows a button per active provider of the tenant; it starts the authorization code flow at the provider. | `A/controller/LoginController.java:94-105`; `A/federation/DynamicClientRegistrationRepository.java:118-140` |
| R6 | `idp_hint` naming a provider sends the browser straight to it; an unknown hint is ignored. | `A/controller/LoginController.java:73-82`; `A/config/IdpHintAwareLoginEntryPoint.java` |
| R7 | The token exchange, user info and JWKS calls go through the outbound guard, follow no redirect and have connect and read timeouts. | `A/federation/OidcLoginHttp.java:24-56` |
| R8 | The ID token is verified: signature through the provider's JWKS, the default OIDC validators (issuer, audience, expiry, nonce). | `A/federation/OidcLoginHttp.java:118-140` |
| R9 | A failed federated sign-in returns to the sign-in page with a generic notice. | `A/federation/FederatedLoginSuccessHandler.java:63-85` (`/login?federation`) |
| R10 | A provider change takes effect without a restart. | `A/federation/DynamicClientRegistrationRepository.java:66-70` (5-minute cache) |
| R11 | A federated sign-in ends in the platform's own authorization code for the client that asked, with the tenant's id in the token. | `A/federation/FederatedLoginSuccessHandler.java:88-110`; kn-acceptance `identity/tests/oidc-federation.spec.ts › idp_hint …` |
| R12 | A federated user signs in only when `ACTIVE`. | `A/federation/FederatedUserMapper.java:171-179` |
| R13 | Only tenant admins manage providers. | `W/interceptor/GatewayStaticRoutes.java:78` (`MANAGE_CONNECTED_APPS`) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`oidc-providers` is a config type** with plan/apply, history, the tree and a generated editor; `active` goes, because the `auth-methods` row's `enabled` offers it. | yes | README design call 1; one switch per method, in the tenant's order. |
| C2 | **Write needs `MANAGE_USERS`**, read `VIEW_SETUP` or `MANAGE_USERS` (today `MANAGE_CONNECTED_APPS`). | yes | Who may let an outside IdP sign users in is a user administrator, as for `auth-methods` (p5/02 C14). |
| C3 | **The secret is a vault credential** of type `oidc-client`, bound to `issuer` and `clientId`, opened only by the capability `identity.oidc-client`, once per callback. Today it is an `enc:v1` field decrypted by kelta-auth and cached with the registration for 5 minutes. | yes (a credential instead of an attribute) | Rule 5; spec p3/05. A changed issuer cannot reuse the old secret. |
| C4 | **Discovery is an outbound job after the save**, with codes, retries, a stale-result guard, and the last good endpoints kept on failure; there are no endpoint overrides; a provider is offered only when ready. A rediscovery is an action (`oidc-provider-discoveries`). | yes | No network call inside a write's transaction (a config apply holds the tenant's locks). Today kelta-auth re-runs discovery at login with admin overrides first; one source of endpoints is simpler, and every OIDC provider publishes discovery. |
| C5 | **A method whose provider is not ready is not offered**, and the lockout guard does not count it. | yes | A button that cannot work is not shown; an admin cannot lock users out behind an IdP never reached. |
| C6 | **The start is a POST bound to the pending request and the browser**, and the callback checks a dedicated `SameSite=Lax`, `Path=/` federation cookie, one start per browser and tenant. Today Spring keeps the request in the HTTP session. | markup: a form per method | Login CSRF (RFC 6749 §10.12) and mix-up between browsers; works whatever `identity.session.cookie-same-site` is. |
| C7 | **The federation state is single use, server-side, short-lived, and bound to the tenant**, and a mismatched callback does not spend it. | yes | Replay and cross-tenant use refused (README → Definition of done). |
| C8 | **PKCE S256 on every start**, even for a confidential client; one redirect URI per provider, matched against the state; RFC 9207 `iss` checked; `prompt=login` and `max_age` forwarded and checked through `auth_time`. | no (to Kelta clients) | OAuth 2.1 / RFC 9700 §2.1.1 and §4.4: code injection and mix-up, also for an IdP without RFC 9207; OIDC Core 3.1.2.1: a client's fresh-authentication request is honoured end to end. |
| C9 | **The ID token checks are listed and closed**: allowed algorithms only (no `none`, no `HS*`), `aud` the client alone, a bounded `iat`, `auth_time` when fresh authentication was asked, constant-time `nonce`, a JWKS refetch on an unknown `kid` that is rate-limited. Identity data comes from the ID token only; userinfo is not called. | yes (refusals) | Today Spring's defaults (RS256 only, userinfo merged in). |
| C10 | **Federated identities link (issuer, `sub`) to a user**, and a linked identity signs in by its link alone. Today every federated sign-in finds or creates the user by the email claim, with no link. | yes | An email changes and can be reassigned at an IdP; `sub` is the stable identifier (OIDC Core 2). |
| C11 | **An unlinked identity joins an existing user only on proof**: an email the IdP verified (`email_verified: true`, or `emailTrust: asserted`), equal to the user's email (ASCII case-insensitive), and the provider's `linkRule`: `verified-email` links at once, `confirm-password` (the default) asks for the user's Kelta password (C12), `never` refuses. A user who is not `ACTIVE` (`user-not-active`), already has an identity of that issuer (`already-linked`) or is a grant holder (C13) is refused; a linked user who is not `ACTIVE` is refused too. Today any email claim takes over the account with that email. | yes | README design call 6. Today's rule lets any IdP a tenant adds sign in as any user, admins included. |
| C12 | **Confirmation by password.** Link resolution that needs it renders the confirmation page: `I/federation/confirm` with a new single-use `link_request` (`KN_IDENTITY_PENDING` `l.<sha256(id)>`, the verified identity, the user, the pending request, the federation cookie's binding, TTL `identity.federation.link-confirm-ttl-seconds`), the user's email masked, one password field. The post is bound to the browser by the federation cookie, which the callback keeps for it, and runs the password path of p5/02 and 09a exactly (dummy hashes, the type and profiles checks, lockout, failure count, `identity.sign-in.min-failure-ms`); success writes the link (`linked_via` `confirm-password`) and completes the sign-in; a failed post spends its `link_request` and renders a new one until lockout (§1 → Confirmation). The password kind must be offered to the user (else `method-not-offered`). | yes | The user proves they own the account, which also covers an IdP that lies about verification. |
| C13 | **A grant holder never signs in by federation.** An unlinked identity whose email matches a grant holder is refused (`grant-holder`, no link written, whatever the rule); a linked identity of a user who holds a platform-admin grant now is refused the same way at every sign-in, so a grant given later does not reach the tenant's IdP. The links stay (listed, removable); they sign in again only once the grant ends. | yes | Spec p1/06 finding 1 and Terms: no tenant confers platform authority. A link hands a credential to whoever runs the tenant's IdP; a one-time confirmation does not control what that IdP does later. |
| C14 | **Admins list and remove links**; removing one ends the sessions it opened. No API creates a link. | yes | Today there is nothing to list: no link exists. A leaver's IdP account must stop opening sessions. |
| C15 | **`profiles` on `auth-methods`** restricts a method to some profiles; the lockout guard requires a usable method open to a `MANAGE_USERS` profile some `ACTIVE` user holds, rechecked on credential, profile, grant, permission and user profile or status writes. A password attempt outside the method's profiles fails like p5/02's type check; a federated sign-in fails the offer check (callback step 11). | yes | p5/02's decided Q2 (break-glass). |
| C16 | **An `oidc` method may be the only internal method** (p5/02 Q2): the guard counts any usable method. | yes | "SSO only" tenants. |
| C17 | **Audit** (spec p2/11): `sign-in.succeeded` gains `method` `federation` and `provider`; `sign-in.failed` gains the reasons `federation-state-invalid`, `idp-mix-up`, `idp-error` (with `idpError`), `idp-token-refused`, `id-token-invalid` (with `check`), `provider-unavailable`, `email-unverified`, `no-account`, `link-not-allowed`, `already-linked`, `grant-holder`, `user-not-active`, `link-confirm-failed`, and the details `provider` and `authMethod` (the method's name, when known: also on p5/02's `method-not-offered` for a password post); a reason with no user coalesces per (tenant, address, reason) as p2/11's `unknown-login`, one with a user per user as `wrong-password`; the IdP's `email` is never the entry's login; new `federated-identity.linked` (`via`) and `federated-identity.unlinked` (actor, `reason` `admin` or `self`); `oidc-providers` changes are config history. The entries never hold a token, a code, `state`, `nonce`, `sub` or `error_description`. | yes (audit API) | README → Definition of done: each sign-in outcome is an audit entry. |
| C18 | **Discovery and the token and JWKS calls go through `kn-egress`**: `https` only, the `net.egress.*` policy, no redirect, the timeouts and caps above. | yes (codes) | Spec p3/05 C18; R3, R7. Today the guard allows `http` and a private range by an env var. |
| C19 | **The pending `PENDING_ACTIVATION` redirect and the invite mail on first sign-in go** with JIT to slice 07. | yes | Slice 07 owns provisioning. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Match or create the user by the email claim on every sign-in | C10, C11; creation is slice 07 | `A/federation/FederatedUserMapper.java:54-150` |
| `isInternal` providers (the platform's own issuer, kept to validate platform JWTs) | The edge trusts only kn-identity's keys (spec p1/10); no provider row validates API tokens. Most of today's 29 rows are this seeded row: provisioning writes one per tenant | `W/listener/TenantProvisioningHook.java:274`; `M/migration-archive/V113__add_is_internal_to_oidc_provider.sql`; usage 29 rows in 28 tenants |
| `audience`, `jwksUri` as admin fields for token validation | The same JWT-validation job, not federation | `M/migration/V1__baseline.sql:3242-3244` |
| `rolesClaim`, `rolesMapping`, `usernameClaim`, `nameClaim`, `emailClaim`, `groupsClaim`, `groupsProfileMapping` | Mapping rules are slice 07's, as data on the provider; this slice reads the standard `email` and `email_verified` claims | `M/migration-archive/V6__add_oidc_claim_mapping.sql`; `A/federation/FederatedUserMapper.java:198-330` |
| Endpoint overrides (`authorizationUri`, `tokenUri`, `userinfoUri`, `jwksUri`, `endSessionUri`) | C4: discovery is the one source | `W/listener/OidcDiscoveryHook.java:84-96` |
| The userinfo call | C9 | `A/federation/OidcLoginHttp.java:84-100` |
| Sign-out at the IdP (`end_session_endpoint`) | Kelta's sign-out ends Kelta's session (09b); signing the user out of their IdP is the IdP's. No tenant asked | — |
| Registration ids `tenantId:providerId` in URLs, the "unknown registration" cache, the 5-minute registration cache | The tenant is the URL's; state carries the provider; nothing is cached but the JWKS | `A/federation/DynamicClientRegistrationRepository.java:60-110`; `A/federation/UnknownRegistrationCache.java` |
| "Encryption key not set disables federation" | The vault key is a bootstrap value core refuses to start without (spec p3/05) | `A/config/FederationConfig.java:47-75` |
| `KELTA_OUTBOUND_ALLOWED_PRIVATE_CIDRS` | `net.egress.allowed-hosts` lists exact destinations (spec p3/05 C22) | kn-acceptance `stack/keycloak/compose.yml` |
| SAML | `later` (README Q2) | 0 SAML IdPs |
| The Fallback profile "Minimum Access" assigned on first sign-in | Slice 07 | `A/federation/FederatedUserMapper.java:28-36` |

## 5. Open questions

No product decision is open: README design call 6 and p5/02's decided Q2 settle the two this
slice would raise. Design calls (recommended; no decision needed unless Craig disagrees):

- **D1. `confirm-password` is the default link rule.** It is the safe default: a tenant that
  trusts its IdP's verification turns on `verified-email`, an access attribute shown in the plan.
  Today's behavior is closest to `verified-email` without the verification check.
- **D2. Discovery after the save, not in it** (C4). The README row says "fetched on save"; the job
  is enqueued by the save, in its transaction, and usually finishes within a second. A synchronous
  fetch would put an outbound call, up to its timeout, inside a write that holds row locks and, in
  a config apply, the tenant's apply lock.
- **D3. Links live in kn-identity's schema**, beside the password credential: a link is a
  credential (it signs a user in). Core holds users; kn-identity holds how they prove who they are.
- **D4. No API creates a link.** A link is made only by proof at sign-in. An admin who wants to
  move a user to SSO sets the rule to `verified-email` or asks the user to sign in once with their
  password. A route that links any identity to any user would be the account-takeover path this
  slice closes.
- **D5. One identity per user per issuer**, and one user per identity. A second account at the same
  IdP is a second user.
- **D6. The federation cookie is its own `SameSite=Lax`, `Path=/` cookie** (C6), so a tenant that sets the
  session cookie `Strict` keeps federation working, and the success answer issues the code without
  a second same-origin hop.
- **D7. The secret's credential type is kn-identity's** (`module:kn-identity`): its consumer owns it,
  as kn-notify owns `smtp-login`. The capability is core's code, like every capability.
- **D8. Keycloak over HTTPS with a name-constrained test CA**, not plain HTTP: `kn-egress` accepts
  only `https`, and the test must run the production client unchanged.

## 6. Test map

`fed` = `acceptance/auth/tests/oidc-federation.spec.ts` (`forSlice('p5/06')`), with
`acceptance/auth/support/federation.ts` (Keycloak's admin API, providers, the federated sign-in
driver). KI-it = `kn_identity::it::federation`, a kn-identity integration test with a local HTTPS
test IdP in Rust (it serves discovery, JWKS and the token endpoint and signs ID tokens with chosen
defects), on `postgres` and `nats`.

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `fed › provider › the config type is served with its schema`; `fed › provider › saving a provider discovers its endpoints`; `kn_core::authz_it::oidc_providers::crud_and_history` | black-box; kn-core |
| R1, C1 | `fed › provider › the type round-trips through the config tree without its discovered fields`; `fed › provider › changing an access attribute is an access step` | black-box |
| R2, C3 | `fed › provider › the client secret is a credential and never a provider attribute`; `fed › provider › a provider a method uses, and the credential a provider uses, cannot be deleted`; `kn_core::authz_it::vault::oidc_client_answer_is_no_store_and_unlogged`, `::oidc_client_refuses_an_unready_or_unoffered_provider`, `::oidc_client_binding_mismatch_after_an_issuer_change`, `::oidc_client_reads_are_audited_in_windows` | black-box; kn-core |
| R3, C4, C18 | `fed › provider › an issuer that does not answer discovery records the error and is not offered`; `fed › provider › a private issuer is DESTINATION_BLOCKED`; `kn_core::authz_it::oidc_discovery::checks_in_order` (each code), `::a_stale_result_is_dropped`, `::a_failure_keeps_the_last_good_endpoints`, `::transient_failures_are_retried`, `::an_issuer_change_clears_the_endpoints` | black-box; kn-core |
| R4, C4 | `fed › provider › rediscovery is an action with a cooldown`; as R3 | black-box |
| C1 | `fed › provider › malformed providers are refused`; `fed › provider › a second provider with the same issuer is a duplicate` | black-box |
| R13, C2 | `fed › provider › a member cannot read or write providers`; `fed › provider › another tenant's provider is not found` | black-box |
| R5, C5, C6 | `fed › sign-in › the sign-in page offers a ready provider's method as a button`; `fed › sign-in › an unready provider's method is not offered, and the guard does not count it`; `fed › refusals › a start from another browser is refused` | black-box |
| R6 | `fed › sign-in › idp_hint starts the method's sign-in directly`; `fed › sign-in › an unknown or disabled idp_hint shows the sign-in page` | black-box |
| R7, C18 | `KI-it::the_token_request_goes_through_egress` (no redirect followed, timeout, cap); `KI-it::jwks_is_cached_and_refetched_once_per_interval` | kn-identity |
| R8, C9 | `KI-it::id_token_checks` (one case per check name: `none`, `HS256` with the secret as key, a foreign `kid`, a wrong key, `iss`, `aud`, `azp` with two audiences, `exp`, `iat` too old and in the future, `nonce`, an empty and an overlong `sub`, `crit`); `KI-it::the_access_token_is_never_read`; `KI-it::userinfo_is_never_called` | kn-identity |
| R9, C17 | `fed › refusals › an IdP error answer shows the failure notice and is audited`; `fed › sign-in › each outcome is audited` | black-box |
| R10, C5 | `fed › refusals › a method disabled after the start is refused at the callback` | black-box |
| R11, C10 | `fed › sign-in › a linked user signs in at Keycloak and gets a code`; `fed › linking › a linked identity stays linked when its email changes at the IdP` | black-box |
| R12 | `fed › refusals › a suspended user cannot sign in with a linked identity, and a reactivated one can` | black-box |
| C6, C7 | `KI-it::the_federation_cookie_is_host_prefixed_lax_and_path_root` (the exact `Set-Cookie`); `fed › refusals › a replayed callback is refused`; `fed › refusals › a callback in another browser is refused and does not spend the state`; `fed › refusals › a callback at another tenant's issuer is refused`; `fed › refusals › a tampered state is refused`; `fed › refusals › an expired start is refused`; `KI-it::state_is_taken_once_under_concurrency` | black-box; kn-identity |
| C8 | `fed › refusals › a second start in the same browser replaces the first`; `fed › refusals › an iss parameter of another issuer is refused`; `fed › refusals › a callback at another provider's redirect URI is refused`; `KI-it::a_code_from_another_start_fails_pkce_or_nonce`; `KI-it::a_missing_iss_is_refused_when_supported`; `KI-it::the_start_sends_s256_and_nothing_of_the_pending_request`; `KI-it::max_age_and_prompt_login_require_a_fresh_auth_time`; `KI-it::the_session_auth_time_is_the_idps` | black-box; kn-identity |
| C3, C7 | `fed › refusals › an inactive credential is provider-unavailable at the callback` | black-box |
| C11 | `fed › linking › an unverified email never links`; `fed › linking › emailTrust asserted links an address the IdP did not verify`; `fed › linking › link rule never refuses an unlinked identity`; `fed › linking › verified-email links on the first sign-in`; `fed › linking › an identity with no account is refused`; `fed › linking › one identity per user per provider`; `KI-it::email_match_is_ascii_case_insensitive_only` | black-box; kn-identity |
| C12 | `fed › linking › confirm-password links only after the user's password`; `fed › linking › a confirmation from another browser is refused`; `fed › linking › a confirmation is single use`; `KI-it::an_expired_link_request_is_refused`; `KI-it::confirmation_runs_the_password_path` (dummy hashes for a type not offered, lockout, floor) | black-box; kn-identity |
| C13 | `fed › linking › a grant holder never signs in by federation`; `KI-it::a_grant_given_after_the_link_refuses_the_link` | black-box; kn-identity |
| C14 | `fed › linking › an admin lists and unlinks a user's identities`; `fed › linking › unlinking ends the sessions the identity opened`; `fed › linking › a member cannot list or unlink another user's identities`; `fed › linking › another tenant cannot see a tenant's identity`; `KI-it::a_grant_holders_link_is_removed_only_by_them_or_a_platform_admin`; `KI-it::anonymization_deletes_links`; `KI-it::an_unlink_racing_a_callback_wins`; `KI-it::a_new_provider_of_the_same_issuer_finds_the_links` | black-box; kn-identity |
| C15 | `fed › sign-in › a method's profiles limit who may use it`; `KI-it::a_portal_user_is_refused_by_an_internal_method_and_not_linked`; `kn_core::authz_it::auth_methods::an_inactive_credential_or_an_unheld_profile_does_not_count`, `::credential_and_user_writes_run_the_guard`; `fed › sign-in › a write that leaves no method for MANAGE_USERS is a lockout`; `kn_core::authz_it::auth_methods::profile_and_grant_writes_run_the_guard`, `::a_profile_a_method_names_cannot_be_deleted` | black-box; kn-core |
| C16 | `fed › sign-in › the only internal method may be a ready oidc method`; `fed › sign-in › a disabled password method is refused at the post` (p5/02's carried case, finding 17) | black-box |
| C17 | as R9; `kn_identity::audit::tests::federation_entries_hold_no_secret_or_subject` | black-box; kn-identity unit |
| C19 | slice 07's cases | — |
| Stack | `kn/tests/compose.rs › phase_five_test_overlays_trust_the_bundle_and_include_keycloak`, `› no_install_includes_keycloak` | kn |

kn-identity's `docs/asvs.json`: V3.5 (federated) and V51 (OAuth/OIDC RP) gain the KI-it cases.

## 7. Contracts touched

kn-protocol (first, rule 9):

- `packages/core/collections/oidc-providers.json` (new); `schemas/config/types/oidc-providers.v1.schema.json`
  (generated); `schemas/identity/oidc-provider-scopes.v1.schema.json`,
  `auth-method-profiles.v1.schema.json` (new);
- `packages/core/collections/auth-methods.json` (`kind` gains `oidc`, `provider`'s `x-kn-ref`,
  `profiles`); `schemas/config/types/auth-methods.v1` regenerated;
- `schemas/internal/sign-in-data.v1.1` (`oidc`, `profiles`);
- `openapi/internal/vault-capabilities.yaml` (`identity.oidc-client`) and its request schema;
- `openapi/core/oidc-provider-discoveries.yaml`; `openapi/identity/federated-identities.yaml`;
- `modules/kn-identity/package/`: `records/credential-types.json` (`oidc-client`, new),
  `records/ui-messages.json` (the keys of §1 and the confirmation page's
  `module.kn-identity.federation.confirm.*`), `platform/setting-definitions.json`, `routes.json`
  (`identity.federated-identities`), `kn-module.json` (version, digest);
- core's `setting-definitions.json` (`federation.*`, namespace `federation`);
- the `event-types` rows and attribute schemas of C17.

kn-core: the collection, hook `oidc-provider-rules` (`crates/core-metadata/src/oidc_providers.rs`), `PlatformWriter::OIDC_DISCOVERY`, the discovery job (`crates/kn-core/src/federation/`; both new security paths), the queue kind
`core.oidc-discovery`, the record extension `redirectUri`, `vault/oidc_client.rs`, the guard's new
inputs, the sign-in data, migration for `oidc_provider` and `auth_method.profiles`; seeded
`ui-routes` and `ui-views`. kn-identity: `federation/` (start, callback, confirmation, the ID token
checks, the JWKS cache), its migration, the routes, `kn-egress` as a dependency. kn-dev:
`compose/keycloak.yaml`, `compose/keycloak/`, the bundle, `compose/overlays/p5.test.yaml`,
`compose/overlays/split.p5.test.yaml`, `scripts/stack-origin.sh`, `acceptance/gate/fixtures.sh`,
`kn/tests/compose.rs`; `acceptance/metadata-contract/support/builders.ts` gains an
`oidc-providers` builder (a provider on an unreachable issuer, so discovery records an error and
nothing else happens) and the `auth-methods` builder's `prepare` makes an `oidc` row on it (p5/02
review finding 1).

## 8. Docs to update

- kn-identity `CLAUDE.md` and `.claude/docs/` (the broker flow, the link table, the federation
  cookie); `docs/asvs.json`.
- kn-core `docs/config-types.md` (`oidc-providers`, `auth-methods`' `profiles` and guard),
  `docs/vault.md` (the capability), `docs/schema.md`, `docs/ui-routes.md`.
- kn-dev: `.claude/docs/stacks.md` (Keycloak, the bundle's fifth CA); `specs/p5/02-sign-in-methods.md`
  (pointers from "How later slices extend this one" and Q2); `specs/p2/11-security-audit-log.md`
  (the reasons and events); `specs/p3/05-credentials-vault.md` (the capability);
  `acceptance/auth/README.md`; this status line; `specs/p5/README.md` row 06; the inventory row's
  notes.

## 9. Review dispositions

Reviewer bot on kelta-io/kn-dev#636 (review of `38089ed`). Every finding is accepted.

| Finding | Disposition |
|---|---|
| B1 blocker: a `__Host-` federation cookie with a sub-path is dropped by browsers | Start step 4: `__Host-<name>-<tenant id>-fed`, `Path=/`, no `Domain` (one per tenant, the name carries the tenant id); D6, C6; `KI-it::the_federation_cookie_is_host_prefixed_lax_and_path_root` checks the exact `Set-Cookie`. |
| B2 blocker: the cookie is cleared before the confirmation needs it | Callback step 3 keeps it when the callback ends on the confirmation page; §1 → Confirmation checks it, spends a failed `link_request` and renders a new one, clears it on success; C12; cases `a confirmation from another browser is refused`, `a confirmation is single use`, `KI-it::an_expired_link_request_is_refused`. |
| B3 blocker: a federated sign-in never checks the user against the method's `userTypes` and `profiles` | Callback step 11, the offer check, on the resolved user before any link or session; C15; `KI-it::a_portal_user_is_refused_by_an_internal_method_and_not_linked`. |
| B4 blocker: a grant holder's link hands platform authority to the tenant's IdP | C13 rewritten: a grant holder never signs in by federation; no link is written, and an existing link of a user granted later is refused at every sign-in (`grant-holder`). C11, C17; `fed › linking › a grant holder never signs in by federation`, `KI-it::a_grant_given_after_the_link_refuses_the_link`. |
| S1: Keycloak SSO cookies break a second login in one case | `support/federation.ts`: each Keycloak login runs in a fresh request context, and redirects are followed only while they stay on Keycloak. |
| S2: `a code from another start` fails the binding, not PKCE | Replaced by `fed › refusals › a second start in the same browser replaces the first` (`400`); code injection is `KI-it::a_code_from_another_start_fails_pkce_or_nonce`; C6 states one start per browser and tenant. |
| S3: the guard counts unusable methods | The guard counts a provider only with an active credential holding a secret, needs a `MANAGE_USERS` profile some `ACTIVE` user holds, and runs on `credentials` and users' `profileId`/`status` writes (p5/02 Q2's list). The `confirm-password` SSO-only gap is stated as accepted, with the admin page's warning and the platform admin's reset (§1 → What the guard does not see). Tests `an_inactive_credential_or_an_unheld_profile_does_not_count`, `credential_and_user_writes_run_the_guard`. |
| S4: no mix-up defence without RFC 9207 | One redirect URI per provider, `I/federation/callback/<name>`; callback step 2 matches it to the state without spending it; C8; `fed › refusals › a callback at another provider's redirect URI is refused`. |
| S5: `max_age` and `prompt=login` not honoured | Start step 5 forwards `max_age`; the `auth_time` check (C9 table); the session's `auth_time` is the IdP's; `KI-it::max_age_and_prompt_login_require_a_fresh_auth_time`, `::the_session_auth_time_is_the_idps`. |
| S6: an unlink can race a callback | The link is re-read and the session written in one `TenantTx` under the user's `UserLock`; `DELETE` takes the same lock; `KI-it::an_unlink_racing_a_callback_wins`. |
| S7: missing security paths | Status line and §7: `compose/keycloak/`, `crates/kn-core/src/federation/`, `crates/core-metadata/src/oidc_providers.rs` join `.github/security-paths.yaml` in the PRs that add them. |
| S8: audit details the cases rely on are not specified | C17: `user-not-active`, `grant-holder`, details `provider` and `authMethod` (also on a password post's `method-not-offered`), coalescing per p2/11, the IdP's email never the login. |
| N1: `302` | `303`. |
| N2: extra audiences | `aud` must be `clientId` alone. |
| N3: Entra multi-tenant issuers | §1: one issuer per provider; a multi-tenant issuer is not served. |
| N4: wrong comment on the discovery error case | Fixed: Keycloak answers `404` for the missing realm. |
| N5: the credential-type case names no credential | It now uses a real `github-token` credential and asserts `OIDC_PROVIDER_CREDENTIAL_TYPE`. |
| N6: links after a provider delete | §1 → Federated identities: links are found by (issuer, subject); a delete keeps them, a new provider of the same issuer finds them; `KI-it::a_new_provider_of_the_same_issuer_finds_the_links`. |
| N7: no lock across calls; link and event in one transaction | §1 → Callback, after step 11. |
| N8: JWKS cache under rule 3 | No change. |

## 10. Build notes

What the build decided where this spec was open or did not match the code (2026-11-17).

| Topic | As built | Why |
|---|---|---|
| Read permission (C2) | `oidc-providers` is readable with `VIEW_SETUP`, `MANAGE_USERS` or `MANAGE_CREDENTIALS`. | The `x-kn-ref` from `credential` makes every credential write read `oidc-providers` (the hook-closure rule), so a profile holding only `MANAGE_CREDENTIALS` lost credential create. A row shows nothing the credential's own properties do not. `VIEW_CREDENTIALS` alone does not read it. |
| Discovery action answer | `202` with `data: null` and `meta.discoveryStatus`. | A JSON:API document needs a primary `data` member. Only the route records the cooldown. |
| `issuer` syntax | Written as `https://host[/path]`, lower-case scheme, no `?`, `#`, `\` or control characters. | The byte-for-byte compare (OIDC Core 3.1.3.7) needs one spelling per issuer. |
| Credential type check | In the `oidc-provider-rules` hook. | One place for every provider rule. |
| Profile in use | The reference guard through `x-kn-ref` answers `409` `IN_USE` with `meta.dependants`. | No separate guard is needed. |
| Lockout triggers | The commit-time triggers on profiles, grants, permissions and users do nothing unless some method names `profiles`; on providers and credentials, unless some method names a provider. The plan-time check stays optimistic; commit enforces it. | A commit must not wait on locks of unrelated tables. |
| Discovery queue | Its own queue kind, found on the workers' 1 s poll; a final give-up is logged and written as the error. | — |
| Unlinked user not `ACTIVE` | `no-account`, not `user-not-active`. | Core's `POST /internal/users/lookup` matches `ACTIVE` users only, and an IdP user need not learn whether an inactive account exists. A *linked* user who is not `ACTIVE` is `user-not-active`. |
| Anonymization | Links are deleted by kn-identity's user rule (`sweeps::end_user_with`, on the principal event), not in core's transaction. | Core never writes kn-identity's schema (D3); the user is no longer `ACTIVE`, so no link signs in meanwhile. |
| Start form | Also carries a hidden `authorize_url`, so an expired pending request restarts as 09a does. | — |
| CSP | `form-action` adds each offered `oidc` method's authorization endpoint origin; the confirmation page adds the client's redirect origin. | The start answers a form post with a redirect, which `form-action` governs. |
| Unlink | Revoke reason `identity-unlinked`. A `DELETE` that races another answers `204`; an unlink that races a callback makes the callback `no-account`. | — |
| Federated session | No `acr`. | Slice 05 decides what the IdP's `acr` and `amr` mean. |
| Confirmation edge cases | A password that must change, or a password method not offered to the user, ends on the sign-in page with `#federation-failed`. | No forced change runs inside a link. |
| Network failures | An unreachable JWKS is `provider-unavailable`; a failed token request is `idp-token-refused`. | — |
| Failure floor | Also on `federation-state-invalid`. | Equal work for every failure. |
| Audit windows | The coalescing key adds `provider`, `authMethod`, `idpError` and `check`. | Two different refusals are two entries. |
| `federated-identities` callers | A session (`amr` with a sign-in method) or a PAT; an app or delegated token is `403`. The `{id}` preflight answers `DELETE` only. | — |
| Test CA bundle | Keycloak's CA is the fifth certificate (the bundle already held four). | — |
| Port | Keycloak is published on `8443`, which the p5/01 module fixture also uses on the host: a run of both moves `KN_DEV_KEYCLOAK_PORT` and `KEYCLOAK_URL` (`.claude/docs/stacks.md`). | — |
| Password post's `method-not-offered` | Carries `authMethod` only when a password method is offered: a disabled method is not in the sign-in data, so its name is unknown and the member is absent. | C17 says "when known". |
| `link-not-allowed` | Refused after the user lookup, so the entry names the matched user; no match is `no-account`. | C17: the user when one was identified. |
| Not seeded yet | The edit view's "Discover again" action. | Follow-up: the generated editor's blocks need an action that posts `oidc-provider-discoveries`. |


> **Later:** p10/14 adds back-channel logout (`POST I/federation/backchannel-logout/<provider>`, reason `idp-logout`), the `sid` of a federated session, `acr` and the broker-down rules R59–R65; runbook in kn-identity `.claude/docs/federation.md`.
