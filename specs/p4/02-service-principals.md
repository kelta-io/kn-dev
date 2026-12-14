# P4.02 — Service principals and signed calls

> **Status:** ✅ Built (2026-11-12). PRs: kn-sdk-rust [#75](https://github.com/kelta-io/kn-sdk-rust/pull/75)
> (v0.28.0); kn-protocol [#180](https://github.com/kelta-io/kn-protocol/pull/180), #182, #184, #185, #186, #187,
> [#188](https://github.com/kelta-io/kn-protocol/pull/188); kn-edge [#62](https://github.com/kelta-io/kn-edge/pull/62) (v0.7.0),
> [#63](https://github.com/kelta-io/kn-edge/pull/63) (v0.7.1); kn-core [#217](https://github.com/kelta-io/kn-core/pull/217), #220, #222,
> #223, #224 (v0.52.0), [#226](https://github.com/kelta-io/kn-core/pull/226) (v0.52.1); kn-identity
> [#76](https://github.com/kelta-io/kn-identity/pull/76) (v0.7.0), #77, #78 (v0.7.1), #79 (v0.7.2); kn-shell
> [#106](https://github.com/kelta-io/kn-shell/pull/106); kn-dev #513 and the `kn` wiring PR. The 7 black-box cases that need no install
> pass on a local all-in-one stack (`KN_PHASE=4 KN_SLICES=p4/02`), and all 16 passed in slice p4/03's local run.
> Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-11). Security slice: the
> spec gets the reviewer bot, and its answers are in §9. Code PRs touch security paths: kn-core `crates/core-modules/` (the key ring, the signer, the principal
> lifecycle, the principal-token client), `crates/kn-core/src/module_signing.rs` and
> `module_signing/` (the module JWKS, the admin routes, rotation and the `kn modules keys` runner),
> `crates/kn-core/src/protection/module_keys.rs` (the keys in `kn protection`),
> `crates/core-identity-data/src/signin.rs`, `users.rs`, `pats.rs` (`SERVICE` rows, the sign-in
> lookup, PAT issuance), `crates/core-settings/src/api.rs` (`amr` checks),
> `crates/core-metadata/src/actor.rs` (a new `PlatformWriter`), `crates/core-authz/` (service
> profiles, PAT minting, `serviceGrantable`); all of kn-identity (the
> service-token grant); kn-edge (the `service` authentication method and route policies);
> kn-sdk-rust `crates/kn-service/src/assertion.rs` (`Amr::Service`), `crates/kn-config/src/lib.rs`
> (a retired variable) and the new `crates/kn-jose/`; kn-dev `kn/src/serve.rs` (identity's address
> handed to core). They merge on green under rule 10's Phase 4 exception, and each PR body names
> the security paths it touches.
> **Repos:** kn-core, kn-identity, kn-edge, kn-sdk-rust, kn-protocol, kn-dev (`kn` wiring,
> `acceptance/modules/`) · **Extractor session:** the p4/02 extractor session, 2026-11-11 ·
> **Implementer session:** the p4/02 implementer session, 2026-11-11
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).
> **Amended 2026-12-13** by spec [p5/01](../p5/01-delegated-tokens.md) C22–C28 (C11, C20 and M13: the install's principal token on an acting route that declares `principal: true`). Not built yet.
> **Amended by p5/01 C22–C28** ([kn-dev spec p5/01](../p5/01-delegated-tokens.md), 2026-12-13): C11 and M13 (a second header, `Kn-Principal-Token`, bound by `pth`, on a `principal` route), C20 and C21 (the optional `acting` claim of a principal grant request and its `exp` cap).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `A/` = `kelta-auth/src/main/java/io/kelta/auth/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`, `SDK/` = `kelta-modules/sdk-rust/`,
`HAR/` = `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`. "Spec p1/NN", "p2/NN"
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
| R15 | The manifest declares what the principal may do: object grants by collection, field visibility, and existing system permission names, with no wildcards. Rules that need the tenant (an unknown name) are checked when the install is planned. | `RC/module/ExternalModuleManifest.java:84-104`; `RC/module/ModuleManifestParser.java:147-155` |

## 3. Deliberate changes

### Keys

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Core generates the keys and holds them in the vault.** Core keeps two rings, `module-call` and `principal-grant`, in the platform table `module_signing_key`. Its columns are `id uuid`, `purpose`, `kid` (unique), `state` (`next` \| `current` \| `previous`), `public_jwk jsonb`, `envelope bytea`, `created_at`, `activated_at` and `retired_at`. A partial unique index allows one row per `(purpose, state)`. RLS is enabled and forced with no policy, the platform-table convention: only `kn_platform` in a `PlatformTx` reaches it. Keys are P-256, generated with `aws-lc-rs` (`EcdsaKeyPair::generate_pkcs8`). The PKCS#8 DER exists only sealed in `envelope` or in memory as `Secret<Vec<u8>>` and the parsed key pair, and only `current`'s stays in a replica's memory: `next` is opened at each load to check its binding and then dropped, and `previous` is never opened (only modules verify with it). Every open derives the public JWK and its RFC 7638 thumbprint from the private key, and a row whose `public_jwk` or `kid` differs is refused: the startup task is not ready, a reload keeps the ring it has, and a `security` line `module_signing.key_mismatch` names the row. No answer, log, trace, event, audit entry, export, bundle or config tree carries it, and no API or command imports or exports a private key. The unused bootstrap variable `KELTA_MODULE_SIGNING_KEY` (kn-sdk-rust `kn-config`) is removed. | no | Rule 5: a private key is a secret, not a setting. A key that is not in memory cannot leak from it, and a published key is always the half of a sealed one, so a database write alone cannot add a key to the JWKS. Rule 6: bootstrap holds only values that cannot change while running, and these keys rotate. Today the key is a plain-text environment variable, rotated by hand with a restart (`ModuleAssertionSigner.java:78`, `:62-65`), and "a leak forges requests to every tenant's modules" |
| C2 | **Sealing.** Each private key is sealed with the vault's platform envelope (spec p3/05 C5). Its type key is `kn-core/module-signing-key`, its credential id is the row's `id`, and its binding properties are `{purpose, kid}`. A copied envelope, or a key moved to another purpose or `kid`, therefore fails to open. The rows join `kn protection status` (`scope: vault`, `purpose: module-signing`, `tenantId` null; kn-protocol `protection-status-line.v1`), `rewrap` (under each purpose's lock) and `clear` (spec p2/21 Annex C; p3/05 C6), and only when no `--tenant` is named. `kn protection clear --module-signing-key <id> [--unmatched-kid <kid>]` removes a key only when it fails to open or its public half or `kid` differs from its private key; a key sealed under a field key outside the ring needs that field key's exact `kid`, as a vault credential does. In the same transaction and under the purpose's lock, it deletes the row, runs C4's fill step, enqueues `ConfigChanged` for `module-signing-keys` and audits `platform-credential.secret-cleared` (`reason: unopenable`, target type `module-signing-key`), so the ring is whole again when the replicas reload. `kn protection clear` reads the field-key ring already (spec p2/21), so it can seal the new key. | no | One sealing path and one runbook for every platform secret |
| C3 | **Rotation.** In one `PlatformTx`, under `pg_advisory_xact_lock` on the purpose, after reading the ring again under the lock: C4's fill step first adds any missing state, then `previous` is deleted, `current` becomes `previous` (`retired_at`), `next` becomes `current` (`activated_at`), and a fresh key is generated as `next`. The transaction enqueues `ConfigChanged` for `module-signing-keys` and audit `module-signing-key.rotated`. An **emergency** rotation deletes all three keys and generates a fresh `current` and a fresh `next`: a leak that exposed `current` (the database with `KELTA_ENCRYPTION_KEY`, or a replica's memory) may have exposed `next` too, so no stored key survives. Modules learn the new `current` through M3's unknown-`kid` refetch. A non-emergency rotation less than `modules.signing.min-rotation-interval-seconds` after the purpose's last rotation of any kind answers `409` `ROTATION_TOO_SOON` (the scheduled task skips, the command exits `1`), so two quick rotations cannot discard the key a replica that has not reloaded yet still signs with. Rotation runs three ways: (a) the background task `module signing rotation`, which on every replica every 10 min rotates each purpose whose `current.activated_at`, read again under the lock, is older than `modules.signing.rotation-days`, where the replica that does not get the lock does nothing; (b) `POST /{slug}/api/admin/module-signing-key-rotations` (C5); (c) `kn modules keys rotate [--purpose …] [--emergency] [--reason <text>]`, which rotates both purposes when `--purpose` is absent, prints one JSON line per purpose (ids and `kid`s only), reads `DATABASE_*` and the field-key ring as `kn protection` does (`KELTA_ENCRYPTION_KEY`, `KELTA_ENCRYPTION_KEY_PREVIOUS`, built in `config_from`), exit `0`, `1` (refused or failed), `2` (usage) or `78` (configuration). | yes (admin route) | A key that signs is published one whole rotation period before it signs, so a module that caches the JWKS already knows it. The key it replaced stays published one more period. No timed waits and no restarts. An emergency assumes every stored key leaked; its remaining windows are in C4. Today, rotation is an operator editing an environment variable on every pod in a set order (`.claude/docs/specs/module-platform/9-external-modules.md:224-228`) |
| C4 | **Every replica signs with the same `current`.** Each core replica loads both rings at start, through the startup task `module signing keys`. Under each purpose's advisory lock it first runs the **fill step**: it generates and seals a missing `current` and a missing `next` (a fresh install, or a ring that `clear` emptied), so a new install starts ready. The fill is `serve`'s one write, and only for a ring that lacks a state: spec p1/02 C22's "never on `serve` start" covers seeds and packages, and a `serve` whose rings are whole writes nothing (kn-core `cli::tests::serve_writes_nothing` fills them first). `kn migrate` writes no key: it reads only `DATABASE_*` and `NATS_*` (spec p1/02) and has no field key to seal with. The task is not ready until each purpose has a `current` and a `next` that open and match (C1). A replica reloads only in its `ConfigChanged` handler, including the `reloaded` deliveries on reconnect (rule 3). After a normal rotation, a replica that has not reloaded yet signs with the key that just became `previous`, which is still published, so its calls still verify. After an emergency rotation, two windows remain. A replica that has not reloaded signs with a discarded key, which a module accepts while its cached JWKS still lists that key (at most `min(max-age, 1 h)`, M3) and refuses once it has refetched. kn-identity drops a discarded `principal-grant` key in its own `ConfigChanged` handler (C20). Core reads keys only through the ring and never per call. | no | Rule 3. Rule 6: only `serve` and the operator commands hold the field key, so they write the keys. An emergency cannot shorten a module's cache: the runbook pairs an emergency rotation with a field-key rotation (spec p2/21) when the vault key may be the source |
| C5 | **Admin routes** (JSON:API, platform admin only: `MANAGE_TENANTS` through the grant, route tag `session-only`, so the edge refuses `amr` other than `oidc`, and core checks again). `GET /{slug}/api/admin/module-signing-keys[/{id}]` returns resources `module-signing-keys` with `purpose`, `kid`, `state`, `publicJwk`, `createdAt`, `activatedAt` and `retiredAt`, and never a private member or the envelope. `POST /{slug}/api/admin/module-signing-key-rotations` takes `purpose` (required, `module-call` \| `principal-grant`), `emergency` (boolean, default `false`) and `reason` (at most 500 characters). It answers `201` with `Location` and a `module-signing-key-rotations` resource: `purpose`, `emergency`, `reason`, `activatedKid` (the old `next`; on an emergency the fresh `current`), `retiredKid` (the old `current`, now `previous`; null on an emergency), `discardedKids` (the old `previous`; on an emergency all three old keys), `nextKid`, `rotatedAt` and `rotatedBy`. A rotation too soon after the last answers `409` `ROTATION_TOO_SOON` (C3). Rotation rows are kept, refuse edits and deletes, and are listed by `GET …/module-signing-key-rotations[/{id}]`. Every route has `x-kn-caller` (spec p2/40). | yes | Rule 2. A rotation is a resource write (spec p2/40), and an operator needs to see which key signs |

### The module JWKS

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **`GET /api/modules/.well-known/jwks.json`**: route `core.modules.jwks` (`base: root`, `tenant: false`, `auth: public`, target `kn-core`, response-header profile `cacheable`). The `api` segment is already one the edge reserves (`edge.api`). It returns the public keys of the `module-call` ring (`next`, `current` and `previous`, when present) in this order. Each key has `kty` `EC`, `crv` `P-256`, `x`, `y`, `kid` (the RFC 7638 thumbprint), `use` `sig` and `alg` `ES256`, and no other member. Media type `application/jwk-set+json` (RFC 7517 §8.5), `Cache-Control: public, max-age=<modules.jwks.max-age-seconds>`, a strong `ETag`, and `304` to a matching `If-None-Match`. Core serves it from the in-memory ring, with no database read. `HEAD` answers the same headers. The `principal-grant` ring is never in it (C19). The edge's public-route admission applies (spec p2/18). The route is tenantless, so the edge resolves no tenant and signs no `Kn-Assertion` for it, and core serves it without one, as it serves `/actuator/health/**`; the route-table snapshot marks it unasserted. | yes | R2. Rule 2: a JWKS follows RFC 7517, not JSON:API. One set for every tenant, since tenancy is a claim (C8). The path is the draft's, so the issuer and the JWKS URL stay one configured value |

### The assertion

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C7 | **Header**: `alg` `ES256`, `kid` (the signing key's thumbprint), and `typ` `kn-module-call+jwt`. There is no `jku`, `jwk`, `x5u`, `x5c` or `crit`. | yes (modules) | RFC 8725 §3.11 explicit typing: a module cannot mistake another JWT for a call, and a call is never valid as anything else. Today `typ` is `JWT` |
| C8 | **Claims.** `iss`: `{platform.public-base-url}/api/modules`. `aud`: the install's base URL (C9). `sub`: the install id. `tenant_id`, `tenant_slug`. `kpv`: `2`. `htm`: the request method, upper case. `htu`: the request URL (C9). `body_sha256`: C10. `hct`: the `Content-Type` value, present exactly when the call has a body. `idk`: the `Idempotency-Key` value, present exactly when the call carries one. `ath`: the base64url (unpadded) SHA-256 of the `Kn-Access-Token` value, present exactly when the call carries one (DPoP's `ath`, RFC 9449 §4.2). `iat`. `exp` = `iat + modules.assertion.lifetime-seconds`. `jti`: a random UUIDv4, new for each call. `caller` appears only when a user's action caused the call: `{sub, user_type, source}`, where `user_type` is `INTERNAL`, `PORTAL` or `SERVICE` and `source` is an open set: `initiator`, `run_as`, `owner`, absent off a flow. Slices 04–07 decide which calls set it. `caller` is information for the module and adds no authority, except for spec [p6/04](../p6/04-files-attachments.md) C6's record-access check (core answers for the call's `caller.sub` when a native platform module forwards the assertion): the call's token is the principal's, whoever caused it (X3 says how slice 04 checks the caller). Nothing else (but a route call's `route` claim, spec [p4/06](06-module-routes.md) C14): no grants, no settings, no token. Every module call in Phase 4 is tenant-scoped, so `tenant_id` is always present: the draft's platform-scope calls are not ported. `platform.public-base-url` becomes a guard setting (C27). While it is blank every module call fails with `MODULE_SIGNING_UNAVAILABLE`, and the startup task `module signing keys` warns once without gating readiness, since an install with no module needs no issuer. Amended by spec [p4/07](07-ports-notify.md) C7, C15: `caller.source` gains `port` and `user_type` gains `SYSTEM`; a native call's `aud` is `kn-native://<id>` and `sub` the module id, and a `platform`-scope credential test carries `scope: "platform"` and no tenant claims. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C10: on an acting route (`actsFor: "caller"`) the call's token is the caller's delegated token, not the principal's, and the `route` claim carries `actsFor`; on every other call `caller` still adds no authority. | yes (modules) | R1, R4. The draft's `aud` (the module id) names the module the manifest claims to be. With install by URL (Q1), two tenants' different modules can claim one id, so only the destination is unique. The draft's `act` is renamed `caller`: RFC 8693's `act` names the party a subject delegated to, and here the user did not delegate to the module. `hct`, `idk` and `ath` bind the headers that change what a call means: a captured call replayed inside its window cannot be sent with a new `Idempotency-Key`, another body type or another token |
| C9 | **`aud` and `htu`.** Slice 01 normalizes the base URL once, when it stores a version (§5 X1): scheme and host lower-cased; IDNA A-labels; no userinfo, query or fragment; the default port dropped; no trailing slash; the path's percent-encoding kept as given. `htu` is the base URL, then the request path below it, then `?` and the query when there is one, exactly as written on the request line. Core sends that request line unchanged after signing. It never re-encodes, re-orders or drops a query parameter, and follows no redirect. Slices 04–06 build each path below the base URL from fixed segments and manifest keys; before signing, core refuses (`MODULE_CALL_INVALID`) a path with a `.` or `..` segment or an encoded `/` (`%2F`, `%5C`), so a call never leaves the base path, and `htu` is taken from the serialized URL that is sent. | yes (modules) | R1; the reference builds `htu` the same way (`ModuleHttpClient.java:281-282`, `:177-200`). Byte equality is the only comparison two independent implementations agree on |
| C10 | **`body_sha256`** is the base64url (unpadded) SHA-256 of the body bytes as sent. With no body, it is the hash of the empty string. Core never sets `Content-Encoding` on a module call, so the bytes the module reads after removing the transfer coding are the bytes that were hashed. | yes (modules) | R1. The draft says base64url while today's SDK README says hex (`SDK/README.md:62`); this states one |
| C11 | **The headers of a module call.** `Authorization: Bearer <assertion>`, `Kn-Access-Token: <principal token>` (C21), `Content-Type`, `traceparent` and `Idempotency-Key` (slices 04, 05). `Kn-Access-Token` goes only on calls that may use the API: actions, schedule runs, event deliveries, `provides` operations, `http` and `sse` route calls (spec [p4/06](06-module-routes.md) C14; a `ws` handshake gets none), and the `installed`, `enabled` and `upgraded` notices. A route call also passes the caller's request headers spec p4/06 C14 allows (an allowlist on a `required` route, a denylist on a `public` one). It never goes on a health check or on the `disabled` and `uninstalled` notices, so an install that gets no work holds no live token. Nothing else identifies the platform or a user. A call never carries `KN_INTERNAL_TOKEN`, a `Kn-Assertion`, a cookie or a user's token. `Authorization` and `Kn-Access-Token` are redacted in every log and span. Every module call goes through `kn-egress` (spec p3/05 C18, C22), registered versions' included: `https` only, the address checked on every connection because DNS can change after install, a private address only when its `host:port` is in `net.egress.allowed-hosts`, and loopback and link-local (`169.254.0.0/16`, `fe80::/10`) never, even when allowlisted. An unlisted private address fails `DESTINATION_BLOCKED`; a listed host that resolves to loopback or link-local fails `UNREACHABLE` (as built: kn-egress's resolver refuses a local answer on every connection). Slice 04 adds the per-install policy. A module call follows no redirect. The fetches of slice 01 carry neither header (R14). Amended by spec [p4/07](07-ports-notify.md) C15: a native call does not go through `kn-egress`; it goes to the operator's native address. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C9, C10: on an acting route `Kn-Access-Token` is a delegated token minted for the caller and the install's principal, in place of the principal token; a module still never receives the user's own token. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C25 (2026-12-13): an acting `http` route that declares `principal: true` also carries the install's principal token as `Kn-Principal-Token`, bound by the claim `pth`, redacted as `Kn-Access-Token` is. | yes (modules) | R5. A module is untrusted (Q1): it must receive nothing it could replay inside the platform, and a re-pointed host must not turn a signed call into a request to an internal address. Today every module request passes `ModuleHostGuard`, re-checked per request (`ModuleHttpClient.java:25-29`) |
| C12 | **Lifetime and replay.** `modules.assertion.lifetime-seconds` is 10–60, default 30. Core signs immediately before it sends. A retry is a new call with a new assertion and a new `jti`: an assertion is never reused, cached or queued. A module refuses a `jti` it has seen until `exp` plus its skew (M12). A retried operation is recognized by its `Idempotency-Key`, never by its `jti`, and `idk` is signed (C8), so the one replay each module replica may admit inside the window (M12) repeats the same key and the operation stays idempotent. | yes (modules) | R3. Today the platform has no replay protection of its own (`ModuleAssertionSigner.java:178-201`) |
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
| M3 | The key comes only from the JWKS of the issuer the module is configured to trust, at `{iss}/.well-known/jwks.json`, never from the token. An operator may configure one other URL for the same set (an internal route to the same platform); it is `https` unless the issuer itself is `http`, and `iss` is still checked against the configured issuer (amended by spec [p4/10](10-module-sdk.md) C4, 2026-11-13). Only keys with `kty` `EC`, `crv` `P-256`, `use` `sig` or absent, and `alg` `ES256` or absent are kept. The module caches the set for at most the answer's `max-age`, capped at 1 h. An unknown `kid` starts at most one refetch per 10 s, single-flight. While the `kid` is unknown and the last fetch failed, the module answers `503`, so the platform retries instead of failing for good. The JWKS fetch follows no redirect, allows at most 64 KiB and times out. Amended by spec [p4/07](07-ports-notify.md) C18: a native module takes core's keys from `GET /internal/modules/module-call-jwks`. |
| M4 | The signature verifies. |
| M5 | `iss` equals the configured issuer exactly. |
| M6 | `aud` equals the module's own base URL, normalized by C9's rules, exactly. The vectors include normalization cases. |
| M7 | `iat` is at most now plus skew, `exp` is after now minus skew, and `exp − iat` is at most 60. Skew is at most 30 s. |
| M8 | `htm` equals the request method. |
| M9 | `htu` equals the base URL, then the raw request path below it, then `?` and the raw query when present, byte for byte. |
| M10 | `body_sha256` equals the base64url (unpadded) SHA-256 of the raw body bytes, computed before any parsing. `hct` equals `Content-Type`, `idk` equals `Idempotency-Key`, and `ath` equals the base64url SHA-256 of `Kn-Access-Token`, each present exactly when its header is. The comparisons are constant-time. |
| M11 | `kpv` is `2`. |
| M12 | `jti` has not been seen. The module keeps each `jti` until `exp` plus skew. A module with several replicas accepts that each replica may admit one replay inside that window, and makes each operation idempotent on `Idempotency-Key`. |
| M13 | `tenant_id` and `sub` name an install the module knows, except on the `installed` notice, which introduces one (slice 03). A module that trusts several platforms keys installs by `(iss, sub)`. The module scopes everything it stores by the install. It uses `Kn-Access-Token` only as `Authorization: Bearer` toward `{platform.public-base-url}/{tenant_slug}/api/…`, or toward one operator-configured internal base of the same platform, `https` unless the issuer is `http` (amended by spec [p4/10](10-module-sdk.md) C4). It never parses the token to decide anything, never sends it elsewhere, and never keeps it past the call, or past the task for an async action (slice 04). Amended by spec [p4/07](07-ports-notify.md) C18: `sub` is the native module's id, and `tenant_id` names an `ACTIVE` tenant unless the call is the platform-scope credential test. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C20: on an acting route `Kn-Access-Token` is the caller's delegated token; the module still never parses it, and learns who called from `caller` or `GET /api/me`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C27 (2026-12-13): a `principal` route's call also carries `Kn-Principal-Token`; the same rules hold for it, and `pth` binds it (M10). |
| M14 | A call whose path is `{base path}/routes` or below it carries a `route` claim, and a call with a `route` claim has such a path (spec [p4/06](06-module-routes.md) C15). A route call's body, query and headers are its caller's input; on a `public` route, anyone's. |

### Service principals

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **The `SERVICE` row.** `platform_user.user_type` stores `SERVICE` (spec p1/06 X3). A `SERVICE` row has no email, username or credential: `email` becomes nullable, with `CHECK ((user_type = 'SERVICE') = (email IS NULL))`, and a `SERVICE` row with a username is refused by a `CHECK`. `displayName` is the manifest's `name` at install, cut to 80 characters with control and format characters (Unicode `Cc`, `Cf`) removed. The module chose it, so the UI never shows it bare: a `SERVICE` actor in audit, history and pickers is the `ui-messages` entry `module.actor` (`Module: {name}`). `status` is `ACTIVE` or `INACTIVE` only. Reads show `userType: SERVICE`. The API's input enum stays `INTERNAL`/`PORTAL`, so a create with `SERVICE` still answers `400` `enum` (spec p1/06 R21). The users API refuses an update or delete of a `SERVICE` row with `403` `MANAGED_BY_MODULE` and detail `Service principals are managed by their module` (R9), since the `ServiceUsers` validator admits only the platform writer `MODULE_HOST`. `/internal/users/lookup` still never matches a `SERVICE` row (spec p1/06 R19), so no sign-in, password reset, claim link or invitation reaches one. `/internal/principals/{tenantId}/{userId}` answers `SERVICE` rows with `userType`, `email: null` and `retiredAt`. kn-identity's principal client reads `email` as optional (`Option<String>`, a display name that falls back to `displayName`), so the grant (C20), the `kn.inval.principal` consumer and the sweeps read a `SERVICE` answer. | yes | R6, R9. Today the principal gets a made-up address (`<module>.<hex>@service.kelta.invalid`, `ModuleServicePrincipalService.java:487-489`) only because the column is required |
| C15 | **The service profile.** Each principal holds its own profile, with `servicePrincipal: true` (a read-only attribute, column `profile.service_principal`). `name` is `module-<install id>` and `description` names the module. A `servicePrincipal` profile is held by exactly one `SERVICE` user, and a `SERVICE` user holds only a `servicePrincipal` profile (a unique partial index and a validator). The API refuses, with `403` `MANAGED_BY_MODULE`: an assignment of the profile to any other user, a change of the principal's `profileId`, and any write to the profile or to its system, object or field grant rows by any caller, a platform admin included. Only `MODULE_HOST` writes them, and `GRANT_CLEANUP` deletes a grant row when its collection or field is deleted (spec p2/04; `core-authz/src/profiles.rs:486`). The grants are the version's declared `permissions` (C15a) that slice 03's consent approved, with `API_ACCESS` always among them. The Cedar bundle compiles them as any profile's (spec p2/14, p2/24), so field security, owner scope (spec p2/25) and record history (spec p2/30) apply to a principal's writes as to any user's. Applying or copying a service profile in a config plan or bundle is refused: service profiles are not in the config tree. | yes | R7, R8; README design call 4. Today the profile is `is_system` yet editable through the API, and any permission can be granted to it (accepted risks, `.claude/docs/concerns.md:529-550`) |
| C15a | **The manifest declares the grants.** Manifest v2 (spec p4/01 Annex A) gains `permissions`, a closed object, default `{}`. `system`: 0–50 distinct permission names (`^[A-Z][A-Z0-9_]*$`). `API_ACCESS` is always granted and is refused in the list, so there is one way to say it. `objects`: 0–200 entries `{collection, actions}`, one per collection, where `actions` is 1–4 distinct record actions (`read`, `create`, `edit`, `delete`, spec p2/04). `fields`: 0–500 entries `{collection, field, visibility}`, one per field, where `visibility` is `READ_ONLY` or `HIDDEN` (a field without an entry is `VISIBLE`, spec p2/04 C11). No wildcards. Nothing is implied: a collection the module's own package adds needs its `objects` entry too, so the consent lists every grant. Slice 01 checks the shape when it fetches. Slice 03 checks the rest when it plans an install or upgrade: each name resolves in the tenant's `permissions` catalog, collections and fields, or in the package's own. It refuses a permission whose catalog entry has `serviceGrantable: false`, and a write action (`create`, `edit` or `delete`) on a system collection: either would let a principal create a credential or an identity, change another user, or act as one, beyond its install. `serviceGrantable` is a new catalog attribute (default `true`, column `permission.service_grantable`), `false` for `MANAGE_USERS`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_CONNECTED_APPS`, `MANAGE_CREDENTIALS`, `MANAGE_WORKFLOWS` and `MANAGE_TENANTS`; a module's own package may add permissions, each `serviceGrantable` by default. Consent can grant only what the consenting user holds at apply: each declared system permission, and each object action through a grant or a data action; slice 03 checks it again at upgrade consent. The consent is all or nothing: the principal's profile holds exactly the declared `permissions` plus `API_ACCESS`, and the admin approves them or does not install. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C2: `permissions.delegated`, of the same shape, lists what the module may use for a caller on an acting route; it is checked against the catalog's `delegationGrantable` and never enters the principal's profile. | yes (modules) | R15; README design call 4. The grants come from the module, because only the module knows what it needs. They are in the manifest, because a fetched version is immutable and pinned (spec p4/01), so what the admin consented to is the version's. A narrowed consent would leave an install that looks healthy while calls fail on a grant it was refused. The reference's implicit full access to the package's own collections (`RC/module/ExternalModuleManifest.java:85-86`) is a grant the consent never shows. Credentials are not grants: a module's credential reads are the manifest's `credentials[]` (spec p4/01, slice 04). The refusals are data in the catalog, not a list in code (rule 1). `MANAGE_USERS` alone lets its holder mint a PAT for any user (`core-authz/src/pats.rs:148-152`) or put one on an admin profile (spec p2/31 R49), and a principal of a module installed by URL would keep that credential after disable. The consent bound stops an admin from acting, through a module they installed, with grants they do not hold |
| C16 | **Lifecycle functions** (kn-core `core-modules`, public to slice 03). Each takes the install's `TenantTx` and writes as `Actor::Platform(PlatformWriter::MODULE_HOST)`, a new member of the closed set (`core-metadata/src/actor.rs`). `create(install, displayName, grants) → principal` adds the profile and the user. `set_grants(principal, grants)` replaces the profile's grants (upgrade, R12). `suspend(principal)` sets `INACTIVE` (disable). `resume(principal)` sets `ACTIVE` (enable). `retire(principal)` sets `INACTIVE` for good: retired is a flag, `platform_user.retired_at`, and a retired principal never resumes (uninstall). A principal is never deleted. Records, history and audit keep naming it, and a later install of the module gets a new principal. Slice 03 adds the foreign key from the install to the principal. | yes (through slice 03) | R10; one principal per install, not per module (R6) |
| C17 | **Not a seat.** A `SERVICE` user counts toward no user or seat quota (spec p2/06), and the profile assignment and user pickers of the UI list only `INTERNAL` and `PORTAL` users. The users list shows `SERVICE` rows, filterable by `userType`. | yes | R6 |
| C18 | **What a principal cannot do, whatever its grants.** The authentication method of a principal token is `service` (C23). It cannot sign in, change or reset a password, or redeem a claim link (C14). It cannot create a PAT, for itself or anyone: kn-edge's `pat-no-credential-issuance` policy becomes `context.amr != "oidc"` (`crates/kn-edge-core/package/route-policies.cedar:23-25`, and kn-core's vendored copy), core's two mint routes (`POST /{slug}/api/me/tokens`, `POST /{slug}/api/admin/users/{id}/tokens`) check `amr == Oidc` themselves, and core refuses a `SERVICE` owner as before (`core-identity-data/src/pats.rs:60`, `:428`). It cannot issue a claim link, an invitation or a password reset for anyone (kn-identity admits `oidc` only: `claim.rs:335`, `delivery/commands.rs:540`, `delivery/work.rs:269`). It cannot reach a `session-only` route (the edge admits `oidc` only, C23). It cannot approve a config plan (spec p2/31, which needs the browser code flow). It cannot open the realtime socket (`403`: README design call 5, a module subscribes through slice 05). It cannot hold the platform-admin grant (a `CHECK` on `platform_admin` and the grant validator). It is refused at userinfo (`401`). Every rule that refuses or limits `amr=pat` binds `amr=service` too, and core's metadata `Amr` defaults to the limited case (fails closed): PAT consent for destructive config (spec p2/31 R49), guard settings, `session-only`. Each check is written as `amr != Oidc`, never `amr == Pat` (`core-settings/src/api.rs:241` changes). The tenant's opt-in `config.apply.destructive-by-pat` never extends to `service`. kn-edge's audit coalescing labels `service` as itself, not `jwt` (`audit/coalesce.rs:84`). | yes | README design call 3: no long-lived credential. A module that could mint itself a PAT, a session or a password would outlive its install's disable |

### The principal token

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **The grant: RFC 7523 §2.1, on kn-identity's internal listener.** Core sends `POST /internal/oauth2/token` (`application/x-www-form-urlencoded`, `Authorization: Bearer <KN_INTERNAL_TOKEN>`) with `grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer` and `assertion=<grant request>`. Any other parameter is refused with `invalid_request`, `scope` included. `KN_INTERNAL_TOKEN` only says the caller is a platform service. The grant request's signature says it is core. The public token endpoint keeps `authorization_code` and `refresh_token` only: a `jwt-bearer` grant there answers `400` `unsupported_grant_type`, and discovery does not advertise it (spec p1/09a C9). The edge never forwards `/internal/**` (spec p1/10). | no (one public refusal) | One standard request, signed by the only party that may decide which principal acts. **Client credentials** would need a secret per install that core stores and sends (today's connected app keeps it twice, `ModuleServicePrincipalService.java:114-120`, `:254-283`): a stored secret, against design call 3. **RFC 8693 token exchange** exchanges a token the caller already holds for the subject. Core holds none, so its `subject_token` would be a JWT core makes up: RFC 7523 plus parameters nothing reads. **The internal token alone** would let every holder of it (the edge, kn-notify) mint a token for any principal of any tenant |
| C20 | **The grant request** is a JWT signed with the `principal-grant` ring's `current` key. Header: `alg` `ES256`, `kid`, `typ` `kn-principal-grant+jwt`. Claims: `iss` `kn-core`, `sub` (the principal's user id), `aud` (`{issuer base}/{slug}` of the principal's tenant: the issuer of the token it asks for), `tenant_id`, `iat`, `exp` (`iat + 30`), and `jti` (UUIDv4). kn-identity checks, in order, and answers RFC 6749 §5.2 errors with no detail beyond the code. (1) `KN_INTERNAL_TOKEN` (`401`). (2) The form (`invalid_request`). (3) `typ`, then `alg` before any key lookup, with `crit` refused (`invalid_grant`). (4) `kid` is in core's `principal-grant` keys. kn-identity reads them from core's `GET /internal/modules/principal-grant-jwks`, which lists that ring's `next`, `current` and `previous`, with the deadline `identity.core-call.timeout-ms` and a 64 KiB answer cap. It refetches in its `ConfigChanged` handler for `module-signing-keys` (the `reloaded` deliveries included) and drops a `kid` the answer no longer lists (rule 3), and refreshes every `identity.core-keys.refresh-interval-seconds` only as a backstop. An unknown `kid` starts one refresh, at most once per `identity.core-keys.min-refresh-interval-seconds`, single-flight. While the last refresh failed, it answers `503` `temporarily_unavailable`. (5) The signature. (6) `iss`, and `aud` equal to the issuer of a tenant. (7) `exp` after now, `iat` not more than 5 s ahead, and `exp − iat` at most 60. (8) The tenant of `aud` is routable and `ACTIVE`, and `tenant_id` names it. (9) `/internal/principals/{tenantId}/{sub}` answers a `SERVICE` user that is `ACTIVE` and not retired. (10) The mint runs in one transaction under a transaction-scoped advisory lock on the user id, which kn-identity's `user-inactive` revoke takes too. It reads the principal again after taking the lock, stamps the token's `iat` and the rows' `created_at` from the database's `now()` (one clock with `statusChangedAt`, spec p1/09b), and inserts the `grant_token` row, whose unique `assertion_jti` refuses a replayed `jti`. A revoke and a mint therefore never interleave: a mint that waited for a revoke sees `INACTIVE`, and a revoke that waited for a mint revokes its token. (4) to (10) fail as `invalid_grant`, except that a core lookup failure answers `503`. A refusal writes a `security` line `service_token.refused` with the reason and counts `kn_identity_service_tokens_total{outcome}`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C7, C8: the same endpoint also takes a delegation grant request (`typ` `kn-delegation-grant+jwt`, with `act`, `tenant_module_id`, `source` and `min_lifetime`), dispatched on `typ`; any other `typ` is `invalid_grant`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C24 (2026-12-13): a principal grant request may carry `acting` (`caller`, `tenant_module_id`, `route`, `max_exp`); kn-identity then also checks the install and a live caller under both users' locks, and caps the token's `exp` at `max_exp`. | no | Separate keys per purpose (C1): a module sees `module-call` signatures and never a signature kn-identity accepts, and an `aud` or `typ` slip cannot turn one into the other. Spec p1/10's JWKS cache rules, reused |
| C21 | **The principal token** is kn-identity's ordinary access token (spec p1/09a, `at+jwt`, RS256, `JWK_SET`). `iss` is `{issuer base}/{slug}`. `sub` is the principal. `aud` is `["{issuer base}/{slug}/api"]`. `client_id` is `kn-module-host`, a reserved id that the `identity.clients` validator refuses. `scope` is `[]`. `tenant_id`, `profile_id`, `profile_name`. `user_type` is `SERVICE`. `auth_method` is `service`. `iat`, `nbf`, `exp`, `jti`. It has no `email` or `preferred_username`, and kn-identity issues no ID token or refresh token for it. Its lifetime is `identity.service-tokens.ttl-seconds` (300–3600, default 900), inside the edge's 86400 s cap (spec p1/10 check 8a). Each principal has one live `identity.grant` (`client_id` `kn-module-host`, `session_sid` and `code_hash` null, `scope` `{}`), created at its first mint and revoked by `user-inactive`; the first mint after a revoke (a resume) creates a new one. Each mint adds one `identity.grant_token` (its `jti`, `expires_at` the token's `exp`, and `assertion_jti` the grant request's `jti`, unique), so the revoke procedure of spec p1/09b finds every live token. kn-identity's migration the next migration (`0005_service_tokens.sql` on today's main) adds `grant_token.assertion_jti` and its unique index. Its background task `service token cleanup` deletes, hourly, the `grant_token` rows of `kn-module-host` grants whose `expires_at` is more than `identity.service-tokens.retention-hours` old, and the revoked grants left without one, so the rows follow the live tokens, not time. The answer is RFC 6749 §5.1: `access_token`, `token_type` `Bearer`, `expires_in`, `Cache-Control: no-store`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C9: delegated tokens share `client_id` `kn-module-host` but carry `auth_method` `delegated`, `act` and `source`; the one-live-grant rule is per principal grant, not per delegated grant, and each `(caller, principal, source)` has its own delegated grant. | yes (modules) | One issuer, one verification path at the edge, one revocation model. The draft had core mint service tokens that the edge verifies against core's JWKS: a second issuer and a second revocation path for one kind of token |
| C22 | **Core's token client** (kn-core `core-modules`). Before a tenant-scoped module call, core takes the install's token from a per-replica cache. It requests a new one when the cached token has less than half its lifetime left, with one request in flight per install. It sends the grant to `KN_IDENTITY_INTERNAL_URL`, a new kn-core bootstrap value, required for a split `kn-core serve` (missing exits `78`), as is `KELTA_AUTH_ISSUER_URI`, which C20's `aud` needs. `kn serve` hands over the loopback listener and refuses an explicit value (`78`). The split stack sets kn-identity's internal listener, which now serves `POST /internal/oauth2/token` beside `GET /internal/jwks` (spec p1/09a says the latter only). The request has its own deadline, `modules.principal-token.timeout-ms` (500–10000, default 2000), no redirect and an 8 KiB answer cap (rule 8). The cache entry for an install is dropped on `kn.inval.principal.<userId>`, on the install's `ConfigChanged`, and on any `401` from kn-identity. A token request that fails, times out or is refused fails that module call with `MODULE_TOKEN_UNAVAILABLE`, which is transient (slices 04 and 05 retry it), and the call is never sent without its token. A call is never sent with an unexpired token of a principal that is `INACTIVE`: the install check of slice 04 comes first. Tokens are `Secret<String>` and are never logged. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C10: on an acting route the token client requests a delegated token instead, cached per replica by `(install, caller, source)` within `modules.delegated-token.cache-entries`; a failure is `503 MODULE_TOKEN_UNAVAILABLE` and the call is not sent. | no | R5. Today the token is cached per app until 60 s before `exp` (`ModuleAccessTokenService.java:142-175`); half the lifetime leaves every module call at least 450 s of API time by default |

### Using the token, and ending it

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C23 | **The `service` authentication method.** The edge's bearer verification (spec p1/10 checks 1–11) accepts `auth_method` `service`. The edge takes `amr` from the token's `auth_method` and passes that value to the route check and into the signed `Kn-Assertion` (`authorize_confirmed`); it never assumes `oidc` for a JWT, as `crates/kn-edge-core/src/pipeline.rs:1684` and `:1698` do today. It signs `Kn-Assertion` with `amr` `service` (kn-sdk-rust `kn_service::assertion::Amr::Service`; kn-core metadata `Amr::Service`). The principal answer must match: `service` requires `userType` `SERVICE`, and `internal` requires `INTERNAL` or `PORTAL`. A mismatch answers `401`. The `session-only` policy admits `oidc` only, so it now refuses `service` as it refuses `pat` and a missing `amr`. PAT issuance routes refuse every `amr` but `oidc` at the edge as well as in core (C18). The realtime socket refuses `service` (C18). The principal reaches the public API as any user does: `API_ACCESS` on the route, then Cedar. | yes | The edge's one verification path (C21). Fails closed: an unknown method is refused |
| C24 | **Disable and uninstall end the tokens.** `suspend` and `retire` set the principal `INACTIVE`. The database trigger stamps `statusChangedAt` (spec p1/09b X17), and core emits `kn.inval.principal.<userId>`. From there spec p1/09b's chain runs unchanged. kn-identity revokes every grant of the user (`user-inactive`) and writes a `j.<jti>` marker for each live token through its outbox, which the edge enforces within about 1 s. The edge refuses a token whose `iat` is before `statusChangedAt` as soon as its principal cache is invalidated, and core refuses a principal that is not `ACTIVE` (spec p1/06, order step 4). `resume` revives no token. Old tokens stay refused by their markers and by the `statusChangedAt` rule, and the next call mints a new one. A tenant that leaves `ACTIVE` ends its principals' tokens through spec p1/09b's tenant sweep. A grant change (`set_grants`) needs no new token: the token names the principal, never its grants. | yes | R10, R11. Today disable only changes the install's status, and the last token keeps working for up to 15 min (`ExternalModuleService.java:192-200`; reference bug) |

### Audit, metrics, settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C25 | **Audit** (spec p2/11): new security `event-types` rows, category `module`. `module-principal.created` (install, module, principal, profile). `module-principal.grants-changed` (added and removed grant names). `module-principal.suspended`, `.resumed` and `.retired`. `service-token.issued` (kn-identity: principal, `jti`, `exp`), coalesced per principal over `identity.service-tokens.audit-window-seconds` (60–86400, default 3600) with `repeats`, as spec p3/05 C19's reads are. `module-signing-key.rotated` (platform: purpose, `activatedKid`, `retiredKid`, `discardedKids`, `nextKid`, `emergency`, `reason`, the trigger `schedule` \| `admin` \| `command`; the actor is the platform admin for `admin`, `operator` for `command` and `system` for `schedule`). `kn protection clear` of a module key audits `platform-credential.secret-cleared` (C2). The actor of a principal's own API writes is `user` with the principal's id: it is a `users` row, and the row's `userType` says it is a service. A module call itself is not an audit entry: it is a span and metrics (C26). What the module then does through the API is audited and historied as the principal's. No entry holds a key, an assertion or a token. | yes (audit log) | R13. Today only token issues are recorded, and key changes leave a startup log line only (`ModuleAssertionSigner.java:131-137`) |
| C26 | **Metrics and logs.** `kn_module_signing_key_age_seconds{purpose,state}`, `kn_module_signing_rotations_total{purpose,trigger}`, `kn_module_calls_signed_total{purpose}`, `kn_module_principal_tokens_total{outcome}` (core: `cached`, `minted`, `failed`), `kn_identity_service_tokens_total{outcome}`, `kn_identity_core_keys_refresh_failed_total`, `kn_identity_core_keys_age_seconds` (time since kn-identity last read core's grant keys). `security` lines: `module_signing.rotated`, `module_signing.key_mismatch`, `service_token.refused`. | no | Operations: an alert on a key age past twice the rotation period means rotation has stopped |
| C27 | **Settings** (rule 1). Core, platform scope: `modules.signing.rotation-days` (1–365, default 30), `modules.signing.min-rotation-interval-seconds` (10–3600, default 60), `modules.assertion.lifetime-seconds` (10–60, default 30), `modules.jwks.max-age-seconds` (60–3600, default 300), `modules.principal-token.timeout-ms` (500–10000, default 2000). kn-identity, platform scope: `identity.service-tokens.ttl-seconds` (300–3600, default 900), `identity.service-tokens.audit-window-seconds` (60–86400, default 3600), `identity.core-keys.refresh-interval-seconds` (30–3600, default 300), `identity.core-keys.min-refresh-interval-seconds` (1–3600, default 10), `identity.service-tokens.retention-hours` (1–720, default 24). Each is a guard setting (`guard: true`, spec p2/31 R49), so a PAT or a principal token cannot change it. The existing `platform.public-base-url` becomes one too, since it is now the module issuer (C8). | yes | Rule 1 |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| A connected app per install (`kmod_…`, `client_credentials`, its secret stored as a BCrypt hash and again encrypted) | C19: a stored per-install secret is the long-lived credential design call 3 rules out | `ModuleServicePrincipalService.java:114-120`, `:254-283`; `MIG/V220__module_service_principal.sql:13-16` |
| The signing key as an environment variable (`KELTA_MODULE_SIGNING_KEY`), hand rotation, the `SIGNING_NOT_CONFIGURED` blocker | C1–C4: serve fills the ring at its first start and is not ready without it | `ModuleAssertionSigner.java:62-78`; `ExternalModulePlanner.java:164-166` |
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
  one principal and ends on disable within about 1 s. Each token lives at most 15 min by default,
  and a module receives one only on calls that may use the API (C11), so an install that gets no
  work holds no live token; one that gets work steadily always holds one, which is what doing
  that work needs. A module sees the same token on several calls. That gives it no more than one token per call would: both
  name the same principal and grants.
- **D5. A rotation without timed waits.** `next` is published a whole period before it signs, so
  no step of a normal rotation waits for caches. An emergency rotation replaces every stored key
  and relies on a module's unknown-`kid` refetch (M3); its remaining windows are C4's.
- **D6. The issuer is derived, not a setting.** `iss` = `{platform.public-base-url}/api/modules`,
  and the JWKS sits under it, so a module configures one value. Moving the public base URL is an
  operator change that every module's configuration follows.

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 01** stores the base URL normalized by C9's rules, refuses one it cannot normalize,
  and gives every module call path that value. Module ids are not unique across versions fetched
  by URL (C8).
- **X2. Slice 03** calls C16's functions in the install's `TenantTx`. `create` runs at install
  apply, `set_grants` at upgrade apply, `suspend` at disable and when the install fails, `resume`
  at enable and `retire` at uninstall. Slice 03 shows the version's declared `permissions` (C15a)
  for consent and applies them all or none (with `API_ACCESS` always), refuses what C15a refuses
  and what writes a system collection (slice 03 C9), bounds them by what the consenting user
  holds, at install, at enable and at every upgrade (slice 03 C9, C25), and adds the foreign key
  from `tenant-modules` to the principal. Its consent dialog flags setup-grade permissions
  (`setupGrade`) and data-wide ones (`dataWide`: `VIEW_ALL_DATA`; `MODIFY_ALL_DATA` is not
  grantable). Its lifecycle notices to the module
  (installed, enabled, disabled, upgraded, uninstalled) are module calls (C11). The `disabled`
  and `uninstalled` notices carry no token, and are sent after the commit that suspends or retires
  the principal (slice 03 C22).
- **X3. Slice 04** sends every action, schedule run and health check through C11's client, with
  no token on a health check. It fills `caller` on actions (`source` from the run, spec p3/03),
  and checks the install before every call. Since the principal's grants, not the caller's, reach
  the API, each action declares the permission its caller must hold, core checks it (a flow run
  checks the run's identity, spec p3/06) before it signs, and the result goes only to that
  caller. The async task's heartbeat returns a fresh principal token from C22's client, never
  past the task's hard deadline (spec p3/08).
- **X4. Slice 05** sends event deliveries through C11's client with no `caller`, and the event id
  as `Idempotency-Key`. A delivered payload passes the principal's read authorization and field
  security first, as an API read by the principal would.
- **X5. Slice 06** (withdrawn by spec [p4/06](06-module-routes.md) C12, D1): the edge does not
  call modules. It routes a module route to core, and core makes the route call with C3's ring and
  C11's client, so core stays the one signer: no edge keys, no `signer` column, and the partial
  unique index stays `(purpose, state)`. A route call carries the `route` claim (spec p4/06 C14),
  and M14 binds it to the call's path.
- **X6. Slice 07** moves kn-notify from `KN_INTERNAL_TOKEN` to signed calls with these rings.
- **X7. Slice 10**: `kn-module` implements M1–M14 (M14: spec p4/06 C15) on kn-sdk-rust's `kn-jose` (below) and the
  vectors. `kn-conformance` adds these checks, each run against a module under test: a valid call
  is admitted; a tampered body, method, URL or query is `401`; an expired assertion is `401`; a
  replayed `jti` is `401`; `alg` `none` or `HS256` is `401`; an unknown `kid` makes the module
  refetch the JWKS; an unreachable JWKS with an unknown `kid` is `503`; another `aud` is `401`.
  The stub module passes all of them.
- **X8. Phase 7** (`kn-migrate-from-kelta`): today's module service principals become `SERVICE`
  rows (`email` null, the made-up address dropped), their profiles `servicePrincipal`, each linked
  to its install (slice 03); their connected apps are not imported (§4).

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
| C3, C5, C6 | `service-principals.spec.ts › an emergency rotation replaces every stored key at once` |
| C19 | `service-principals.spec.ts › the principal grant is reachable neither through the edge nor at the public token endpoint` |
| R1, R4, C7–C11 † | `service-principals.spec.ts › every call to the fixture module carries an assertion that verifies against the module JWKS` |
| R3, C8–C10, M8–M10 † | `service-principals.spec.ts › a tampered body, method, path, query or bound header fails verification` |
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
| C1, C2 | `core_modules::ring::tests::a_generated_key_is_sealed_and_opens_only_for_its_purpose_and_kid`, `::the_private_key_never_serializes` (`Secret`, no `Serialize`), `::a_row_whose_public_jwk_or_kid_differs_is_refused` | kn-core |
| C1 | `kn_core::authz_it::module_signing::only_current_stays_in_memory` (`next` opened at load and dropped, `previous` never opened) | kn-core integration |
| C1 | `kn_core::authz_it::module_signing::no_answer_log_or_span_carries_a_private_key` (a canary through rotation, list, JWKS, export and audit) | kn-core integration |
| C2 | `kn_core::protection::it::status_counts_module_signing_keys`, `::rewrap_reseals_module_signing_keys`, `::clear_deletes_an_unopenable_key_and_refills_the_ring` | kn-core integration |
| C3 | `kn_core::authz_it::module_signing::rotation_moves_next_current_previous`, `::emergency_rotation_generates_fresh_current_and_next`, `::concurrent_rotations_rotate_once` (two replicas, one lock), `::the_schedule_rotates_only_an_old_current` (re-read under the lock), `::a_rotation_too_soon_is_refused_unless_emergency`, `::a_missing_state_is_filled_before_rotating` | kn-core integration |
| C3, C25 | `kn_core::authz_it::module_signing::rotation_is_audited_with_its_trigger`, `::rotation_rows_refuse_edits_and_deletes` | kn-core integration |
| C3 | `kn_core::cli::tests::modules_keys_rotate_exit_codes` (`0`, `1` too soon, `2` usage, `78` no field key) | kn-core |
| C4 | `kn_core::authz_it::module_signing::every_replica_signs_with_current_after_the_broadcast`, `::a_replica_that_missed_a_rotation_signs_with_a_still_published_key`, `::serve_is_not_ready_without_both_rings`, `::the_startup_task_fills_rings_idempotently_under_the_lock`, `::migrate_writes_no_key` | kn-core integration |
| C6 | `kn_core::authz_it::module_signing::answers_public_members_only`, `::no_database_read_per_request`, `::etag_and_304`, `::head_answers_the_same_headers`; `kn_core::routes::tests::route_table` (`core.modules.jwks` unasserted); `kn_core::edge::tests` (the route's profile `cacheable`); `kn_edge_core::headers::tests::cacheable_profile_leaves_caching_to_the_upstream`; kn-protocol `csp-contract.test.mjs › cacheable is the api profile without its caching headers` | kn-core integration, kn-edge, kn-protocol |
| C7, C8, C10 | `core_modules::call::tests::vectors` (kn-protocol `module-call-vectors.json`), `::caller_only_when_set`, `::empty_body_hashes_the_empty_string`, `::hct_idk_and_ath_only_with_their_headers` | kn-core |
| C8 | `kn_core::authz_it::module_calls::a_blank_public_base_url_fails_with_module_signing_unavailable` | kn-core integration |
| C9 | `core_modules::call::tests::htu_is_the_request_line_byte_for_byte`, `::query_order_and_encoding_are_kept`, `::normalization_vectors`, `::dot_segments_and_encoded_slashes_are_refused` | kn-core |
| C11 | `kn_core::authz_it::module_calls::a_call_carries_only_its_assertion_token_and_trace` (a recording server: no internal token, no `Kn-Assertion`, no cookie), `::no_redirect_is_followed`, `::headers_are_redacted_in_logs_and_spans`, `::every_call_goes_through_egress`, `::a_registered_module_resolving_to_a_denied_address_is_blocked` (loopback and link-local, allowlisted or not, and an unlisted private address); `core_modules::call::tests::the_token_goes_only_on_calls_that_may_use_the_api` (none on a health check or the `disabled` and `uninstalled` notices) | kn-core integration |
| R14 | `core_modules::fetch::tests::no_ambient_credentials`, `::no_redirect` (slice 01's fetch, through its recording server) | kn-core |
| C12 | `kn_core::authz_it::module_calls::a_retry_signs_a_new_assertion` | kn-core integration |
| M1–M13 | `kn_jose::verify::tests::module_call_vectors` (every vector's expected result), `::alg_none_and_hs256_fail_before_key_lookup`, `::jwks_cache_unknown_kid_single_flight`, `::failed_refresh_with_unknown_kid_is_unavailable` | kn-sdk-rust |
| C14 | `kn_core::authz_it::module_principals::service_rows_have_no_email_or_username`, `::only_module_host_writes_service_rows`, `::lookup_never_matches_service` (spec p1/06 R19 kept), `::principal_answers_service_rows`; `core_identity_data::users::tests::display_name_is_cut_and_cleaned`; `kn_core::tenancy::it::service_user_update_and_delete_refused`; `kn_identity::core_client::tests::principal_client_reads_a_service_row`; `kn_identity::service_token::tests::user_inactive_consumer_revokes_a_service_principal`; `kn_identity::it::delivery::no_invitation_reset_or_claim_link_reaches_a_service_principal` (a command by user id) | kn-core, kn-identity integration |
| C15 | `kn_core::authz_it::module_principals::a_service_profile_is_held_by_its_principal_only`, `::grant_rows_of_a_service_profile_refuse_every_api_writer`, `::a_platform_admin_cannot_edit_a_service_profile`, `::grant_cleanup_deletes_a_service_profiles_grant`, `::a_plan_refuses_a_service_profile` | kn-core integration |
| C15a | kn-protocol `schemas/module/examples/`: `valid/with-permissions`, `invalid/permissions-api-access` (`apiAccessImplied`), `invalid/permissions-duplicate-collection`, `invalid/permissions-duplicate-field` (`unique`), run by `scripts/validate.mjs` and `core_modules::manifest::tests::annex_d_fixtures`; `core_modules::manifest::tests::permissions_shape` (every bound and refusal); `core_model::registry::tests::service_grantable_defaults_and_seeds` | kn-protocol, kn-core |
| C15 | `kn_core::authz_it::module_principals::a_principal_write_is_field_secured_owner_scoped_and_historied` | kn-core integration |
| C16 | `kn_core::authz_it::module_principals::create_suspend_resume_retire`, `::a_retired_principal_never_resumes`, `::set_grants_recompiles_the_bundle`; `core_modules::principals::tests::grant_names_list_each_grant_once_without_api_access` | kn-core integration |
| C17 | `kn_core::quota::it::service_users_count_toward_no_user_quota` | kn-core |
| C18 | `kn_core::authz_it::module_principals::a_principal_cannot_mint_a_pat_for_another_user` (both mint routes, with `MANAGE_USERS` held by grant and by data action), `::a_principal_cannot_create_a_pat`, `::a_principal_cannot_hold_platform_admin`, `::a_principal_cannot_open_the_realtime_socket`; `kn_core::authz_it::modules::amr_service_is_bound_by_every_pat_rule` (destructive config consent and its PAT opt-in, guard settings, `core-settings` `api.rs`); `kn_core::authz_it::pats::service_user_cannot_hold_a_token`; `kn_core::authz_it::owner_guest::service_is_decided_like_internal`; `kn_edge_core::authz::tests::credential_issuance_admits_oidc_only`; `kn_identity::it::delivery::signed_pat_or_service_origin_is_refused_before_core_or_target_on_every_issuance_and_work_route` (claim links, invitations, resets and delivery work, `amr` `pat` and `service`) | kn-core, kn-edge, kn-identity integration |
| C19 | `kn_identity::oidc::token::tests::jwt_bearer_is_unsupported_on_the_public_endpoint`, `::discovery_does_not_advertise_jwt_bearer`; `kn_identity::service_token::tests::needs_the_internal_token`, `::refuses_scope_and_unknown_parameters`; `kn_identity::internal::tests::route_table_is_the_key_set_and_the_service_token_grant` | kn-identity |
| C20 | `kn_identity::service_token::tests::refuses_wrong_typ_alg_crit_iss_aud_lifetime_and_skew`, `::refuses_a_module_call_assertion` (a `module-call` key and `typ`), `::refuses_a_replayed_jti`, `::refuses_an_inactive_retired_or_non_service_principal`, `::refuses_a_tenant_id_that_is_not_the_tenant_of_aud`, `::a_mint_racing_a_suspend_never_outlives_it` (both orders), `::iat_is_the_databases_clock`, `::unknown_kid_refreshes_once`, `::failed_refresh_is_temporarily_unavailable`, `::core_lookup_failure_is_503`; `kn_identity::core_keys::tests::config_changed_refetches_and_drops_a_discarded_kid`, `::fetch_has_a_deadline_and_a_cap` | kn-identity integration |
| C21 | `kn_identity::service_token::tests::claims` (no `email`, `auth_method` `service`, `client_id` `kn-module-host`, `aud` `I/api`, lifetime), `::records_a_grant_and_grant_token` (one grant per principal, one `grant_token` per mint), `::no_id_or_refresh_token`, `::cleanup_deletes_expired_service_token_rows`; `kn_identity::clients::tests::kn_module_host_is_reserved` | kn-identity |
| C22 | `kn_core::authz_it::module_tokens::the_grant_request_is_signed_with_the_principal_grant_key`, `::reuses_until_half_life`, `::one_request_in_flight_per_install`, `::dropped_on_principal_invalidation`, `::a_failed_request_fails_the_call_transiently_without_sending_it`, `::timeout_is_enforced`, `::nothing_is_cached_until_invalidations_are_followed` | kn-core integration |
| C22 | `kn/tests/modules.rs › core_mints_a_principal_token_through_the_loopback_listener` (`kn serve`; `KN_IDENTITY_INTERNAL_URL` refused) | kn integration |
| C23 | `kn_service::assertion::tests::amr_service_round_trips`; `kn_edge_core::jwt::tests::auth_method_service_needs_a_service_principal`, `::auth_method_internal_refuses_a_service_principal`; `kn_edge_core::authz::tests::session_only_admits_oidc_only`; `kn_edge_core::pipeline::tests::a_service_token_is_refused_on_session_only_and_forwarded_as_amr_service`; `kn_edge_core::audit::coalesce::tests::service_is_labelled_service` | kn-sdk-rust, kn-edge |
| C24 | `kn_core::authz_it::module_principals::suspend_and_retire_enqueue_principal_inval`; `kn/tests/modules.rs › a_suspended_principals_token_is_refused_at_the_edge` (marker within 2 s, then the `statusChangedAt` rule), `› resume_revives_no_token` | kn integration |
| C25 | `kn_core::authz_it::module_principals::lifecycle_is_audited`; `kn_identity::service_token::tests::issues_are_audited_once_per_window_with_repeats` | kn-core, kn-identity |
| C27 | `core_settings::seed::tests::module_settings_are_guards`; `kn_identity::settings::tests::service_token_settings_are_guards` | kn-core, kn-identity |

## 7. Contracts touched

kn-protocol:

- `module/openapi.yaml` (the v2 text slice 01 lands): "Authenticating the platform" is M1–M13.
  "Calling the platform" names `Kn-Access-Token` (C21, M13). `PlatformAssertionClaims` becomes
  C8's claims (`aud` the base URL, `caller` in place of `act`, `typ`). The `platformAssertion`
  scheme names `{iss}/.well-known/jwks.json`.
- `schemas/modules/module-call-assertion.v1.schema.json` (header and claims, C7, C8: `hct`, `idk` and `ath` among them) and
  `schemas/modules/module-call-vectors.json`: a fixed test-only P-256 key, its JWK and
  thumbprint, requests (with and without a body or query), their assertions, and for each tampered
  or expired variant the check that fails (a changed `Content-Type`, `Idempotency-Key` or token among them, and base URL normalization cases for M6). `scripts/module-call-vectors.test.mjs` recomputes them.
- `schemas/module/manifest.v2.schema.json` (spec p4/01 Annex A): the `permissions` object (C15a), with
  vectors for each refusal. The `permissions` catalog schema gains `serviceGrantable` (default
  `true`), and core's seed sets it `false` on C15a's six entries.
- `schemas/modules/principal-grant.v1.schema.json` (C20).
- `openapi/core/modules.yaml`: `GET /api/modules/.well-known/jwks.json` (C6, `x-kn-caller`
  public). `openapi/core/platform-admin.yaml`: the `module-signing-keys` and
  `module-signing-key-rotations` routes (C5, `session-only`), with
  `schemas/modules/module-signing-key.v1.schema.json` and `module-signing-key-rotation.v1.schema.json`.
- `openapi/internal/modules.yaml`: core's `GET /internal/modules/principal-grant-jwks` (`next`, `current`, `previous`).
  `openapi/internal/tenancy.yaml`: the principal answer's `email` nullable, `userType` `SERVICE`,
  `retiredAt`. The `users` resource schema: `email` nullable, `userType` `SERVICE` on reads,
  `retiredAt`.
  `openapi/identity/internal.yaml`: `POST /internal/oauth2/token` (C19, C20, form body, RFC 6749
  §5 answers).
- `schemas/identity/` access-token claims: `auth_method` gains `service`, `user_type` gains
  `SERVICE`, and `email` and `preferred_username` are absent for `service`. `clients.v1.schema.json`
  reserves `kn-module-host`.
- Route rows: `core.modules.jwks`; `core.api.admin.module-signing-keys*` tagged `session-only`.
  kn-edge's `session-only` policy reads `amr == "oidc"`, and `pat-no-credential-issuance` reads
  `amr != "oidc"` (kn-edge's package and kn-core's vendored copy).
- `schemas/events/event-types.v1.yaml`: C25's rows (category `module`).
- `errors.yaml`: `MANAGED_BY_MODULE` (403), `ROTATION_TOO_SOON` (409). The module-call failure codes
  `MODULE_SIGNING_UNAVAILABLE`, `MODULE_TOKEN_UNAVAILABLE` (transient) and `MODULE_CALL_INVALID`,
  for slices 04 and 05 to record.
- Settings: C27's definitions in core's and kn-identity's packages, `guard: true`; `platform.public-base-url`
  becomes `guard: true`. `ui-messages`: `module.actor` (C14).
- Bootstrap: kn-core `KN_IDENTITY_INTERNAL_URL` (required by a split `serve`; declared in
  `kn::DECLARED_VARS`, refused by `kn serve`), and `KELTA_AUTH_ISSUER_URI` required by a split
  `serve`. `KELTA_MODULE_SIGNING_KEY` is removed from kn-config.
- kn-identity: migration `0005_service_tokens.sql` (C21).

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
  `KN_IDENTITY_INTERNAL_URL` refused, the startup task `module signing keys` (which fills the
  rings: `kn migrate` writes no key), and `kn modules keys rotate` (with the field-key ring).
  Rule 10's list gains the module host (this PR: kn-core `crates/core-modules/`, `crates/core-wasm/`,
  the module signing keys' routes, rotation and `modules keys` runner
  `crates/kn-core/src/module_signing.rs` and `module_signing/`, their protection commands
  `crates/kn-core/src/protection/module_keys.rs`, and `crates/core-identity-data/src/signin.rs`,
  `users.rs` and `pats.rs`; kn-sdk-rust `crates/kn-jose/`, `crates/kn-service/src/assertion.rs`
  and slice 10's `crates/kn-module/`).
- `.github/CODEOWNERS` in the same PRs: kn-core adds `crates/core-wasm/`, `module_signing.rs`,
  `module_signing/`, `protection/module_keys.rs` and the three `core-identity-data` files (`crates/core-modules/` is
  there); kn-sdk-rust adds `crates/kn-jose/` and `crates/kn-module/`.
- Spec p2/21 Annex A's domain table (the `kn-core/module-signing-key` type of the vault envelope),
  spec p1/09a's token claims table (`auth_method` `service`) and its internal listener, which now
  serves `POST /internal/oauth2/token` beside `GET /internal/jwks` for core as well as the edge,
  spec p1/10's check list (`service`, `amr` from `auth_method`), each with a pointer here.
- homelab-argo `kelta-next-staging/`: the NetworkPolicy of kn-identity's internal listener admits
  kn-core as well as the edge (spec `specs/ops/homelab-staging.md`).
- `inventory/features.yaml`: `core.modules.signing-jwks` and `core.modules.service-principals`
  stay yellow when this slice is built, since the † cases skip, and turn green with slice p4/03,
  once those cases run. This status line.

## 9. Review

The reviewer bot's findings (kn-dev#506 comment 6806921355) and where each is answered:

| Finding | Answer |
|---|---|
| B1 a principal with `MANAGE_USERS` mints a PAT for any user | C18 (`pat-no-credential-issuance` reads `amr != "oidc"`, core's two mint routes check `amr == Oidc`, kn-identity's link, invitation and reset paths noted), C15a (`serviceGrantable: false` on `MANAGE_USERS` and five more, no write action on a system collection, so no principal writes another user's `email`, `username` or `profileId`); §7 (the policy change); tests `::a_principal_cannot_mint_a_pat_for_another_user`, `::credential_issuance_admits_oidc_only`, `::a_service_caller_cannot_issue_links_invitations_or_resets`. The black-box PAT case stays on `/api/me/tokens`: the admin mint needs a grant C15a now refuses |
| B2 an emergency promotes a key as exposed as the one it replaces | C3 (an emergency deletes all three keys and generates a fresh `current` and `next`), C1 (only `current` stays in memory), C4 (the remaining windows, the runbook pairing with a field-key rotation), C5 (`activatedKid`, `discardedKids`), D5; tests `::emergency_rotation_generates_fresh_current_and_next`, `::only_current_stays_in_memory`; the black-box case `an emergency rotation replaces every stored key at once` |
| M1 the edge's pipeline hardcodes `amr` `oidc` | C23 (`amr` from `auth_method` through `authorize_confirmed` into the route check and `Kn-Assertion`); test `pipeline::tests::a_service_token_is_refused_on_session_only_and_forwarded_as_amr_service` |
| M2 `Idempotency-Key` is not signed | C8 (`idk`, `hct` for `Content-Type`, `ath` for the token), M10 (each checked when its header is present), C12; the vectors (§7) |
| M3 kn-identity's grant-key cache runs on a timer | C20 (4) (`ConfigChanged` refetch that drops discarded `kid`s, timer as a backstop up to 3600 s, `next`/`current`/`previous` listed, `identity.core-call.timeout-ms`, 64 KiB cap), C26 (refresh-failure counter, age gauge), C27; tests `core_keys::tests::config_changed_refetches_and_drops_a_discarded_kid`, `::fetch_has_a_deadline_and_a_cap` |
| M4 migrate and the command must seal but hold no field key | C4 (serve's startup task fills the rings under the lock; `kn migrate` writes no key), C3 (c) (the command reads the field-key ring as `kn protection` does, exit `78`), §8; tests `::the_startup_task_fills_rings_idempotently_under_the_lock`, `::migrate_writes_no_key`, `::modules_keys_rotate_exit_codes` |
| M5 the SSRF guard covered only installs by URL | C11 (every module call through `kn-egress`, re-checked per connection, private hosts only by `net.egress.allowed-hosts`, loopback and link-local never); tests `::every_call_goes_through_egress`, `::a_registered_module_resolving_to_a_denied_address_is_blocked` |
| M6 a null `email` breaks kn-identity's principal client | C14 (`Option<String>`, the display-name fallback), §7 (`openapi/internal/tenancy.yaml`, the `users` schema); tests `principal_client_reads_a_service_row`, `user_inactive_consumer_revokes_a_service_principal` |
| M7 the module holds a credential without a break | C11 (the token only on calls that may use the API; none on health checks or the `disabled` and `uninstalled` notices), X2, X3 (heartbeat never past the task's hard deadline), D4 reworded; test `::the_token_goes_only_on_calls_that_may_use_the_api` |
| M8 consent can grant more than the consenting admin holds | C15a (bounded by the consenting user's grants at apply), X2 (again at upgrade consent; slice 03's black-box case) |
| M9 confused deputy through module actions | C8 (`caller` adds no authority), X3 (each action declares the permission its caller must hold, checked before signing; results only to that caller) |
| m1 other `== pat` checks fail open | C18 (`!= Oidc` everywhere, `core-settings/src/api.rs:241`, no PAT opt-in for `service`, the coalescing label); tests `::amr_service_is_bound_by_every_pat_rule`, `coalesce::tests::service_is_labelled_service` |
| m2 `clear` can leave a ring without `current` | C2 (`clear` runs the fill step in its transaction), C3 (a rotation fills a missing state first); tests `::clear_deletes_an_unopenable_key_and_refills_the_ring`, `::a_missing_state_is_filled_before_rotating` |
| m3 rotation under the lock; quick double rotations | C3 (re-read under the lock; `409` `ROTATION_TOO_SOON` within `modules.signing.min-rotation-interval-seconds`, emergencies exempt), C27. The floor is the replicas' reload lag, not the JWKS `max-age`: a module that cached an older set meets the new `current` as an unknown `kid` and refetches (M3) |
| m4 `public_jwk` and `kid` not bound to the private key | C1 (each open derives the JWK and thumbprint and refuses a differing row; `next` is opened at load for this check and dropped); test `::a_row_whose_public_jwk_or_kid_differs_is_refused` |
| m5 the tenantless JWKS route gets no `Kn-Assertion` | C6 (served unasserted like `/actuator/health/**`, marked in the route-table snapshot) |
| m6 C20's check order, `tenant_id`, one clock | C20 (8)–(10) (`tenant_id` against the tenant of `aud`; the mint under the user's advisory lock, `iat` from the database, the unique `assertion_jti` at insert); tests `::refuses_a_tenant_id_that_is_not_the_tenant_of_aud`, `::a_mint_racing_a_suspend_never_outlives_it`, `::iat_is_the_databases_clock` |
| m7 grant rows grow without limit; the migration is missing | C21 (one grant per principal, one `grant_token` per mint, `service token cleanup`, migration `0005_service_tokens.sql`), C27 (`identity.service-tokens.retention-hours`), §7 |
| m8 C15 blocks `GRANT_CLEANUP` | C15 (`GRANT_CLEANUP` deletes a service profile's grant with its collection or field); test `::grant_cleanup_deletes_a_service_profiles_grant` |
| m9 the display name comes from the module | C14 (80 characters, no `Cc`/`Cf`, shown as the `ui-messages` entry `module.actor`), §7 |
| m10 one refusal, two error codes | C14 (users answer `403` `MANAGED_BY_MODULE`, as profiles do) |
| m11 M6, M9, M13 gaps | M6 (normalized, vectors), C9 (no dot segments or encoded slashes; `htu` from the serialized URL), M13 (the `installed` notice; `(iss, sub)`), C8 (every Phase 4 call is tenant-scoped; the draft's platform-scope calls not ported) |
| m12 bootstrap and settings | C22 (`KN_IDENTITY_INTERNAL_URL` and `KELTA_AUTH_ISSUER_URI` required by a split `serve`), C27 and C8 (`platform.public-base-url` a guard setting; a blank value warns and fails module calls but does not gate readiness, since an install without modules needs no issuer), §8 (spec p1/09a's internal listener, the staging NetworkPolicy) |
| m13 hand-offs | X5 (`(signer, purpose, state)`, the edge's private keys stay in the edge, never its `Kn-Assertion` key), X4 (payloads pass the principal's read authorization and field security), X8 (Phase 7's conversion) |
| m14 test map gaps | §6 (the command's exit codes, R14, `HEAD`, egress, kn-identity's `ConfigChanged` drop, the mint/suspend race, `tenant_id`/`aud`); `HEAD` was already in the black-box `cacheable` case; §8 (the rows stay yellow until slice p4/03) |
| m15 rule 10 and CODEOWNERS | kn-dev `CLAUDE.md` rule 10 (this PR: the JWKS handler, the `modules keys` runner, `core-identity-data`'s `signin.rs`, `users.rs`, `pats.rs`, kn-sdk-rust `kn-service/src/assertion.rs`), §8 (the CODEOWNERS lines) |

## 10. Build notes

Design calls the build made where the spec left a question open, and the build's departures.
Each is reflected in the text and test map above.

- **B1. Test paths.** The integration tests live in kn-core's `authz_it` harness:
  `authz_it::module_signing`, `::module_calls`, `::module_tokens` and `::module_principals`, not
  `modules_it::*`. The signer and URL rules are `core_modules::call::tests` (one module, `call`,
  holds C7–C12). Slice p4/01's fetch carries R14 (`core_modules::fetch::tests`).
- **B2. Egress (C11).** An unlisted private address fails `DESTINATION_BLOCKED`. A listed host that
  resolves to loopback or link-local fails `UNREACHABLE`: `core_modules::call` connects through
  kn-egress with a resolver (`NeverLocal`) that refuses a local answer on every connection, and
  `target` refuses an address literal.
- **B3. Manifest keys (C15a).** JSON Schema cannot state "one `objects` entry per collection, one
  `fields` entry per field, no `API_ACCESS`". They are manifest code checks: `unique` at the
  repeated entry's `collection` or `field`, and the new constraint code `apiAccessImplied` at
  `/permissions/system/<n>` (kn-protocol #186, kn-core #224).
- **B4. `SERVICE` rows (C14, C16).**
  - A `SERVICE` row has no email and no username (`(user_type='SERVICE') = (email IS NULL)`).
  - It is `ACTIVE` or `INACTIVE`; `retired_at` is set only on an `INACTIVE` `SERVICE` row.
  - The display name is in `firstName`, falling back to the module id.
  - A row is never deleted, not even by the module host.
  - A trigger refuses any change into or out of `SERVICE`, and another refuses a platform-admin
    grant to a `SERVICE` user.
  - The lifecycle audits with the actor `system`, correlated by the install request.
  - kn-identity also reads the row directly through `core-identity-data` (the delivery fence's
    target, the claim mint), where `email` is now `Option<String>`. `fence::Current::recipient()`
    gives it, and every sender, login comparison and password-policy check refuses on `None` as
    it does on an ineligible target, so it never sends to or compares with an empty address.
- **B5. Service profile writers (C15).** Besides `PlatformWriter::MODULE_HOST`, only
  `GRANT_CLEANUP` and `DEFINITIONS` may write a service profile's grants, and only to delete them.
  `DEFINITIONS` covers the delete that follows a deleted field.
- **B6. `serviceGrantable` (C15a).** The lifecycle functions check only that each name exists and
  is not platform-only; slice p4/03 refuses `serviceGrantable: false` at consent. The previous
  content-hash rule leaves out system-maintained fields added after it
  (`core_metadata::provenance::NEWER_THAN_THE_LEGACY_RULE`: `profiles.servicePrincipal`,
  `users.retiredAt`), so a hash recorded under it still reads as unedited.
- **B7. Realtime socket (C18).** The edge answers `403` (C23). Behind it, core answers `401`,
  because kn-service accepts a socket credential only with `amr` `oidc`.
- **B8. The grant at kn-identity (C19–C21, C25).**
  - Another `grant_type` at the internal endpoint is `invalid_request`.
  - A missing or wrong internal token is `401 invalid_client` with `WWW-Authenticate: Bearer`.
  - The mint locks the user and takes `iat` from the database clock after the lock. A mint whose
    `iat` falls before `statusChangedAt` answers `503`.
  - A live grant created before `statusChangedAt` is revoked and replaced.
  - Refusals are not audited (a `security` log line and a metric). `service-token.issued` is
    coalesced, with one closing event per window.
  - Expired rows are cleaned up hourly (a fixed interval).
  - A refetch of core's keys that fails on `reloaded` only logs.
  - Extra tests: `kn_identity::internal::tests::route_table_is_the_key_set_and_the_service_token_grant`
    and `kn_identity::core_client::tests::principal_client_reads_a_service_row`.
  - kn-identity's existing `amr != Oidc` checks refuse `service` on claim links, invitations,
    resets and delivery work. The PAT test covers both (kn-identity #77).
- **B9. `kn` (C22, C3).**
  - `ServeConfig::core_outbound` exposes the outbound values `services` hands core, so
    `kn/tests/modules.rs` mints through exactly what `kn serve` wires.
  - `kn modules keys rotate` is embedded like `kn protection`.
  - C24's `statusChangedAt` case runs on a second `kn serve` replica started after the marker is
    purged: an edge never ends a marker early, so only a replica that never saw it shows the rule
    alone. The edge compares `iat` and `statusChangedAt` in whole seconds.
- **B10. Staging.** homelab-argo `kelta-next-staging/`'s `namespace-only` NetworkPolicy already
  admits kn-core to kn-identity's `8081`. Its `kn-core` Deployment needs
  `KN_IDENTITY_INTERNAL_URL` (`http://kn-identity:8081`) with the Phase 4 image bump: a Phase 4
  split `kn-core serve` exits `78` without it (`compose/overlays/split.p4.yaml` does the same for the split
  stack).
- **B11. `/api/me` (C14).** A `SERVICE` caller's `email` is null in both `principal.v1` schemas
  (kn-protocol #185 for the internal one, #187 for `GET /{slug}/api/me`); kn-shell already falls
  back when it is missing.
- **B12. The JWKS through the edge (C6).** The edge sets its route's response-header profile on
  every answer, and the default profile `api` holds `Cache-Control: no-store`. So the JWKS lost
  its `public, max-age` at the edge. Core's own tests had not caught this: they call core directly.
  The black-box case caught it on a local all-in-one stack. `edge.response-headers` now seeds
  `cacheable`, the `api` headers without `Cache-Control` and `Pragma`, for a public answer that
  sets its own caching (kn-protocol #188, kn-edge module 1.1.0; kn-edge #63). The route names it
  (kn-core #226). An operator's stored profiles that lack `cacheable` fall back to `api`, so a
  module then refetches the set on each unknown `kid` (M3) instead of caching it.
- **B13. Open, for later slices.**
  - `MANAGE_MODULES` (slice p4/01) is not among C15a's non-grantable permissions; slice p4/03
    decides whether it is.
  - Adding a defaulted column to a package collection (`permission.service_grantable` here,
    `setup_grade` in 0046) changes the stored hash of tenant rows installed before it, so they read
    as `KEEP_MODIFIED`. A generic fix is a separate change.
  - C17's pickers list only `INTERNAL` and `PORTAL` users: kn-shell's part.
