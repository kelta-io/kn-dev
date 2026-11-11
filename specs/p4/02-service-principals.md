# P4.02 — Service principals and signed calls

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted
> 2026-11-11). Security slice: the spec gets the reviewer bot, and its answers are in §9. Code PRs
> touch security paths: kn-core `crates/core-modules/` (the key ring, the signer, the principal
> lifecycle, the principal-token client), `crates/core-metadata/src/actor.rs` (a new
> `PlatformWriter`), `crates/core-authz/` (service profiles); all of kn-identity (the
> service-token grant); kn-edge (the `service` authentication method and route policies);
> kn-sdk-rust `crates/kn-service/src/assertion.rs` (`Amr::Service`), `crates/kn-config/src/lib.rs`
> (a retired variable) and the new `crates/kn-jose/`; kn-dev `kn/src/serve.rs` (identity's address
> handed to core). They merge on green under rule 10's Phase 4 exception, and each PR body names
> the security paths it touches.
> **Repos:** kn-core, kn-identity, kn-edge, kn-sdk-rust, kn-protocol, kn-dev (`kn` wiring,
> `acceptance/modules/`) · **Extractor session:** the p4/02 extractor session, 2026-11-11 ·
> **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `A/` = `kelta-auth/src/main/java/io/kelta/auth/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`, `SDK/` = `kelta-modules/sdk-rust/`,
`HAR/` = `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/`. "Spec p1/NN", "p2/NN"
and "p3/NN" are earlier slices, and their terms are used as defined there: `TenantTx`,
`PlatformTx`, `ConfigChanged`, `Secret<T>`, `Kn-Assertion`, grant, grant token, revocation marker,
`statusChangedAt`, key ring, `kid`, vault envelope, `session-only`, platform writer. "The draft" is
kn-protocol PR #1's v2 text (`module/openapi.yaml` on `feature/protocol-v2-contracts`), which
slice p4/01 cuts to Phase 4. The README's design calls 3 and 4 and its Decisions Q1 and Q2 apply.

## 1. Scope

Inventory rows: `core.modules.signing-jwks`, `core.modules.service-principals`.

Today a module is called by the platform with a short-lived ES256 JWT that binds the call's
method, URL and body, and checks it against the platform's module JWKS. With each call it gets a
short-lived token for its install's service principal, and calls the public API with that token.
The principal is a `SERVICE` user that holds only the module's grants: it is not a seat and cannot
sign in. Kelta Next keeps those jobs. It changes three things. No module and no platform component
holds a long-lived credential for a principal. The signing keys are generated, sealed and rotated
by core, never configured by an operator. Disabling an install ends its tokens.

This slice builds the mechanisms. Slice p4/03 (install) and p4/04 (invocation) call them:

- **The key ring** (kn-core `core-modules`): P-256 keys for two purposes, `module-call` (core's
  assertion on each call to a module) and `principal-grant` (core's request to kn-identity for a
  principal's token). Core generates the keys and seals them with the vault's platform envelope.
  Each purpose has states `next`, `current` and `previous`, and rotates on a schedule or on the
  platform admin's request. The change is broadcast.
- **The module JWKS**: `GET /api/modules/.well-known/jwks.json`, public, one set for the platform.
- **The module call client** (kn-core `core-modules`): one function that every call to a module
  goes through. It signs the assertion, attaches the principal's token and sends the request.
- **Service principals** (kn-core): one `SERVICE` user per install, with its own service profile.
  The lifecycle functions `create`, `suspend`, `resume` and `retire` are called by slice 03.
- **The service-token grant** (kn-identity): RFC 7523's JWT bearer grant on kn-identity's internal
  listener. Core proves who it is with a `principal-grant` signature, and kn-identity mints an
  ordinary `at+jwt` access token for the principal.
- **The `service` authentication method** (kn-edge, kn-sdk-rust, kn-core): the edge admits a
  service token, and every rule written for `amr=pat` also binds `amr=service`.
- **What a module must verify**: the normative checks (M1–M13) that slice 10's `kn-module` and
  `kn-conformance` implement, with kn-protocol vectors.

It moves no gate suite. Its black-box cases are `acceptance/modules/tests/service-principals.spec.ts`
(`forSlice('p4/02')`), which the Phase 4 gate runs (slice 15). The cases that need an installed
module also wait for slice p4/03 (§6).

### Terms

| Term | Meaning |
|---|---|
| install | One tenant's install of one module version (slice p4/03's `tenant-modules` row). |
| module call | One HTTP request core makes to a module's base URL for an install: an action, an event delivery, a lifecycle notice, a schedule run, a health check (slices 03–05). Every attempt is a new call. |
| assertion | The `module-call` JWT core signs for one module call, sent as `Authorization: Bearer`. Not the edge's internal `Kn-Assertion`. |
| service principal | The `SERVICE` user of one install. |
| service profile | The profile of one service principal (`servicePrincipal: true`). It holds the install's consented grants and nothing else. |
| principal token | An access token kn-identity mints for a service principal (`auth_method` `service`), sent to the module as `Kn-Access-Token`. |
| grant request | Core's RFC 7523 request to kn-identity for a principal token, a JWT signed with a `principal-grant` key. |
| ring | The keys of one purpose: at most one `next`, one `current` and one `previous`. |
| base URL | The module version's base URL as slice 01 stores it, normalized by C9. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Core signs every call to a module with a short-lived ES256 JWT that binds the method, the full URL and a hash of the body. A new JWT is signed for each call. | `W/module/ModuleAssertionSigner.java:178-201`, `:82` (60 s); `W/module/ModuleHttpClient.java:307-321` |
| R2 | The public keys are published as an unauthenticated JWKS that modules cache (5 min). It can hold several keys at once, so a key can rotate. The `kid` is the key's RFC 7638 thumbprint. | `W/controller/ModuleJwksController.java:29-51`; `ModuleAssertionSigner.java:156-162`, `:284-288`; `kelta-gateway/src/main/resources/application.yml:236` |
| R3 | A module checks the call before it acts. The algorithm must be ES256 and `kid` must name a key of the JWKS. It checks the signature, `iss` and `aud`, and `exp` with 30 s of skew, and that `exp − iat` is at most 60 s. It checks `htm` and `htu` against the request and compares `body_sha256` in constant time. A `jti` it has already seen is refused. While the JWKS cannot be read, the module answers `503`, not `401`. | `SDK/src/assertion.rs:334-388`, `:390-432`; `SDK/README.md:70-78` |
| R4 | The assertion names the install (`sub`) and its tenant (`tenant_id`, `tenant_slug`). When a user caused the call, it also names that user; a flow action adds how the user was chosen (`initiator`, `run_as`, `owner`). | `ModuleAssertionSigner.java:178-201`, `:215-228`; `W/module/ExternalModuleRegistry.java:285-319` |
| R5 | Each tenant-scoped call also carries a short-lived token for the install's service principal. The module uses it on the public API and never holds a credential of its own. | `ModuleHttpClient.java:307-321`; `W/module/ModuleAccessTokenService.java:26-35`, `:142-175`; `.claude/docs/specs/module-platform/9-external-modules.md:276-281` |
| R6 | Each install has one `SERVICE` user. It is not a seat, has no credential and cannot sign in, even with a password set. | `W/service/ModuleServicePrincipalService.java:71-76`, `:92-96`; `MIG/V220__module_service_principal.sql:18-21`; `HAR/ModuleServicePrincipalScenarioTest.java:157-174` |
| R7 | The principal's access is its own profile, which holds the module's declared grants and `API_ACCESS`. The principal has no other access. | `ModuleServicePrincipalService.java:265-268`, `:410-440`; `HAR/ModuleServicePrincipalScenarioTest.java:109-123` |
| R8 | A write made with the token is the principal's: `createdBy` is the service user. | `HAR/ModuleServicePrincipalScenarioTest.java:88-107` |
| R9 | The users API cannot update or delete a service principal. | spec p1/06 R21; `W/listener/IdentityCollectionGuardHook.java:45-50` |
| R10 | Uninstall deactivates the principal and refuses the tokens it was already issued. | `W/module/ExternalModuleService.java:208-227`; `ModuleServicePrincipalService.java:356-373` |
| R11 | An inactive principal gets no token. | `A/service/KeltaTokenCustomizer.java:56-60`, `:170-187`; `HAR/ModuleServicePrincipalScenarioTest.java:145-155` |
| R12 | An upgrade replaces the principal's grants. Grants that widen need the admin's consent again. Slice 03 does the consent. | `ModuleServicePrincipalService.java:298-347`; `W/module/ExternalModulePlanner.java:447-450` |
| R13 | Each token issue is recorded. | `A/service/ConnectedAppTokenRecorder.java:20-29` |
| R14 | Fetching a module's manifest and UI bundle sends no credential and follows no redirect. | `ModuleHttpClient.java:27-35` |

## 3. Deliberate changes

### Keys

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Core generates the keys and holds them in the vault.** Core keeps two rings, `module-call` and `principal-grant`, in the platform table `module_signing_key`. Its columns are `id uuid`, `purpose`, `kid` (unique), `state` (`next` \| `current` \| `previous`), `public_jwk jsonb`, `envelope bytea`, `created_at`, `activated_at` and `retired_at`. A partial unique index allows one row per `(purpose, state)`. RLS is enabled and forced with no policy, the platform-table convention: only `kn_platform` in a `PlatformTx` reaches it. Keys are P-256, generated with `aws-lc-rs` (`EcdsaKeyPair::generate_pkcs8`). The PKCS#8 DER exists only sealed in `envelope` or in memory as `Secret<Vec<u8>>` and the parsed key pair. No answer, log, trace, event, audit entry, export, bundle or config tree carries it, and no API or command imports or exports a private key. The unused bootstrap variable `KELTA_MODULE_SIGNING_KEY` (kn-sdk-rust `kn-config`) is removed. | no | Rule 5: a private key is a secret, not a setting. Rule 6: bootstrap holds only values that cannot change while running, and these keys rotate. Today the key is a plain-text environment variable, rotated by hand with a restart (`ModuleAssertionSigner.java:78`, `:62-65`), and "a leak forges requests to every tenant's modules" |
| C2 | **Sealing.** Each private key is sealed with the vault's platform envelope (spec p3/05 C5). Its type key is `kn-core/module-signing-key`, its credential id is the row's `id`, and its binding properties are `{purpose, kid}`. A copied envelope, or a key moved to another purpose or `kid`, therefore fails to open. The rows join `kn protection status` (`scope: vault`, purpose `module-signing`), `rewrap` and `clear` (spec p2/21 Annex C; p3/05 C6). `clear` of a key that fails to open deletes that row, and the next rotation replaces it. | no | One sealing path and one runbook for every platform secret |
| C3 | **Rotation.** In one `PlatformTx`, under `pg_advisory_xact_lock` on the purpose: delete `previous`, `current` becomes `previous` (`retired_at`), `next` becomes `current` (`activated_at`), and a fresh key is generated as `next`. The transaction enqueues `ConfigChanged` for `module-signing-keys` and audit `module-signing-key.rotated`. An **emergency** rotation also deletes the old `current` at once instead of keeping it as `previous`. Rotation runs three ways: (a) the background task `module signing rotation`, which on every replica every 10 min rotates each purpose whose `current.activated_at` is older than `modules.signing.rotation-days`, where the replica that does not get the lock does nothing; (b) `POST /{slug}/api/admin/module-signing-key-rotations` (C5); (c) `kn modules keys rotate [--purpose …] [--emergency]` (`DATABASE_*` only, exit `0`, `1`, `2`). | yes (admin route) | A key that signs is published one whole rotation period before it signs, so a module that caches the JWKS already knows it. The key it replaced stays published one more period. No timed waits and no restarts. Today, rotation is an operator editing an environment variable on every pod in a set order (`.claude/docs/specs/module-platform/9-external-modules.md:224-228`) |
| C4 | **Every replica signs with the same `current`.** Each core replica loads both rings at start, through the startup task `module signing keys`, which is not ready until each purpose has a `current` and a `next`. It reloads only in its `ConfigChanged` handler, including the `reloaded` deliveries on reconnect (rule 3). A replica that has not yet reloaded signs with the key that just became `previous`, which is still published, so its calls still verify. After an emergency rotation, its calls fail at modules until it reloads. Core reads keys only through the ring and never per call. The migrate step `provision-module-signing-keys` creates any missing `current` and `next` at once, idempotently. `kn migrate` runs it after `load-core-metadata-package`, so a fresh install starts ready. | no | Rule 3; spec p1/02 (`migrate` is the one writer at install) |
| C5 | **Admin routes** (JSON:API, platform admin only: `MANAGE_TENANTS` through the grant, route tag `session-only`, so the edge refuses `amr` other than `oidc`, and core checks again). `GET /{slug}/api/admin/module-signing-keys[/{id}]` returns resources `module-signing-keys` with `purpose`, `kid`, `state`, `publicJwk`, `createdAt`, `activatedAt` and `retiredAt`, and never a private member or the envelope. `POST /{slug}/api/admin/module-signing-key-rotations` takes `purpose` (required, `module-call` \| `principal-grant`), `emergency` (boolean, default `false`) and `reason` (at most 500 characters). It answers `201` with `Location` and a `module-signing-key-rotations` resource: `purpose`, `emergency`, `reason`, `activatedKid`, `retiredKid` (the old `current`, now `previous`; null on an emergency), `discardedKids` (the old `previous`, and on an emergency the old `current` too), `nextKid`, `rotatedAt` and `rotatedBy`. Rotation rows are kept, refuse edits and deletes, and are listed by `GET …/module-signing-key-rotations[/{id}]`. Every route has `x-kn-caller` (spec p2/40). | yes | Rule 2. A rotation is a resource write (spec p2/40), and an operator needs to see which key signs |

### The module JWKS

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **`GET /api/modules/.well-known/jwks.json`**: route `core.modules.jwks` (`base: root`, `tenant: false`, `auth: public`, target `kn-core`). The `api` segment is already one the edge reserves (`edge.api`). It returns the public keys of the `module-call` ring (`next`, `current` and `previous`, when present) in this order. Each key has `kty` `EC`, `crv` `P-256`, `x`, `y`, `kid` (the RFC 7638 thumbprint), `use` `sig` and `alg` `ES256`, and no other member. Media type `application/jwk-set+json` (RFC 7517 §8.5), `Cache-Control: public, max-age=<modules.jwks.max-age-seconds>`, a strong `ETag`, and `304` to a matching `If-None-Match`. Core serves it from the in-memory ring, with no database read. `HEAD` answers the same headers. The `principal-grant` ring is never in it (C19). The edge's public-route admission applies (spec p2/18). | yes | R2. Rule 2: a JWKS follows RFC 7517, not JSON:API. One set for every tenant, since tenancy is a claim (C8). The path is the draft's, so the issuer and the JWKS URL stay one configured value |

### The assertion

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C7 | **Header**: `alg` `ES256`, `kid` (the signing key's thumbprint), and `typ` `kn-module-call+jwt`. There is no `jku`, `jwk`, `x5u`, `x5c` or `crit`. | yes (modules) | RFC 8725 §3.11 explicit typing: a module cannot mistake another JWT for a call, and a call is never valid as anything else. Today `typ` is `JWT` |
| C8 | **Claims.** `iss`: `{platform.public-base-url}/api/modules`. `aud`: the install's base URL (C9). `sub`: the install id. `tenant_id`, `tenant_slug`. `kpv`: `2`. `htm`: the request method, upper case. `htu`: the request URL (C9). `body_sha256`: C10. `iat`. `exp` = `iat + modules.assertion.lifetime-seconds`. `jti`: a random UUIDv4, new for each call. `caller` appears only when a user's action caused the call: `{sub, user_type, source}`, where `user_type` is `INTERNAL`, `PORTAL` or `SERVICE` and `source` is an open set: `initiator`, `run_as`, `owner`, absent off a flow. Slices 04–07 decide which calls set it. Nothing else: no grants, no settings, no token. A blank `platform.public-base-url` makes every module call fail with `MODULE_SIGNING_UNAVAILABLE`, and the startup task logs it once. | yes (modules) | R1, R4. The draft's `aud` (the module id) names the module the manifest claims to be. With install by URL (Q1), two tenants' different modules can claim one id, so only the destination is unique. The draft's `act` is renamed `caller`: RFC 8693's `act` names the party a subject delegated to, and here the user did not delegate to the module |
| C9 | **`aud` and `htu`.** Slice 01 normalizes the base URL once, when it stores a version (§5 X1): scheme and host lower-cased; IDNA A-labels; no userinfo, query or fragment; the default port dropped; no trailing slash; the path's percent-encoding kept as given. `htu` is the base URL, then the request path below it, then `?` and the query when there is one, exactly as written on the request line. Core sends that request line unchanged after signing. It never re-encodes, re-orders or drops a query parameter, and follows no redirect. | yes (modules) | R1; the reference builds `htu` the same way (`ModuleHttpClient.java:281-282`, `:177-200`). Byte equality is the only comparison two independent implementations agree on |
| C10 | **`body_sha256`** is the base64url (unpadded) SHA-256 of the body bytes as sent. With no body, it is the hash of the empty string. Core never sets `Content-Encoding` on a module call, so the bytes the module reads after removing the transfer coding are the bytes that were hashed. | yes (modules) | R1. The draft says base64url while today's SDK README says hex (`SDK/README.md:62`); this states one |
| C11 | **The headers of a module call.** `Authorization: Bearer <assertion>`, `Kn-Access-Token: <principal token>` (C21), `Content-Type`, `traceparent` and `Idempotency-Key` (slices 04, 05). Nothing else identifies the platform or a user. A call never carries `KN_INTERNAL_TOKEN`, a `Kn-Assertion`, a cookie or a user's token. `Authorization` and `Kn-Access-Token` are redacted in every log and span. A call to a module installed by URL goes through `kn-egress` (spec p3/05 C18; slice 04 adds the per-install policy). A module call follows no redirect. The fetches of slice 01 carry neither header (R14). | yes (modules) | R5. A module is untrusted (Q1): it must receive nothing it could replay inside the platform |
| C12 | **Lifetime and replay.** `modules.assertion.lifetime-seconds` is 10–60, default 30. Core signs immediately before it sends. A retry is a new call with a new assertion and a new `jti`: an assertion is never reused, cached or queued. A module refuses a `jti` it has seen until `exp` plus its skew (M12). A retried operation is recognized by its `Idempotency-Key`, never by its `jti`. | yes (modules) | R3. Today the platform has no replay protection of its own (`ModuleAssertionSigner.java:178-201`) |
| C13 | **What a module must verify** is normative and published as kn-protocol vectors. It is listed under "Module verification" below. | yes (modules) | R3; the draft omits `jti` and the lifetime cap |

### Module verification

A module MUST refuse a call that fails any check below, with `401` and no body detail. The one
exception is M3's `503`. kn-protocol `module/openapi.yaml` → "Authenticating the platform" says
these checks in this order, and `schemas/modules/module-call-vectors.json` carries a fixed key,
requests, assertions and the expected result of each check.

| # | Check |
|---|---|
| M1 | `Authorization` is `Bearer` and a compact JWS of at most 8 KiB. |
| M2 | Header `typ` is `kn-module-call+jwt` (case-insensitive) and `alg` is `ES256`. Any other `alg`, `none` included, fails before a key is looked up. `crit` fails. `jku`, `jwk`, `x5u` and `x5c` are ignored. `kid` is required. |
| M3 | The key comes only from the JWKS of the issuer the module is configured to trust, at `{iss}/.well-known/jwks.json`, never from the token. Only keys with `kty` `EC`, `crv` `P-256`, `use` `sig` or absent, and `alg` `ES256` or absent are kept. The module caches the set for at most the answer's `max-age`, capped at 1 h. An unknown `kid` starts at most one refetch per 10 s, single-flight. While the `kid` is unknown and the last fetch failed, the module answers `503`, so the platform retries instead of failing for good. The JWKS fetch follows no redirect, allows at most 64 KiB and times out. |
| M4 | The signature verifies. |
| M5 | `iss` equals the configured issuer exactly. |
| M6 | `aud` equals the module's own base URL exactly (C9). |
| M7 | `iat` is at most now plus skew, `exp` is after now minus skew, and `exp − iat` is at most 60. Skew is at most 30 s. |
| M8 | `htm` equals the request method. |
| M9 | `htu` equals the base URL, then the raw request path below it, then `?` and the raw query when present, byte for byte. |
| M10 | `body_sha256` equals the base64url (unpadded) SHA-256 of the raw body bytes, computed before any parsing. The comparison is constant-time. |
| M11 | `kpv` is `2`. |
| M12 | `jti` has not been seen. The module keeps each `jti` until `exp` plus skew. A module with several replicas accepts that each replica may admit one replay inside that window, and makes each operation idempotent on `Idempotency-Key`. |
| M13 | `tenant_id` and `sub` name an install the module knows. The module scopes everything it stores by the install. It uses `Kn-Access-Token` only as `Authorization: Bearer` toward `{platform.public-base-url}/{tenant_slug}/api/…`. It never parses the token to decide anything, never sends it elsewhere, and never keeps it past the call, or past the task for an async action (slice 04). |

### Service principals

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **The `SERVICE` row.** `platform_user.user_type` stores `SERVICE` (spec p1/06 X3). A `SERVICE` row has no email, username or credential: `email` becomes nullable, with `CHECK ((user_type = 'SERVICE') = (email IS NULL))`, and a `SERVICE` row with a username is refused by a `CHECK`. `displayName` is the module's display name at install. `status` is `ACTIVE` or `INACTIVE` only. Reads show `userType: SERVICE`. The API's input enum stays `INTERNAL`/`PORTAL`, so a create with `SERVICE` still answers `400` `enum` (spec p1/06 R21). The users API refuses an update or delete of a `SERVICE` row with `403` `MANAGED_BY_MODULE` and detail `Service principals are managed by their module` (R9), since the `ServiceUsers` validator admits only the platform writer `MODULE_HOST`. `/internal/users/lookup` still never matches a `SERVICE` row (spec p1/06 R19), so no sign-in, password reset, claim link or invitation reaches one. `/internal/principals/{tenantId}/{userId}` answers `SERVICE` rows with `userType`. | yes | R6, R9. Today the principal gets a made-up address (`<module>.<hex>@service.kelta.invalid`, `ModuleServicePrincipalService.java:487-489`) only because the column is required |
| C15 | **The service profile.** Each principal holds its own profile, with `servicePrincipal: true` (a read-only attribute, column `profile.service_principal`). `name` is `module-<install id>` and `description` names the module. A `servicePrincipal` profile is held by exactly one `SERVICE` user, and a `SERVICE` user holds only a `servicePrincipal` profile (a unique partial index and a validator). The API refuses, with `403` `MANAGED_BY_MODULE`: an assignment of the profile to any other user, a change of the principal's `profileId`, and any write to the profile or to its system, object or field grant rows by any caller, a platform admin included. Only `MODULE_HOST` writes them. The grants are those slice 03's consent approved, with `API_ACCESS` always among them. The Cedar bundle compiles them as any profile's (spec p2/14, p2/24), so field security, owner scope (spec p2/25) and record history (spec p2/30) apply to a principal's writes as to any user's. Applying or copying a service profile in a config plan or bundle is refused: service profiles are not in the config tree. | yes | R7, R8; README design call 4. Today the profile is `is_system` yet editable through the API, and any permission can be granted to it (accepted risks, `.claude/docs/concerns.md:529-550`) |
| C16 | **Lifecycle functions** (kn-core `core-modules`, public to slice 03). Each takes the install's `TenantTx` and writes as `Actor::Platform(PlatformWriter::MODULE_HOST)`, a new member of the closed set (`core-metadata/src/actor.rs`). `create(install, displayName, grants) → principal` adds the profile and the user. `set_grants(principal, grants)` replaces the profile's grants (upgrade, R12). `suspend(principal)` sets `INACTIVE` (disable). `resume(principal)` sets `ACTIVE` (enable). `retire(principal)` sets `INACTIVE` for good: retired is a flag, `platform_user.retired_at`, and a retired principal never resumes (uninstall). A principal is never deleted. Records, history and audit keep naming it, and a later install of the module gets a new principal. Slice 03 adds the foreign key from the install to the principal. | yes (through slice 03) | R10; one principal per install, not per module (R6) |
| C17 | **Not a seat.** A `SERVICE` user counts toward no user or seat quota (spec p2/06), and the profile assignment and user pickers of the UI list only `INTERNAL` and `PORTAL` users. The users list shows `SERVICE` rows, filterable by `userType`. | yes | R6 |
| C18 | **What a principal cannot do, whatever its grants.** The authentication method of a principal token is `service` (C23). It cannot sign in, change or reset a password, or redeem a claim link (C14). It cannot create a PAT (core already refuses `SERVICE`, `core-identity-data/src/pats.rs:60`, `:428`). It cannot reach a `session-only` route (the edge admits `oidc` only, C23). It cannot approve a config plan (spec p2/31, which needs the browser code flow). It cannot open the realtime socket (`403`: README design call 5, a module subscribes through slice 05). It cannot hold the platform-admin grant (a `CHECK` on `platform_admin` and the grant validator). It is refused at userinfo (`401`). Every rule that refuses or limits `amr=pat` binds `amr=service` too, and core's metadata `Amr` defaults to the limited case (fails closed): PAT consent for destructive config (spec p2/31 R49), guard settings, `session-only`. | yes | README design call 3: no long-lived credential. A module that could mint itself a PAT, a session or a password would outlive its install's disable |

### The principal token

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **The grant: RFC 7523 §2.1, on kn-identity's internal listener.** Core sends `POST /internal/oauth2/token` (`application/x-www-form-urlencoded`, `Authorization: Bearer <KN_INTERNAL_TOKEN>`) with `grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer` and `assertion=<grant request>`. Any other parameter is refused with `invalid_request`, `scope` included. `KN_INTERNAL_TOKEN` only says the caller is a platform service. The grant request's signature says it is core. The public token endpoint keeps `authorization_code` and `refresh_token` only: a `jwt-bearer` grant there answers `400` `unsupported_grant_type`, and discovery does not advertise it (spec p1/09a C9). The edge never forwards `/internal/**` (spec p1/10). | no (one public refusal) | One standard request, signed by the only party that may decide which principal acts. **Client credentials** would need a secret per install that core stores and sends (today's connected app keeps it twice, `ModuleServicePrincipalService.java:114-120`, `:254-283`): a stored secret, against design call 3. **RFC 8693 token exchange** exchanges a token the caller already holds for the subject. Core holds none, so its `subject_token` would be a JWT core makes up: RFC 7523 plus parameters nothing reads. **The internal token alone** would let every holder of it (the edge, kn-notify) mint a token for any principal of any tenant |
| C20 | **The grant request** is a JWT signed with the `principal-grant` ring's `current` key. Header: `alg` `ES256`, `kid`, `typ` `kn-principal-grant+jwt`. Claims: `iss` `kn-core`, `sub` (the principal's user id), `aud` (`{issuer base}/{slug}` of the principal's tenant: the issuer of the token it asks for), `tenant_id`, `iat`, `exp` (`iat + 30`), and `jti` (UUIDv4). kn-identity checks, in order, and answers RFC 6749 §5.2 errors with no detail beyond the code. (1) `KN_INTERNAL_TOKEN` (`401`). (2) The form (`invalid_request`). (3) `typ`, then `alg` before any key lookup, with `crit` refused (`invalid_grant`). (4) `kid` is in core's `principal-grant` keys. kn-identity reads them from core's `GET /internal/modules/principal-grant-jwks` and refreshes every `identity.core-keys.refresh-interval-seconds`. An unknown `kid` starts one refresh, at most once per `identity.core-keys.min-refresh-interval-seconds`, single-flight. While the last refresh failed, it answers `503` `temporarily_unavailable`. (5) The signature. (6) `iss`, and `aud` equal to the tenant's issuer. (7) `exp` after now, `iat` not more than 5 s ahead, and `exp − iat` at most 60. (8) `jti` is new: the grant row's unique `assertion_jti` refuses a replay. (9) The tenant is routable and `ACTIVE`. (10) `/internal/principals/{tenantId}/{sub}` answers a `SERVICE` user that is `ACTIVE`, not retired, and whose `statusChangedAt` is not after `iat`. (4) to (10) fail as `invalid_grant`, except that a core lookup failure answers `503`. A refusal writes a `security` line `service_token.refused` with the reason and counts `kn_identity_service_tokens_total{outcome}`. | no | Separate keys per purpose (C1): a module sees `module-call` signatures and never a signature kn-identity accepts, and an `aud` or `typ` slip cannot turn one into the other. Spec p1/10's JWKS cache rules, reused |
| C21 | **The principal token** is kn-identity's ordinary access token (spec p1/09a, `at+jwt`, RS256, `JWK_SET`). `iss` is `{issuer base}/{slug}`. `sub` is the principal. `aud` is `["{issuer base}/{slug}/api"]`. `client_id` is `kn-module-host`, a reserved id that the `identity.clients` validator refuses. `scope` is `[]`. `tenant_id`, `profile_id`, `profile_name`. `user_type` is `SERVICE`. `auth_method` is `service`. `iat`, `nbf`, `exp`, `jti`. It has no `email` or `preferred_username`, and kn-identity issues no ID token or refresh token for it. Its lifetime is `identity.service-tokens.ttl-seconds` (300–3600, default 900), inside the edge's 86400 s cap (spec p1/10 check 8a). Each mint records an `identity.grant`: `client_id` `kn-module-host`, `session_sid` and `code_hash` null, `scope` `{}`, `assertion_jti` the grant request's `jti`, and `expires_at` the token's `exp`. It also records its one `identity.grant_token`, so the revoke procedure of spec p1/09b finds it. The answer is RFC 6749 §5.1: `access_token`, `token_type` `Bearer`, `expires_in`, `Cache-Control: no-store`. | yes (modules) | One issuer, one verification path at the edge, one revocation model. The draft had core mint service tokens that the edge verifies against core's JWKS: a second issuer and a second revocation path for one kind of token |
| C22 | **Core's token client** (kn-core `core-modules`). Before a tenant-scoped module call, core takes the install's token from a per-replica cache. It requests a new one when the cached token has less than half its lifetime left, with one request in flight per install. It sends the grant to `KN_IDENTITY_INTERNAL_URL`, a new optional kn-core bootstrap value. `kn serve` hands over the loopback listener and refuses an explicit value (`78`). The split stack sets kn-identity's internal listener. The request has its own deadline, `modules.principal-token.timeout-ms` (500–10000, default 2000), no redirect and an 8 KiB answer cap (rule 8). The cache entry for an install is dropped on `kn.inval.principal.<userId>`, on the install's `ConfigChanged`, and on any `401` from kn-identity. A token request that fails, times out or is refused fails that module call with `MODULE_TOKEN_UNAVAILABLE`, which is transient (slices 04 and 05 retry it), and the call is never sent without its token. A call is never sent with an unexpired token of a principal that is `INACTIVE`: the install check of slice 04 comes first. Tokens are `Secret<String>` and are never logged. | no | R5. Today the token is cached per app until 60 s before `exp` (`ModuleAccessTokenService.java:142-175`); half the lifetime leaves every module call at least 450 s of API time by default |

### Using the token, and ending it

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C23 | **The `service` authentication method.** The edge's bearer verification (spec p1/10 checks 1–11) accepts `auth_method` `service` and signs `Kn-Assertion` with `amr` `service` (kn-sdk-rust `kn_service::assertion::Amr::Service`; kn-core metadata `Amr::Service`). The principal answer must match: `service` requires `userType` `SERVICE`, and `internal` requires `INTERNAL` or `PORTAL`. A mismatch answers `401`. The `session-only` policy admits `oidc` only, so it now refuses `service` as it refuses `pat` and a missing `amr`. PAT issuance routes refuse `service` at the edge as well as in core. The realtime socket refuses `service` (C18). The principal reaches the public API as any user does: `API_ACCESS` on the route, then Cedar. | yes | The edge's one verification path (C21). Fails closed: an unknown method is refused |
| C24 | **Disable and uninstall end the tokens.** `suspend` and `retire` set the principal `INACTIVE`. The database trigger stamps `statusChangedAt` (spec p1/09b X17), and core emits `kn.inval.principal.<userId>`. From there spec p1/09b's chain runs unchanged. kn-identity revokes every grant of the user (`user-inactive`) and writes a `j.<jti>` marker for each live token through its outbox, which the edge enforces within about 1 s. The edge refuses a token whose `iat` is before `statusChangedAt` as soon as its principal cache is invalidated, and core refuses a principal that is not `ACTIVE` (spec p1/06, order step 4). `resume` revives no token. Old tokens stay refused by their markers and by the `statusChangedAt` rule, and the next call mints a new one. A tenant that leaves `ACTIVE` ends its principals' tokens through spec p1/09b's tenant sweep. A grant change (`set_grants`) needs no new token: the token names the principal, never its grants. | yes | R10, R11. Today disable only changes the install's status, and the last token keeps working for up to 15 min (`ExternalModuleService.java:192-200`; reference bug) |

### Audit, metrics, settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C25 | **Audit** (spec p2/11): new security `event-types` rows, category `module`. `module-principal.created` (install, module, principal, profile). `module-principal.grants-changed` (added and removed grant names). `module-principal.suspended`, `.resumed` and `.retired`. `service-token.issued` (kn-identity: principal, `jti`, `exp`), coalesced per principal over `identity.service-tokens.audit-window-seconds` (60–86400, default 3600) with `repeats`, as spec p3/05 C19's reads are. `module-signing-key.rotated` (platform: purpose, `activatedKid`, `retiredKid`, `discardedKids`, `nextKid`, `emergency`, `reason`, the trigger `schedule` \| `admin` \| `command`). The actor of a principal's own API writes is `user` with the principal's id: it is a `users` row, and the row's `userType` says it is a service. A module call itself is not an audit entry: it is a span and metrics (C26). What the module then does through the API is audited and historied as the principal's. No entry holds a key, an assertion or a token. | yes (audit log) | R13. Today only token issues are recorded, and key changes leave a startup log line only (`ModuleAssertionSigner.java:131-137`) |
| C26 | **Metrics and logs.** `kn_module_signing_key_age_seconds{purpose,state}`, `kn_module_signing_rotations_total{purpose,trigger}`, `kn_module_calls_signed_total{purpose}`, `kn_module_principal_tokens_total{outcome}` (core: `cached`, `minted`, `failed`), `kn_identity_service_tokens_total{outcome}`. `security` lines: `module_signing.rotated`, `service_token.refused`. | no | Operations: an alert on a key age past twice the rotation period means rotation has stopped |
| C27 | **Settings** (rule 1). Core, platform scope: `modules.signing.rotation-days` (1–365, default 30), `modules.assertion.lifetime-seconds` (10–60, default 30), `modules.jwks.max-age-seconds` (60–3600, default 300), `modules.principal-token.timeout-ms` (500–10000, default 2000). kn-identity, platform scope: `identity.service-tokens.ttl-seconds` (300–3600, default 900), `identity.service-tokens.audit-window-seconds` (60–86400, default 3600), `identity.core-keys.refresh-interval-seconds` (30–86400, default 300), `identity.core-keys.min-refresh-interval-seconds` (1–3600, default 10). Each is a guard setting (`guard: true`, spec p2/31 R49), so a PAT or a principal token cannot change it. | yes | Rule 1 |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| A connected app per install (`kmod_…`, `client_credentials`, its secret stored as a BCrypt hash and again encrypted) | C19: a stored per-install secret is the long-lived credential design call 3 rules out | `ModuleServicePrincipalService.java:114-120`, `:254-283`; `MIG/V220__module_service_principal.sql:13-16` |
| The signing key as an environment variable (`KELTA_MODULE_SIGNING_KEY`), hand rotation, the `SIGNING_NOT_CONFIGURED` blocker | C1–C4: the ring exists from the first `kn migrate`, and serve is not ready without it | `ModuleAssertionSigner.java:62-78`; `ExternalModulePlanner.java:164-166` |
| The made-up service email `@service.kelta.invalid` | C14: a `SERVICE` row has no email | `ModuleServicePrincipalService.java:487-489` |
| An editable `is_system` principal profile; any permission grantable to it | C15: a service profile is written only by its install | `.claude/docs/concerns.md:529-550` |
| Disable that leaves the principal's token alive | reference bug, fixed by C24 (a §3 change) | `ExternalModuleService.java:192-200` |
| The Redis user revocation marker (`user:revoked:<tenant>:<user>`) | spec p1/09b's markers and `statusChangedAt` rule (C24) | `W/service/UserAccessRevocationMarker.java:15-27` |
| `typ: JWT`, `aud` = module id, the claim name `act` | C7, C8 | `ModuleAssertionSigner.java:203-206`, `:178-201` |
| The draft's service tokens minted by core and verified by the edge against core's JWKS | C21: one issuer of access tokens | draft `internal/openapi.yaml:61-62` |
| Per-tenant module signing keys (`tenant_module_signing_key`) | already gone with the JAR runtime (inventory `core.modules.jar-runtime`) | `MIG/V186__tenant_module_signing_key.sql:1-68` |

## 5. Open questions

None for Craig. Q1 and Q2 settle the product calls. Design calls this spec makes, open to review:

- **D1. Core generates and holds the keys; no operator handles one.** A private key that an
  operator generates, pastes and rotates by hand (today) or mounts as a file (the edge's own key)
  is a key that leaks through deploy tooling. The vault already seals platform secrets under the
  key ring that rotates (spec p2/21), so the signing keys add a type, not a mechanism. The cost is
  that the module JWKS is only as safe as `KELTA_ENCRYPTION_KEY`, which every other platform
  secret already depends on.
- **D2. Two purposes, two rings.** One key could sign both module calls and grant requests, kept
  apart by `typ` and `aud` (RFC 8725 allows it). Separate keys mean a module, which receives
  `module-call` signatures, never holds a signature kn-identity would accept, even if an
  implementation skips a check. The second ring is the same code with another `purpose` value.
- **D3. RFC 7523, not RFC 8693 or client credentials** (C19, its Why column).
- **D4. A per-replica token cache, not a token per call.** A token per call would put a
  kn-identity round trip and a grant row on every event delivery. A cached token is still bound to
  one principal, ends on disable within about 1 s, and lives at most 15 min by default. A module
  sees the same token on several calls. That gives it no more than one token per call would: both
  name the same principal and grants.
- **D5. A rotation without timed waits.** `next` is published a whole period before it signs, so
  no step waits for caches. An emergency rotation is the one case that relies on a module's
  unknown-`kid` refetch (M3).
- **D6. The issuer is derived, not a setting.** `iss` = `{platform.public-base-url}/api/modules`,
  and the JWKS sits under it, so a module configures one value. Moving the public base URL is an
  operator change that every module's configuration follows.

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 01** stores the base URL normalized by C9's rules, refuses one it cannot normalize,
  and gives every module call path that value. Module ids are not unique across versions fetched
  by URL (C8).
- **X2. Slice 03** calls C16's functions in the install's `TenantTx`. `create` runs at install
  apply, `set_grants` at upgrade apply, `suspend` at disable, `resume` at enable and `retire` at
  uninstall. Slice 03 owns which grants the consent produces (with `API_ACCESS` always), and the
  foreign key from `tenant-modules` to the principal. Its consent dialog flags permissions that let
  a principal create credentials for others (`MANAGE_USERS`). Its lifecycle notices to the module
  (installed, enabled, disabled, upgraded, uninstalled) are module calls (C11): the `disabled`
  and `uninstalled` notices are sent before `suspend` and `retire`, with a token that is still
  live.
- **X3. Slice 04** sends every action, schedule run and health check through C11's client. It
  fills `caller` on actions (`source` from the run, spec p3/03), and checks the install before
  every call. The async task's heartbeat returns a fresh principal token from C22's client.
- **X4. Slice 05** sends event deliveries through C11's client with no `caller`, and the event id
  as `Idempotency-Key`.
- **X5. Slice 06**: the edge calls a module's routes directly, so it signs `module-call`
  assertions with keys of its own. Its public keys join this JWKS through the same ring table,
  with `purpose` `module-call` and a `signer` column (`kn-core` \| `kn-edge`). It never forwards
  its internal `Kn-Assertion` or the caller's token to a module, and fills `caller` from the
  request.
- **X6. Slice 07** moves kn-notify from `KN_INTERNAL_TOKEN` to signed calls with these rings.
- **X7. Slice 10**: `kn-module` implements M1–M13 on kn-sdk-rust's `kn-jose` (below) and the
  vectors. `kn-conformance` adds these checks, each run against a module under test: a valid call
  is admitted; a tampered body, method, URL or query is `401`; an expired assertion is `401`; a
  replayed `jti` is `401`; `alg` `none` or `HS256` is `401`; an unknown `kid` makes the module
  refetch the JWKS; an unreachable JWKS with an unknown `kid` is `503`; another `aud` is `401`.
  The stub module passes all of them.

**`kn-jose`** (kn-sdk-rust, new, a security path). ES256 JWS sign and verify on `aws-lc-rs`, the
RFC 7638 thumbprint, the JWKS document, and the JWKS cache of spec p1/10 → Keys (refresh interval,
unknown-`kid` single flight, keep the old set on a failed fetch, `503` while unknown). kn-core signs
and serves with it, kn-identity caches core's grant keys with it, and slice 10's `kn-module`
verifies with it. The edge's RS256 cache moves onto it when the edge next changes those paths.
That is not this slice.

## 6. Test map

### Black-box (`acceptance/modules/tests/service-principals.spec.ts`, `forSlice('p4/02')`)

Cases marked † also need an installed module and a call to it. They skip until slice p4/03 is built
(`test.skip(!sliceBuilt('p4/03'), …)`): its lifecycle notices (installed, enabled, disabled; X2) are
the calls they check, so they need no action of slice 04. They drive the suite's fixture module,
which records each request it receives, answers `401` to one that fails M1–M12, and can replay one. The helpers in
`acceptance/modules/support/installs.ts` follow slice 03's install API. The case verifies each
captured assertion itself (`support/module-call.ts`, a reference verifier of M1–M12), so the
failures of tampered and expired calls are tested one check at a time.

| Rule | Test |
|---|---|
| R2, C6 | `service-principals.spec.ts › the module JWKS serves the module-call ring's public ES256 keys and nothing else` |
| C6 | `service-principals.spec.ts › the module JWKS is cacheable and answers 304 to its ETag` |
| C1, C5 | `service-principals.spec.ts › the platform admin lists both rings without private members` |
| C5, C18, C23 | `service-principals.spec.ts › only a platform admin's session reaches the signing-key routes` |
| C3, C5, C6 | `service-principals.spec.ts › a rotation promotes the pre-published key and keeps the previous one published` |
| C3, C6 | `service-principals.spec.ts › an emergency rotation drops the old current key at once` |
| C19 | `service-principals.spec.ts › the principal grant is reachable neither through the edge nor at the public token endpoint` |
| R1, R4, C7–C11 † | `service-principals.spec.ts › every call to the fixture module carries an assertion that verifies against the module JWKS` |
| R3, C9, C10, M8–M10 † | `service-principals.spec.ts › a tampered body, method, path or query fails verification` |
| R3, C12, M7, M12 † | `service-principals.spec.ts › an expired or replayed assertion is refused by the fixture module` |
| C3, C4 † | `service-principals.spec.ts › calls after a rotation are signed by the promoted key` |
| R5, C21 † | `service-principals.spec.ts › the principal token is an access token for the SERVICE user and holds no human claims` |
| R7, R8, C15, C23 † | `service-principals.spec.ts › the principal token reaches the public API with only the consented grants` |
| C18 † | `service-principals.spec.ts › a principal token cannot mint a PAT, reach a session-only route, open the realtime socket or read userinfo` |
| R6, R9, C14, C15, C17 † | `service-principals.spec.ts › the users API shows the principal and refuses to edit it or its profile` |
| R10, R11, C24 † | `service-principals.spec.ts › a disabled install's token is refused and stays refused after it is enabled again` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1, C2 | `core_modules::ring::tests::a_generated_key_is_sealed_and_opens_only_for_its_purpose_and_kid`, `::the_private_key_never_serializes` (`Secret`, no `Serialize`) | kn-core |
| C1 | `kn_core::modules_it::signing::no_answer_log_or_span_carries_a_private_key` (a canary through rotation, list, JWKS, export and audit) | kn-core integration |
| C2 | `kn_core::protection::it::status_counts_module_signing_keys`, `::rewrap_reseals_module_signing_keys`, `::clear_deletes_an_unopenable_key_and_the_next_rotation_replaces_it` | kn-core integration |
| C3 | `kn_core::modules_it::signing::rotation_moves_next_current_previous`, `::emergency_rotation_discards_current`, `::concurrent_rotations_rotate_once` (two replicas, one lock), `::the_schedule_rotates_only_an_old_current` | kn-core integration |
| C3, C25 | `kn_core::modules_it::signing::rotation_is_audited_with_its_trigger`, `::rotation_rows_refuse_edits_and_deletes` | kn-core integration |
| C4 | `kn_core::modules_it::signing::every_replica_signs_with_current_after_the_broadcast`, `::a_replica_that_missed_a_rotation_signs_with_a_still_published_key`, `::serve_is_not_ready_without_both_rings`, `::migrate_provisions_rings_idempotently` | kn-core integration |
| C6 | `core_api::modules::jwks::tests::answers_public_members_only`, `::no_database_read_per_request`, `::etag_and_304` | kn-core |
| C7, C8, C10 | `core_modules::assertion::tests::vectors` (kn-protocol `module-call-vectors.json`), `::caller_only_when_set`, `::empty_body_hashes_the_empty_string` | kn-core |
| C8 | `kn_core::modules_it::calls::a_blank_public_base_url_fails_with_module_signing_unavailable` | kn-core integration |
| C9 | `core_modules::url::tests::htu_is_the_request_line_byte_for_byte`, `::query_order_and_encoding_are_kept`, `::normalization_vectors` | kn-core |
| C11 | `kn_core::modules_it::calls::a_call_carries_only_its_assertion_token_and_trace` (a recording server: no internal token, no `Kn-Assertion`, no cookie), `::no_redirect_is_followed`, `::headers_are_redacted_in_logs_and_spans` | kn-core integration |
| C12 | `kn_core::modules_it::calls::a_retry_signs_a_new_assertion` | kn-core integration |
| M1–M13 | `kn_jose::verify::tests::module_call_vectors` (every vector's expected result), `::alg_none_and_hs256_fail_before_key_lookup`, `::jwks_cache_unknown_kid_single_flight`, `::failed_refresh_with_unknown_kid_is_unavailable` | kn-sdk-rust |
| C14 | `core_identity_data::users::tests::service_rows_have_no_email_or_username`, `::only_module_host_writes_service_rows`, `::lookup_never_matches_service` (spec p1/06 R19 kept); `core_identity_data::internal::tests::principal_answers_service_rows` | kn-core integration |
| C15 | `core_authz::profiles::tests::a_service_profile_is_held_by_its_principal_only`, `::grant_rows_of_a_service_profile_refuse_every_api_writer`, `::a_platform_admin_cannot_edit_a_service_profile`; `kn_core::authz_it::config::a_plan_refuses_a_service_profile` | kn-core integration |
| C15 | `kn_core::authz_it::modules::a_principal_write_is_field_secured_owner_scoped_and_historied` | kn-core integration |
| C16 | `kn_core::modules_it::principals::create_suspend_resume_retire`, `::a_retired_principal_never_resumes`, `::set_grants_recompiles_the_bundle` | kn-core integration |
| C17 | `kn_core::quota::it::service_users_count_toward_no_user_quota` | kn-core |
| C18 | `kn_core::authz_it::modules::a_principal_cannot_create_a_pat`, `::a_principal_cannot_hold_platform_admin`, `::amr_service_is_bound_by_every_pat_rule` (destructive config consent, guard settings), `::a_principal_cannot_open_the_realtime_socket` | kn-core integration |
| C19 | `kn_identity::oidc::token::tests::jwt_bearer_is_unsupported_on_the_public_endpoint`, `::discovery_does_not_advertise_jwt_bearer`; `kn_identity::service_token::tests::needs_the_internal_token`, `::refuses_scope_and_unknown_parameters` | kn-identity |
| C20 | `kn_identity::service_token::tests::refuses_wrong_typ_alg_crit_iss_aud_lifetime_and_skew`, `::refuses_a_module_call_assertion` (a `module-call` key and `typ`), `::refuses_a_replayed_jti`, `::refuses_an_inactive_retired_or_non_service_principal`, `::refuses_a_principal_changed_after_iat`, `::unknown_kid_refreshes_once`, `::failed_refresh_is_temporarily_unavailable`, `::core_lookup_failure_is_503` | kn-identity integration |
| C21 | `kn_identity::service_token::tests::claims` (no `email`, `auth_method` `service`, `client_id` `kn-module-host`, `aud` `I/api`, lifetime), `::records_a_grant_and_grant_token`, `::no_id_or_refresh_token`; `kn_identity::clients::tests::kn_module_host_is_reserved` | kn-identity |
| C22 | `kn_core::modules_it::tokens::reuses_until_half_life`, `::one_request_in_flight_per_install`, `::dropped_on_principal_invalidation`, `::a_failed_request_fails_the_call_transiently_without_sending_it`, `::timeout_is_enforced` | kn-core integration |
| C22 | `kn/tests/modules.rs › core_mints_a_principal_token_through_the_loopback_listener` (`kn serve`; `KN_IDENTITY_INTERNAL_URL` refused) | kn integration |
| C23 | `kn_service::assertion::tests::amr_service_round_trips`; `kn_edge_core::jwt::tests::auth_method_service_needs_a_service_principal`, `::auth_method_internal_refuses_a_service_principal`; `kn_edge_core::policies::session_only_admits_oidc_only` | kn-sdk-rust, kn-edge |
| C24 | `kn/tests/modules.rs › a_suspended_principals_token_is_refused_at_the_edge` (marker within 2 s, then the `statusChangedAt` rule), `› resume_revives_no_token` | kn integration |
| C25 | `kn_core::modules_it::principals::lifecycle_is_audited`; `kn_identity::service_token::tests::issues_are_audited_once_per_window_with_repeats` | kn-core, kn-identity |
| C27 | `core_settings::seed::tests::module_settings_are_guards`; `kn_identity::settings::tests::service_token_settings_are_guards` | kn-core, kn-identity |

## 7. Contracts touched

kn-protocol:

- `module/openapi.yaml` (the v2 text slice 01 lands): "Authenticating the platform" is M1–M13.
  "Calling the platform" names `Kn-Access-Token` (C21, M13). `PlatformAssertionClaims` becomes
  C8's claims (`aud` the base URL, `caller` in place of `act`, `typ`). The `platformAssertion`
  scheme names `{iss}/.well-known/jwks.json`.
- `schemas/modules/module-call-assertion.v1.schema.json` (header and claims, C7, C8) and
  `schemas/modules/module-call-vectors.json`: a fixed test-only P-256 key, its JWK and
  thumbprint, requests (with and without a body or query), their assertions, and for each tampered
  or expired variant the check that fails. `scripts/module-call-vectors.test.mjs` recomputes them.
- `schemas/modules/principal-grant.v1.schema.json` (C20).
- `openapi/core/modules.yaml`: `GET /api/modules/.well-known/jwks.json` (C6, `x-kn-caller`
  public). `openapi/core/platform-admin.yaml`: the `module-signing-keys` and
  `module-signing-key-rotations` routes (C5, `session-only`), with
  `schemas/modules/module-signing-key.v1.schema.json` and `module-signing-key-rotation.v1.schema.json`.
- `openapi/internal/modules.yaml`: core's `GET /internal/modules/principal-grant-jwks`.
  `openapi/identity/internal.yaml`: `POST /internal/oauth2/token` (C19, C20, form body, RFC 6749
  §5 answers).
- `schemas/identity/` access-token claims: `auth_method` gains `service`, `user_type` gains
  `SERVICE`, and `email` and `preferred_username` are absent for `service`. `clients.v1.schema.json`
  reserves `kn-module-host`.
- Route rows: `core.modules.jwks`; `core.api.admin.module-signing-keys*` tagged `session-only`.
  kn-edge's `session-only` policy reads `amr == "oidc"`.
- `schemas/events/event-types.v1.yaml`: C25's rows (category `module`).
- `errors.yaml`: `MANAGED_BY_MODULE` (403). The module-call failure codes `MODULE_SIGNING_UNAVAILABLE`
  and `MODULE_TOKEN_UNAVAILABLE` (transient), for slices 04 and 05 to record.
- Settings: C27's definitions in core's and kn-identity's packages, `guard: true`.
- Bootstrap: kn-core `KN_IDENTITY_INTERNAL_URL` (optional; declared in `kn::DECLARED_VARS`, refused
  by `kn serve`). `KELTA_MODULE_SIGNING_KEY` is removed from kn-config.

## 8. Docs to update

- kn-core `CLAUDE.md` (crate map: `core-modules`; security paths: the ring, the signer, the
  principal functions, the token client), `docs/modules.md` (new: the ring, rotation, the JWKS, the
  call client, principals), `docs/runbooks/module-signing.md` (new: rotation, emergency rotation,
  the key-age alert), `docs/runbooks/field-keys.md` (signing keys in `status`, `rewrap` and
  `clear`), `docs/errors.md`.
- kn-identity `CLAUDE.md` and `docs/tokens.md` (the internal grant, the service token,
  `kn-module-host`).
- kn-edge `CLAUDE.md` (`auth_method` `service`, `session-only` reads `oidc`).
- kn-sdk-rust `CLAUDE.md` (`kn-jose`; `Amr::Service`; `KELTA_MODULE_SIGNING_KEY` removed).
- kn-dev `CLAUDE.md`. The `kn` section gains core's grant client on the loopback listener,
  `KN_IDENTITY_INTERNAL_URL` refused, the migrate step `provision-module-signing-keys`, the
  startup task `module signing keys`, and `kn modules keys rotate`. Rule 10's list gains the
  module host (this PR: kn-core `crates/core-modules/` and `crates/core-wasm/`, kn-sdk-rust
  `crates/kn-jose/` and slice 10's `crates/kn-module/`).
- Spec p2/21 Annex A's domain table (the `kn-core/module-signing-key` type of the vault envelope),
  spec p1/09a's token claims table (`auth_method` `service`), spec p1/10's check list (`service`),
  each with a pointer here.
- `inventory/features.yaml`: `core.modules.signing-jwks` and `core.modules.service-principals`
  turn green when built. This status line.

## 9. Review

The reviewer bot's findings, and where each is answered: filled in when the review lands.
