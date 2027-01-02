# P5.03 — Password recovery and email verification (security)

> **Status:** ✅ Built (2026-11-19, [#666](https://github.com/kelta-io/kn-dev/pull/666); the admin record action
> `core.users.verify-email`, 2026-12-06; spec reviewed by Craig, 2026-11-17: "approve
> everything and continue on the plan"). Q1 is taken as recommended under that instruction (§5).
> What the build changed in this spec is in §10. **Security slice**: the reviewer bot reviews this spec on its PR, and
> §9 answers each finding. Its code PRs touch security paths (all of `kn-identity/`; kn-core's
> `crates/core-authz/` for the principal and the internal route) and wait for Craig's review
> (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-notify (two mail templates), kn-shell (the
> account page), kn-dev (monorepo directories) · **Extractor session:** p5/03 extraction,
> 2026-11-18 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc.

Reference prefixes: A = `kelta-auth/src/main/java/io/kelta/auth`, AT =
`kelta-auth/src/main/resources/templates`, M = `kelta-worker/src/main/resources/db/migration-archive`,
E = `e2e-tests/tests`. Kelta Next prefixes: KI = `kn-identity/crates/kn-identity/src`, KIT =
`kn-identity/crates/kn-identity/templates`, I = a tenant issuer (`<issuer base>/<slug>`). This spec
extends [spec p5/02](02-sign-in-methods.md) (the password section), [spec p5/10](10-portal-sign-in.md)
(the request pattern and the sign-in links) and [spec p2/17](../p2/17-invites-admin-reset.md) (mailed
claim links and their redemption), and changes nothing they do not name.

## 1. Scope

Inventory rows: `identity.forgot-password`, `identity.email-verification`.

Two jobs:

- **Forgot password.** A signed-out user who forgot their password follows "Forgot password?" on
  the tenant's sign-in page, types their email and gets a one-time link. The link opens the
  existing claim page, where they set a new password under the tenant's password rules (spec
  p5/04). Every other session of the user ends and every refresh token is revoked (spec p1/09b).
  The answer to the request is the same page whatever the address.
- **Email verification.** A user proves they own their email address: they ask for a link (or an
  admin sends one), and opening it marks the address verified. Redeeming any other mailed link
  (an invite, a reset, a magic link) proves the same, so most users are verified without asking.
  The fact is core's `users.emailVerifiedAt`, cleared when the email changes, and OIDC clients see
  it as `email_verified`. Slice 11's self-signup and later features read it.

Both use the one link machinery (README design call 3): claim links of two new purposes,
`PASSWORD_RESET` and `EMAIL_VERIFICATION`, minted under the user lock, mailed as sealed intents
through the notify port (spec p4/07, p2/17 R10–R12), stored only as hashes, one-time, and revoked
by any change to the user (p2/17 R13). There is no second token table.

The slice adds:

- the password section's "Forgot password?" link (p5/02 → How later slices extend);
- kn-identity's pages `GET`/`POST I/forgot-password` (the request) and `GET`/`POST I/verify-email`
  (the verification landing and redemption), and its JSON:API command `POST I/email-verifications`;
- the `PASSWORD_RESET` purpose on the claim page `I/claim` (p2/17's redemption);
- core's system-maintained field `users.emailVerifiedAt`, its internal write
  `POST /internal/users/{userId}/email-verifications` and the principal's `emailVerified`;
- userinfo's `email_verified` from that field (today always `false`);
- the account page's email row in the shell.

It moves no gate suite. Its cases are in `acceptance/auth/` (README → Definition of done), with the
disposable Mailpit sink of the Phase 2 stacks.

### Terms

| Term | Meaning |
|---|---|
| reset link | A claim link of purpose `PASSWORD_RESET`, mailed on a forgot-password request. Redeeming it sets the user's password. |
| verification link | A claim link of purpose `EMAIL_VERIFICATION`. Redeeming it marks the address it was mailed to verified. |
| mailed link | A claim link that has a delivery intent in state `ACCEPTED` (Notify took the mail, p2/17 R12). A link handed over by `POST I/claim-links` or written by `kn bootstrap` has no intent, and one whose intent was cancelled or never accepted is not mailed: neither proves a mailbox (review finding 8). |
| recoverable | A user may receive a reset link when the user is `ACTIVE` and `INTERNAL`, has an email, is not a grant holder (an effective platform-admin grant, Q1), and the tenant's `password` method is offered to them (p5/02: enabled, `userTypes` holds `INTERNAL`, `profiles` absent or holds the user's profile). A user without a password credential is recoverable too, and the link sets their first password (R5), **unless the user has a federated identity** (p5/06): a user who signs in through an IdP and has no password never gets one from a mailbox alone, which would bypass the IdP's MFA and offboarding (review finding 5). |
| verified | `users.emailVerifiedAt` is set. Core clears it in the same write that changes `email` (C9). |

### The "Forgot password?" link (extends spec p5/02)

The password section (KIT `signin.html`) gains, after the submit button, while the tenant setting
`identity.password-reset.enabled` is true:

```html
<p class="method-links"><a id="forgot-password" href="<I>/forgot-password?auth_request=<id>"><module.kn-identity.reset.link></a></p>
```

`auth_request` is the page's pending request (09a), so a reset started there can resume it (C5).
With the setting false the link is absent and `I/forgot-password` answers `404` (the message page
"Not found"): a tenant whose users' passwords are managed by an admin turns self-service recovery
off.

### The request (`GET`/`POST I/forgot-password`)

**`GET I/forgot-password`** (`auth_request` optional) answers the page "Reset your password"
(`200`, 09a's page headers, the tenant's theme and copy, p5/02 C8, C9): one form
`POST I/forgot-password` with the hidden `auth_request` (when the query had one), the email field
`#forgot-email` (`type="email"`, `name="email"`, `autocomplete="email"`, `required`,
`maxlength="320"`) and the button `#forgot-submit` ("Email me a reset link"), and a link back to the
sign-in page for the pending request (or to the shell's sign-in without one, below). An unknown or
expired `auth_request` is dropped: the page renders without it (C5). The `GET` reads the sign-in
data (fail closed: 09a's `503` page), so a tenant whose `password` method is disabled for every
user type answers the same page (its posts find nobody recoverable).

**`POST I/forgot-password`** (form `auth_request?`, `email`), under p2/11's pre-authentication
admission like a password post (the client address's permit, its `Retry-After`):

1. The sign-in data is read (fail closed: 09a's `503` page). `identity.password-reset.enabled`
   false answers `404` as the `GET` does.
2. `email` is trimmed and lower-cased as p5/10 request step 3. One that is empty, longer than 320
   characters or has no `@` re-renders the page with `#forgot-invalid` ("Enter an email address."),
   status `200`, and records nothing.
3. **The answer is the same for every address** from here on: the page "Check your email"
   (`#password-reset-sent`, status `200`) with the address as typed (autoescaped), the TTL in
   minutes and the back link. It is sent no sooner than `identity.sign-in.min-failure-ms` after
   the post arrived, whatever was done (C4), under p5/10's floor rule: the setting's documented
   minimum exceeds the mint path's p99, and an overrun is counted as
   `identity_password_reset_floor_overrun_total` (no label but the tenant).
4. In one `TenantTx` of the issuer path's tenant (never another tenant: C3), the user is looked up
   by email. Core stores emails lower-cased (spec p1/06: `CHECK (email = lower(email))`), so the
   lower-cased address matches exactly; the link's `login` is the **stored** email, never the
   typed text (review finding 2). Then, in order, the first that holds decides, and only the last
   one mints:
   - no user: `password-reset.refused` reason `unknown-login`, `actor.login` the address (p2/11
     Q4's rule), user `null`;
   - the user is not `ACTIVE`: reason `inactive-user`;
   - the user is not recoverable (not `INTERNAL`, no `password` method offered, a grant holder, or
     federated without a password): reason `not-recoverable`;
   - the user's `UserLock` is taken with a **bounded try** (`pg_try_advisory_xact_lock`, retried for
     at most `identity.password-reset.lock-wait-ms`, well inside the floor). Not taken: reason
     `throttled` (review finding 3: parallel posts for one address must not queue past the floor);
   - under that lock: the user's `PASSWORD_RESET` links created in the last
     `identity.password-reset.window-seconds` number `identity.password-reset.max-requests` or
     more, or the tenant's `PASSWORD_RESET` links created in the last hour number
     `identity.password-reset.tenant-max-per-hour` or more: reason `throttled` (review finding 15);
   - the user has an open `ADMIN_RESET` link, or an open `FIRST_PASSWORD` link while the user has a
     password: reason `link-open`. A self-service request never supersedes an admin reset, so
     someone who knows only the address cannot cancel it (review finding 7). An open invite of a
     user without a password is superseded like an earlier reset link: the new link goes to the
     same address, so the request takes nothing from its owner, and a lost invite mail is
     recovered (spec p6/03 C2; Craig, 2026-12-12);
   - otherwise, still under that lock, a `PASSWORD_RESET` link is minted (09a `claim::mint`, the
     purpose and TTL fixed by the route) with the user's current subject generation and
     credential/reset epoch (p2/17), the pending request's id and `sha256(binding)` when the post
     carried an `auth_request` whose browser binding matches (p5/10 C7), and its mail intent
     (`user.password_recovery`) committed in the same transaction (p2/17 R10). It supersedes the
     user's open `PASSWORD_RESET` link (C6). `claim-link.created` records it with `purpose`.
5. No refusal reason reaches the browser, a log line at `INFO` or above, or a metric label. Every
   answer after step 2 has the same status, body (but the echoed address and the pending request's
   ids) and header set; the page sets no cookie. `password-reset.refused` coalesces like
   `sign-in.failed` (p2/11 → Coalescing), so a flood of unknown addresses writes bounded rows.

A locked-out user (p5/04) is recoverable: the reset is how they get back in (R6).

### The reset (`I/claim` with a `PASSWORD_RESET` link)

The mail's link is `I/claim#<token>`, the claim page of 09a and p2/17: the token is in the fragment,
the page's script copies it into the form, and a `GET` never redeems. The page and its post are
unchanged except as below; the server picks the purpose from the hash-matched row (p2/17 §7), never
from the client.

`POST I/claim` with a `PASSWORD_RESET` link runs p2/17's redemption (KI `delivery/redeem.rs`):

1. The link is looked up by the token's hash in the issuer tenant's `TenantTx`; unknown, expired,
   revoked or redeemed answers the "Link expired" page (`400`), one page for every reason, with a
   "Request a new link" link to `I/forgot-password` (C8). **The claim page redeems exactly
   `FIRST_PASSWORD`, `ADMIN_RESET` and `PASSWORD_RESET`**: a link of any other purpose
   (`EMAIL_VERIFICATION`, `MAGIC_LINK`, `PORTAL_INVITE`) answers the same page and is neither spent
   nor revoked (review finding 1: a verification link, which a manager may ask for, must never set
   a password). The match on purpose is closed; a new purpose redeems nowhere until a spec names
   its page.
2. `newPassword` ≠ `confirmPassword`, or a password rule fails: the form again with every failed
   rule's message (p5/04 C6, its classes and history included, the history-refusal bound
   included); the link stays open.
3. The user is re-checked after the lock waits (p2/17 B): `ACTIVE`, `INTERNAL`, the stored email,
   the subject generation and the credential/reset epoch unchanged, still recoverable (the
   `password` method offered, not a grant holder, not federated without a password) and
   `identity.password-reset.enabled` still true (review finding 12). A failure revokes the link
   (`user-changed`, or `not-recoverable`) and answers "Link expired".
4. In one `TenantTx` under the user lock, as p2/17's `ADMIN_RESET` redemption: the link is
   redeemed; the credential is replaced (its old hash becomes a history entry, p5/04 C5) or, for a
   user without one, inserted; `password_set_at` is now, `force_change`, `failed_attempts` and
   `locked_until` are cleared (C7), the credential/reset epoch advances; every other open link of
   the user is revoked (`superseded`) and its unsent intent cancelled; **every grant of the user is
   revoked and every session of the user is purged** (reason `password-change`, 09b's revoke
   procedure: every refresh token, every browser session, their access tokens' `KN_REVOCATIONS`
   markers); the `user.password_changed` notice is enqueued (p2/17 R9); `claim-link.redeemed`
   (`purpose`) and `password.changed` (`via: PASSWORD_RESET`) are recorded; when a lock was cleared,
   `account.unlocked` (p5/04 C14, `actor` the user, `via: PASSWORD_RESET`) too. Commit.
   **A sign-in that raced the reset gets nothing** (review finding 4): 09a's sign-in creates its
   session and code only in its `Proven` transaction under the same user lock, after re-reading the
   credential hash it verified (09a's rehash guard, `oidc/signin.rs` `check_password`); a reset that
   committed first changed the hash, so that sign-in fails as a wrong password. A code issued before
   the reset belongs to a session the reset purged, and its redemption finds no session (09b).
5. When the link is a mailed link (Terms), the email is stamped verified (C9, below), after the
   commit and outside any transaction. A failure is a `WARN` line and
   `identity_email_verification_stamp_failed_total`; the reset still succeeded.
6. **The answer** (`200`, the message page "Your new password is set. Sign in with it."):
   - when the link carries a pending request that is still open and the request's binding cookie in
     this browser matches the link's `sha256(binding)`: the redemption writes a reset notice (the
     tenant, the user's login, an expiry) into the pending bucket under `r.<binding>`, and the page
     has a link `#continue` to the issuer origin plus that request's `authorize_url`. Authorize
     makes a new pending request for that URL, so it takes the notice (read once and deleted) for
     the browser's cookie and sets `password_reset` and the login hint on the new request (§10). The authorize endpoint finds no session (redeeming signs nobody in, p2/17 §7)
     and shows the sign-in page for that request, with the notice `#password-reset-notice` ("Your
     password was reset. Sign in with your new password.") and the username pre-filled, both from
     the record, never from a query parameter (review finding 20);
   - otherwise: 09a's "Continue to sign in" link `#continue` to the shell's sign-in
     (`<platform.ui-base-url or platform.public-base-url>/<slug>/login`), or no link when neither is
     set.
   - Both forms add the line `#tokens-notice` "API tokens were not revoked. Review them on your
     tokens page." with a link to the shell's tokens page (review finding 13).
   - `I/claim` and `I/verify-email`, and each of their re-renders (which put the token back into a
     hidden field), send `Cache-Control: no-store` and `Referrer-Policy: no-referrer` (09a).

PATs are not revoked (p2/17 §7, approved 01's unaffected-token rule): a PAT is a separate,
listed and revocable credential, and the user who resets because of a theft revokes its PATs on
the tokens page.

### Email verification

**The fact.** Core's `users` gains `emailVerifiedAt` (`DATETIME`, nullable, `systemMaintained`
like `lastLoginAt`, spec p1/06 C15: an API value answers `400` `systemMaintained`). A trigger on
`platform_user` sets it to `NULL` in any write that changes `email` (as `statusChangedAt`'s trigger,
spec p1/09b X17), so no write path can keep a stale verification. It is readable wherever the
user is (`GET /api/users`, `GET /api/me`, views, flows, the audit's record history).

**The write** (kn-core, caller kn-identity only: `KN_INTERNAL_TOKEN` **and** a `Kn-System-Call`
assertion with `sub` `kn-identity`, signed with kn-identity's ring key as its port calls are, p4/07
C25; any other caller, kn-edge and kn-notify included, answers `403`; review finding 14):
`POST /internal/users/{userId}/email-verifications`, body `{tenantId, email}`. In the tenant's
`TenantTx`: `UPDATE … SET email_verified_at = now() WHERE id = $user AND email = $email AND
status = 'ACTIVE'` — a narrow update of a system-maintained field, like the logins stamp (p1/06): no
history, no record-change event, `updatedAt` unchanged. One row: `204` (also when it was already
set; the time is kept). The user missing or not `ACTIVE`: `404`. Another email: `409`. kn-identity
never writes core's table.

**The principal.** `/internal/principals/{tenantId}/{userId}` gains `emailVerified` (boolean). It
is not part of the subject generation (p2/17's tuple): it grants nothing, and a verification must not
revoke the user's open links.

**`email_verified` in userinfo** (09a's claim decisions): for scope `email`, `email_verified` is the
principal's `emailVerified`, read with the other current values. A client whose `idTokenClaims`
lists `email_verified` gets it in the ID token too. kn-protocol's `oidc.yaml` drops `const: false`.

**Which links verify.** Redeeming a **mailed link** of any purpose (`FIRST_PASSWORD` sent by an
invite, `ADMIN_RESET`, `PASSWORD_RESET`, `MAGIC_LINK`, `PORTAL_INVITE`, `EMAIL_VERIFICATION`)
proves the link's user reads mail at the link's `login`: after the redemption commits, kn-identity
calls the write with that `login`, and on `204` records `email.verified` with `via` the link's
purpose (review finding 10). A link that is not a mailed link (Terms) verifies nothing. The open
verification link is revoked (`superseded`) only after a stamp answered `204` (finding 8). A user
that JIT provisioning creates (p5/07) is created with `emailVerifiedAt = now()` by core's
`federated-users` route **only when the ID token said `email_verified: true`**; an
`emailTrust: asserted` provider's user starts unverified, since nobody verified that address and
Kelta must not tell its own OIDC clients it did (review finding 6).

**The command** `POST I/email-verifications` (JSON:API, kn-identity `post_api` with a `Policy`, CORS
and `OPTIONS` preflight like `user-invitations`; the edge authenticates it):

| Step | Answer |
|---|---|
| Not a user's code-flow access token (a PAT, a service principal's or a delegated token): `delivery::commands::code_flow_caller` | `403` `FORBIDDEN`, before the body is read |
| Body `{"data":{"type":"email-verifications","attributes":{"userId": …}}}`; a wrong type `409` `TYPE_CONFLICT`; missing or malformed `userId` | `400` `INVALID_PAYLOAD`, pointer `/data/attributes/userId` |
| `userId` is the caller (the same tenant, the issuer's, and the same user id): allowed. Another user: p2/17 R1's authority (current `MANAGE_USERS` in the issuer's tenant; a grant holder target only by a platform admin; another tenant never) | `403` `FORBIDDEN`, before the target is looked up |
| The target is missing | `404` `NOT_FOUND` |
| The target is not `ACTIVE`, is `SERVICE`, or has no email | `400` `INVALID_PAYLOAD`, pointer `/data/attributes/userId` |
| The target's email is verified | `409` `EMAIL_ALREADY_VERIFIED` |
| Under the target's `UserLock`: its `EMAIL_VERIFICATION` links created in the last `identity.email-verification.window-seconds` number `identity.email-verification.max-requests` or more | `429` `TOO_MANY_ATTEMPTS`, `Retry-After` (seconds until the oldest leaves the window) |
| Core unreachable or over `identity.core-call.timeout-ms` | `503` |
| Success | `202` `{"data":{"type":"email-verifications","id":<intent id>,"attributes":{"state":"PENDING","expiresAt":…}}}`, `Cache-Control: no-store`: an `EMAIL_VERIFICATION` link minted, its `user.email_verification` intent committed in the same transaction, the user's open verification link superseded; `email.verification-requested` (actor, target) recorded |

The link and its URL are never in an answer.

**The landing and the redemption** (`I/verify-email`):

- The mail's link is `I/verify-email#<token>`. **`GET I/verify-email`** answers the page "Verify
  your email" (`200`, 09a's headers, the claim page's one hashed script that copies the fragment
  into the form and removes it from history): one form `POST I/verify-email` with the hidden
  `token` and the button `#verify-email-submit` ("Verify my email"). A `GET` never redeems, and the
  page never submits itself: only the button posts (a scanner that runs scripts spends nothing,
  finding 16).
- **`POST I/verify-email`** (form `token`), under p2/11's pre-authentication admission:
  1. The link is looked up by hash in the issuer tenant's `TenantTx`. Unknown, a purpose other than
     `EMAIL_VERIFICATION`, expired, revoked or redeemed: the page `#verify-email-expired` (`400`,
     "This verification link is invalid, expired or was already used."), one page for every case.
     A link of another purpose is neither spent nor revoked (finding 1).
  2. The user is re-checked as the claim page does (`ACTIVE`, the stored email, the subject
     generation unchanged). A failure revokes the link (`user-changed`) and answers the expired page.
  3. Core's write with the link's `login`. `409` or `404` revokes the link (`user-changed`) and
     answers the expired page; unreachable answers 09a's `503` page and leaves the link open.
  4. In one `TenantTx` under the user lock: the link is redeemed by a conditional update (`WHERE
     redeemed_at IS NULL AND revoked_at IS NULL`); zero rows (a parallel post won) answers the
     expired page; `email.verified` (`via: EMAIL_VERIFICATION`) recorded. Commit (finding 11). (A crash between 3 and 4 leaves a verified email and an
     open link, whose second post verifies again: harmless.)
  5. `200` `#email-verified` ("Your email address is verified.") with the "Continue" link to the
     shell (as above), or none.
- The redemption starts no session and changes nothing but the link's own user's verification, so
  it needs no landing cookie and no confirm step (unlike p5/10 C8): a cross-site post of a token
  verifies the token's own user, whose mailbox received it.

**The account page** (kn-shell `src/account/`, not a security path): the email row shows the address
and "Verified" or "Not verified" from `GET /api/me`'s `emailVerifiedAt`; while not verified it has
the button "Send verification email", which calls `POST I/email-verifications` with the caller's
own id and then shows "Check your inbox" (or the error's detail: `429`, `409`). Copy is shell
`ui-messages` (`shell.account.email.*`).

An admin sends a verification mail for a user from the seeded user detail view: the record action
`core.users.verify-email`, "Send verification email" (kn-shell's setup bundle, placed by the
seeded view `core.users.detail`'s `actions` after p2/17's Invite and Reset, spec p2/41), shown
while the record's `emailVerifiedAt` is empty and the caller holds `MANAGE_USERS`. It is p2/17's
delivery dialog with a third command: a confirm, then one `POST I/email-verifications` for the
record's id through `@kn/shell-api`'s `issuer.requestEmailVerification`, and "Request queued"
only for the exact `202` pending receipt. A refusal shows its own copy, never the service's
`detail`: `409 EMAIL_ALREADY_VERIFIED`, `429` and `400 INVALID_PAYLOAD` (inactive, a service user
or no email). Copy is `core.userDelivery.verify*` and its three refusals in kn-shell's
`mfe/setup/messages/en.json`, seeded as kn-core `ui-messages`. The issuer stays the authority
(`MANAGE_USERS`, the target's eligibility, the rate limit).

### Sign-in links (the claim link machinery, extends p2/17 and p5/10)

- `identity.claim_link.purpose` and `identity.delivery_intent.purpose` gain `PASSWORD_RESET` and
  `EMAIL_VERIFICATION`, each a link purpose with a fixed template (KI `delivery/crypto.rs`
  `Purpose`): `user.password_recovery` and `user.email_verification`. The intent's AAD binds the
  purpose (p2/17 R11).
- **Two open links per user at most** (C6): one credential or sign-in link (`FIRST_PASSWORD`,
  `ADMIN_RESET`, `PASSWORD_RESET`, `MAGIC_LINK`, `PORTAL_INVITE`), and one verification link. The
  partial unique index becomes `UNIQUE (tenant_id, user_id, (purpose = 'EMAIL_VERIFICATION')) WHERE
  redeemed_at IS NULL AND revoked_at IS NULL`. A new link supersedes the open link of its class
  only. A redeemed credential link revokes the open verification link too (it has just verified
  the address).
- **Retention.** The task `link cleanup` deletes ended `PASSWORD_RESET` and
  `EMAIL_VERIFICATION` links with their final intents, as it does sign-in links: these purposes can
  be asked for by anyone who knows an address, so their rows must not grow without end.
- **Mail** (kn-notify's package, `transactional: true`, `tenant.brand` as p5/02 C17):
  - `user.password_recovery` (`firstName?`, `actionUrl`, `expiresAt`): subject "Reset your
    {{ tenant.name }} password"; body with the button "Reset password", the expiry, and "If you did
    not ask for this, ignore this mail. Your password has not changed." (`user.password_reset`
    stays the admin reset's: its password was already disabled.)
  - `user.email_verification` (`firstName?`, `email`, `actionUrl`, `expiresAt`): subject "Verify
    your email for {{ tenant.name }}"; the button "Verify my email".
  - The token is never in a subject.

### Settings

kn-identity's (`identity` namespace, platform and tenant scopes, read live):

| Key | Schema | Default |
|---|---|---|
| `identity.password-reset.enabled` | boolean | true |
| `identity.password-reset.ttl-seconds` | integer 300–86400 | 3600 |
| `identity.password-reset.max-requests` | integer 1–20 | 3 |
| `identity.password-reset.window-seconds` | integer 60–3600 | 900 |
| `identity.password-reset.tenant-max-per-hour` | integer 10–100000 | 500 |
| `identity.password-reset.lock-wait-ms` | integer 0–500 | 100 |
| `identity.email-verification.ttl-seconds` | integer 3600–604800 | 172800 |
| `identity.email-verification.max-requests` | integer 1–20 | 3 |
| `identity.email-verification.window-seconds` | integer 60–86400 | 3600 |

### Copy

Packaged `ui-messages` rows of area `identity` (p5/02 → Copy), `en` text:

| Key | `en` |
|---|---|
| `module.kn-identity.reset.link` | `Forgot password?` |
| `module.kn-identity.reset.heading` | `Reset your password` |
| `module.kn-identity.reset.email` | `Email` |
| `module.kn-identity.reset.submit` | `Email me a reset link` |
| `module.kn-identity.reset.invalid` | `Enter an email address.` |
| `module.kn-identity.reset.sent.heading` | `Check your email` |
| `module.kn-identity.reset.sent.body` | `If {email} belongs to an account that can reset its password, a reset link is on its way. It works once and expires in {minutes} minutes.` |
| `module.kn-identity.reset.back` | `Back to sign in` |
| `module.kn-identity.reset.done` | `Your new password is set. Sign in with it.` |
| `module.kn-identity.reset.again` | `Request a new link` |
| `module.kn-identity.sign-in.password-reset` | `Your password was reset. Sign in with your new password.` |
| `module.kn-identity.verify.heading` | `Verify your email` |
| `module.kn-identity.verify.submit` | `Verify my email` |
| `module.kn-identity.verify.done` | `Your email address is verified.` |
| `module.kn-identity.verify.expired` | `This verification link is invalid, expired or was already used.` |

### How later slices extend this one

| Slice | Adds | Changes nothing of |
|---|---|---|
| 11 Headless portal and self-signup | a self-signed-up `PORTAL` user is verified by redeeming its portal invite (a mailed link) | the purposes, the verification write |
| 05 MFA | a reset completes no sign-in, so MFA still guards the next one; an admin's MFA reset is its own command | the reset |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | The sign-in page has a "Forgot password?" link to a page with one email field; the answer is the same "Check your email" page whatever the address. | `AT/login.html:267`; `A/controller/ForgotPasswordController.java:44-56`; `E/auth/forgot-password.spec.ts:39-52` |
| R2 | Only an `ACTIVE`, non-`SERVICE` account with that email gets a link; it names the tenant and carries the link and its expiry (`user.password_reset`). | `A/service/PasswordResetService.java:120-157`, `:284-299` |
| R3 | A reset link works once, expires after one hour, and a new one replaces the earlier one. | `PasswordResetService.java:53`, `:143-148`, `:217-242` |
| R4 | The new password meets the tenant's password policy and history; a refused password leaves the link usable. | `PasswordResetService.java:187-195`; `E/auth/forgot-password.spec.ts:118-123` |
| R5 | A user without a password yet sets a first one through the same page ("Set your password"). | `PasswordResetService.java:164-170`; `ForgotPasswordController.java:58-69` |
| R6 | A reset clears the forced change, the failed attempts and the lock. | `PasswordResetService.java:199-204` |
| R7 | A reset ends the user's other sessions and refresh tokens, and mails `user.password_changed`. | `PasswordResetService.java:211-212`, `:302-326` |
| R8 | A reset started from an app's sign-in returns to the sign-in form, which resumes the app; opened elsewhere, the page links to the tenant's app. | `ForgotPasswordController.java:85-94`; `E/auth/forgot-password.spec.ts:127-132` |
| R9 | A used, expired or unknown link answers one error page. | `ForgotPasswordController.java:96-99`; `E/auth/forgot-password.spec.ts:134-140` |
| R10 | The mailed link opens only a host that serves the account's tenant, never a host the request chose. | `PasswordResetService.java:247-282` |
| R11 | A user asks for an email verification link (48 hours); opening it marks the email verified, once. | `A/controller/EmailVerificationController.java:35`, `:51-109`; `M/V135__add_email_verification_and_welcome_tracking.sql:8-15` |
| R12 | The verification request answers the same whether or not the address has an account. | `EmailVerificationController.java:58-61` |
| R13 | Requests, resets and verifications are security log entries. | `PasswordResetService.java:150,210`; `EmailVerificationController.java:82,107` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Reset and verification links are claim links** (`PASSWORD_RESET`, `EMAIL_VERIFICATION`), hash-only, minted under the user lock, mailed as sealed intents through the notify port. Today the token is a plaintext UUID in `user_credential.reset_token` and `platform_user.email_verification_token`, and the mail is sent from a thread. | no | README design call 3. Hash-only storage, revocation on user changes (p2/17 R13), the outbox and Notify idempotency come with the machinery. |
| C2 | **The link is `I/claim#<token>` (the fragment)** and the verification link `I/verify-email#<token>`; a `GET` never redeems. Today `/reset-password?token=` and `GET /auth/email/verify?token=` put the token in a query and verification spends it on `GET`. | yes | A query reaches logs and `Referer`; mail scanners prefetch links. |
| C3 | **The tenant is the issuer path's**: the request looks up one tenant's user, and the link is under that tenant's issuer. Today one request mails a link for every tenant where the address has an account, on the request's `Host` when trusted. | yes | 09a Topology 3: every page knows its tenant. R10's host check becomes unnecessary: the URL is built from the configured issuer, never from a request header (p2/17 R4). |
| C4 | **Equal answer in equal time**: the mail is an intent committed in the request's transaction and sent by kn-identity's delivery worker, and the answer waits for the failure floor. Today the mail is queued on a virtual thread, and the lookup's work still differs. | no | Account enumeration by timing (ASVS V6.3.1). |
| C5 | **The same browser resumes its request** by the link's stored `sha256(binding)` (p5/10 D4); any other browser gets the shell's sign-in. Today the saved request lives in the HTTP session. | yes (R8 kept) | One rule for every mailed link. |
| C6 | **One open credential link and one open verification link per user**; a reset request supersedes an earlier reset link and an open invite of a user without a password, never an open admin reset (`link-open`; Craig, 2026-12-12: a lost invite mail is recovered, spec p6/03 C2). Today the reset and the invite share one column, so a reset request replaces an invite, and the verification token is a second column. | no | p2/17 R3, extended by class so that a verification mail never kills a pending reset, and an anonymous request cannot cancel an admin reset (review finding 7); an invite it supersedes is replaced by a link to the same address. |
| C7 | **A reset clears the lock** (R6 kept) and records `account.unlocked`. | yes (audit) | p5/04 C14: every unlock is an audit entry. |
| C8 | **The expired page offers a new link** (`I/forgot-password`). | yes | R9 kept; one step back to recovery. |
| C9 | **Verification is core's `users.emailVerifiedAt`**, cleared by a trigger when the email changes, and stamped by every mailed link's redemption and by JIT creation. Today `email_verified` is a column nothing reads (only anonymization clears it), set only by the verification link, and kept when the email changes. | yes | A verification is a fact about an address: a new address is unverified. One user resource carries it for views, flows and slice 11. |
| C10 | **`email_verified` in userinfo is real.** Today Kelta Next answers `false` always (09a claim decisions). | yes | OIDC clients (and slice 11) need it; the claim was `false` only because nothing verified addresses. |
| C11 | **Verification is asked for by the signed-in user, or an admin for a user** (`POST I/email-verifications`, `202`). Today `POST /auth/email/send-verification` is anonymous and takes any address, so anyone can mail any user. | yes | An anonymous sender is a mail cannon; the users who need verification are signed in or invited. R12's enumeration concern disappears: the caller names a user id it may manage. |
| C12 | **The reset revokes every grant and session of the user** (09b's revoke procedure, `KN_REVOCATIONS` markers), not "other sessions": the redeeming browser has none, since redeeming signs nobody in. | yes | p2/17 §7: no automatic sign-in from a mailed link, so MFA (slice 05) and the password rules guard the next sign-in. |
| C13 | **A tenant switch** `identity.password-reset.enabled` (default true). Today every tenant has the page. | yes | Rule 1: a tenant whose admins manage passwords turns self-service off. |
| C14 | **Grant holders get no reset link** (Q1); they recover through a peer platform admin's admin reset or `kn bootstrap --reset-admin-credential`. | yes | A mailbox must not be the only factor that replaces a platform admin's password (p5/10 C11). |
| C15 | **Audit as structured entries** (p2/11): `password-reset.refused` (reasons `unknown-login`, `inactive-user`, `not-recoverable`, `throttled`, `link-open`; the address only as `actor.login`); `claim-link.created` and `.redeemed` with `purpose`; `password.changed` `via`; `email.verification-requested`; `email.verified` `via`. Today the lines interpolate the raw email. | yes (audit API) | README → Definition of done; log injection. |
| C16 | **Spent links are deleted** after `identity.recovery-link.retention-days` (§10). Today tokens stay in their columns until replaced. | no | Retention. |
| C17 | **Branded pages and mail** (p5/02 C8, C9, C17) and a separate `user.password_recovery` template. Today one `user.password_reset` mail serves both the self-service and the admin reset. | yes | The two mails say different things: only the admin reset has already disabled the password. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `POST /auth/password/reset-request`, `POST /auth/password/reset` (JSON for an external frontend) | Passwords are entered only on the issuer's pages (09a); a tenant frontend signs portal users in by magic link (slice 11). 1 request in 30 days for the whole row. | `A/controller/PasswordController.java:172-192`; inventory `usage.requests30d: 1` |
| `POST /auth/email/send-verification` (anonymous, by address) | C11. | `EmailVerificationController.java:51-84` |
| The request's `Host` as the link's origin; the custom-domain check | C3. Custom domains are later. | `PasswordResetService.java:247-282` |
| The `ipAddress` variable of `user.password_changed` (always `"unknown"`) | Never filled. | `PasswordResetService.java:315-322` |
| The `expiresIn` literal ("1 hour", "48 hours") | `expiresAt` is the variable every identity template uses (p2/17 R9). | `PasswordResetService.java:291-294` |

## 5. Open questions

### Product decisions (taken as recommended under "approve everything and continue on the plan")

- **Q1. Self-service reset for platform admins (grant holders)?** Today any user, platform admins
  included, can reset by mail. *Recommendation:* no. The reset replaces the password from the
  mailbox alone, before slice 05's MFA exists, and a platform admin's account reaches every tenant.
  09a already says no credential flow runs for a grant holder unless a platform admin or that user
  starts it, and an anonymous request proves neither. A grant holder who forgets their password asks
  a peer platform admin for an admin reset (p2/17) or the operator runs `kn bootstrap
  --reset-admin-credential`. The request answers the same page (no enumeration). If yes, the
  `not-recoverable` branch drops the grant-holder test, and slice 05 should require MFA at the next
  sign-in after a grant holder's reset.

### Design calls (recommended; no decision needed unless Craig disagrees)

- **D1. The reset reuses the claim page** rather than a reset page of its own: p2/17 already redeems
  `ADMIN_RESET` there with the epoch fence, history and revocation, and `PASSWORD_RESET` differs only
  in its eligibility (no `force_change` needed; a missing credential is inserted).
- **D2. Verification lives in core**, not in kn-identity: it is a fact about the user's address that
  views, flows, filters and self-signup read, and the user and its email are core's. The write is a
  narrow internal stamp like `lastLoginAt`; the trigger makes a changed email unverified with no
  code path to forget. A kn-identity table keyed by (user, email) would need its own read route for
  every one of those readers.
- **D3. Every mailed link verifies**, so invited and reset users are verified without a second mail,
  and the verification link is only for users who never redeemed one (federated users without JIT,
  users whose email changed).
- **D4. The switch is a setting, not an `auth-methods` member**: it gates one page of the password
  kind and has no other shape; the method catalog stays the list of ways to sign in.
- **D5. No reset auto sign-in.** The user signs in with the new password, so the next sign-in runs
  every step (expiry, MFA later) and the reset path cannot become a sign-in that skips them.

## 6. Test map

`recovery` = `acceptance/auth/tests/password-recovery.spec.ts` (`forSlice('p5/03')`): the cases under
`P5.03 password recovery › <reset|verify> ›`, 33 in all. They typecheck and list; none has run
against a stack.

| Rule | Test | Where |
|---|---|---|
| R1, C13 | `recovery › reset › the sign-in page links to the forgot-password page`; `recovery › reset › the switch hides the link and the page` | black-box |
| R1, R12, C4 | `recovery › reset › the request answers the same page for every address` (known, unknown and inactive: one body, one header set); `recovery › reset › a malformed email answers the invalid notice`; `kn_identity::it::recovery::request_answers_after_the_floor_whatever_the_outcome` (a contended known address included), `::no_reason_reaches_the_answer_or_a_log_line`, `::a_tenant_over_its_hourly_budget_mints_nothing` | black-box; kn-identity |
| R2 | `recovery › reset › only a recoverable user gets a link` (inactive, portal); `kn_identity::it::recovery::a_user_without_the_password_method_gets_no_link`, `::a_federated_user_without_a_password_gets_no_link` | black-box; kn-identity |
| R2, R10, C3, C17 | `recovery › reset › the mailed link is the claim page of this tenant's issuer` | black-box |
| R3, C6 | `recovery › reset › a link works once`; `recovery › reset › a new request supersedes the earlier link`; `recovery › reset › a request supersedes an open invite`; `recovery › reset › an open admin reset is not superseded by a request`; `kn_identity::it::recovery::{a_request_supersedes_an_open_invite, a_request_never_supersedes_an_admin_reset}`; `recovery › reset › the fourth request in the window sends nothing`; `kn_identity::it::recovery::parallel_requests_mint_at_most_the_window` | black-box; kn-identity |
| R3 | `kn_identity::it::recovery::an_expired_reset_link_is_refused` (clock) | kn-identity |
| R4 | `recovery › reset › a password the policy refuses leaves the link usable` | black-box |
| R5 | `recovery › reset › a user without a password sets a first one` | black-box |
| R6, C7 | `recovery › reset › a reset unlocks a locked-out user` | black-box |
| R7, C12 | `recovery › reset › a reset ends every session and refresh token` (and mails the changed notice); `kn_identity::it::recovery::a_reset_writes_markers_for_live_access_tokens`, `::a_reset_revokes_every_refresh_token` (the refresh grant answers `invalid_grant`), `::a_sign_in_proven_before_a_reset_commits_no_session` | black-box; kn-identity |
| R8, C5 | `recovery › reset › the same browser returns to its pending sign-in`; `kn_identity::it::recovery::another_browser_gets_the_shell_link` | black-box; kn-identity |
| R9, C8 | `recovery › reset › a used or unknown link answers one page with a new-link link` | black-box |
| R13, C15 | `recovery › reset › every outcome is an audit entry`; `kn_identity::it::recovery::the_email_is_actor_login_only` | black-box; kn-identity |
| C1 | `recovery › reset › a verification link never sets a password`; `recovery › verify › a reset link never verifies`; `recovery › reset › a reset link is refused after an email change`; `kn_identity::claim::tests::reset_and_verification_links_store_only_the_hash`, `::the_claim_page_redeems_only_credential_purposes`; `kn_identity::it::recovery::a_user_change_revokes_an_open_reset_link`, `::the_switch_is_checked_at_redemption` | black-box; kn-identity |
| C3 | `recovery › reset › another tenant's issuer refuses the link`; `recovery › verify › another tenant's user cannot be asked for` | black-box |
| C14, Q1 | `kn_identity::it::recovery::a_grant_holder_gets_no_link` | kn-identity |
| C16 | `kn_identity::it::recovery::spent_links_are_deleted_after_retention` | kn-identity |
| C17 | `kn_notify::template::tests::recovery_and_verification_templates_render_the_brand` | kn-notify unit |
| R11, C2 | `recovery › verify › a user verifies their own email`; `recovery › verify › opening the link verifies nothing until the post` | black-box |
| R11 | `recovery › verify › a verification link works once` | black-box |
| C9 | `recovery › verify › a reset verifies the email`; `recovery › verify › an email change clears the verification`; `recovery › verify › a verification link is refused after an email change`; `recovery › verify › emailVerifiedAt cannot be written through the API`; `kn_core::authz_it::users::email_change_clears_verification_in_every_write_path`; `kn_core::authz_it::internal::email_verification_stamps_only_the_current_email`, `::email_verification_needs_kn_identitys_system_call`; `kn_core::authz_it::federated_users::a_jit_user_is_verified_only_on_the_id_tokens_claim` (an `asserted` provider's user starts unverified); `kn_identity::it::recovery::only_an_accepted_intent_stamps`, `::parallel_verification_posts_redeem_once` | black-box; kn-core; kn-identity |
| C10 | `recovery › verify › userinfo reports the verification` | black-box |
| C11 | `recovery › verify › only the user or a manager may ask`; `recovery › verify › an already verified email is refused`; `recovery › verify › a PAT cannot ask`; `kn_identity::it::recovery::a_tenant_manager_may_ask_for_a_member` (a manager who is not a platform admin) | black-box; kn-identity |
| C6 | `kn_identity::it::recovery::a_verification_link_never_supersedes_a_reset_link` | kn-identity |
| C9 (shell) | `kn-shell src/account/verifyEmail.test.tsx › shows the status and sends a verification` | kn-shell unit |
| C11 (admin action) | `kn-shell mfe/setup/src/core/userDelivery.test.tsx › sends one verification after the confirm and shows it as queued`, `› a verification refused with …`, `› offers the verification only while the email is not verified`, `› requires MANAGE_USERS …`; `acceptance/ui › P5.03 setup verification action › an admin sends one verification email for an unverified user, only after the confirm` | kn-shell unit; black-box |

kn-identity's `docs/asvs.json`: V6.3.1 (enumeration) gains `request_answers_after_the_floor_whatever_the_outcome`;
V6.4.x (credential recovery) gains the black-box reset cases and
`reset_and_verification_links_store_only_the_hash`; V7.4.x (session termination after a credential
change) gains `a reset ends every session and refresh token`.

## 7. Contracts touched

kn-protocol (first, rule 9):

- `openapi/identity/oidc.yaml`: userinfo's `email_verified` becomes a boolean (no `const`);
- `openapi/identity/` (the kn-identity JSON:API document): `POST I/email-verifications` and its
  `email-verifications` resource; the error code `EMAIL_ALREADY_VERIFIED`;
- `openapi/internal/` (core's internal routes): `POST /internal/users/{userId}/email-verifications`
  (the `Kn-System-Call` requirement);
  the principal's `emailVerified`;
- `packages/core/collections/users.json`: `emailVerifiedAt` (`systemMaintained`);
- `modules/kn-identity/package/platform/setting-definitions.json` (the nine settings);
  `modules/kn-identity/package/records/ui-messages.json` (the copy keys); `kn-module.json`;
- `modules/kn-notify/package/records/message-templates.json` (`user.password_recovery`,
  `user.email_verification`), its `kn-module.json`;
- the `event-types` rows `password-reset.refused` (its five reasons; coalesced), `email.verification-requested`,
  `email.verified` (`via`: one of the six mailed purposes), and `via` on `password.changed` and
  `account.unlocked`, with their attribute schemas.

kn-core: the field, its trigger (a migration), the internal route and its route-table snapshot, the
principal, the `federated-users` create's stamp, the user detail view's action and its copy.
kn-identity: the link in the password section; the routes `I/forgot-password`, `I/verify-email`,
`I/email-verifications` (and its preflight) and their snapshot, and its package route
`identity.email-verifications` (`POST`, `OPTIONS`, auth `required`, kn-protocol
`modules/kn-identity/package/routes.json`, module 1.14.0), without which the edge forwards it
through the public `identity.tenant` route with no assertion; the purposes
(`migrations/<next>_recovery_links.sql`: the `purpose` checks of `claim_link` and
`delivery_intent`, the open-link index by class); the redemption branch for `PASSWORD_RESET`; the
stamp after every mailed link's redemption; userinfo; the cleanup task's purposes. kn-shell: the
account page's email row. kn-notify: the two templates.

## 8. Docs to update

- kn-identity `CLAUDE.md` (the package map: `recovery`, the verification stamp) and `.claude/docs/`
  (`claim-links.md`: the purposes and the two classes; `pages.md`: the forgot-password and verify
  pages; `oidc.md`: `email_verified`); `docs/asvs.json`.
- kn-core `docs/` (users: `emailVerifiedAt`; internal routes).
- kn-shell `CLAUDE.md` (the account page's email row).
- kn-dev: this status line; `specs/p5/README.md` (row 03's status); `specs/p5/02-sign-in-methods.md`
  → How later slices extend (the link lands); `specs/p1/09a-identity-core.md` claim decisions
  (pointer: `email_verified` is real from p5/03); `specs/p2/17-invites-admin-reset.md` §4 (pointer:
  public forgot password is p5/03); `acceptance/auth/README.md`; the two inventory rows' notes.

## 9. Review dispositions

An independent reviewer read the spec and its cases on PR #663 (2026-11-18). Each finding and what
changed:

| Finding | Disposition |
|---|---|
| 1. high: nothing stops `I/claim` from redeeming an `EMAIL_VERIFICATION` link, which a manager may ask for, so it would set a password | Reset step 1: the claim page redeems exactly `FIRST_PASSWORD`, `ADMIN_RESET`, `PASSWORD_RESET`; any other purpose answers "Link expired", unspent; verify step 1 the reverse. Cases `a verification link never sets a password`, `a reset link never verifies`; unit `the_claim_page_redeems_only_credential_purposes`. |
| 2. Lower-cased typed email against an exactly compared stored email | Request step 4: core stores emails lower-cased (p1/06's `CHECK`), and the link's `login` is the stored email, never the typed text. No mixed-case address can exist, so no case is added. |
| 3. Parallel posts for a known address queue on the user lock past the floor | Request step 4: a bounded try of the lock (`identity.password-reset.lock-wait-ms`); not taken is `throttled`. The floor test includes a contended address. |
| 4. A sign-in that verified the old password before the reset commits | Reset step 4: the sign-in's `Proven` transaction re-reads the hash under the same user lock (09a's guard), so it fails after a reset; `a_sign_in_proven_before_a_reset_commits_no_session`. |
| 5. A federated user without a password would get one from the mailbox | Terms (recoverable): such a user is not recoverable; `a_federated_user_without_a_password_gets_no_link`. No tenant opt-in until a tenant needs one. |
| 6. `emailTrust: asserted` would mark an unverified address verified | Which links verify: JIT stamps only on the ID token's `email_verified: true`; the core test renamed. |
| 7. An anonymous request supersedes an admin's invite or reset link | Request step 4: an open `ADMIN_RESET` link (or `FIRST_PASSWORD` link of a user with a password) answers `link-open` and mints nothing; C6; case `an open admin reset is not superseded by a request`. Revised 2026-12-12 (Craig): an invite of a user without a password is superseded, since the new link goes to the same address; case `a request supersedes an open invite`. |
| 8. "Mailed" defined by purpose; a cancelled intent would stamp | Terms (mailed link): an intent in state `ACCEPTED`; the verification link is revoked only after a `204` stamp; `only_an_accepted_intent_stamps`. |
| 9. Integrity cases missing: email change, another tenant | Cases `a reset link is refused after an email change`, `a verification link is refused after an email change`, `another tenant's issuer refuses the link`, `another tenant's user cannot be asked for`. |
| 10. `email.verified` with `via: PASSWORD_RESET` was not in the contract | Which links verify: every stamp records `email.verified` with `via` the purpose; §7 lists the values. |
| 11. Parallel verification posts | Verify step 4: a conditional redeem; the loser answers the expired page; `parallel_verification_posts_redeem_once`. |
| 12. Open reset links outlive the switch | Reset step 3 re-checks `identity.password-reset.enabled`; `the_switch_is_checked_at_redemption`. |
| 13. PATs survive a reset and nothing says so | Reset step 6: `#tokens-notice` with a link to the tokens page. PATs stay unrevoked (p2/17 §7). |
| 14. The internal write trusted any `KN_INTERNAL_TOKEN` holder | The write needs kn-identity's `Kn-System-Call` too; `email_verification_needs_kn_identitys_system_call`. |
| 15. Tenant-wide mail and audit volume | `identity.password-reset.tenant-max-per-hour`; `password-reset.refused` coalesces like `sign-in.failed`; `actor.login` is at most 320 characters by step 2. |
| 16. Scanners that run scripts; headers of re-renders | The verify page never submits itself; `no-store` and `no-referrer` on `I/claim`, `I/verify-email` and their re-renders. |
| 17. The command's self branch ignored the tenant | The self branch compares tenant and user. |
| 18. Cases that could pass for the wrong reason | Refusal audits are matched by the address or the user id (`support/recovery.ts` `refusal`); the portal branch snapshots its mail first; every "nothing sent" check first waits for the refusal's audit entry, which is written in the request's transaction, before it checks the mailbox. The manager case's admin may also be a platform admin; the plain manager path is `a_tenant_manager_may_ask_for_a_member`. |
| 19. Coverage gaps: password method not offered, refresh `invalid_grant`, the changed notice, the compared answers | `a_user_without_the_password_method_gets_no_link` and `a_reset_revokes_every_refresh_token` (kn-identity: the suite's client keeps its refresh token in a cookie); the session case waits for the changed notice; the same-page case compares the inactive answer and the header names too. |
| 20. Where the sign-in page gets its notice and login | Reset step 6: written into the pending request's KV record under the binding match, never from a query. |

## 10. Build notes (2026-11-18)

What the build changed in this spec, and why:

- **Resume after a reset** (Reset step 6). The spec wrote the notice into the old pending request's
  KV record. Authorize always makes a new pending request from the `authorize_url`, so a flag on
  the old record would never reach the sign-in page. The link stores the old request's key and
  `sha256(binding)`; at redemption, when that request is still open and bound to this browser's
  cookie, kn-identity writes a reset notice `r.<binding>` (tenant, login, expiry) in
  `KN_IDENTITY_PENDING`. Authorize takes it (once) for the cookie it reads and sets
  `Pending.password_reset` and the login hint. Never from a query parameter (finding 20 holds).
- **Retention setting.** `identity.recovery-link.retention-days` (platform scope, default 30,
  1–365) deletes spent and expired `PASSWORD_RESET` and `EMAIL_VERIFICATION` links and their
  intents, and since 2027-01-01 (ops/simplification stage 1) redeemed and revoked `FIRST_PASSWORD`
  and `ADMIN_RESET` links, which no task deleted. One task, `link cleanup`, runs this and p5/10's
  `identity.sign-in-link.retention-days`.
- **Admission.** Core's `identity-security` admission gains the action `EMAIL_VERIFICATION`: the
  caller's own user in the same tenant is allowed without `MANAGE_USERS`; another tenant is always
  refused; otherwise `MANAGE_USERS` or the platform admin, as for the other commands.
- **The lookup.** A forgot-password request reads the user with core's lookup `anyStatus` (it
  answers `status` and `emailVerified`), so an inactive user is told apart from an unknown one in
  the audit, never in the answer.
- **The stamp** carries `KN_INTERNAL_TOKEN` and a `Kn-System-Call` signed per call with
  kn-identity's ring key over the body (kn-jose `system_call`, as for port calls), bound to the
  tenant; core answers `204`, `404` or `409` `EMAIL_CHANGED`.
- **Verification links are their own class**: `cancel_links` (a credential change, a new invite or
  reset) never revokes an open `EMAIL_VERIFICATION` link; only a `204` stamp, an email change or
  a newer verification link does.
- **Shell copy keys** are `shell.account.email.*` (kn-shell's namespace), not `account.email.*`.
- **The admin record action** "Send verification email" (`core.users.verify-email`) was left out
  of #666 and built on 2026-12-06 (The account page, above): `@kn/shell-api`'s `Issuer` gained
  `requestEmailVerification`, the setup bundle's delivery dialog a third command, and the seeded
  `core.users.detail` view the action after Reset password.

