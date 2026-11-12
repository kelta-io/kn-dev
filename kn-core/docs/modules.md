# Modules: signed calls and principal tokens

The module host's core is the crate `core-modules` (kn-dev specs p4/01, p4/02; **security
path**). This page covers what spec p4/02 builds: the signing rings, the module JWKS, the signed
call and the principal token. The rings' operations (rotation, emergency rotation, `kn
protection`) are in [`runbooks/module-signing.md`](runbooks/module-signing.md).

## The signing rings

Two rings of P-256 keys, `module-call` and `principal-grant`, each with `next`, `current` and
`previous`, in the platform table `module_signing_key`. Each private key is a platform vault
envelope (`kn-core/module-signing-key`, bound to `{purpose, kid}`). `core_modules::signing::Rings`
holds both in memory: it is loaded by the startup task `module signing keys`, and after that it
changes only in its `ConfigChanged` handler for `module-signing-keys`. Only `current`'s private key
stays in memory.

`GET /api/modules/.well-known/jwks.json` publishes the `module-call` ring (RFC 7517, a strong
`ETag`, `Cache-Control: public, max-age=<modules.jwks.max-age-seconds>`). The `principal-grant`
ring is published only to kn-identity, at `GET /internal/modules/principal-grant-jwks`.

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
