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
  `ADMIN_RESET`, `PASSWORD_RESET`) and one open verification link. A reset request supersedes an
  earlier `PASSWORD_RESET` and an open invite of a user without a password (a lost invite mail,
  spec p6/03 C2); an open admin reset, or an invite of a user with a password, answers `link-open`
  and mints nothing (`recovery::decide`). `delivery::store::cancel_links` never revokes an `EMAIL_VERIFICATION` link.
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
- **Retention.** One task, `link cleanup` (`link_cleanup.rs`; at start, then hourly), deletes every
  kind of ended link with its final mail intent: reset and verification links (redeemed, revoked or
  expired), and first-password and admin-reset links (redeemed or revoked), after
  `identity.recovery-link.retention-days`; sign-in, invite, signup and link-code links after
  `identity.sign-in-link.retention-days`. An expired first-password or admin-reset link that nobody
  used stays: it holds back the automatic invite. So does a link whose mail is unsettled or whose
  intent a `delivery_work` row names.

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
- The `link cleanup` task deletes spent ones (redeemed, revoked or expired) after
  `identity.sign-in-link.retention-days`, with their mail intents; a link whose intent a
  `delivery_work` row references stays.

## Links that activate an invitee (kn-dev spec p9/07 R22)

A node invitation that created its user (core's read answers `existingUser: false`) mails that
`PENDING_ACTIVATION` user a `FIRST_PASSWORD` link (`INTERNAL`) or a `PORTAL_INVITE` (`PORTAL`)
with `activates_user` set (migration `0050`: only on those purposes, never a resume or link-code,
never changed after the insert; `store::insert_link` refuses it elsewhere). Its redemption takes
the exclusive metadata guard before the user lock (`fence::lock_activating`), sets the password or
starts the session, and moves the user to `ACTIVE` in the same transaction
(`core_identity_data::signin::activate_invitee`, audited `user.status-changed`). It activates
nothing when the link is expired, revoked or spent, when the user is no longer pending (`INACTIVE`,
`LOCKED`, `ANONYMIZED`, already `ACTIVE`), or for another user. The gap sweep keeps an activating
link while its user is pending with the link's email (`sql::revoke_open_links_but`). A pending
invitee whose link expired is activated by a root admin and invited again.

## Link-codes (kn-dev spec p5/11)

A **link-code** is a `MAGIC_LINK` or `PORTAL_SIGNUP` claim link minted by a headless request
(`POST I/sign-in-links`, `POST I/portal-signups`; `headless`). Migration `0015` stores the request
on the row: `client_id`, `redirect_uri`, `scope`, `state`, `nonce`, `code_challenge`. The code is
`ksl_` and base64url of 32 random bytes; only its `sha256` is stored. The mail carries the app's
redirect URI with the fragment `#code=<link-code>&state=<state>&iss=<I>`, built from the stored
request, never from the mail intent's input.

- **Two code kinds at `POST I/oauth2/token`.** `grant_type=authorization_code` with a code that
  starts `ksl_` goes to `headless::token::grant`; any other code is the KV authorization code of
  the hosted flow (`oidc::token`). A link-code is redeemed only by a portal app (`signInLinks` and
  `authorization_code`), only by the app, redirect URI and PKCE verifier its request named. A
  mismatch answers `invalid_grant` and leaves the link open; a reuse by its own app (same redirect
  URI) revokes the grant it issued (`Selector::Code`, `code-reuse`); a reuse by another app revokes
  nothing.
- **The redemption** runs under the user lock: the eligibility re-check (a link that is no longer
  eligible is revoked `ineligible`), the MFA rule (a factor-required user gets `invalid_grant`: the
  request path refuses them first), the redeem, the supersede of other open links, the grant with
  no session (`sid` none), `sign-in.succeeded` (`method` `magic-link`) and `claim-link.redeemed` (`clientId`,
  `headless: true`), then the issue audit (`commit_user_issue_with`). One code, one grant, also
  under parallel posts.
- **`PORTAL_SIGNUP`** is a link-code minted for a pending signup user (`PENDING_ACTIVATION`,
  `signup_pending_until`). Its redemption first calls core's activate route
  (`headless::core::SignupCore`); an activated user is redeemed as above, an ineligible one has
  the link revoked, core unreachable answers `503` with the link left open. The mint fence admits
  only a signup user (`signup_user()`). `PORTAL_SIGNUP` is excluded from the `user-changed` and
  gap-sweep revocations: its user is pending by design.
- **Revocation by configuration.** C10's reconcile (`connected_apps::registry::revoke_link_codes`)
  revokes open link-codes whose app is no longer a portal app, and open `PORTAL_SIGNUP` links
  whose app no longer offers signup (`ineligible`, per user under the user lock).
- **Cleanup.** The `link cleanup` task deletes spent link-codes like other sign-in links,
  and per routable tenant calls core's expired-signup route while it answers `more` (at most 20
  calls a run), which anonymizes signups that were never redeemed.
