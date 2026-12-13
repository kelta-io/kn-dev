# Native sign-in (kn-dev spec p8/03)

Native apps (the Apple app, later Android, the watch) sign in in the system browser (RFC 8252),
with a redirect to a private-use app scheme, PKCE S256 and a refresh family bound to a key the
device holds (RFC 9449 DPoP). A device with no browser gets its own family through the device
authorization grant (RFC 8628). Every user can list where they are signed in and sign out one
session or all of them. Paths are relative to `crates/kn-identity/src/`.

| Module | Owns | Spec |
|---|---|---|
| `clients` | the seeded `kelta-native` client (public, `redirectRule: native-app-scheme`, `requireDpop`, `deviceGrant`, `browserSessionBound: false`), the scheme rule over the platform settings `native.apple.app-ids` and `native.android.app-ids` | R1–R3, R11 |
| `oidc::dpop` | the proof's checks in R7's order, the `jti` taken once in `KN_IDENTITY_CHALLENGES` (`p.<sha256(jti)>`, TTL the proof age window), the RFC 7638 thumbprint | R4, R7 |
| `oidc::refresh` | step 6's key check (a bound family's proof must carry its key: else `dpop-mismatch`, the family revoked) and the retry (R9) | R8, R9 |
| `oidc::device` | `POST I/oauth2/device_authorization`, `POST I/device-approvals`, the token endpoint's `device_code` grant | R16–R19 |
| `device_sessions`, `store::sql::device` | `GET`/`DELETE I/device-sessions[/{id}]`, `POST I/user-sign-outs` | R20–R23 |

Migration `0016_native_auth.sql` adds `identity.grant.dpop_jkt`, `user_agent`, `last_used_at`
(backfilled from the newest refresh token, else `created_at`), `superseded_at` on refresh tokens,
and `device_code` to the grant type check.

## The client and the redirect (R1–R3)

`kelta-native` is a platform client seeded by kn-identity's package. An operator who builds their
own app adds `<TEAMID>.<bundle id>` to `native.apple.app-ids` (or a package name to
`native.android.app-ids`) and it signs in with no deploy: the settings registry changes only in
its `ConfigChanged` handler (rule 3). A redirect is allowed only when it is exactly
`<scheme>:/<slug>/auth/callback`, `<scheme>` an id lower-cased, matching `^[a-z][a-z0-9.+-]*$`
with a `.`; anything else is the authorize page's `400`, never a redirect. A bad entry is skipped
with an ERROR line.

## DPoP (R4–R9)

- `authorize` takes `dpop_jkt` (required for a `requireDpop` client); the code remembers it.
- The token endpoint reads one `DPoP` header (`invalid_dpop_proof` otherwise, `400`): `typ
  dpop+jwt`, `alg ES256`, a public P-256 `jwk` with no private member, `htm POST`, `htu` equal to
  `{issuer}/oauth2/token`, `iat` within `identity.dpop.proof-max-age-seconds`, no `ath`, a fresh
  `jti`. A KV failure is `503` and spends nothing. No server nonce (C4).
- The code redemption needs a proof whose thumbprint equals the code's `dpop_jkt`; a missing
  proof leaves the code unspent, another key is `invalid_grant`. The grant stores the
  thumbprint; access tokens stay bearer (C3), `token_type: Bearer`.
- A refresh of a bound family needs a proof by its key. Another key or none: the family is
  revoked (`dpop-mismatch`) and `token.dpop-mismatch` is audited.
- **The retry (R9).** A spent token presented again with the family's own key, within
  `identity.refresh.retry-window-seconds` (zero turns it off) of its successor's issue, while
  that successor was never presented, rotates from the presented one: the unused successor is
  marked `superseded_at` under the user lock. A superseded token presented later is reuse. Two
  racing requests: one wins, the other is reuse (`refresh::it::concurrent_retry_and_rotation_one_wins`).
- Native grants have no `session_sid` (R11): ending the browser session leaves them, and a reuse
  on the native family leaves the browser session.

## The device grant (R16–R19)

- `POST I/oauth2/device_authorization`, form-encoded, `no-store`: a `deviceGrant` client (else
  `401 invalid_client`), `scope`, `dpop_jkt`. `device_code` is 32 random bytes; `user_code` 8
  letters of `BCDFGHJKLMNPQRSTVWXZ`, shown `XXXX-XXXX`. Both live only as SHA-256 in
  `KN_IDENTITY_PENDING` (`dc.<hash>`, `uc.<hash>`), TTL `identity.device-code.ttl-seconds`.
  `verification_uri` is `{platform.ui-base-url}/{slug}/account/devices/approve`, the shell's
  approve page.
- `POST I/device-approvals` (JSON:API): a user's code-flow token of a first-party client (the edge
  signs `cjti` on the route; the grant is read by `sql::grant_of_jti`) approves or denies by
  compare-and-swap. An unknown, expired or decided code is `404 DEVICE_CODE_NOT_FOUND`; failures
  count per user (`da.<tenant>.<user>`, `identity.device-code.max-failed-approvals` in
  `identity.device-code.failure-window-seconds`, then `429`).
- The poll is dispatched before client authentication, so no Origin rule applies: RFC 8628 §3.5's
  `authorization_pending`, `slow_down` (a poll faster than `interval`), `access_denied`,
  `expired_token`. After an approval the user check runs first, then one redemption by
  compare-and-swap: a grant of type `device_code`, no browser session, bound to the
  authorization's key, `user_agent` from the poll. A second redemption revokes that grant
  (`device-code-reuse`).

## Device sessions (R20–R23)

A device session is a live grant with a refresh family of a first-party client (connected apps'
are in `I/app-consents`). The routes need a user's code-flow token on a `credential-issuance`
edge route, so `current` marks the caller's own grant. `filter[user]` and another user's session
need core's `DEVICE_SESSIONS` admission (`MANAGE_USERS`), else `404`. Before the admission, every
other-user branch (another `filter[user]`, a session that is not the caller's or an unknown id,
another user's sign-out) needs a credential bound at the tenant's root, else `403
ORG_NODE_NOT_ENFORCED` (kn-dev spec p9/07 C9, until slice p9/07). The delete and the sign-out
run the revoke procedure in one `TenantTx` under the owner's lock (`user-revoke` or
`admin-revoke`; `signed-out-everywhere`); a web grant's browser session is purged with it.
Self-service sign-out everywhere keeps the current grant unless `includeCurrent`. Events:
`device-session.revoked`, `user.signed-out-everywhere`, `device-authorization.approved`,
`.denied`, `token.dpop-mismatch` (R24); none holds a token, a code or a thumbprint.

The web pages are kn-shell's `core.account.devices` and `core.account.devices.approve`, and the
setup actions `core.users.sessions` and `core.users.sign-out-everywhere`.

## Tests

`it::dpop`, `it::refresh` (`dpop_mismatch_…`, `retry_supersedes_…`, `concurrent_retry_…`,
`native_family_follows_the_tenant_limits`, `native_client_has_no_origin_rule`), `it::device`,
`it::audit`, `it::store` (`grant_records_user_agent_cut_and_cleaned`,
`last_used_at_moves_at_rotation`, `migrate_0016_backfills_last_used_at`), the unit tests of
`oidc::dpop` over kn-protocol's `schemas/identity/dpop-proof-vectors.json`, and the black-box
`acceptance/identity/tests/native-client.spec.ts`, `device-grant.spec.ts`,
`device-sessions.spec.ts` and the P8.03 cases of `refresh.spec.ts` and `revocation.spec.ts`.
