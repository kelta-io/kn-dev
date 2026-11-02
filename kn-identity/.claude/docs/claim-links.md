# Claim links

A claim link lets a user without a credential set a first password.

- **Token**: 32 CSPRNG bytes, base64url. Only its SHA-256 is stored
  (`identity.claim_link.token_hash`, a `Secret`). The URL is `I/claim#<token>`: the fragment
  reaches no server. No log line carries the token or the URL.
- **Mint** (`POST I/claim-links`, behind the edge with a bearer): a platform admin for any
  tenant's user, a caller with `MANAGE_USERS` for its own tenant's users. The target must be
  `ACTIVE`, not a `SERVICE` user, and without a credential. A grant holder's link may be minted
  only by a platform admin. A new mint revokes the user's open link (`superseded`); one open
  link per user (a partial unique index); a concurrent mint that loses twice answers `409`.
  TTL `identity.claim-link.ttl-seconds`. A JSON:API route (spec p2/40 D1), as the password
  change: kn-jsonapi's negotiation first (`406`, `415`, `400` for any query parameter), then the
  body's document checks (`web::create_attributes`: `409` `TYPE_CONFLICT`, `403`
  `CLIENT_ID_UNSUPPORTED`), then `userId` / `tenantId` field errors. The answer is `201` with the
  `claim-links` resource (`tenantId`, `userId`, `url`, `expiresAt`), `no-store`, no `Location`
  and no `links`: the link is shown once and has no read URL (A23). Errors go through
  `web::api_errors` (`meta.requestId`, `meta.path`).
- **Redeem** (`GET`/`POST I/claim`): the token comes from the page's script (fragment) into a
  hidden field, never the query. Checks: unexpired, unredeemed, unrevoked, the user unchanged
  since the mint (core's `statusChangedAt` and email), the new-password rules. One redeem wins
  (`redeemed_at` set under the user lock); the credential is inserted.
- **Revocation**: `kn.inval.principal.<userId>` (durable consumer `kn-identity-claim-links` on
  `KN_INVAL`) revokes the user's links created before the event. Each start of the task first
  sweeps every user with an open link against core (the gap rule), so events missed while down
  are covered.
- **Bootstrap**: `kn bootstrap --claim-link-out <path>` mints a link minted as by a platform
  admin, TTL `identity.bootstrap.claim-link-ttl-minutes`, and writes it only to the new `0600`
  file.
- **Audit**: every mint, redeem, revoke and refused redeem writes one `security` line with ids
  only.
