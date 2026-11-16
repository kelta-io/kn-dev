# Personal access tokens in kn-core (spec p2/01)

The contract is kn-dev `specs/p2/01-pats.md` and kn-protocol `openapi/core/tokens.yaml`. This
page maps it onto the code. The routes (crate `core-authz`, module `pats`) and the store
(crate `core-identity-data`, module `pats`) are security paths (`.github/CODEOWNERS`).

## Data

| What | Where |
|---|---|
| Tokens | `personal_access_token` (migration `0012`; `docs/schema.md`) |
| The token | never stored: `token_hash` is its SHA-256; `token_prefix` (`klt_` + 4) is shown in lists |
| Limits | settings `pat.max-live-per-user` (10), `pat.max-lifetime-days` (365), `pat.self-service-enabled` (true); category `security`, write permission `MANAGE_USERS` |
| Revocation | the row's `revoked_at`/`revoked_by` (kept), and the marker `pat.<sha256>` in `KN_REVOCATIONS` (kn-revocation `enqueue_pat_revoked`, TTL to the token's expiry) |

## Token

`pats::generate()`: `klt_` and 40 characters of `[A-Za-z0-9]` from `getrandom` (rejection
sampling, no modulo bias), returned as `Secret<String>`. `pats::hash()` is SHA-256 of the
whole token. `is_token_shape()` is the format check the edge also applies.

## Mint (`pats::mint`)

1. The route checks the body (`resource_object`, `Target::Create("personal-access-tokens")`):
   `409 TYPE_CONFLICT`, `403 CLIENT_ID_UNSUPPORTED`, `400 INVALID_PAYLOAD`.
2. `validate()` returns every field error at once: `name` (required, 1–200, no control
   character), `expiresAt` (required, RFC 3339, in the future, at most
   `pat.max-lifetime-days` ahead).
3. `SELECT … FROM platform_user … FOR UPDATE` on the owner: concurrent mints for one user
   serialize here, so the live-count cap holds (`409 TOO_MANY_TOKENS`). Not `ACTIVE` → `409
   CONFLICT`; a `SERVICE` user → `403`.
4. A live token with the same name → `400` code `unique` on `/data/attributes/name` (the partial
   unique index backs it).
5. Insert, commit, answer `201` with the token once, `Cache-Control: no-store` and `Location`.

The self route needs `pat.self-service-enabled`; the admin route needs `MANAGE_USERS`, a user of
the URL's tenant (`404` otherwise), and a platform admin for a grant holder's tokens (C12).

## Revoke

`pats::revoke` (one) and `pats::revoke_all` (a user's live tokens) set `revoked_at`/`revoked_by`
and enqueue each marker in the same transaction. `MarkerTx` carries either a `TenantTx` or a
`PlatformTx` plus the tenant, since the users pipeline writes in either. The caller commits the
returned `PendingReceipt`s with its transaction. The `users` effect `pat-revoke` runs
`revoke_all` when a write moves a user from `ACTIVE` to anything else; reactivation restores no
token.

## Edge-facing internal routes

- `GET /internal/pats/{tenantId}/{sha256}`: the live token of that hash in that tenant (`id`,
  `userId`, `expiresAt`), in that tenant's `TenantTx`. A malformed hash (not 64 lower-case hex
  digits), an unknown or non-routable tenant, or no live token → `404`.
- `POST /internal/pats/last-used`: `{at, tokens: [{tenantId, sha256}]}` (1 to 100,000 items),
  grouped by tenant, one `TenantTx` each; unknown tenants are skipped. `last_used_at` becomes
  `LEAST(at, now())` and never moves back. `204`.

## Logs

`pats::security()` writes one `tracing` event with target `security` per mint and per revoked
token: `action` (`pat.created`, `pat.revoked`), `token_id`, `tenant_id`, `owner_id`,
`actor_tenant_id`, `actor_user_id`,
`reason` (revoke). Never the token or its hash.

## Tests

`crates/kn-core/src/authz_it/pats.rs` (through `serve`'s router, a database and NATS),
`core_identity_data::pats::tests` and `core_authz::pats::tests` (unit), and kn-dev
`acceptance/api/tests/pats.spec.ts`.
