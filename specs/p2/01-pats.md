# P2.01 — Personal access tokens (security): the PAT store, its API, the edge's PAT path, the API-tokens page

> **Status:** ✅ Built 2026-11-02 (kelta-io/kn-dev#148 (the build revisions), kelta-io/kn-sdk-rust#25
> `v0.13.0`, kelta-io/kn-protocol#40 and #42, kelta-io/kn-core#50 `v0.25.0`, kelta-io/kn-edge#14
> `v0.3.0`, kelta-io/kn-shell#17 and #19 `v0.4.0`). The `acceptance/api` and `acceptance/edge` p2/01 cases and
> the end-user UI cases passed on a local stack; the admin UI case waits for the setup bundle's
> user page (§9 → Acceptance run). Security slice (Phase 2 README → Security slices; agent guide
> rule 10). The security paths are:
> core's token generator, mint, revoke and internal PAT routes and the users write hook that
> revokes a deactivated user's tokens (kn-core `core-identity-data`); the `pat.<sha256>` marker
> writer (kn-sdk-rust `kn-revocation`) and the Cedar route schema the validator embeds (kn-sdk-rust
> `kn-routes`); the edge's PAT path, its cache and the route check's context (kn-edge); the route
> policy and the route tags (kn-protocol, vendored by kn-core). During Phase 2 their PRs merge with
> squash auto-merge once green (rule 10's Phase 2 exception); each PR body names the paths it
> touches. The shell's pages are not a rule-10 path. This spec gets the reviewer bot.
> **Repos:** kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-shell; tests in kn-dev `acceptance/` ·
> **Extractor session:** subagent of the kn-dev orchestrator session, 2026-11-02 · **Implementer
> session:** subagent of the kn-dev orchestrator session, 2026-11-02
> **Reference:** `kelta-io/kelta` at `73425a2510551e56ba6e19059e1d5059ba8e688b` — trust the code at
> that SHA over any doc.

Reference paths are relative to that checkout. Abbreviations:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`,
`UI/` = `kelta-ui/app/src/`, `CLI/` = `kelta-web/packages/cli/src/`,
`MCP/` = `kelta-mcp/src/main/java/io/kelta/mcp/`.
"Spec p1/NN" is a Phase 1 spec in `specs/p1/`; "README" is `specs/p2/README.md`. Usage numbers
are the inventory's aggregates (`core.identity-data.pats`: 31 requests in 30 days, 15 tenants,
174 rows; `edge.pat-auth`: 13,378 requests in 30 days); no identifier is copied here.

## 1. Scope

Inventory rows: `core.identity-data.pats`, `edge.pat-auth`.

This slice makes personal access tokens (PATs) work end to end, the job today's Kelta does for
scripts, CI and integrations: a user (or an admin for a user) mints a long-lived bearer token, the
token acts as its owner at the edge, and the user can list and revoke it. It delivers:

- **The PAT store** (kn-core `core-identity-data`): a tenant table, the token generator and the
  mint, list and revoke rules (Store, Token).
- **The self-service API** `/api/me/tokens` and **the admin API** `/api/admin/users/{userId}/tokens`
  (JSON:API, `personal-access-tokens`; Self-service API, Admin API).
- **Revocation** through the outbox: a `pat.<sha256>` marker in `KN_REVOCATIONS`, written in the
  revoking `TenantTx` (spec p1/10 → Revocation view), and every live token of a user who leaves
  `ACTIVE` revoked in the users write's transaction (Lifecycle).
- **The internal routes** the edge calls: `GET /internal/pats/{tenantId}/{sha256}` and
  `POST /internal/pats/last-used` (Internal API).
- **The edge's PAT path**, as spec p1/10 → Credentials → PATs specified it, amended here: the
  lookup is per tenant, and the route check gets the credential kind (Edge).
- **One route policy**: a PAT never issues credentials. Minting a PAT or a sign-in link needs a
  signed-in session (Route policy).
- **Settings**: core's `pat.*` and the edge's `edge.pat.*` (Settings).
- **The shell**: the API-tokens page, its user-menu entry, and an "API tokens" action on a user
  (Shell).
- **Phase 7**: the converter copies today's tokens, so a migrated tenant's integrations keep
  working; spec p1/10's interim migration refusal is lifted (Migration).

Tests: `acceptance/api/tests/pats.spec.ts`, `acceptance/edge/tests/pat.spec.ts`,
`acceptance/ui/tests/end-user/api-tokens.spec.ts` and `acceptance/ui/tests/admin/user-api-tokens.spec.ts`,
all Kelta Next cases (`forSlice('p2/01')`). kn-acceptance's `@contract` suite
`api/tests/edge/pat.spec.ts` was dropped at the move into kn-dev (spec ops/acceptance-in-kn-dev
§4: the Kelta Next cases do the same job). Staging's per-release check "a PAT call" (README →
Staging) is `acceptance/edge/tests/pat.spec.ts › a PAT reaches core as its owner`.

**Not in the config tree.** A PAT is a per-user credential. The tree holds no secrets, users or
per-user items (README Q2, decided), so no PAT is exported, planned or applied, and this slice adds
no config type and no JSON Schema for slice 08. The `pat.*` settings are ordinary setting
definitions: their tenant values (and, from slice 23, profile values) are in the tree like every
other setting value (slices 20 and 31). A CI deploy PAT (slices 31, 37) is minted by an admin for a
dedicated user and held in the CI system's secret store, never in the repo.

### Terms

| Term | Meaning |
|---|---|
| PAT | A personal access token: `klt_` plus 40 characters. It acts as its owner. |
| owner | The user a PAT belongs to and acts as. |
| live | A token that is not revoked and not expired. |
| token hash | The SHA-256 of the whole token string (its UTF-8 bytes): 32 bytes stored, 64 lower-case hex digits on the wire. |
| prefix | The token's first 8 characters (`klt_` and 4 more), stored and listed so a user can tell tokens apart. |
| marker | The `KN_REVOCATIONS` key `pat.<sha256>` (spec p1/10 → Revocation view). |
| amr | The `Kn-Assertion` claim saying how the edge authenticated the caller: `oidc` (an access token) or `pat` (spec p1/06 Caller identity contract). |
| credential-issuance route | A route that creates a credential for a user or lifts a lock on one: a PAT mint, a sign-in (claim) link mint, spec p2/17's invitation and reset commands, or spec p5/04's admin unlock (`POST I/account-unlocks`). Tagged `credential-issuance` in the route table. |

### Token

- **Format.** (Kept on its merits, not for compatibility: Phase 7 imports today's tokens as data,
  so a migrated integration keeps its token, and the fixed prefix lets secret scanners find a
  leaked one.) `klt_` followed by 40 characters drawn uniformly from `[A-Za-z0-9]` (about 238
  bits) with the OS CSPRNG (rejection sampling, no modulo bias). The edge checks the shape
  `^klt_[A-Za-z0-9]{40}$` before any lookup (R1).
- **Stored.** Only the token hash, as `bytea` (32 bytes), read into a `Secret<[u8; 32]>` (rule 5).
  The plain token exists only in core's memory while the mint answer is written
  (`Secret<String>`), and in that answer.
- **Never exposed.** No log line, trace attribute, metric label or error carries a token or its
  hash. Log lines and errors name the token by id. The mint answer is `Cache-Control: no-store`.
- **Not a collection** (D4). PATs are not a system collection: no record API, no metadata
  history, not listed under `/api/resources`. Only the routes below read or write them.

### Store

One kn-core migration, `NNNN_personal_access_tokens.sql` (head + 1 when the slice lands). The
tenant table `personal_access_token` (spec p1/02 conventions: `tenant_id`, RLS forced with the
tenant policy, written only through a `TenantTx`):

| Column | Type | Rule |
|---|---|---|
| `id` | `uuid` | UUIDv7, primary key. |
| `tenant_id` | `uuid` | The owner's tenant. |
| `user_id` | `uuid` | The owner. FK `(tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT` (Kelta Next has no user delete, spec p1/06 C12). |
| `name` | `text` | 1–200 characters after trimming, no control character (`CHECK`). |
| `token_prefix` | `text` | `CHECK (token_prefix ~ '^klt_[A-Za-z0-9]{4}$')`. |
| `token_hash` | `bytea` | `CHECK (octet_length(token_hash) = 32)`. `UNIQUE (token_hash)` across tenants: a collision of two 238-bit tokens does not happen, and the global index lets the converter (Migration) refuse a duplicate. |
| `expires_at` | `timestamptz` | `NOT NULL`. |
| `last_used_at` | `timestamptz` | Null until the edge reports a use. |
| `created_at` | `timestamptz` | `now()` of the minting transaction. |
| `created_by` | `uuid` | The caller who minted it (the owner, or an admin). No FK (spec p1/03 audit rule). |
| `revoked_at`, `revoked_by` | `timestamptz`, `uuid` | Null while not revoked. A revoke keeps the row. `revoked_by` is null for a revoke without an actor. |

Indexes: `UNIQUE (tenant_id, user_id, name) WHERE revoked_at IS NULL` (C3);
`(tenant_id, user_id, created_at DESC)`.

### Self-service API (`/api/me/tokens`)

JSON:API 1.1 per spec p2/40 (rule 2): media type `application/vnd.api+json`, `kn-jsonapi`'s
negotiation, documents and errors.
Not external contract (Q1). Reached through core's `core.api` route (`API_ACCESS`); the mint
also matches `core.api.me.tokens.mint` (Route policy).

| Method | Path | Answer |
|---|---|---|
| GET | `/api/me/tokens` | `200` `{"data": [<token>…]}`: the caller's tokens that are not revoked, expired ones included, newest first (`created_at DESC, id DESC`). No `token`. No pagination: live tokens are bounded by `pat.max-live-per-user`. |
| POST | `/api/me/tokens` | Mint for the caller (below) → `201` with the token and `attributes.token`. |
| GET | `/api/me/tokens/{id}` | `200` `{"data": <token>}`: one of the caller's tokens that is not revoked (the resource's `links.self`); else `404` as a revoke. |
| DELETE | `/api/me/tokens/{id}` | Revoke one of the caller's tokens → `204`. |

The resource (`type` `personal-access-tokens`):

```json
{
  "data": {
    "type": "personal-access-tokens",
    "id": "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0901",
    "attributes": {
      "name": "nightly export",
      "tokenPrefix": "klt_Ab3x",
      "expiresAt": "2027-02-01T00:00:00Z",
      "lastUsedAt": null,
      "createdAt": "2026-11-03T09:00:00Z",
      "token": "klt_…"
    },
    "relationships": {
      "createdBy": { "data": { "type": "users", "id": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001" } }
    },
    "links": { "self": "/acme/api/me/tokens/019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0901" }
  },
  "jsonapi": { "version": "1.1" }
}
```

`token` is present only in the mint's `201`. Every other answer has the other five attributes.
`createdBy` is a relationship (spec p2/40 D6); `links.self` is the self-service URL for the
caller's own tokens and the admin URL (`/{slug}/api/admin/users/{userId}/tokens/{id}`) on the admin
routes.

**Mint** (`POST /api/me/tokens`), in this order:

1. The body is a JSON:API document `{"data": {"type": "personal-access-tokens", "attributes":
   {"name", "expiresAt"}}}`. A body that is not one answers `400` `INVALID_PAYLOAD`; another
   `data.type` answers `409` `TYPE_CONFLICT` and a `data.id` `403` `CLIENT_ID_UNSUPPORTED` (spec
   p2/40 rule 6). Other
   attributes are ignored (`scopes`, `expiresInDays` included: today's shape then fails on the
   missing `expiresAt`, never silently).
2. `pat.self-service-enabled`, resolved for the caller (tenant and, from slice 23, profile), is
   false → `403` `FORBIDDEN`, detail `Personal access tokens are turned off`. List and revoke
   still work, so a user can clean up.
3. Field rules, every failure in one answer (title `Validation Error`, pointer
   `/data/attributes/<field>`):
   - `name`: a string, trimmed. Missing, null or blank → `nullable` (`Field is required`); longer
     than 200 characters → `maxLength` (`Length must be <= 200`); a control character → `pattern`
     (`Value does not match required pattern`).
   - `expiresAt`: an RFC 3339 date-time with an offset. Missing or null → `nullable`; not a
     date-time → `type` (`Invalid type, expected DATETIME`); not after the transaction's `now()`
     → `minValue` (`Value must be in the future`); after `now()` plus `pat.max-lifetime-days`
     days → `maxValue` (`Value must be at most <n> days from now`). There is no minimum
     lifetime: a token that expires in seconds is allowed (tests and short jobs use it).
4. One `TenantTx`. Lock the owner's `platform_user` row (`FOR UPDATE`): concurrent mints for one
   user are serialized, so the count below cannot be raced. The owner must be `ACTIVE` (else
   `409` `CONFLICT`, detail `The user is not active`) and not `SERVICE` (else `403` `FORBIDDEN`,
   detail `Service principals cannot hold personal access tokens`; no `SERVICE` user exists
   before Phase 4, spec p1/06 X3).
5. Count the owner's live tokens. At `pat.max-live-per-user` or more → `409` `TOO_MANY_TOKENS`,
   detail `A user can hold at most <n> active personal access tokens`.
6. A non-revoked token of the owner with the same name → `400` `unique` at `name` (`Value must be
   unique`). The partial unique index gives the same answer to a race.
7. Generate the token, hash it, insert the row (`created_by` = the caller), write the `security`
   line `pat.created`, commit, answer `201` with `Cache-Control: no-store` and `Location` =
   `links.self`.

**Revoke** (`DELETE /api/me/tokens/{id}`): one `TenantTx`. A malformed id, an unknown id, another
user's token or a revoked one → `404` `NOT_FOUND`, detail `Personal access token '<id>' not
found`. Otherwise set `revoked_at` = `now()` and `revoked_by` = the caller, enqueue the marker
(Lifecycle), write `pat.revoked` (reason `self`), commit, answer `204`. Any credential may revoke,
the PAT being revoked included (a CLI's "sign out and revoke" uses it). An expired token can be
revoked.

### Admin API (`/api/admin/users/{userId}/tokens`)

The same document shapes. Reached through `core.api.admin` (`API_ACCESS`, tag `admin`, so a
`PORTAL` caller is refused by the edge's `portal-not-admin` policy); the mint also matches
`core.api.admin.users.tokens.mint` (Route policy).

| Method | Path | Answer |
|---|---|---|
| GET | `/api/admin/users/{userId}/tokens` | `200`, the user's tokens as the self-service list shows them. |
| GET | `/api/admin/users/{userId}/tokens/{id}` | `200`, one of the user's tokens that is not revoked; else `404`. |
| POST | `/api/admin/users/{userId}/tokens` | Mint for the user → `201`. `createdBy` is the admin. |
| DELETE | `/api/admin/users/{userId}/tokens/{id}` | Revoke one of the user's tokens → `204` (reason `admin`). |

Checks, in this order, before the body is read:

1. The caller holds `MANAGE_USERS` (its principal's `systemPermissions`), else `403` `FORBIDDEN`,
   detail `Insufficient permissions: MANAGE_USERS required`.
2. `{userId}` is a user of the URL's tenant, else (malformed, unknown, another tenant's) `404`
   `NOT_FOUND`, detail `User '<userId>' not found`. An admin manages tokens of its own tenant
   only; there is no cross-tenant form (today's rule, R11).
3. Mint and revoke: a user who holds the platform-admin grant (the target principal's
   `platformAdmin`) is managed only by a platform admin: anyone else gets `403` `FORBIDDEN`,
   detail `Platform admins are managed by platform admins` (C12; spec p1/06 C23, spec p1/09a →
   Claim links). The list is allowed.

The mint then runs the self-service steps 1, 3, 4 (target `ACTIVE`, not `SERVICE`), 5, 6 and 7.
`pat.self-service-enabled` does not apply: an admin can mint for a user whom self-service does not
allow. The revoke runs the self-service revoke with the user's id.

### Lifecycle

- **Marker.** Every revoke enqueues, in the revoking `TenantTx`, the outbox message that writes
  `$KV.KN_REVOCATIONS.pat.<sha256>` with `{"revokedAtMs": <now>, "expiresAtMs": <expiresAt + 120
  s>}` and `Nats-TTL` = max(1 s, `expiresAt` + 120 s − now), capped at the bucket's `max_age`
  (86,520 s). This is spec p1/09b's access-token marker with the PAT's `expiresAt` as `exp`
  (kn-sdk-rust `kn-revocation`: `pat_revoked_message`, `enqueue_pat_revoked`, beside
  `access_revoked_message`). The edge drops the marker locally at `expiresAtMs` or at
  `revokedAtMs` + `max_age`, whichever is earlier (spec p1/10). After that a lookup finds the row
  revoked and answers `Invalid or expired token`; the marker only has to outlive the edge's
  longest cache entry (D6).
- **Deactivation.** A users write that moves a user out of `ACTIVE` (any other status,
  `ANONYMIZED` included) revokes every token of the user that is not revoked, in the write's
  `TenantTx`: `revoked_at` = `now()`, `revoked_by` = the write's actor (null for a trusted write
  without one), a marker each, one `pat.revoked` line each (reason `user-inactive`). It runs as a
  stage of the users write pipeline (spec p1/06 → Users contract), after the grant-holder stage,
  so a refused write revokes nothing. Today the hook revokes after the commit, best effort (C7).
- **Reactivation** restores no token (today's rule).
- **Unaffected:** a password change, a sign-out, a session or refresh-token revocation (spec
  p1/09b) and a profile change. A PAT acts with the owner's current profile and type at once:
  the edge drops the cached principal on `kn.inval.principal.<userId>` (spec p1/06 C16).
- **Tenant status.** A tenant that is not `ACTIVE` is not routable: the edge answers `404`
  `TENANT_NOT_FOUND` before any credential is read (spec p1/10 C3). Its tokens are kept and work
  again when the tenant is `ACTIVE` again.
- **Expiry.** An expired token is refused (`Token has expired`), stays listed, and can be revoked.
  No row is deleted in Phase 2 (§5 → Follow-ups: a retention job).

### Internal API

Authenticated with `KN_INTERNAL_TOKEN` like every core internal route (spec p1/04 Q6), compared in
constant time; a missing or wrong token answers `401` with no body. Never routed by the edge
(spec p1/10 Matching 3a). Caller: kn-edge only.

| Method | Path | Rule |
|---|---|---|
| GET | `/internal/pats/{tenantId}/{sha256}` | `sha256` is 64 lower-case hex digits. Reads in that tenant's `TenantTx` (rule 4): `200` `{"id", "userId", "expiresAt"}` for the token whose hash it is and whose `revoked_at` is null, expired or not. Otherwise (no such row, a revoked row, an unknown or non-routable tenant, a malformed hash) `404`. |
| POST | `/internal/pats/last-used` | Body `{"at": "<RFC 3339>", "tokens": [{"tenantId", "sha256"}, …]}`, 1–100,000 items. Grouped by tenant, one `TenantTx` per tenant (never one transaction across tenants): `UPDATE … SET last_used_at = LEAST(at, now()) WHERE token_hash = ANY(…) AND revoked_at IS NULL AND (last_used_at IS NULL OR last_used_at < LEAST(at, now()))`. An unknown tenant is skipped. `204`; a malformed body `400`. |

Schemas: kn-protocol `openapi/internal/pats.yaml` and `schemas/internal/pat-lookup.v1.schema.json`
(§7).

### Edge (amends spec p1/10 → Credentials → PATs)

Spec p1/10's steps hold except where this list differs. Tenant resolution (pipeline step 6) has
already run, so the tenant is known.

1. **Shape.** `^klt_[A-Za-z0-9]{40}$`, else `401` `Invalid or expired token`. The key is the
   lower-case hex SHA-256 of the token.
2. **Marker.** A `pat.<sha256>` marker answers `401` `Token has been revoked`. This check comes
   first.
3. **Cache.** The moka cache is keyed by `(tenantId, sha256)` and holds `{id, userId, expiresAt}`
   or "not found". A miss calls `GET /internal/pats/{tenantId}/{sha256}` with the resolved tenant
   (`edge.internal-call.timeout-ms`); concurrent misses for one key make one call. `404` →
   `401` `Invalid or expired token`, cached for `edge.pat.negative-ttl-seconds`. A failed or
   timed-out call → `503` `SERVICE_UNAVAILABLE`, never cached: the edge never admits a PAT it
   could not check. Entries live `edge.pat.cache-ttl-seconds`; at most `edge.pat.cache-max-entries`.
4. **Expiry.** `expiresAt` at or before now → `401` `Token has expired`, checked on every request
   against the cached value.
5. **Tenant.** (C5) Spec p1/10's step 5 is gone: a token of another tenant is not found in the
   URL's tenant, so it answers `401` `Invalid or expired token`. The detail `Token is not valid
   for this tenant` is no longer used.
6. **Principal.** `(tenantId, userId)` through spec p1/10 → Principal, as for an access token:
   missing or not `ACTIVE` → `401` `User is not active`. The assertion carries `sub` = `userId`
   and `amr` = `pat`.
7. **Route check** with the context `{amr}` (Route policy).
8. **Last used.** The edge records each `(tenantId, sha256)` it admitted. Every
   `edge.pat.last-used-window-seconds` it sends `POST /internal/pats/last-used` with the window's
   end as `at`, in batches of at most `edge.pat.last-used-max-tokens` items. A failed batch is
   logged (`warn`) and dropped, and counted in `kn_edge_pat_last_used_dropped_total`:
   `lastUsedAt` is informational. A changed window applies at once: the running window ends by
   now plus the new value.
9. **Invalidation.** A `pat.<sha256>` marker evicts every entry with that hash. Every NATS
   reconnect and every `reloaded` of the revocation watch flushes the cache (spec p1/10).

The edge counts lookups in `kn_edge_pat_lookups_total{result}` (`hit`, `miss`, `not_found`,
`error`) and refusals in `kn_edge_pat_refused_total{reason}` (`shape`, `revoked`, `unknown`,
`expired`). A `kn-edge` unit test ties the lifetimes: the schema maximum of
`edge.pat.cache-ttl-seconds` plus the maximum of `edge.internal-call.timeout-ms` is below
`KN_REVOCATIONS`'s `max_age` (D6).

**Ordering with rate limits** (spec p1/10, finding 18: "the PAT slice ships with or after
`edge.rate-limiting`"). No tenant uses Kelta Next before Phase 7, and slices 01 and 18 are both in
Phase 2's gate, so 01 may merge before 18 (D7). With `edge.rate-limit.pat-lookup-per-minute` set, slice 18 spends
the client address's budget on each cold lookup that reaches core; a refusal without a lookup spends
nothing (spec p2/18 → Refused PATs).

### Route policy: a PAT never issues credentials

A leaked PAT must not be able to make more credentials that outlive its revocation (C2). The rule
is data in the route table and the platform policy set, not code in core:

- **Cedar schema** (kn-protocol `cedar/edge-route.cedarschema`, embedded by kn-sdk-rust
  `kn-routes`): the action gains a context.

  ```cedar
  action "route" appliesTo {
    principal: [User],
    resource: [Route],
    context: { amr: String },
  };
  ```

  The edge sets `amr` (`oidc` or `pat`) on every request it checks. The existing policies still
  validate.
- **Policy** (kn-protocol `packages/system-modules/kn-edge/route-policies.cedar`):

  ```cedar
  // A personal access token never issues credentials: minting a PAT or a sign-in link needs a
  // signed-in session (spec p2/01).
  @id("pat-no-credential-issuance")
  forbid (principal, action == Action::"route", resource)
  when { resource.tags.contains("credential-issuance") && context.amr == "pat" };
  ```

- **Tags.** `credential-issuance` on three routes:

  | Route id | Owner | Base, path | Methods | Other fields |
  |---|---|---|---|---|
  | `core.api.me.tokens.mint` (new) | core (`metadata/system/routes.json`) | `root`, tenant, `/api/me/tokens` | `POST` | `auth` `required`, permission `API_ACCESS`, target `kn-core` |
  | `core.api.admin.users.tokens.mint` (new) | core | `root`, tenant, `/api/admin/users/*/tokens` | `POST` | as above, tags `admin` and `credential-issuance` |
  | `identity.claim-links` (tag added) | kn-identity (kn-protocol `packages/system-modules/kn-identity/routes.json`) | `issuer`, tenant, `/claim-links` | `POST`, `OPTIONS` | unchanged |

  Each new route lists only `POST`, so a `GET` or a `DELETE` of the same path falls to
  `core.api` or `core.api.admin` (kn-edge `registry.rs`: the method decides between matching
  patterns).
- **Answer.** `403` `FORBIDDEN`, detail `Access denied`, logged `authz.denied` with the route id
  (spec p1/10 Refusals).
- **Later routes.** Slice 17's invite and reset routes and Phase 5's federation-link routes carry
  the tag; nothing else changes.

### Settings

Core's definitions (`owner: core`, kn-core `metadata/system/platform/setting-definitions.json`;
core's package declares the namespace `pat`), category `security`, `protected: false`:

| Key | Schema | Default | Scopes | Exposure | `writePermission` | Read by |
|---|---|---|---|---|---|---|
| `pat.max-live-per-user` | integer 1–100 | 10 | platform, tenant | client | `MANAGE_USERS` | mint step 5; the shell shows "n of max" |
| `pat.max-lifetime-days` | integer 1–3650 | 365 | platform, tenant | client | `MANAGE_USERS` | mint step 3; the shell's expiry choices |
| `pat.self-service-enabled` | boolean | true | platform, tenant, profile | client | `MANAGE_USERS` | self-service mint step 2; the shell's menu entry and Create button |

Profile values become writable with slice 23 (spec p1/04 Q29); until then the platform and tenant
values apply. Defaults equal today's constants (`W/controller/PersonalAccessTokenController.java:48`,
`:161`); the switch is new (D5).

The edge's definitions (kn-protocol `packages/system-modules/kn-edge/platform/setting-definitions.json`,
spec p1/10's table, unchanged values), `allowedScopes` `["platform"]`, exposure `platform`:

| Key | Schema | Default |
|---|---|---|
| `edge.pat.cache-ttl-seconds` | integer 1–3600 | 300 |
| `edge.pat.negative-ttl-seconds` | integer 1–3600 | 30 |
| `edge.pat.cache-max-entries` | integer 1000–10000000 | 100000 |
| `edge.pat.last-used-window-seconds` | integer 10–86400 | 300 |
| `edge.pat.last-used-max-tokens` | integer 1–100000 | 10000 |

### Shell (kn-shell `src/core/`)

(spec p2/09a, 2026-11-02) The setup UI is a micro-frontend: the action `core.users.api-tokens`
is setup code and lands in the `setup` bundle (kn-shell `mfe/setup/`, beside
`core.users.sign-in-link`), so this slice's UI part is built after 09a. The page `shell.api-tokens`
and its user-menu item are end-user code: they stay in the shell, in `src/account/` next to the
change-password page, not in `src/core/`, which 09a moves into the bundle.

Core's package seeds one route and widens one (`metadata/system/records/ui-routes.json`; the
examples of kn-protocol `schemas/ui/ui-route.v1.schema.json` follow):

| name | path | area / chrome | target | permissions |
|---|---|---|---|---|
| `core.account.tokens` (new) | `/account/tokens` | app / app | `shell.api-tokens` | — |
| `core.users.detail` (changed) | `/users/:id` | setup / setup | `kn.record-detail` over `users`, actions `["core.users.sign-in-link", "core.users.api-tokens"]` | as before |

- **User menu.** "API tokens" (`api-tokens-menu-item`) opens `core.account.tokens`. It shows when
  the route is seeded and the client setting `pat.self-service-enabled` resolves true for the
  user, or the user holds a token (the page then lists them for revoking).
- **Page `shell.api-tokens`** (heading "API tokens"):
  - A table `api-tokens-table`, one row `api-token-row-<id>` per token: Name, Prefix
    (`klt_Ab3x…`), Expires (a date; an "Expired" badge when past), Last used ("Never" when
    null), Created. Empty: `api-tokens-empty`, "No API tokens yet."
  - "Create token" (`create-api-token-button`, only when `pat.self-service-enabled`; else the
    text "Your administrator has turned off API tokens.") opens `create-api-token-dialog`: Name
    (`api-token-name`), Expires in (`api-token-expiry`: 30, 60, 90, 180 or 365 days, the ones
    not over `pat.max-lifetime-days`, default 90 or the largest allowed), Create
    (`create-api-token-submit`). The shell sends `expiresAt` = now plus the days. Field errors
    show under their fields; `TOO_MANY_TOKENS` and other errors use spec p1/11 → Errors.
  - `201` replaces the form with `api-token-created-dialog`: "Copy this token now. It will not
    be shown again.", the token in a read-only field `api-token-value`, Copy
    (`copy-api-token-button`) and Done (`api-token-created-done`). The token is never stored
    (no web storage, no query cache entry, no log); closing the dialog discards it.
  - Revoke (`revoke-api-token-<id>`) asks for confirmation (`revoke-api-token-confirm`); `204`
    removes the row.
- **Action `core.users.api-tokens`** ("API tokens", shown with `MANAGE_USERS`) opens
  `user-api-tokens-dialog`: the user's tokens (rows `user-api-token-row-<id>`, same columns,
  Revoke `revoke-user-api-token-<id>`, confirmed with `revoke-user-api-token-confirm`), and "Create token"
  (`create-user-api-token-button`; Name `user-api-token-name`, Expires in `user-api-token-expiry`,
  Create `create-user-api-token-submit`), whose `201` shows the token once in the dialog
  (`user-api-token-value`, Copy `copy-user-api-token-button`). `403` for a grant holder shows
  "Only a platform admin can manage this user's tokens."

### Migration (Phase 7)

The converter copies `user_api_token` (`MIG/V1__baseline.sql:2777-2791`): `id`, `tenant_id`,
`user_id`, `name`, `token_prefix`, `token_hash` (hex → 32 bytes; a row whose hash is not 64 hex
digits is reported and skipped), `expires_at`, `last_used_at`, `created_at`; `revoked` true →
`revoked_at` (the row's `revoked_at`, else `updated_at`, else the migration time); `created_by`
and `revoked_by` null; `scopes` dropped. Two non-revoked tokens of one user with one name cannot
exist today (`uq_user_api_token_name_per_user` covers revoked rows too). So a migrated tenant's
integrations keep working with the same tokens. This lifts spec p1/10's interim rule (Q1, finding
21): the per-tenant migration check no longer refuses a tenant with live PATs once the target
distribution has this slice. Today's Redis markers (`pat:revoked:<hash>`) are not copied: the
rows carry the revocation.

### `security` log lines

One line at INFO per event, with the action, token id, tenant id, owner id, actor tenant and user
id, and for a revoke the reason (`self`, `admin`, `user-inactive`): `pat.created`, `pat.revoked`.
Slice 11 added the audit events `pat.created` and `pat.revoked` beside them (done, spec p2/11).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A PAT is `klt_` plus 40 characters from `[A-Za-z0-9]`, from a CSPRNG. | `W/controller/PersonalAccessTokenController.java:46-47`, `:57`, `:226`, `:478-485` |
| R2 | Only the SHA-256 of the token is stored; the token is shown once, in the mint answer, and never again. | `:110-127` (the list never returns it), `:176-182`, `:227` |
| R3 | The first 8 characters are stored and listed as the prefix. | `:228` |
| R4 | A name is required, trimmed, at most 200 characters. | `:154-156`, `:171` |
| R5 | A user holds at most 10 live tokens (not revoked, not expired); an expired token does not count. | `:48`, `:214-222` |
| R6 | A token expires; its lifetime is at most 365 days. | `:159-163`; `MIG/V1__baseline.sql:2785` (`expires_at NOT NULL`) |
| R7 | The list holds the caller's tokens that are not revoked, expired ones included, newest first, never the token or its hash. | `:110-127` |
| R8 | A user revokes only its own tokens; another user's, an unknown or a revoked token is `404`. | `:273-290` |
| R9 | A revoked token is refused at once by the edge. | `:421` (Redis marker); `G/auth/PatAuthenticationFilter.java:138-148` |
| R10 | A `SERVICE` user (module principal) cannot hold a PAT: `403`. | `:207-211` |
| R11 | An admin with `MANAGE_USERS` mints, lists and revokes the tokens of a user of its own tenant; a user outside it is `404`; admin mints and revokes are audited. | `W/controller/AdminPersonalAccessTokenController.java:22-41`, `:59-102` |
| R12 | A user who leaves `ACTIVE` loses every token; reactivation restores none. | `W/listener/UserSessionRevocationHook.java:30-33`, `:113-131` |
| R13 | A PAT acts as its owner: the same user id, profile and user type as the owner's own sign-in (a `PORTAL` owner's PAT is a portal caller). | `G/auth/PatAuthenticationFilter.java` (spec p1/10 R6); `edge.pat-auth` row |
| R14 | A token's last use is stamped at most once per window. | `W/controller/InternalPatUsageController.java:27-46`; spec p1/10 R7 |
| R15 | An unknown, revoked, expired or other tenant's token answers `401`. | spec p1/10 R2, R6 |
| R16 | Mints and revokes are logged with the actor. | `:256`, `:288`; `W/controller/AdminPersonalAccessTokenController.java:30-33` |
| R17 | The API-tokens page lists name, prefix, expiry, last use and creation; creates with 30, 60, 90 (default), 180 or 365 days; shows the token once with Copy; revokes after a confirmation. | `UI/pages/ApiTokensPage/ApiTokensPage.tsx:29`, `:118-192`, `:299-336` |
| R18 | An admin mints a token for a user from the user's page (`MANAGE_USERS`). | `UI/pages/UserDetailPage/UserDetailPage.tsx:242-256`, `:616-640` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The token API is JSON:API** (`personal-access-tokens`): the mint takes `expiresAt` instead of `expiresInDays` (no default) and answers `201` with the id; a revoke answers `204`. Today: plain JSON, `200 {token, name, tokenPrefix, scopes, expiresAt}` without an id, `200 {status, tokenId}`. | yes: the UI and the CLI (both rebuilt), any script that mints | One document shape for every admin API (spec p1/06, p1/09a); the id lets a client revoke what it minted. Not external contract (Q1). |
| C2 | **A PAT never issues credentials.** Minting a PAT (self or admin) or a sign-in link with a PAT answers `403` `Access denied`: a route policy over the tag `credential-issuance` and the assertion's `amr`. Today a PAT mints PATs (`kelta token create` after `kelta auth login` stores one, `CLI/commands/token.ts`). | yes: minting needs a signed-in session | A leaked PAT could otherwise mint fresh tokens that survive its revocation. Data, not code (rule 1): the tag and the policy are route-table rows. |
| C3 | **A name is unique among the user's tokens that are not revoked.** Today `UNIQUE (user_id, name)` covers revoked rows, so a revoked token's name can never be used again (`MIG/V1__baseline.sql:4982-4983`). | yes: a revoked name can be reused | Reference bug. |
| C4 | **The limits are settings** (`pat.max-live-per-user`, `pat.max-lifetime-days`), plus a self-service switch (`pat.self-service-enabled`). Over the limit answers `409` `TOO_MANY_TOKENS`; today `400` with a plain `error`. | yes: the code and status | Rule 1: tenants may want different limits; a tenant may want only admin-minted tokens (D5). |
| C5 | **The edge looks a token up in the URL's tenant**: `GET /internal/pats/{tenantId}/{sha256}` in that tenant's `TenantTx`. Another tenant's token answers `401` `Invalid or expired token`; today `Token is not valid for this tenant` (`G/auth/PatAuthenticationFilter.java:242-251`), and spec p1/10 step 5 planned the same. | yes: the detail (the status stays `401`) | Rule 4: a lookup by hash alone would read across tenants. The answer no longer tells a caller that a token is valid elsewhere. |
| C6 | **Revocation through the outbox**: the marker is enqueued in the revoking transaction. Today a Redis key written after the commit, best effort (`:421`; 366 days). | no: never lost | Rule 8 (spec p1/05 C21). |
| C7 | **Deactivation revokes in the users write's transaction.** Today an after-commit hook that logs and swallows a failure (`W/listener/UserSessionRevocationHook.java:124-130`). | no | Rule 8. |
| C8 | **The revoke keeps `revoked_at` and `revoked_by`**; today a `revoked` flag plus `revoked_at`. | no | Spec p1/06 C26's pattern. |
| C9 | **The hash is stored as 32 bytes** (`bytea`) and read as `Secret<[u8; 32]>`; today `varchar(500)` hex. | no | Rule 5. |
| C10 | **No scopes, no request count** in the store or the API (§4). | yes: `scopes` and `requestCount` leave the list | Stored and never enforced; shown nowhere. |
| C11 | **Last-used stamps are batched** (one call per window for many tokens, with tenant ids); today one call per token per window (`InternalPatUsageController`). | no: `lastUsedAt` within the window, as today | Spec p1/10 step 7; rule 4 (one `TenantTx` per tenant). |
| C12 | **Admin mints need an `ACTIVE` target, and a grant holder's tokens are minted and revoked only by a platform admin.** Today any existing user of the tenant (`:203-206`). | yes: `409` `CONFLICT`, `403` | A token for an inactive user is useless; spec p1/06 C23: a tenant admin must never get a credential that acts as a platform admin. |
| C13 | **The validate route is internal.** Today `GET /api/me/tokens/validate/{tokenHash}` answers any caller that reaches the worker (`:431-470`). | yes: the route is gone | Only the edge needs it; a public hash oracle helps nobody. |
| C14 | **The page moves to `/{slug}/account/tokens`** (today `/{slug}/app/api-tokens`, `UI/App.tsx:1637`) and the admin form becomes a dialog action on the user page. | UI only | Spec p1/11's route rows and record actions; UI routes are not contract. |
| C15 | **The edge serves no PAT while core is down** (spec p1/10 C17, decided there). | yes: `503` | Restated so the parity report lists it once with this slice. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Scopes (`scopes` column, `pat_scopes` claim) | Stored and forwarded, never enforced: every token is `["api"]` and nothing reads the claim. A scoped token is a Phase 8 feature if a tenant asks for one; Cedar's context can carry it then. | `MIG/V1__baseline.sql:2784`; `:165-168`; `G/auth/PatAuthenticationFilter.java:234-257` |
| `requestCount` (a Redis counter per token) | Returned by the list, shown by no page. | `:90-106`; `UI/pages/ApiTokensPage/ApiTokensPage.tsx` |
| The grace cache | Spec p1/10 C17 (decided). | `G/auth/PatAuthenticationFilter.java:185-205` |
| The public validate route | C13. | `:431-470` |
| Bootstrap tokens (`core.tenancy.bootstrap-token`) | Decision `later`, 0 requests. Today a `bootstrap-…` PAT minted by `TenantBootstrapTokenController` for a new tenant; Kelta Next's first access is the claim link (spec p1/09a). | `W/controller/TenantBootstrapTokenController.java`; `:296-303` |
| "Use with Claude Code" in the created-token dialog | It shows `claude mcp add` commands for the MCP server, which is Phase 5 (`mcp.transport`). The MCP slice may add the snippet as data. | `UI/pages/ApiTokensPage/ApiTokensPage.tsx:341-363` |
| MCP's PAT session store | Phase 5 (`mcp.transport`); MCP calls reach core through the edge with the PAT like any client. | `MCP/auth/PatSessionStore.java` |
| Redis caches `pat:<hash>` (90 days) and `pat:revoked:<hash>` (366 days) | The edge's moka cache and the `KN_REVOCATIONS` marker replace them (spec p1/10). | `:421`, `:469` |
| `kelta auth login` minting a PAT after the OIDC sign-in | CLI behavior; kn-cli (Phase 5) keeps its OAuth tokens, and `token create` needs a signed-in session (C2). | `CLI/commands/token.ts` |

## 5. Open questions

### Questions for Craig

- **Q1. Is `/api/me/tokens` external contract?** *Answered by rule 2 (Craig, 2026-11-02):*
  `/api/me/tokens` is not in rule 2's contract list, so it is not contract; since the same day
  rule 2 keeps no compatibility with today's Kelta at all (spec ops/acceptance-in-kn-dev), so
  C1 and C2 stand. The question as it was asked: ROADMAP Guiding rule 1 lists "PAT auth" and
  "`/api/me`". Spec p1/06 read `/api/me` as `GET /api/me/identity` and `GET /api/me/permissions`
  (§1 there); spec p2/40 Q1 (decided, Craig 2026-11-02) replaces them with `GET /api/me` and
  `GET /api/me/permissions` as JSON:API resources and drops `/api/me/identity`. The token routes are called by today's UI and CLI, both rebuilt, and by 31 requests
  in 30 days; an integration holds a PAT, it does not mint one. *Recommendation:* the contract is
  PAT auth (a minted token authenticates as its owner, and is refused once revoked, expired or
  its owner is inactive); the token API is not contract, so it becomes JSON:API (C1).
  *Revised before the build (2026-11-02):* nothing here is pinned to today's Kelta any more. PAT
  auth is tested by the Kelta Next cases of `acceptance/edge/tests/pat.spec.ts` and
  `acceptance/api/tests/pats.spec.ts`; the refusal details (`Invalid or expired token`, `Token has
  been revoked`, `Token has expired`, `User is not active`) are spec p1/10's, kept because they are
  clear, not because a client depends on them.
- **Q2. The new cases in the Phase 1 gate list.** `acceptance/gate/p1.yaml` counts every test of a gate
  suite, skipped ones too, so the four new Kelta Next files enter it as exclusions with
  `status: proposed` (they skip below `KN_PHASE` 2, the same class as the later-phase exclusions
  accepted on 2026-11-01). Until accepted, a Phase 1 gate run cannot pass. *Recommendation:*
  accept; slice 39's `p2.yaml` runs them. **Moot (Craig, 2026-11-02):** a case tagged for a
  later phase's slice is out of an earlier phase's gate by rule (spec p1/12 §9 → Later-phase
  cases by rule). The cases take `forSlice('p2/01')` (tag `@p2-01`) and need no entry
  (kelta-io/kn-acceptance#49).

### Design calls (recommended; the reviewer may overturn)

- **D1. JSON:API for the token API** (C1): the admin APIs' document and error shapes, so the
  shell's one error mapping and `@kn/sdk`'s client serve it.
- **D2. "A PAT never issues credentials" as a route policy** (C2). The alternative, a check in
  core's mint handler, is code that an operator could not change and that kn-identity would need
  again for claim links. A tag plus one `forbid` covers every credential route, later ones
  included, and is a route-table row. List and revoke stay open to a PAT.
- **D3. A per-tenant lookup** (C5). The edge knows the tenant before it reads a credential
  (pipeline step 6), so the lookup is scoped by construction and no `PlatformTx` reads tokens.
- **D4. A dedicated resource, not a system collection.** A collection would put a credential
  table on the generic record path (rule 5's pitfall: "a secret stored in a plain field is served
  by every generic read path"), and "only your own rows" is not expressible before slice 25's
  owner scope.
- **D5. `pat.self-service-enabled`** (true by default, today's behavior). A tenant that wants only
  admin-minted tokens (CI users, integrations) sets it false; with slice 23's profile values it
  allows self-service for some profiles only. One boolean, one check, no permission catalog
  change.
- **D6. Marker lifetime.** The access-token formula with the PAT's `expiresAt`, capped by the
  bucket. The marker must outlive the edge's longest positive cache entry for the token, which
  can be filled by a lookup that started just before the revoke: at most
  `edge.pat.cache-ttl-seconds` (≤ 3600) plus the internal-call timeout after the revoke, far
  below 86,520 s. After the marker expires, core's `404` refuses the token. A unit test ties the
  bounds.
- **D7. 01 before 18** (finding 18): no tenant reaches Kelta Next before Phase 7, and the Phase 2
  gate runs with both.
- **D8. No minimum lifetime.** `expiresAt` only has to be in the future: tests (`Token has
  expired`) and short jobs use seconds. The UI offers days.
- **D9. No pagination of the list.** Live tokens are bounded by the setting; expired ones
  accumulate slowly and a retention job (Phase 3) can delete them.
- **D10. Settings namespace `pat`**, category `security`, `writePermission` `MANAGE_USERS` (the
  permission that already governs users' credentials), not `protected`: a tenant decides its own
  integrations' token policy. The schema bounds (100 tokens, 3650 days) cap what a tenant can set.

### Follow-ups for other slices

- **11 (security audit log):** audit event types for `pat.created` and `pat.revoked` replace the
  `security` lines.
- **17 (invites, resets):** their mint routes carry the `credential-issuance` tag.
- **18 (rate limits):** a cold PAT lookup can spend the client address's budget (Edge → Ordering).
- **25 (caller types):** a PAT carries its owner's user type through the principal; design call 8's
  portal caller is an admin-minted PAT of a `PORTAL` user (`acceptance/api/tests/pats.spec.ts › a portal
  user's token acts as a portal caller`).
- **31, 37 (plan, apply, git workflow):** a CI deploy PAT is an admin-minted PAT of a dedicated
  `INTERNAL` user whose profile may apply config, rotated within `pat.max-lifetime-days`; 37's
  docs say so.
- **02 (realtime) and 39 (the Phase 2 gate):** spec p2/02's edge case for a PAT on the socket waits
  for `PAT_TOKEN`; the gate's fixtures mint it once this slice is built (an admin-minted PAT of the
  tenant A admin, revoked at teardown).
- **Phase 3:** a retention job type may delete tokens revoked or expired longer than a setting
  (built: `core.pats.retention`, spec p3/04 C12).
- **Phase 4:** `SERVICE` users exist; the mint already refuses them (R10).
- **Phase 5:** kn-cli signs in with OAuth and mints with that session (C2); the MCP slice may add
  the "use with" snippet.
- **Phase 7:** the converter (Migration).

## 6. Test map

Every case runs on Kelta Next only (spec ops/acceptance-in-kn-dev: no `@contract` case, no
reference stack). The tests were kn-acceptance#45, now in kn-dev `acceptance/`; the contracts are
kn-protocol#26 (merged 2026-11-02). They skip until this slice lands (`forSlice("p2/01")`, tag `@p2-01`: `KN_PHASE` 3 or
later, or `KN_PHASE` 2 with `KN_SLICES` unset or listing `p2/01`). The Kelta Next suites gate the same way and
are expected to fail until the slice is built. kn-core and kn-edge test names are the spec's; the
implementer may place them in other modules and lists them in §9.

| Rule | Test | Where |
|---|---|---|
| R1 | `pats.spec.ts › a mint answers the token once, as a personal-access-tokens resource`; `pat.spec.ts › a token of another shape is 401`; `core_identity_data::pats::tests::token_alphabet_and_length` | `acceptance/api/`, `acceptance/edge/`; kn-core unit |
| R2 | `pats.spec.ts › a mint answers the token once, as a personal-access-tokens resource`, `› the list shows the caller's tokens newest first, expired ones too, and never a token`; `core_identity_data::pats::tests::only_the_hash_is_stored` | `acceptance/api/`; kn-core integration |
| R3 | `pats.spec.ts › a mint answers the token once, as a personal-access-tokens resource` | `acceptance/api/` |
| R4 | `pats.spec.ts › name and expiresAt are validated` | `acceptance/api/` |
| R5 | `pats.spec.ts › at most ten live tokens; an expired one does not count`; `core_identity_data::pats::tests::concurrent_mints_respect_the_limit` | `acceptance/api/`; kn-core integration |
| R6 | `pats.spec.ts › name and expiresAt are validated` | `acceptance/api/` |
| R7 | `pats.spec.ts › the list shows the caller's tokens newest first, expired ones too, and never a token` | `acceptance/api/` |
| R8 | `pats.spec.ts › a revoke answers 204 and the token leaves the list`, `› a revoke of an unknown, revoked or other user's token is 404` | `acceptance/api/` |
| R9 | `pats.spec.ts › a revoke answers 204 and the token leaves the list`; edge `pat.spec.ts › a revoked PAT is 401 Token has been revoked` | `acceptance/api/`, `acceptance/edge/` |
| R10 | `core_identity_data::pats::tests::service_user_cannot_hold_a_token` (fixture row) | kn-core integration |
| R11 | `pats.spec.ts › an admin mints, lists and revokes a user's tokens`, `› the admin routes need MANAGE_USERS`, `› another tenant's user and an unknown user are 404` | `acceptance/api/` |
| R12 | `pats.spec.ts › deactivation revokes every token and reactivation restores none` | `acceptance/api/` |
| R13 | `pats.spec.ts › a portal user's token acts as a portal caller`; edge `pat.spec.ts › a PAT reaches core as its owner` | `acceptance/api/`, `acceptance/edge/` |
| R14 | edge `pat.spec.ts › the last use is stamped`; `core_identity_data::pats::tests::last_used_never_goes_back` | `acceptance/edge/`; kn-core integration |
| R15 | edge `pat.spec.ts › an unknown PAT is 401 Invalid or expired token`, `› an expired PAT is 401 Token has expired`, `› another tenant's PAT is 401 Invalid or expired token` | `acceptance/edge/` |
| R16 | `core_identity_data::pats::tests::mint_and_revoke_write_one_security_line` (no token or hash in the line) | kn-core unit |
| R17 | `end-user/api-tokens.spec.ts › creates a token, shows it once and lists it`, `› revokes a token after confirmation`, `› the user menu opens the API tokens page` | `acceptance/ui/` |
| R18 | `admin/user-api-tokens.spec.ts › an admin creates and revokes a user's token from the user page` | `acceptance/ui/` |
| C1 | `pats.spec.ts › a mint answers the token once, as a personal-access-tokens resource`, `› a revoke answers 204 and the token leaves the list` | `acceptance/api/` |
| C2 | `pats.spec.ts › a mint with a PAT is refused; a list and a revoke with one work`; edge `pat.spec.ts › a credential-issuance route refuses a PAT`; `kn_routes::tests::route_policies_validate_with_the_amr_context` | `acceptance/api/`, `acceptance/edge/`; kn-sdk-rust unit |
| C3 | `pats.spec.ts › a name is unique among the user's tokens that are not revoked` | `acceptance/api/` |
| C4 | `pats.spec.ts › the limits are settings`, `› self-service off stops a mint, not a list or a revoke` | `acceptance/api/` |
| C5 | edge `pat.spec.ts › another tenant's PAT is 401 Invalid or expired token`; `core_identity_data::internal::tests::pat_lookup_reads_only_the_named_tenant` | `acceptance/edge/`; kn-core integration |
| C6 | `core_identity_data::pats::tests::revoke_enqueues_the_marker_in_its_transaction` (a rolled-back revoke leaves no message); `kn_revocation::writer::tests::pat_marker_ttl_and_body` | kn-core integration; kn-sdk-rust unit |
| C7 | `core_identity_data::users::tests::deactivation_revokes_tokens_in_the_write` (a refused write revokes nothing) | kn-core integration |
| C8 | `core_identity_data::pats::tests::revoke_keeps_the_row` | kn-core integration |
| C9 | `core_identity_data::pats::tests::only_the_hash_is_stored` | kn-core integration |
| C10 | `pats.spec.ts › a mint answers the token once, as a personal-access-tokens resource` (no `scopes`, no `requestCount`) | `acceptance/api/` |
| C11 | edge `pat.spec.ts › the last use is stamped`; `kn_edge::pat::tests::last_used_batches_respect_the_max` | `acceptance/edge/`; kn-edge unit |
| C12 | `pats.spec.ts › an inactive user gets no token`, `› a platform admin's tokens are minted only by a platform admin`; `core_identity_data::pats::tests::platform_admin_mints_for_a_grant_holder` | `acceptance/api/`; kn-core integration |
| C13 | edge `pat.spec.ts › the validate route is gone` | `acceptance/edge/` |
| C14 | R17, R18's tests | `acceptance/ui/` |
| C15 | `kn_edge::pat::tests::failed_lookup_is_503_and_not_cached` (the lookup fails or times out: `503`, and the next request asks again) | kn-edge unit |
| Edge cache and lifetimes (D6) | `kn_edge::pat::tests::cache_is_keyed_by_tenant_and_hash`, `::marker_evicts_every_tenant_entry`, `::cache_ttl_bound_is_below_the_bucket_age` | kn-edge unit |

## 7. Contracts touched

kn-protocol (kn-protocol#26, merged 2026-11-02, ahead of the code; kn-dev's `kn/` and kn-core vendor
it at a pinned commit; the Cedar schema and policy validate strictly with `cedar-policy` 4.14.0):

- `openapi/core/tokens.yaml` (new): `/api/me/tokens`, `/api/me/tokens/{id}`,
  `/api/admin/users/{userId}/tokens`, `/api/admin/users/{userId}/tokens/{id}`, the
  `personal-access-tokens` resource, the mint document, the errors.
- `schemas/core/personal-access-token.v1.schema.json` (new): the resource's attributes (with
  `token` only in the mint answer) and the mint request.
- `openapi/internal/pats.yaml` (new) and `schemas/internal/pat-lookup.v1.schema.json` (new): the
  lookup answer, and the last-used body as its `$defs/lastUsed`.
- `schemas/internal/revocation-marker.v1.schema.json`: `pat.<sha256>` is no longer "reserved";
  core's outbox relay writes it. `asyncapi/internal.v1.yaml`: core's relay publishes
  `$KV.KN_REVOCATIONS.pat.>`.
- `cedar/edge-route.cedarschema`: the `route` action's context `{amr}`.
- `packages/system-modules/kn-edge/route-policies.cedar`: `pat-no-credential-issuance`.
- `packages/system-modules/kn-edge/platform/setting-definitions.json`: the five `edge.pat.*`
  definitions.
- `packages/system-modules/kn-identity/routes.json`: tag `credential-issuance` on
  `identity.claim-links`.
- `schemas/ui/ui-route.v1.schema.json`: the `core.account.tokens` example and the widened
  `core.users.detail` example.
- `errors.yaml`: the code `TOO_MANY_TOKENS` (409); `CONFLICT`'s and `FORBIDDEN`'s descriptions name
  the token routes; the constraint descriptions of `minValue` and `maxValue` cover a date-time.
- `packages/protocol/src/index.ts`: the token resource and mint document types for the shell
  (regenerated).

kn-sdk-rust: `kn-revocation` (`pat_revoked_message`, `enqueue_pat_revoked`); `kn-routes` (the
schema with the context, and the policy validation test).

kn-core: the migration; the routes and `routes.json` rows; the setting definitions and the `pat`
namespace; the `ui-routes` rows; the vendored kn-edge and kn-identity packages.

NATS: core's NATS user may publish `$KV.KN_REVOCATIONS.pat.>` (production accounts and the
homelab manifests; the dev and test stacks run without NATS permissions).

## 8. Docs to update

- kn-core: `docs/schema.md` (`personal_access_token`); `CLAUDE.md` (`core-identity-data`: PATs,
  the internal PAT routes); `.claude/docs/pats.md` (new): the mint and revoke rules, the marker,
  the deactivation stage, the `security` lines.
- kn-edge: `CLAUDE.md` and `docs/operations.md`: the PAT path, its cache, metrics and settings,
  the `amr` context.
- kn-sdk-rust: `CLAUDE.md` / README: `kn-revocation`'s PAT writer; `kn-routes`' context.
- kn-shell: `CLAUDE.md`: `shell.api-tokens` and `core.users.api-tokens`.
- kn-dev: `specs/p1/10-edge.md` gets a pointer under Credentials → PATs ("amended by spec p2/01:
  steps 3 and 5"); this status line; `specs/p2/README.md` row 01's spec link.
- `inventory/features.yaml`: `core.identity-data.pats` and `edge.pat-auth`: `planned:` notes
  point here; the tests of §6; each row turns green when its Kelta Next cases pass.
- kn-dev `acceptance/` (was kn-acceptance; its `api/README.md` PAT row is retired): `acceptance/api/README.md`, `acceptance/edge/README.md`,
  `acceptance/ui/README.md` (case tables). No gate-list entry: later-phase cases are out of the
  Phase 1 gate by rule (Q2).

## 9. As built

Built 2026-11-02 by the implementer session.

**Where it lives.**

- kn-core:
  - `core-identity-data::pats`: generation, hashing, field rules, the store with its per-user row
    lock, the marker enqueued in the revoking transaction, the `pat-revoke` deactivation effect
    and the `security` lines.
  - `core-authz::pats`: the four public routes on spec p2/40's envelope (`enveloped`,
    `resource_object`).
  - `core-authz::internal`: the two internal routes.
  - Migration `0012_personal_access_tokens.sql`; `0010` is p2/04's and `0011` p2/12's.
  - Docs: `.claude/docs/pats.md` and `docs/schema.md`.
- kn-edge: `kn_edge_core::pat` (shape, hash, cache, refusals, last-used batch) and the PAT branch
  of `pipeline::authenticate`.
- kn-sdk-rust `v0.13.0`: the `pat.<sha256>` writer in `kn-revocation`, and the `amr` context in
  `kn-routes`. The context change breaks callers, hence a minor version.
- kn-shell:
  - `src/account/ApiTokens.tsx`, the page.
  - `src/chrome/UserMenu.tsx`, the menu entry.
  - `mfe/setup/src/core/userApiTokens.tsx`, the record action.

**Design calls.**

1. **Edge cache.** The edge reuses its `TtlCache` (single flight, negative TTL), keyed by
   `(tenant, sha256)`. It needs no new cache crate.
2. **Marker eviction.** The marker check runs first on every PAT request. A hit evicts that hash's
   entry in every tenant, and a `reloaded` config event clears the cache. No SDK observer hook
   was needed.
3. **Last-used reports.**
   - The restartable background task `pat last-used` polls the batch window every second. It
     reports at most `edge.pat.last-used-max` tokens per call and reports once more at shutdown.
   - Drops are counted in `kn_edge_pat_last_used_dropped_total`.
4. **Admin expiry choices.** The admin dialog offers every expiry choice, because the setup bundle
   reads no settings. Core enforces `pat.max-lifetime-days`.
5. **Menu queries.** The user menu reads `GET /api/me/tokens` only when self-service is off. It
   then shows the entry only while the caller still holds a token.
6. **Page key.** The page key is `shell.api-tokens`, not `core.api-tokens`. Spec p2/09a C6 allows
   a component key only as `kn.*`, `shell.*` or a setup-bundle key, and this page is the shell's
   own (kn-core#50, kn-shell#19, kn-protocol#42).
7. **B5 budget.**
   - The page and its messages (`API_TOKEN_MESSAGES`) sit in its lazy chunk, outside B5's
     end-user walk.
   - The menu entry and the route add 1,204 bytes, and main was 139 bytes under the budget.
   - Spec p2/09a D9 allows the raise: 721,065 plus 4%, or 750,000. The new figure is in kn-shell
     `scripts/check-bundles.mjs` and `acceptance/ui/support/setup-mfe.ts`.
8. **SERVICE users (R10).** `SERVICE` users exist only from Phase 4. The integration test drops
   `platform_user_user_type_check` in its own database to write one.

**Test names as built** (§6 names in brackets where they differ):

- kn-core integration, `kn-core authz_it::pats::*`:

  | As built | Rules | §6 name |
  |---|---|---|
  | `only_the_hash_is_stored` | R2, C9 | |
  | `revoke_and_document_refusals` | R8, C8 | `revoke_keeps_the_row` |
  | `concurrent_mints_respect_the_limit` | R5 | |
  | `service_user_cannot_hold_a_token` | R10 | |
  | `platform_admin_mints_for_a_grant_holder` | C12 | |
  | `deactivation_revokes_tokens_in_the_write` | C7 | |
  | `revoke_enqueues_the_marker_in_its_transaction` | C6 | |
  | `pat_lookup_reads_only_the_named_tenant` | C5 | |
  | `last_used_never_goes_back` | R14 | |
  | `mint_and_revoke_write_one_security_line` | R16 | |

- kn-core unit:
  - `core_identity_data::pats::tests::{token_alphabet_and_length, hash_is_sha256_of_the_token, field_rules}`
  - `core_authz::pats::tests::mint_document_checks`
- kn-edge unit, `kn_edge_core::pat::tests::*` (`kn_edge::pat::tests` in §6):
  - `shape_and_hash`
  - `cache_is_keyed_by_tenant_and_hash`
  - `marker_evicts_every_tenant_entry`
  - `cache_ttl_bound_is_below_the_bucket_age`
  - `last_used_batches_respect_the_max`
  - `failed_lookup_is_503_and_not_cached`
  - `a_pat_reaches_core_as_its_owner`
  - `refusals`
  - `a_credential_issuance_route_refuses_a_pat`
  - `an_inactive_owner_is_401`
  - `a_ws_route_refuses_a_pat`
- kn-sdk-rust:
  - `kn_revocation::writer::tests::pat_marker_ttl_and_body`
  - `kn_routes::tests::route_policies_validate_with_the_amr_context`
- kn-shell:
  - `src/account/apiTokens.test.tsx`
  - `mfe/setup/src/core/userApiTokens.test.tsx`
  - `src/chrome/UserMenu.test.tsx`: the API tokens entry.

**Acceptance run (2026-11-02).** The run used a local test stack (`compose.yaml` +
`compose/overlays/test.yaml`) under its own project name, with these environment values:
`KN_PHASE=2 KN_SLICES=p2/01`, a tenant A admin, the platform admin, a tenant B admin, and
`identity.direct-login.enabled` on.

The `kn` image was built from kn-dev `kn/` with `[patch]` paths, all on kn-sdk-rust `v0.14.0`:

- kn-core#50, with kn-core#48 and #49 merged locally;
- kn-edge `v0.3.0`;
- kn-identity `v0.5.0`.

The shell was kn-shell#17. The run patched its boot locally for spec p2/40's `/api/me`, since
merged as kn-shell#18.

| Suite | Result |
|---|---|
| `acceptance/api/tests/pats.spec.ts` | 17 of 17 passed |
| `acceptance/edge/tests/pat.spec.ts` | 9 of 9 passed |
| `acceptance/ui/tests/end-user/api-tokens.spec.ts` | 3 of 3 passed |
| `acceptance/ui/tests/admin/user-api-tokens.spec.ts` | failed before the dialog |

The admin UI case fails because the setup bundle's user page answered "Collection not found":
its collection read predates spec p2/40. The kn-shell unit test covers the dialog. Rerun the case
once the bundle reads spec p2/40's collection API.

The run's findings were fixed:

- **The admin UI case's fixture** sent `profileId` as an attribute. Since spec p2/40 it is a
  relationship; the fixture is fixed in this PR.
- **`filter[key]` on `setting-values`.** The `pat.*` setting cases read values with
  `filter[key]`, which core answered `400 INVALID_QUERY`. kelta-io/kn-core#48 accepts it.

`forSlice('p2/01')` stays on every case, as for p2/05: the cases run when `KN_SLICES` names p2/01
or at the Phase 2 gate.

**Left.**

- The admin UI case, as above.
- The `kn/` pins (kn-core `v0.25.0`, kn-edge `v0.3.0`), as a pin-only PR after kn-identity links
  kn-core `v0.25.0`.
