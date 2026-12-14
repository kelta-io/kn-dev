# Service tokens

Spec: kn-dev `specs/p4/02-service-principals.md` C19 to C21, C24 to C27. Code:
`service_token.rs` (the grant, the mint, the cleanup), `core_keys.rs` (core's grant keys),
`oidc/claims.rs` (`issue_service`), `store/sql.rs` (the service-grant statements),
`audit/coalesce.rs` (`observe_service_token`), `migrations/0005_service_tokens.sql`.

A module install acts as a service principal: a `users` row of type `SERVICE` that core owns.
When core calls a module, or a module calls the API, core needs that principal's access token.
Core never mints one: it asks kn-identity over the internal listener, so there is one issuer, one
verification path at the edge and one revocation model.

## The grant

`POST /internal/oauth2/token` on the internal listener only (`internal::table()`; the public
router has no such route, and the edge never forwards `/internal/**`). RFC 7523 §2.1:

```
POST /internal/oauth2/token
Authorization: Bearer <KN_INTERNAL_TOKEN>
Content-Type: application/x-www-form-urlencoded

grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer&assertion=<grant request>
```

The grant request is a JWT that core signs with its `principal-grant` ring's `current` key:
header `alg` `ES256`, `kid`, `typ` `kn-principal-grant+jwt`; claims `iss` `kn-core`, `sub` (the
principal), `aud` (`{issuer base}/{slug}`), `tenant_id`, `iat`, `exp` (`iat + 30`), `jti`. kn-jose
(kn-sdk-rust `crates/kn-jose`, `grant`) owns its format and the header and signature checks;
kn-identity never parses JOSE itself.

The checks run in order. An error answer carries the code alone (RFC 6749 §5.2, no
`error_description`), with `Cache-Control: no-store`:

| Step | Check | Refusal |
|---|---|---|
| 1 | `KN_INTERNAL_TOKEN`, constant time, before the body is read | `401` `invalid_client`, `WWW-Authenticate: Bearer` |
| 2 | the form: `application/x-www-form-urlencoded` (parameters allowed), UTF-8, at most 9 KiB, exactly `grant_type` (the JWT bearer URN) and a non-empty `assertion`, once each. Any other parameter, `scope` and `client_id` included, any other grant type | `400` `invalid_request` |
| 3 | `typ`, then `alg` (`ES256` only), `crit` refused, a `kid`: before any key lookup | `400` `invalid_grant` |
| 4 | the `kid` is one of core's `principal-grant` keys (below) | `invalid_grant`; `503` while the last refresh failed |
| 5 | the signature; then the claims are exactly the contract's | `invalid_grant` |
| 6 | `iss` is `kn-core`; `aud` is exactly a tenant's issuer (`IssuerBase::tenant_issuer`) | `invalid_grant` |
| 7 | `exp` after now, `iat` at most 5 s ahead, `exp − iat` at most 60 (kn-jose `check_time`, on the service clock) | `invalid_grant` |
| 8 | that tenant is `ACTIVE` and `tenant_id` names it | `invalid_grant` |
| 9 | core's `/internal/principals/{tenantId}/{sub}` answers a `SERVICE` user, `ACTIVE`, `retiredAt` absent | `invalid_grant`; `503` when core fails |
| 10 | the mint (below); a replayed `jti` | `invalid_grant`; `503` on a storage or audit failure |

Every refusal writes one `security` line `service_token.refused` with `reason` (`internal_token`,
`content_type`, `parameter`, `typ`, `alg`, `crit`, `unknown_kid`, `keys_unavailable`,
`signature`, `malformed`, `iss`, `aud`, `time`, `tenant_inactive`, `tenant_id`,
`principal_inactive`, `principal_unknown`, `core_unavailable`, `replayed`, `storage`, …),
`outcome` (the code) and, once the signature verified, `tenant_id` and `user_id`. It never holds
the assertion or a token (rule 5: the assertion leaves the form as a `Secret<String>`, the token
is a `Secret<String>` until the answer).

## Core's keys

`core_keys::CoreKeys` is kn-jose's `JwksCache` over `CoreKeySource`, which reads core's
`GET /internal/modules/principal-grant-jwks` (that ring's `next`, `current` and `previous`)
through `CoreApi::principal_grant_jwks`: `KN_INTERNAL_TOKEN`, the deadline
`identity.core-call.timeout-ms`, no redirect, and a 64 KiB cap read chunk by chunk
(`HttpCore::send_capped`).

- **Rule 3:** `wiring::dispatcher` registers a handler on `module-signing-keys` (core's platform
  config collection for the rings). Each `ConfigChanged`, and each `reloaded` delivery (the
  backstop, a reconnect), refetches at once. A good answer replaces the whole set, so a `kid`
  core discarded is gone. A failed refetch keeps the set. For a `module-signing-keys` event it
  returns the error, so the consumer retries the event as a `reloaded` delivery. A failed
  `reloaded` refetch is only logged: the backstop and the unknown-`kid` refresh cover it.
  Returning it would fail every `reloaded` delivery while core cannot answer, for example a core
  without the route. The consumer would then retry without end, rebuilding every registry and
  waking the tenant sweep each time.
- **Backstop:** a set older than `identity.core-keys.refresh-interval-seconds` is refreshed
  before a lookup uses it.
- **Unknown `kid`:** one refresh, single-flight, at most once per
  `identity.core-keys.min-refresh-interval-seconds`. While the last refresh failed, an unknown
  `kid` is `503` `temporarily_unavailable`; a known one still verifies.
- **Metrics:** `kn_identity_core_keys_refresh_failed_total` (a failed or unparsable read),
  `kn_identity_core_keys_age_seconds` (since the last good read).

## The mint

One `TenantTx` under the user lock (`locking.md`), which the `user-inactive` revoke takes too:

1. `sql::lock_user`, then core's principal again: a revoke that ran first set it `INACTIVE`.
2. `sql::fresh_now` (`clock_timestamp()` after the lock): the token's `iat` and the rows'
   `created_at`. It is the database clock, the one `statusChangedAt` is stamped with, read after
   the principal, so it is never before the principal's last status change and the edge's
   `iat < statusChangedAt` rule never refuses a token minted after a resume. An earlier value
   answers `503`.
3. The principal's live `kn-module-host` grant (`sql::live_service_grant`, `FOR UPDATE`). None,
   or one made before the principal's `statusChangedAt` (a suspend the revoke has not reached
   yet), makes a new grant (`sql::insert_service_grant`: `session_sid` and `code_hash` null,
   `scope` `{}`, `auth_time` the first mint); an old one is revoked first through the revoke
   procedure (`user-inactive`, with its tokens' markers).
4. `sql::insert_service_token`: the next generation of the grant, `access_jti`,
   `access_expires_at`, and `assertion_jti` (the grant request's `jti`), whose unique partial
   index `grant_token_assertion_jti` refuses a replay in any tenant. The grant's `expires_at`
   is raised to the token's `exp`, so the revoke procedure's `LIVE_ACCESS` query and the sweeps
   find every live token.
5. `service-token.issued` (below), then one commit for the markers and the audit queue
   (`Revocations::commit_audited`).

A revoke and a mint therefore never interleave: a mint that waited for a revoke reads
`INACTIVE` and mints nothing, and a revoke that waited for a mint finds its `grant_token` row
and writes its `j.<jti>` marker (`service_token::tests::a_mint_racing_a_suspend_never_outlives_it`).

## The token

`claims::issue_service`: the ordinary `at+jwt` (RS256, `JWK_SET`) with `iss` `I`, `sub`, `aud`
`["I/api"]`, `client_id` `kn-module-host`, `scope` `[]`, `tenant_id`, `profile_id`,
`profile_name`, `user_type` `SERVICE`, `auth_method` `service`, `iat`, `nbf`, `exp`, `jti`. No
`email`, no `preferred_username` (`Subject.email` is `None`), no ID token, no refresh token. Its
lifetime is `identity.service-tokens.ttl-seconds`, capped at the edge's 86400 s. The answer is
RFC 6749 §5.1: `{"access_token", "token_type": "Bearer", "expires_in"}`, `Cache-Control:
no-store`. Userinfo refuses the token (it has no email); the edge and core accept it.

`kn-module-host` is a reserved client id: the `identity.clients` validator refuses it
(`clients::RESERVED_CLIENT_IDS`), so no configured client can share the grants.

## Ending tokens

Suspend and retire set the principal `INACTIVE` in core, which emits `kn.inval.principal.<id>`.
The user rule (`sweeps.md` in `sessions.md`) revokes every grant of the user (`user-inactive`)
and writes a marker per live token. The edge also refuses a token older than `statusChangedAt`.
A resume revives no token: the next mint makes a new grant. A tenant that leaves `ACTIVE` ends its
principals' tokens through the tenant sweep.

## Audit

`service-token.issued` (category `module`, lane `ordinary`), coalesced per principal over
`identity.service-tokens.audit-window-seconds` (`audit/coalesce.rs` `observe_service_token`):
the first token of a window writes the first event (`jti`, `expiresAt`, `coalescing.phase`
`first`); each further token increments the window and keeps its `jti` and expiry in the row's
`details`; the `audit window closer` writes the closed event with the last token and `repeats`.
Actor `system`, user and target (`user`) the principal. A closed lane rolls the mint back
(`503`). These windows never count toward the failure windows' cap
(`audit.coalesce.max-windows`). Refusals are not audited: the catalog has no entry for them; the
`security` line and the metric record them.

## Cleanup

The background task `service token cleanup` (restartable; `wiring::service_token_cleanup`,
`service_token::run_cleanup`) runs at start and then hourly. Each tenant in its own `TenantTx`
(`sql::delete_expired_service_tokens`): the `grant_token` rows of `kn-module-host` grants
expired more than `identity.service-tokens.retention-hours` ago, then the revoked
`kn-module-host` grants left without a token. It takes no user lock: it touches no live token
and no live grant. A failing tenant is logged and retried on the next pass.

## Settings and metrics

Platform scope, each a guard setting (`guard: true`, spec p2/31 R49):

| Key | Bounds | Default |
|---|---|---|
| `identity.service-tokens.ttl-seconds` | 300–3600 | 900 |
| `identity.service-tokens.audit-window-seconds` | 60–86400 | 3600 |
| `identity.service-tokens.retention-hours` | 1–720 | 24 |
| `identity.core-keys.refresh-interval-seconds` | 30–3600 | 300 |
| `identity.core-keys.min-refresh-interval-seconds` | 1–3600 | 10 |

`kn_identity_service_tokens_total{outcome}`: `issued`, `invalid_client`, `invalid_request`,
`invalid_grant`, `temporarily_unavailable`.

## Tests

`service_token::tests::*` (the grant through the internal router: refusals on a lazy pool, the
mint on a migrated database), `core_keys::tests::*`, `clients::tests::kn_module_host_is_reserved`,
`oidc::token::tests::{jwt_bearer_is_unsupported_on_the_public_endpoint,
discovery_does_not_advertise_jwt_bearer}`, `settings::tests::service_token_settings_are_guards`,
`internal::tests::route_table_is_the_key_set_and_the_service_token_grant`,
`core_client::tests::principal_client_reads_a_service_row`.

kn-core v0.51.0's `platform_user` has no `SERVICE` type yet, so the database tests store an
`INTERNAL` row and the stub core answers it as `SERVICE`.

## Delegated tokens

Spec: kn-dev `specs/p5/01-delegated-tokens.md` C7 to C9, C12, C16, C18, C19. Code: `delegation.rs`
(the grant's checks (6) to (12) and the mint), `service_token.rs` (the shared endpoint: (1) to (5)
and the dispatch on `typ` through kn-jose's `grant::verify_any`), `oidc/claims.rs`
(`issue_delegated`), `store/sql.rs` (`live_source_token`, `live_delegated_grant`,
`insert_delegated_grant`), `store/revoke.rs` (the cascade), `audit/coalesce.rs`
(`observe_delegated_token`), `migrations/0006_delegated_tokens.sql`.

On an acting module route (`actsFor: caller`) core asks for a token with which the install's
principal acts for the signed-in caller. The request is a `kn-delegation-grant+jwt` on the same
`POST /internal/oauth2/token`, signed by the same `principal-grant` key; its claims are kn-jose's
`DelegationClaims` (`sub` the caller, `act.sub` the principal, `tenant_module_id`, `source`,
`min_lifetime`). Any other `typ` than the two grants is `invalid_grant`, and a nested `act` is
malformed.

Checks after (5), each `invalid_grant` unless stated: `iss` `kn-core` and `aud` a tenant's
issuer; the time window; the tenant `ACTIVE` and named by `tenant_id`; `act.sub` core's `ACTIVE`,
unretired `SERVICE` principal whose `tenantModuleId` is `tenant_module_id`; `sub` an `ACTIVE`
`INTERNAL` or `PORTAL` user other than `act.sub`; `min_lifetime` 1 to 900. Then the mint, in one
`TenantTx` under both users' locks (the lower id first): both users read again, the database clock
not before either `statusChangedAt` (else `503`), and the source:

- `access-token`: a live `grant_token` (not revoked, unexpired, `exp` equal to the request's) of a
  grant of `sub`, whose client is `firstParty` (`identity.clients[].firstParty`, seeded `true` for
  `kelta-platform` and `kelta-cli`) and unnarrowed (`Client::is_unnarrowed`: `apiAccess`, and the
  grant's scope only `openid`, `profile`, `email`), and never a `kn-module-host` token (a service
  or another delegated token). Checked under the caller's lock, so it serializes with a revoke of
  the source.
- `pat`: core's to check; its `exp` is taken.

A source with less than `min_lifetime` seconds left is refused. The token lives the earlier of
`identity.delegated-tokens.ttl-seconds` and the source's `exp`.

The token: `at+jwt`, `iss` the tenant's issuer, `sub` the caller, `aud` `["{issuer}/api"]`,
`client_id` `kn-module-host`, `scope` `[]`, the caller's `profile_id`, `profile_name`,
`user_type`, `auth_method` `delegated`, `act {sub}`, `source` `{type: "access-token", jti}` or
`{type: "pat", id}`; no email, no ID token, no refresh token.

Storage: an `identity.grant` of `kn-module-host` with `actor_user_id` (the principal),
`source_type` and `source_ref` (the source `jti` or PAT id, canonical UUID); the CHECK
`grant_delegation_complete` sets all three or none. One live grant per `(user, actor, source)`
(`grant_delegated_live`); one made before either user's last status change is revoked
(`user-inactive`) and replaced. Each mint adds one `grant_token` with the request's
`assertion_jti`, which refuses a replay.

Ending (C16, `store/revoke.rs`): `user-inactive` or `tenant-inactive` of a user with selector
`User` or `UserCreatedBefore` also revokes the delegated grants where the user is the actor; as
`user_id` they are the user's own grants. Revoking any grant also revokes the delegated grants
whose `access-token` source is one of its tokens. Every revoked grant gets its markers through
kn-identity's outbox in the same transaction. The sweeps' holder listing (`sql::grant_holders`)
names actors too.

A delegated token is a bearer nowhere in kn-identity: `routes::CREDENTIALS` classifies every
public route, and `routes::tests::no_bearer_route_admits_delegated` proves the bearer routes take
`auth_method` `internal` only (`oidc/userinfo.rs` `verify_bearer`) and that only userinfo and
revocation verify an access token.

Audit: `delegated-token.issued` (category `module`), coalesced per caller, principal and
`source.type` over `identity.delegated-tokens.audit-window-seconds`; actor `user` the caller with
`via {type: module, userId: <principal>}`, target `{type: grant}`, details `tenantModule`,
`source.type`, `jti`, `exp` (never the source's `jti`). Refusals write the `security` line
`delegated_token.refused` and count `kn_identity_delegated_tokens_total{outcome}`; a request
refused before its `typ` is read counts as a service-token refusal.

Cleanup: `service token cleanup` deletes delegated `grant_token` rows expired more than
`identity.delegated-tokens.retention-hours` ago and revoked delegated grants left without one
(`ServiceTokenCleanup::delegated_tokens`, `delegated_grants`).

| Key | Bounds | Default |
|---|---|---|
| `identity.delegated-tokens.ttl-seconds` | 120–900 | 300 |
| `identity.delegated-tokens.audit-window-seconds` | 60–86400 | 3600 |
| `identity.delegated-tokens.retention-hours` | 1–720 | 24 |

Tests: `delegation::tests::*` (refusals on a lazy pool; the source, the mint, cleanup and audit on
a migrated database), `delegation::tests::revoke::*` (C16),
`routes::tests::no_bearer_route_admits_delegated`,
`settings::tests::delegated_token_settings_are_guards`.

## The acting principal token

Spec: kn-dev `specs/p5/01-delegated-tokens.md` C24, C28 and §9 R6. Code: `service_token.rs`
(`check_acting`, `max_exp_admitted`, `acting_caller`, `mint`), `audit/coalesce.rs`
(`observe_acting_principal_token`), `audit/events.rs` (`acting_principal_token_issued`).

On a `principal` module route, core asks for a principal token with an ordinary principal grant
request that carries `acting` (`caller`, `tenant_module_id`, `route`, `max_exp`; kn-jose
`grant::Acting`). After checks (1)–(10), kn-identity refuses (`invalid_grant`, the `security` line
`service_token.refused` with the reason):

- `acting-wrong-install`: `sub` is not the principal of `acting.tenant_module_id`;
- `acting-caller-inactive`: the caller is not an `ACTIVE` `INTERNAL` or `PORTAL` user of the
  tenant, is a `SERVICE` user, or is `sub`;
- `acting-max-exp`: `max_exp` is not after `iat`, or is later than `iat` plus
  `identity.delegated-tokens.ttl-seconds` plus 5 s;
- `acting-route`: the route key is empty or longer than 64 characters.

The mint takes both users' locks (the lower id first), reads both again under them, and answers
`503` when `iat` is before either user's `statusChangedAt`. The token is an ordinary principal
token whose `exp` is the earlier of the service-token TTL and `max_exp`; nothing in it names the
caller or the route. Its `grant_token` row belongs to the principal's live grant, so a revoke of
the principal ends it. The mint writes `acting-principal-token.issued` (never
`service-token.issued`), coalesced per caller, principal and route over
`identity.delegated-tokens.audit-window-seconds`.

Tests: `service_token::tests::acting::*`.

