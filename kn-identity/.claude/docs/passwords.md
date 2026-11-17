# Passwords

## Stored schemes (`password::verify`)

- `{argon2}` + an argon2id PHC string: what Kelta Next writes (`identity.password.argon2`
  parameters). Spring's `Argon2PasswordEncoder` reads it.
- `{bcrypt}$2a|b|y$…` and bare `$2a|b|y$…`: today's hashes, verified and rehashed to argon2id
  at the next successful sign-in. The rehash is a compare-and-set on the old hash, so it never
  overwrites a password changed meanwhile.
- Anything else never matches.

## Equal work, equal timing

Every sign-in check (`Hasher::check`) does one argon2id and one bcrypt verification, whatever
the outcome: unknown login, no credential, locked credential, wrong password. A failure then
waits until `identity.sign-in.min-failure-ms` plus 0–50 ms of jitter after the request started.
`it::failure_timing_is_equal` runs 200 attempts of each kind concurrently and checks that the
p99 work stays under the floor and the trimmed means agree within 10 ms; it runs alone
(the root `.config/nextest.toml`). p99 is the bar, not every attempt: on a CPU-throttled CI runner (a
pod's CFS quota, neighbours on the node) a hash or a pool's first connection now and then outlasts
the floor, and that attempt answers `Unavailable` at the floor by design. So at most 1 % of a
kind's attempts may overrun, and their answers count in the means. One untimed attempt per kind
opens the pool's connections first. `it::concurrent_failures_all_count` checks counting, not
timing, so it runs on a 3 s floor. The hashing crates build at `opt-level = 3` in dev and test profiles
so debug builds stay under the floor.

The hashing pool has half the CPUs as workers; `identity.password.hash-queue` bounds the
waiting requests (a full queue answers `503`).

Since spec p2/11 the floor belongs to the detached attempt (`audit::attempt`) and every failure
writes its outcome under it: `audit.md`.

## Lockout

`identity.password.lockout-threshold` consecutive failures lock the credential for
`identity.password.lockout-duration-seconds`. Failures are counted by one atomic `UPDATE` of
the credential row (`sql::count_failure`, not under the user lock), so concurrent failures all
count. A locked attempt is not counted and does the same work. A
success resets the count; an expired lock starts fresh.

## New-password rules (`password::policy`)

Length (`identity.password.min-length`, default 15; `max-length` 128), the common-password list
(`identity.password.dictionary-check`: a whole-value match ignoring case), and personal data
(`identity.password.personal-data-check`: no 3-character segment of the email's local part or
the display name). Today's messages are kept.

`data/common-passwords.txt` is data of the package (not a setting). Its header names its
sources: the NCSC's top 100,000 of the Pwned Passwords corpus (via SecLists). Replace it only
with a list of the same kind and update the header.

## The shared check (`oidc::signin::check_credential`)

Sign-in, direct login and both password changes run one check: read the credential (an unknown
login reads `NO_USER`), one argon2id and one bcrypt computation, count a wrong password of a
credential that is not locked. A match writes nothing; the caller decides. Sign-in
(`check_password`) resets the count and rehashes; a password change writes the new hash. A full
hashing queue is `Busy` (`503` with `Retry-After: 1`), never a failure.

(review finding 7) Sign-in's write runs under the user lock. After a match `check_password`
opens a `TenantTx`, takes the lock and re-reads the credential `FOR UPDATE`
(`sql::credential_for_update`). A hash that changed since it was verified (a password change, a
claim, another rehash) fails the attempt as `Checked::Failed`: the same answer as a wrong
password, padded to the failure floor, and counted as nothing. Otherwise it resets the count and
rehashes, and answers `Checked::Ok` with the open transaction (`signin::Proven`: the
transaction, the lock and its `now()`). The caller writes under that lock, then commits: the
sign-in form takes the pending request and writes the new session (`signin::start_session` →
`session::create`); direct login inserts its grant. A password change or a sweep, which ends
sessions and grants under the same lock, therefore either ran before the re-check or sees what
the sign-in wrote. A flagged credential commits the reset at once (`Checked::MustChange`).

## Self-service change (`password::change`, `POST I/auth/password/change`)

Spec p1/09b → Password change (self-service); kn-protocol `openapi/identity/account.yaml`.

1. **Authentication** (every refusal `401` `UNAUTHORIZED`, detail `Invalid or expired JWT
   token`, `WWW-Authenticate: Bearer error="invalid_token"`): a bearer in the `Authorization`
   header verified like userinfo's (`verify_bearer`); a live grant whose grant token has that
   `jti` and whose user is `sub` (`sql::live_grant_of_access`); the principal `ACTIVE`; the
   lookup by its email the same user; the grant no older than the user's (principal and lookup)
   or the tenant's `statusChangedAt`. The session cookie, a query or form `access_token`, an ID
   token and another tenant's token are refused.
2. **Body** (`web::create_attributes`, spec p2/40 rule 6): `INVALID_PAYLOAD` for a body that is
   not JSON or has no `data` object; `409` `TYPE_CONFLICT` for a `data.type` other than
   `password-changes` (`required` when it is missing), `403` `CLIENT_ID_UNSUPPORTED` for any
   `data.id` (pointers `/data/type`, `/data/id`); then `required` / `type` field errors for a
   missing, empty or non-string attribute.
3. **Current password** with the shared check; wrong, locked and missing answer the same `400`
   `CURRENT_PASSWORD_INVALID` after `identity.sign-in.min-failure-ms`.
4. **New ≠ current** (`VALIDATION_FAILED` "Password was recently used"), then the rules (one
   `VALIDATION_FAILED` per failed rule, pointer `/data/attributes/newPassword`).
5. **Write**, in one `TenantTx` under the user lock: the caller's grant re-read
   (`sql::grant_is_live`, `revoked_at IS NULL`, `FOR UPDATE`; a revoke that committed since
   step 1 answers `401`, review finding 2); `sql::change_password` (the rehash guard
   on the hash read; zero rows is `409` `CONFLICT` "Your password changed meanwhile. Try
   again.", nothing counted), `password_set_at = now()`, count and lock reset, `force_change`
   cleared; every grant of the user except the caller's revoked (`password-change`); every
   session key of the user purged, the caller's included. Then `201` with the `password-changes`
   resource (`id` a new UUIDv7, attribute `changedAt` RFC 3339; spec p2/40 A22): no `Location`
   and no `links`, since a change has no read URL.

A JSON:API route (spec p2/40 D1): `routes::table` adds it with `post_api` and kn-jsonapi's
`Policy::NONE`, so before the handler resolves the tenant or reads the bearer, negotiation
answers `406` (`Accept`), `415` (a `Content-Type` other than `application/vnd.api+json`, or with
a parameter other than `ext`/`profile`) and `400` (any query parameter). Those answers come from
kn-jsonapi's layer without the CORS and security headers below. Errors use `web::api_errors`
(kn-jsonapi's renderer, `ErrorObject`): every document has `jsonapi.version` `1.1`, every error
`meta.requestId` (kn-service's `RequestId`: the edge's `X-Request-Id` when valid, else a UUIDv7;
kn-service's request-id layer echoes it as a header) and, without a `source`, `meta.path`.
Every answer is `application/vnd.api+json`. Answers carry
the page security headers (`no-store`) and userinfo's CORS (`identity.cors.allowed-origins`, no
credentials). Its preflight is `OPTIONS I/auth/password/change` (`crate::preflight`): a listed
origin gets the CORS headers, `Access-Control-Allow-Methods: POST` and
`Access-Control-Allow-Headers: Authorization, Content-Type`.

## Forced change at sign-in (`password::forced`)

`kn bootstrap`'s password is stored with `force_change = true`; nothing else sets the flag in
Phase 1, and only a password change clears it.

- **Sign-in** (`POST I/login`): the correct password of a flagged credential is
  `Checked::MustChange`. No session, no code, no login recorded. The pending request is taken
  (a purge at the revision read), a change ticket is stored, and the change form answers `200`.
  An anonymous browser cookie is set again for the ticket's lifetime.
- **Ticket**: `KN_IDENTITY_TICKETS` key `t.<sha256(ticket)>`; the value (`forced::Ticket`) holds
  the tenant, the user, the login, the taken pending request, the browser binding and
  `expiresAt` (TTL `identity.authorize.pending-ttl-seconds`). The ticket itself is only in the
  form's hidden `change_request`.
- **Form** (`templates/change-password.html`): today's markup, with `form-action 'self'` and the
  origin of the ticket's `redirect_uri` (the completed change redirects to the client).
- **`POST I/change-password`**, in order: an unknown, used, expired or other-tenant ticket
  restarts `authorize_url` (09a's R9 check, else "Sign-in error"); a cookie that does not hash
  to the ticket's binding is "Sign-in error" `400` with nothing checked; then each failure
  re-renders the form with the same ticket: confirmation mismatch, the shared check ("Current
  password is incorrect.", padded), new = current, the rules (joined with "; "), a rehash-guard
  miss ("Your password changed meanwhile. Try again.", nothing counted, the ticket kept).
- **Success**, in one `TenantTx` under the user lock: the guarded write, then the ticket taken
  at its revision (another request used it: roll back and restart), every grant revoked
  (`password-change`), every session purged, then the new session written
  (`signin::start_session`, review finding 7); commit; `password.forced_change_completed`. Then
  the sign-in finishes as 09a's (`signin::finish_sign_in`: the login recorded, a code, `303` to
  the client with the session cookie).
- **Direct login** of a flagged credential with the right password: `403`
  `credentials_expired`, no token, not counted.

`security` lines: `password.changed`, `password.forced_change_completed`,
`password.change_refused` (reason class only: `current-password`, `reused`, `rule`,
`confirmation`, `conflict`), and `session.ended` (reason `password-change`).

No password expires: a password stays valid until the user changes it or it is reset (ASVS 5.0
V6.2.10). The forced change above applies only to the bootstrap password, a first-use secret.
