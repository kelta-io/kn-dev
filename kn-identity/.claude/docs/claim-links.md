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

## Password reset and email verification (kn-dev spec p5/03)

Two more purposes share the machinery: `PASSWORD_RESET` and `EMAIL_VERIFICATION`
(`migrations/0011_recovery_links.sql`), each hash-only, minted under the user lock and mailed as a
sealed intent (`delivery`).

- **Two classes of open link.** One open credential link per user (`FIRST_PASSWORD`,
  `ADMIN_RESET`, `PASSWORD_RESET`) and one open verification link. A reset request supersedes only
  an earlier `PASSWORD_RESET`; an open invite or admin reset answers `link-open` and mints
  nothing. `delivery::store::cancel_links` never revokes an `EMAIL_VERIFICATION` link.
- **Who redeems what.** `I/claim` redeems only the credential purposes; `I/verify-email` only
  `EMAIL_VERIFICATION`. Any other purpose answers the expired page, unspent.
- **The stamp.** After a mailed link (its intent `ACCEPTED`) is redeemed, kn-identity calls core's
  `POST /internal/users/{userId}/email-verifications` (`recovery::stamp_after_redeem`), outside
  any transaction. A failure is a `WARN` and `identity_email_verification_stamp_failed_total`.
  A verification link is redeemed and revoked only after a `204`; `409` `EMAIL_CHANGED` or `404`
  revokes it.
- **Resume.** A reset link records the pending request and `sha256(binding)` of the page it was
  asked from. Redeemed in the same browser while that request is open, it writes the notice
  `r.<binding>` in `KN_IDENTITY_PENDING`; authorize takes it once for the new pending request
  (`password_reset`, the login hint).
- **Retention.** The task `recovery link cleanup` (hourly) deletes spent and expired reset and
  verification links older than `identity.recovery-link.retention-days`, with their intents.

## Sign-in links (kn-dev spec p5/10)

`MAGIC_LINK` and `PORTAL_INVITE` share the claim link table (migration `0012`) and its token rules:
32 random bytes, only `sha256` stored, one open credential-class link per user (a new sign-in link
supersedes an open invite, reset or sign-in link), and the same revocations (`user-changed`, the
gap sweep, which also keeps an active `PORTAL` user's links). They differ from a claim link in three ways:

- Redeeming one starts a browser session and sets no password. The claim page refuses both as an
  expired link; `claim-links` refuses a `PORTAL` target.
- The mailed URL is `{issuer}/magic-link/continue#<token>`, a landing that redeems only on the
  Continue post (`magic_link::redeem`). A magic link remembers the pending request that asked
  (`pending_key`, `binding_hash`); another browser first answers a confirmation whose one-time
  value's digest is stored for 300 s (`confirm_hash`, `confirm_expires_at`).
- The `sign-in link cleanup` task deletes spent ones (redeemed, revoked or expired) after
  `identity.sign-in-link.retention-days`, with their mail intents; a link whose intent a
  `delivery_work` row references stays.
