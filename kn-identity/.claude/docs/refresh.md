# Refresh tokens, the refresh grant and the refresh cookie

Spec: kn-dev `specs/p1/09b-identity-sessions.md` → Two lifetimes, Refresh grant, Tokens from a
refresh, Refresh tokens, Refresh cookie, Storage; R4–R7, R15, C1–C4, C19. Code:
`oidc/refresh.rs`, `oidc/token.rs` (client authentication, the `Origin` rule, code redemption),
`store/sql.rs` (`insert_grant`, `refresh_token`, `refresh_token_for_update`, `rotate`),
`clients.rs` (`refreshTokens`, `refreshTokenCookie`), `settings.rs` (`refresh_idle`,
`refresh_max_age`).

## Grants and refresh tokens

- A **grant** (`identity.grant`) is one code redemption or one direct login: user, client,
  scope, `auth_time`, `acr`, `session_sid`, `code_hash`, `expires_at`, `refresh_expires_at` (the
  family's end) and `revoked_at` / `revoke_reason`. Every token issued for it shares its fate:
  revoking the grant ends them all (the revoke procedure, `revocation.md`).
- Each **generation** is one `identity.grant_token` row: `generation` (0 at redemption), the
  access token's `jti` and expiry, the refresh token's SHA-256 and expiry, and `rotated_at` once
  it was spent.
- Only a client with `refreshTokens` gets refresh tokens (seeded: `kelta-platform`, through the
  cookie, and `kelta-cli`, in the token answer's body: kn-dev spec p5/19 C11 replaced R6's "the
  CLI has none"; its access token stays 900 s, its family follows the tenant's
  `identity.refresh.idle-timeout-seconds` and `max-age-seconds`, and it has no refresh cookie and
  no post-logout redirect). The validator caps such a client's `accessTokenTtlSeconds` at 3600.
  An install whose stored `identity.clients` overrides the seed keeps its CLI entry until an
  operator sets `refreshTokens` on it.
- A refresh token is 32 bytes from the OS CSPRNG, base64url (43 characters)
  (`refresh::new_token`). Only its SHA-256 is stored (`refresh::hash_of`); the value and the hash
  are `Secret<…>` without `Serialize` (C2). Each token works exactly once (Q5).
- `grant.expires_at` is the later of the newest access token's expiry and the newest refresh
  token's own expiry (`insert_grant`; `rotate` raises it with `greatest`), so no token of the
  grant outlives it (finding 20). A grant without refresh tokens ends with its access token.

## Lifetimes (C3, R6)

`refresh::lifetimes(values, now, family_end)`:

- **Family:** first issue + `identity.refresh.max-age-seconds` (default 7 776 000 s, 90 days),
  stored in `grant.refresh_expires_at` when the family starts. Rotations keep it.
- **Token:** the earlier of now + `identity.refresh.idle-timeout-seconds` (default 2 592 000 s,
  30 days) and the family's end. Each rotation starts a new idle window.
- Both values are read when a token is issued, **shortened only**: the smaller of the tenant's
  effective value and the value it would get without its tenant value (`Values::shortened`,
  finding 19). A changed value applies to tokens issued after it; stored tokens keep their
  expiry.
- The refresh grant checks the stored expiries (`refresh::expired`): the token's own and the
  family's, on the service clock (`state.clock`) at step 6, and again on the database clock
  under the user lock at step 9 (review finding 3).

## The refresh grant (`grant_type=refresh_token`)

The steps run in this order; the code numbers them.

1. **Client authentication** (`token::authenticated_client`): a missing or unknown client is
   `401` `invalid_client`; a repeated parameter is `400` `invalid_request`. For a cookie client
   the `Origin` rule (below) follows; a refused `Origin` is `400` `invalid_request`.
2. The client has `refreshTokens`, or `400` `unauthorized_client`.
3. **The token:** the cookie for a cookie client (a `refresh_token` parameter is
   `invalid_request`), the `refresh_token` parameter for any other client. Missing is
   `invalid_request`.
4. **Lookup** by hash (`sql::refresh_token`) in a short `TenantTx`, without a lock. Unknown is
   dead.
5. **Another client's token** is dead and revokes nothing (`refresh.client_mismatch`,
   finding 9).
6. **Revoked grant:** dead (`refresh.revoked_grant_presented`). **Spent token** (`rotated_at`
   set): reuse. The grant's session ends and every grant bound to it is revoked (`refresh-reuse`)
   in a transaction of its own under the user lock, with `token.reuse-detected` on the audit queue
   (spec p2/11 C19; `audit.md`), WARN `refresh.reuse_detected`, then dead (C1). A revoke that finds
   nothing live writes no event; a closed `containment` lane or a failed purge answers `503` and
   keeps the grant, so the spent token retries. **Expired** token or family: dead.
7. **Scope:** an optional `scope` must be a non-empty subset of the grant's, or `400`
   `invalid_scope` (R15). The new tokens carry the asked scope; the grant keeps its own.
8. **The user check** against core, with no database lock held (C4):
   - the principal: `404`, not `ACTIVE`, or `statusChangedAt` after the grant's `created_at`
     revokes the grant (`user-inactive`);
   - the tenant's `statusChangedAt` after `created_at` revokes it (`tenant-inactive`);
   - the lookup by the principal's current email must answer the same user. An email change
     keeps the grant; another user (or none) revokes it (`user-inactive`).

   The claims come from this lookup: always current data. Any revoke here answers dead. A core
   failure or timeout (`identity.core-call.timeout-ms`) answers `503` and spends nothing (R4).
9. **Rotation**, in one `TenantTx`: take the user lock, then `refresh_token_for_update`
   (`FOR UPDATE OF t, g`) and check again. A grant revoked meanwhile is dead. A token spent
   meanwhile means a concurrent rotation won: revoke the grant as reuse in this transaction.
   (review finding 3) The token's own expiry and the family's end are checked again on the
   transaction's clock: steps 6–8 ran on the service clock and waited on core, so a token that
   expired meanwhile is dead here, nothing revoked. Otherwise issue the tokens with `iat` on the
   transaction's clock, `rotate` (mark the token spent, insert generation + 1, raise
   `expires_at`) and commit.
10. **The answer:** `access_token`, `token_type`, `expires_in`, `scope`, `id_token` only when the
    scope holds `openid` (R7), and the new refresh token (in the body, or the cookie with
    `refresh_expires_in`).

**Dead** is `400` `invalid_grant` with one body for unknown, foreign, revoked, spent and expired
tokens: `refresh::DEAD_TOKEN`, "The refresh token is not valid." The answer does not tell a live
family from a dead one (finding 11). **Every transient failure** (database, settings, core)
answers `503` `temporarily_unavailable` with `Retry-After: 1`, never `invalid_grant`, so the
client keeps its token (R4).

**Tokens from a refresh** have new `jti`s. The access token has 09a's claims from current data.
The ID token keeps the grant's `sid`, `auth_time` and `acr`, and has no `nonce` (R7).

**Metric** `identity_refresh_total{outcome}`: `rotated`, `invalid_grant`, `reuse`,
`invalid_client`, `invalid_request`, `invalid_scope`, `unauthorized_client`, `unavailable`.
`token::grant` counts the refusals before step 2 (`TokenError::outcome`); `refresh::grant`
counts the rest.

## Assignments and the switch (kn-dev spec p9/02 R19 to R23)

Every refresh re-reads the grant's assignment under the user lock (step 9a, after the expiry
check): not live, or bound at or before its cutoff, revokes the grant (`assignment-removed`,
`assignment-suspended` or `node-suspended`) and answers `invalid_grant`. The new access token's
profile is the assignment's, read there.

The switch is the refresh grant with `org_assignment=<id>`. Only a `firstParty` client may send
it (else `400 invalid_request`, before anything is read). Under the lock, the target must be a
live assignment of the grant's user (else `400 invalid_target`, one description for every
case), and the grant's sign-in method (`grant.sign_in_method`, null for the password row) must
allow its profile with an MFA rule the grant's `amr` meets (else
`400 insufficient_user_authentication`). A refused switch spends and revokes nothing (the
transaction rolls back). Then, in the refresh's transaction: `sql::rebind` (the grant's
assignment, node and `bound_at = now()`), `Revocations::revoke_tokens` (every live access token of
the grant, `grant_token.revoked_at` and `revoke_reason` `assignment-switch`, a `j.` marker each,
and every delegated grant sourced from one of them), the rotation, `session.assignment-switched`
(the grant, `clientId`, `fromAssignment`, `toAssignment`), one commit; then the use is recorded.

## Concurrency

- Two rotations of one token both pass steps 4–8. The user lock orders their step 9: the second
  sees `rotated_at` under `FOR UPDATE` and revokes the grant as reuse (C1).
- A revoke that commits before a rotation's step 9 leaves the rotation dead at the re-check. A
  revoke that waits for the rotation's lock sees the new generation and marks its access token
  (finding 9).
- `locking.md` lists every path that takes the user lock.

## The refresh cookie (C19)

- **Who:** a public client with `refreshTokens` and `refreshTokenCookie`; the validator refuses
  the flag otherwise (`clients::tests::cookie_flag_needs_refresh_tokens_and_a_public_client`).
  Seeded: `kelta-platform`.
- **Shape** (`RefreshCookie::new(issuer base, issuer path)`): `__Secure-kn_rt` with `Secure` on
  an `https` issuer base, `kn_rt` without `Secure` on an `http` loopback base (09a C30). The
  scheme comes from `IssuerBase` only, never from a forwarded header. `Path=<issuer
  path>/oauth2/`, so it reaches only the token and revocation endpoints. **Custom host** (kn-dev
  spec p9/10 R28): when the edge forwarded the call from a custom host (`X-Forwarded-Host`
  naming an `ACTIVE` custom host of the issuer's tenant: `TenantCtx.custom_host`, set in
  `web::resolve`), `RefreshCookie::of` sets and clears it at `Path=/oauth2/` on that host, the
  path the browser called; never a `Domain`. Any other forwarded host keeps the issuer path. `HttpOnly`,
  `SameSite=Strict`, `Max-Age` = seconds to the token's expiry.
- **Set** at code redemption and at each rotation. The body then has `refresh_expires_in` and no
  `refresh_token`.
- **Read** only when the browser sent the name exactly once.
- **`Origin` rule:** a cookie client's request at `I/oauth2/token` or `I/oauth2/revoke` must carry
  an `Origin` that is `I`'s own, listed in `identity.cors.allowed-origins`, or `https://<host>` of
  an `ACTIVE` custom host of the issuer's tenant (kn-dev spec p9/10 R28; never another
  tenant's) (`refresh::origin_allowed`). Otherwise the answer is `400` `invalid_request`, and nothing is
  read, redeemed or spent. CORS on both endpoints allows credentials for a listed origin only.
- **Cleared** (`Max-Age=0`):
  - on every `invalid_grant` of the refresh grant for a cookie client (dead, foreign, reuse,
    expired, failed user check);
  - by the revocation endpoint when it read the cookie and answers `200`;
  - by end-session when the session cookie is anonymous or the hint's user's (`sessions.md`).

  Never on a `503` (the client retries with the same token), nor on `invalid_request`,
  `invalid_client`, `unauthorized_client` or `invalid_scope`.
- No log line holds the cookie, the token or its hash (`secrets.md`).

## Tests

| Spec name | Here |
|---|---|
| R4 `identity_refresh::tests::core_timeout_is_503_and_spends_nothing` | `it::refresh::core_timeout_is_503_and_spends_nothing` (StubCore answers `CoreError::Unavailable`, as a timeout does; the timeout itself: `core_client::tests::every_call_has_a_timeout`) |
| R4 `::no_transient_failure_answers_invalid_grant` | `oidc::refresh::tests::no_transient_failure_answers_invalid_grant` (an unreachable database) |
| R5 `identity_refresh::tests::unknown_client_is_401`, `::repeated_client_id_is_invalid_request` | `oidc::refresh::tests::*`; also `::client_without_refresh_tokens_is_unauthorized_client` |
| R5 `::other_clients_token_is_invalid_grant_and_revokes_nothing`, `::dead_foreign_and_unknown_tokens_share_one_body` | `it::refresh::*` |
| R6 `identity_refresh::tests::rotation_starts_a_new_idle_window`, `::idle_expired_token_is_invalid_grant` | `oidc::refresh::tests::rotation_starts_a_new_idle_window` (lifetimes) and `it::refresh::*` (test clock) |
| (review finding 3) step 9 re-checks the expiry on the database clock | `it::refresh::expiry_is_rechecked_on_the_database_clock_under_the_lock` |
| R7 (unit: `sid`, `auth_time`, no `nonce`; `id_token` only with `openid`) | `it::refresh::refreshed_id_token_keeps_sid_and_auth_time_and_has_no_nonce`, `oidc::refresh::tests::token_answer_shapes` |
| R12 `identity_refresh::tests::grant_older_than_status_change_is_revoked` | `it::refresh::grant_older_than_status_change_is_revoked` |
| R15 | `it::refresh::refresh_may_narrow_the_scope_never_widen_it` |
| C1 `identity_refresh::it::*` | `it::refresh::concurrent_rotation_one_wins_the_other_is_reuse` (an outside connection holds the user lock until both rotations wait on it), `::reuse_marks_every_live_access_token`, `::revoke_during_rotation_marks_the_new_token` |
| C2 `identity_refresh::it::only_the_hash_is_stored` | `it::refresh::only_the_hash_is_stored` |
| C2 `identity_store::tests::refresh_hash_has_no_serialize`, `::code_hash_has_no_serialize` | `store::tests::*` (a compile-time check with the technique of `static_assertions::assert_not_impl_any!`, no new dependency; `Debug` leaks nothing) |
| C3 `identity_refresh::tests::absolute_limit_bounds_every_rotation`, `::tenant_value_applies_to_new_tokens_only` | `oidc::refresh::tests::absolute_limit_bounds_every_rotation`, `::limits_are_read_at_issue`; `it::refresh::family_end_bounds_every_stored_token`, `::tenant_value_applies_to_new_tokens_only` |
| C3 `identity_settings::tests::*` (finding 19) | `settings::tests::*` |
| C4 `identity_refresh::tests::claims_come_from_current_data`, `::email_change_keeps_the_grant`, `::lookup_of_another_user_revokes` | `it::refresh::*` |
| C11 `identity_oidc::it::code_reuse_revokes_refreshed_tokens_too` | `it::refresh::code_reuse_revokes_refreshed_tokens_too` |
| C19 `identity_cookie::tests::name_and_attributes`, `::cleared_on_every_invalid_grant` | `oidc::refresh::tests::name_and_attributes`, `::cookie_is_read_only_when_sent_once`; `it::refresh::cleared_on_every_invalid_grant` |
| C19 (Kelta Next suite rows, here too) | `it::refresh::code_redemption_sets_the_cookie_and_leaves_the_token_out_of_the_body`, `::refresh_reads_the_cookie_and_rotates_it`, `::refresh_token_in_the_body_is_refused`, `::unlisted_origin_is_refused_and_spends_nothing`, `::reuse_clears_the_cookie` |
| C19 `identity_settings::tests::cookie_flag_needs_refresh_tokens_and_a_public_client` | `clients::tests::cookie_flag_needs_refresh_tokens_and_a_public_client` |
| C19 `identity_secrets::tests::refresh_cookie_is_not_logged` | `it::secrets::refresh_cookie_is_not_logged` |
| `identity_refresh_total` outcome labels | `oidc::token::tests::refusal_outcomes_are_the_error_names` |

## Bound families (kn-dev spec p8/03)

A grant with `dpop_jkt` is a bound family (the native client, a device grant). At step 6 its
refresh needs a DPoP proof by that key: none or another key revokes the family
(`dpop-mismatch`). A spent token of a bound family presented again by its own key within
`identity.refresh.retry-window-seconds`, while its successor was never presented, is a retry,
not reuse: it rotates from the presented generation and marks the unused successor
`superseded_at`, all under the user lock; a superseded token presented later is reuse. Each
rotation moves `grant.last_used_at`. Native grants have no `session_sid` and ignore the cookie
and its `Origin` rule. Details: `.claude/docs/native.md`.
