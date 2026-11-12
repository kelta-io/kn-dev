# Modules: signed calls, principal tokens and service principals

The module host's core is the crate `core-modules` (kn-dev specs p4/01, p4/02; **security
path**). This page covers what spec p4/02 builds: the signing rings, the module JWKS, the signed
call, the principal token and the service principal. The rings' operations (rotation, emergency
rotation, `kn protection`) are in [`runbooks/module-signing.md`](runbooks/module-signing.md).

## The signing rings

Two rings of P-256 keys, `module-call` and `principal-grant`, each with `next`, `current` and
`previous`, in the platform table `module_signing_key`. Each private key is a platform vault
envelope (`kn-core/module-signing-key`, bound to `{purpose, kid}`). `core_modules::signing::Rings`
holds both in memory: it is loaded by the startup task `module signing keys`, and after that it
changes only in its `ConfigChanged` handler for `module-signing-keys`. Only `current`'s private key
stays in memory.

`GET /api/modules/.well-known/jwks.json` publishes the `module-call` ring (RFC 7517, a strong
`ETag`, `Cache-Control: public, max-age=<modules.jwks.max-age-seconds>`). Its route names the
edge's response-header profile `cacheable` (the `api` headers without `Cache-Control` and
`Pragma`), so the edge keeps that caching instead of the `api` profile's `no-store`. The
`principal-grant` ring is published only to kn-identity, at `GET /internal/modules/principal-grant-jwks`.

## A signed call (`core_modules::call`)

`CallClient::send(install, request, limits)` is the one way core calls a module.

1. `target` checks the URL (C9). The install's base URL must be stored normalized. The path
   starts with `/` and has no `.` or `..` segment and no encoded `/` or `\`. The URL parser must
   serialize the URL as `htu` (base URL, path, `?query`), byte for byte. Anything else is
   `MODULE_CALL_INVALID`, before anything is signed.
2. A call whose `CallKind` may use the API (everything except a health check and the `disabled`
   and `uninstalled` notices) takes the install's principal token first (below).
3. `bind` makes the claims (`kn_jose::call::CallClaims`). `iss` is
   `{platform.public-base-url}/api/modules`, `aud` is the base URL and `sub` is the install. They
   also hold `htm`, `htu`, `body_sha256`, and `hct`, `idk` and `ath` exactly when their headers are
   sent. `exp` is `iat` + `modules.assertion.lifetime-seconds`, and `jti` is new each time. The
   claims are signed with the `module-call` ring's `current` key. A retry is a new `send`.
4. The request goes through `kn-egress` with the platform's `net.egress.*` policy. It follows no
   redirect, and it never reaches a loopback or link-local address, even one that
   `net.egress.allowed-hosts` lists: `NeverLocal` refuses a name that resolves to one, and `target`
   refuses an address literal.

The call carries only `Authorization: Bearer <assertion>`, `Kn-Access-Token`, `Content-Type`,
`Idempotency-Key` and `traceparent`. Both credentials are sensitive header values and are never
logged.

| Code | Means |
|---|---|
| `MODULE_SIGNING_UNAVAILABLE` | `platform.public-base-url` is blank, or the rings are not loaded |
| `MODULE_TOKEN_UNAVAILABLE` | no principal token (transient) |
| `MODULE_CALL_INVALID` | the call cannot be signed as it would be sent |
| `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, `UNEXPECTED_ANSWER` | kn-egress's outcome |

## Principal tokens (`core_modules::token`)

`TokenClient` is each replica's cache of principal tokens, one per install. On a miss, or when a
token has less than half its lifetime left, it sends one request per install to kn-identity's
`POST /internal/oauth2/token`: RFC 7523 §2.1 with `KN_INTERNAL_TOKEN`, and a grant request
(`kn_jose::grant`, `typ` `kn-principal-grant+jwt`, `aud` `{issuer base}/{slug}`) signed by the
`principal-grant` ring. The request has its own deadline (`modules.principal-token.timeout-ms`),
follows no redirect and reads at most 8 KiB.

An entry is dropped on `kn.inval.principal.<userId>` and on a lost connection (the background task
`module token invalidations` on `KN_INVAL`). It is also dropped on a `reloaded` delivery, on the
install's change (`drop_install`, slice p4/03's handler) and on a `401` from kn-identity. Until the
task is subscribed, no token is cached. Metrics: `kn_module_principal_tokens_total{outcome}`
(`cached`, `minted`, `failed`) and `kn_module_calls_signed_total{purpose}`.

## Service principals (kn-dev spec p4/02 C14–C18, C24, C25)

Each module install acts through its own service principal: a `users` row with `userType`
`SERVICE`, holding its own service profile. `core_modules::principals::Principals` is the only
writer of both. Slice 03 (install, upgrade, disable, uninstall) calls it in the install's
`TenantTx` and commits the returned pending receipts.

| Function | Does | Audit (`category` `module`) |
|---|---|---|
| `create(install, displayName, grants)` | adds the profile `module-<install id>` (`servicePrincipal: true`), its grants plus `API_ACCESS`, and the `SERVICE` user (`ACTIVE`, `firstName` the cleaned display name, or the module id) | `module-principal.created` |
| `set_grants(principal, grants)` | makes the profile's grants exactly `grants` plus `API_ACCESS` (upgrade) | `module-principal.grants-changed` (added, removed), only when something changed |
| `suspend(principal)` | `INACTIVE` (disable); its tokens end through `kn.inval.principal.<userId>` | `module-principal.suspended` |
| `resume(principal)` | `ACTIVE` again (enable); no old token revives | `module-principal.resumed` |
| `retire(principal)` | `INACTIVE` for good, `retiredAt` set (uninstall); the row and profile are kept | `module-principal.retired` |

Each step is a no-op when there is nothing to do. A retired principal never resumes and its grants
never change (`PrincipalError::Retired`). A principal is never deleted.

- **Writer.** Every write goes through the pipeline as `Actor::Platform(PlatformWriter::MODULE_HOST)`,
  so validation, history, the outbox and the bundle recompile run as for any write. The audit
  entries' actor is `system`, correlated by the install's request.
- **Grants.** `Grants { system, objects, fields }`. Each name must resolve in the tenant's catalog,
  collections and fields, and a `platformOnly` permission is refused. Whether a module may ask for
  a grant (`serviceGrantable`, no write action on a system collection) and whether the consenting
  admin holds it is slice 03's consent check, not this mechanism.
- **The `SERVICE` row** (`core-identity-data` `users`): no email, no username, no credential;
  `ACTIVE` or `INACTIVE` only. Only `MODULE_HOST` writes one. Every other writer, a platform admin
  or another platform writer included, gets `403 MANAGED_BY_MODULE`. The API's `userType` input
  enum stays `INTERNAL`/`PORTAL`. The sign-in lookup never matches a `SERVICE` row. The UI shows
  the actor as the `ui-messages` entry `module.actor` (`Module: {name}`), never the bare name.
- **The service profile** (`core-authz` `profiles::ServiceProfiles`): it and its system, object and
  field grants answer `403 MANAGED_BY_MODULE` to every writer but `MODULE_HOST`. A grant is still
  deleted with its collection or field. Service profiles and their grants are not in the config
  tree: an export leaves them out, and a plan that names one or adds a grant to one is
  `422 ITEM_NOT_WRITABLE`.
- **Not a seat.** `quota.max-users` counts `INTERNAL` users only.
- **What a principal cannot do.** It cannot mint a PAT (`amr != oidc` on both mint routes; core
  refuses a `SERVICE` owner), hold the platform-admin grant (the grant's validator and the
  `platform_admin_not_service` trigger), or open the realtime socket (core accepts a socket's
  credential claims only with `amr` `oidc`; the edge answers `403`).
