# Revocation: the revoke procedure, the revocation endpoint and markers

Spec: kn-dev `specs/p1/09b-identity-sessions.md` → The revoke procedure, Revocation reaches the
edge, Revocation endpoint; C9–C11, C18. Code: `store/revoke.rs` (`Revocations`, `Selector`,
`Reason`), `oidc/revocation.rs`, `oidc/refresh.rs::revoke_in_own_tx`. The relay that publishes
the markers: `outbox.md`. The lock every caller holds: `locking.md`.

## The revoke procedure (`Revocations`)

The one way any path ends a grant. `Revocations::revoke(outbox, &mut tx, &lock, selector,
reason)` runs in the caller's `TenantTx`:

1. Checks that `lock` is this transaction's (`UserLock::check`); another transaction's lock is
   an error.
2. `UPDATE identity.grant SET revoked_at = now(), revoke_reason = $reason WHERE tenant_id = $1
   AND user_id = <the lock's user> AND <selector> AND revoked_at IS NULL RETURNING id,
   client_id`. Selectors: `Grant(id)`, `Code(code hash)`, `Session(sid)`, `User`,
   `UserExcept(grant)`, `UserCreatedBefore(statusChangedAt)`. Every one names the lock's user
   only. A grant already revoked is not touched again and gets no new markers.
3. Reads the revoked grants' access tokens that may still pass a check:
   `access_expires_at > now() - 120 s`, on the transaction's clock.
4. Enqueues one marker per token on kn-identity's outbox:
   `kn_revocation::enqueue_access_revoked(outbox, tx, jti, exp_ms, now_ms)`.
   - Subject: `$KV.KN_REVOCATIONS.j.<jti>`.
   - Body: `{"revokedAtMs": <now>, "expiresAtMs": <exp + 120 000>}`.
   - Header: `Nats-TTL: <max(1, ceil(exp + 120 s − now))>s`.
   - Partition key: `(KN_REVOCATIONS, j.<jti>)`.

One `Revocations` may collect several calls in one transaction (end-session revokes several
`sid`s). `Revocations::commit(outbox, tx)` commits through `Outbox::commit`, which wakes this
process's relay. Then it writes one `security` line `grant.revoked` per grant (tenant, user,
client, grant id, reason, markers written) and counts `identity_grants_revoked_total{reason}`
and `identity_revocation_markers_total`. A rolled-back transaction leaves no marker and revokes
nothing (spec 05 C1).

| Reason | Path |
|---|---|
| `sign-out` | end-session (`logout::end`), by `Session(sid)` |
| `refresh-reuse` | the refresh grant, steps 6 and 9 (`refresh.md`) |
| `code-reuse` | a second redemption of a code, or a lost redemption race (`token::revoke_reused`), by `Code` |
| `client-revoke` | `POST I/oauth2/revoke`, by `Grant` |
| `password-change` | the self-service change (`UserExcept(caller grant)`) and the forced change (`User`) (`passwords.md`) |
| `user-inactive` | the refresh grant's user check (`Grant`); the user rule (`User`, `UserCreatedBefore`); the service-token mint's stale `kn-module-host` grant (`Grant`, `service-tokens.md`) |
| `tenant-inactive` | the refresh grant's tenant check (`Grant`); the tenant rule (`User`, `UserCreatedBefore`) |
| `user-anonymized` | the user rule for a user core anonymized (`User`; kn-dev spec p9/12 R50: the same transaction erases the user's credentials, `sessions.md` → An anonymized user). Like `user-inactive` and `tenant-inactive`, it also revokes the delegated grants in which the user is the acting principal |

`refresh::revoke_in_own_tx(state, ctx, user, selector, reason)` runs the procedure in a
`TenantTx` of its own under `user`'s lock. The refresh grant, code reuse and the revocation
endpoint use it.

### Assignment selectors and reasons (kn-dev spec p9/02)

`Selector::Assignment { id, cutoff }` revokes a user's live grants bound to `id` (all of them
without a cutoff, else those bound at or before it, whole seconds); `Selector::Nodes` those bound
at one of the nodes at or before its cutoff. The reasons `assignment-removed`,
`assignment-suspended`, `node-suspended`, `binding-missing` (migration `0019`: every grant live
before it) and `assignment-switch` (a delegated grant whose source token a switch revoked).
`Revocations::revoke_tokens` revokes a grant's live access tokens by token
(`grant_token.revoked_at`, `revoke_reason`), with their markers and the delegated cascade, and
leaves the grant live (the switch).

## The revocation endpoint (`POST I/oauth2/revoke`)

RFC 7009. Form `token` and an optional `token_type_hint`, which is ignored: a value of three
dot-separated parts is an access token, anything else a refresh token. CORS like the token
endpoint, its preflight (`OPTIONS`, `crate::preflight`) included.

1. **Client authentication**, as at the token endpoint (`401` `invalid_client`).
2. **The token.** A cookie client must pass the `Origin` rule (`refresh.md`). Then: no `token`
   means the refresh cookie; a JWT-shaped `token` is an access token; any other `token` is `400`
   `invalid_request` (its refresh token is a cookie). Any other client must send `token`.
3. **Its grant.** An access token of this issuer (`typ` `at+jwt`, a published key, `iss` = `I`;
   expiry ignored) by its `jti`. A refresh token by its hash, a spent one included: it still names
   its grant, so revoking a rotated token ends the live family.
4. Unknown, unverifiable, an ID token, or a grant already revoked: `200`.
5. **Another client's token** revokes nothing and logs `revocation.foreign_client`. A public
   caller gets `200` and learns nothing. A caller that authenticated with a secret gets `400`
   `invalid_request` (finding 11).
6. **Revoke the whole grant** (`client-revoke`, `revoke_in_own_tx`), then `200` with an empty
   body and `Cache-Control: no-store`.

When the endpoint read the refresh cookie (a cookie client without `token`), every answer
clears it, as the spec's step 6 says ("whatever it answers"): `200`, a foreign client's `400`,
and a store failure's `503` (review finding 4). The browser asked to sign out of this client,
so a retry has nothing to gain from the cookie. `token` is a `Secret<String>` from parsing on
(`web::take_secret`, review finding 6).

## Markers and the edge

- **Bucket** `KN_REVOCATIONS`: kn-nats's declaration (per-key TTL, history 1, `max_age` 86 520 s,
  not a setting). `kn-identity migrate` and `kn migrate` provision it. Serve's startup task
  `revocations bucket check` keeps serve not ready until it exists.
- **Writers:** only kn-identity's relay, with NATS permission for `$KV.KN_REVOCATIONS.j.>` only
  (`outbox.md`). **Readers:** kn-edge's `kn_revocation::RevocationView` (slice 10).
- **Bound.** Postgres, NATS and kn-identity's relay are up, and its outbox drains. Then every edge
  replica refuses a revoked access token within 1 s of the revoking commit, p99. The commit wakes
  this process's relay; the 100 ms poll covers partitions another replica holds. A sweep that
  revokes thousands of tokens at once may pass the bound for its own markers.
  `kn.outbox.lag_seconds{outbox="identity"}` is a marker's age at publish.
- **Without the edge,** userinfo, the refresh grant and the password-change call read the grant
  in Postgres, so they refuse a revoked grant at once (C11).
- **Outage.** During a NATS or relay outage the markers wait in the outbox and arrive within 1 s
  of recovery. Revocation keeps working on Postgres alone. A token revoked during the outage
  passes the edge for the outage's length plus 1 s, never past its own `exp`: at most 3600 s for
  a client with `refreshTokens`.
- **Margin.** `expiresAtMs` and the TTL add 120 s to `exp`, so the edge's clock skew on `exp`
  must stay at most 60 s (X18).

## The sweeps

Status changes end access through the same procedure, one user and one lock at a time: the user
rule, the tenant rule, the tenant part and the gap sweep. They are described in `sessions.md` →
Ending access on status changes.

A service principal's tokens end the same way: each mint adds a `grant_token` row to the
principal's `kn-module-host` grant and raises the grant's `expires_at`, so the user rule's
`user-inactive` revoke finds every live service token and writes its marker
(`service-tokens.md` → Ending tokens).

## Tests

| Spec name | Here |
|---|---|
| C9 `kn/identity/revocation.spec.ts › …` (here as well) | `it::revoke::revoking_a_refresh_token_ends_its_grant`, `::revoking_an_access_token_ends_its_grant`, `::unknown_or_malformed_token_answers_200`, `::a_refused_revocation_ends_nothing`, `::revoking_a_rotated_refresh_token_ends_the_live_family` |
| C9 `identity_revoke::tests::public_caller_learns_nothing_about_foreign_tokens`, `::confidential_caller_gets_400_for_a_foreign_token` | `it::revoke::*` (they need the database) |
| C19 `› revocation reads the cookie and clears it` | `it::revoke::revocation_reads_the_cookie_and_clears_it` |
| (review finding 4) the cookie is cleared on a `503` too | `it::revoke::cookie_is_cleared_on_a_503_too` |
| C10 `identity_revocation::it::markers_cover_every_live_access_token` | `it::revoke::markers_cover_every_live_access_token` (a token expired 60 s ago gets a marker, one expired 121 s ago does not; subject, `Nats-TTL`, body) |
| C18 `identity_revocation::it::markers_are_enqueued_in_the_revoking_tx` | `it::revoke::markers_are_enqueued_in_the_revoking_tx` (a rollback leaves no marker and revokes nothing; a revoked grant is not revoked twice) |
| C1 markers for reuse and a revoke during rotation | `it::refresh::reuse_marks_every_live_access_token`, `::revoke_during_rotation_marks_the_new_token` |
| C11 `identity_oidc::it::code_reuse_revokes_refreshed_tokens_too` | `it::refresh::code_reuse_revokes_refreshed_tokens_too` |
| The lock is checked at run time | `it::store::lock_of_another_transaction_is_refused` |
| Relay isolation (C18, finding 4) | `it::outbox::bucket_failure_stalls_only_the_identity_relay` (`outbox.md`) |

## Native sign-in reasons (kn-dev spec p8/03)

`dpop-mismatch` (a bound family's refresh without its key), `user-revoke` (a user's own device
session ended, `DELETE I/device-sessions/{id}`; `admin-revoke` for another user's),
`signed-out-everywhere` (`POST I/user-sign-outs`: selector `User`, or `UserExcept` the caller's
current grant), `device-code-reuse` (a device code redeemed twice: the grant it made). Each runs
the procedure above under the owner's lock; a web grant's browser session is purged with it.

Reason `idp-logout` (kn-dev spec p10/14 R22): a verified back-channel logout token ended the session.

## `idp-logout` (kn-dev spec p10/14 R22)

The back-channel logout endpoint ends sessions through the same revoke procedure, by `Session(public_sid)` under the user's lock, with the reason `idp-logout`; the user, the link and every other session stay. See `federation.md`.
