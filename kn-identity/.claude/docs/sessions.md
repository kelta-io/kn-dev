# Browser sessions, end-session and the status sweeps

Spec: kn-dev `specs/p1/09b-identity-sessions.md` → Browser sessions, End-session (and its Sign-out
confirmation, P4/C20), Ending access, Missed events. Code: `session.rs`, `oidc/logout.rs`, `sweeps.rs`, `store/kv.rs` (listing),
`clients::post_logout_allowed`, `wiring::{dispatcher, tenant_sweep}`.

## The session value and its two limits

`KN_IDENTITY_SESSIONS` key `u.<tenantId>.<userId>.<sha256(cookie id)>`, value
`{publicSid, authTime, acr, userType, createdAt, touchedAt, expiresAt}`. A value without
`touchedAt` does not parse, so it is no session.

- **Absolute:** `expiresAt` = sign-in + `identity.session.max-age-seconds`; nothing moves it.
- **Idle:** valid while `now < touchedAt + idle`, where `idle` is the tenant's
  `identity.session.idle-timeout-seconds` **read at use** (`session::read(kv, key, now, idle)`).
  A shorter limit applies to live sessions at once.
- The KV TTL, min(idle, `expiresAt` − now) (`Session::ttl`), is cleanup only. Every read checks
  both limits from the value.
- Readers: the authorization endpoint (`authorize::run`) and code redemption (`token::redeem`,
  under the user lock). Both use `session::read` with the tenant's idle value.

## Touch

Only the authorization endpoint touches (`session::touch`), and only when
`now − touchedAt ≥ idle / 10`. The write is `Kv::update`: a raw publish with
`Nats-Expected-Last-Subject-Sequence` (the revision read) and `Nats-TTL`. On a wrong sequence it
re-reads and retries once, writing only if the re-read is live with the same `publicSid` and
`expiresAt`; a second conflict gives up and uses the session as re-read. A missing key answers
`None` ("no session"): a touch never creates a key, so it cannot bring back a session a
sign-out purged. A KV failure is `503`. Refresh, userinfo and the token endpoint never touch.

## Listing and ending

- `session::list(kv, tenant, user, now)`: `Kv::keys` on `u.<tenantId>.<userId>.>` (NATS: an
  ordered push consumer, headers only, last per subject, skipping delete and purge markers),
  then a read of each value. It is bounded by `identity.kv.timeout-ms` like every KV call
  (`Listing::User`). Used only by end-session, password change and the sweeps, never on a hot
  path.
- `session::users_with_sessions(kv, tenant)` lists `u.<tenantId>.>` through
  `KvStore::tenant_keys` (`Listing::Tenant`). (review finding 1) A tenant-wide listing reads
  every session key of the tenant, so it has its own bound: the constant
  `kv::TENANT_LISTING_TIMEOUT` (20 s), or `identity.kv.timeout-ms` when that is longer. **A
  constant, not paging:** the listing is one ordered consumer, and 20 s stays under the sweep
  consumers' 30 s `ack_wait` (the tenant rule sends a progress ack just before it). A tenant whose
  listing still times out is a failed tenant of that sweep run (below).
- `session::purge(kv, &tx, &lock, key)` ends a session: the key must be the locked user's and
  the lock this transaction's. The purge is unconditional (no expected sequence), inside the
  transaction that revokes the grants, before its commit (Q12). A KV failure rolls back and
  answers an error; a retry finishes it. It is the only way to purge a session:
  `KvStore::remove` and `KvStore::take` refuse `Bucket::Sessions` (fail closed, `503`), and
  `KvStore::purge_session` needs a `&UserLock` (`locking.md`).
- `session::create(kv, &tx, &lock, key, &session, ttl)` starts one the same way (review finding
  7): sign-in and the forced change write the new session under the user lock, before the
  commit of the transaction that proved the password (`passwords.md`), so a password change or
  a sweep either ends it or ran before the sign-in re-checked the hash.
- A session that fails the user check is purged under the user lock too: code redemption purges
  it inside its own locked transaction (`token::redeem`); the authorization endpoint opens a
  `TenantTx`, takes the lock and purges, only in that rare branch (`authorize::purge_dead_session`).

## End-session (`GET`/`POST I/connect/logout`)

`oidc/logout.rs`. Every check runs before any effect; each refusal is the `400` "Sign-out error"
page (`p#error`, `form-action 'none'`), never a redirect:

1. body or query over `identity.authorize.max-request-bytes`; any repeated parameter;
2. `id_token_hint` missing or empty: the sign-out confirmation below instead of steps 3–5;
3. the hint fails `verify_hint`: the provider's keys, no `typ` header (an `at+jwt` access token
   is refused), `iss` = `I`, a UUID `sub`. Expiry is ignored and a revoked grant does not matter
   (Q19);
4. `client_id` sent and not in the hint's `aud`. The client is `client_id`, else `azp`;
5. `post_logout_redirect_uri` sent and refused by `clients::post_logout_allowed`.

`post_logout_allowed`: no rule refuses every URI (the CLI). Both rules need an absolute
`http(s)` URI with no userinfo or fragment, and refuse 09a's ambiguous spellings (upper-case
scheme or host, default port, trailing dot, backslash, `%2F`/`%5C`/`%2E`, dot segments). The
parser must spell the URI as sent, except that an empty path may lack its `/`. `exact` compares
raw strings with `postLogoutRedirectUris`; `redirect-origin` matches the origin of any
`redirectUris` or `postLogoutRedirectUris` entry. Kn-dev spec p9/10 R27: a first-party
`origin-tenant-callback` client whose rule is `redirect-origin` (the shell) also takes any path
and query on `https://<host>` of an `ACTIVE` custom host of the issuer's tenant
(`oidc::redirect::post_logout_node`); the confirmation and the "did not finish" page are then
branded by that host's node (R29, `logout::sign_out_pages`). Another tenant's host is refused.

The effect (`logout::end`) is one `TenantTx` under the user lock of the hint's `sub`:

- list the user's sessions;
- end the hint's `sid` session (found by listing, so a cross-site `POST` without the cookie
  still ends it) and the browser's own cookie session when it is the same user's. A cookie key
  missing from the listing is purged anyway;
- revoke `Selector::Session(sid)` (`sign-out`) for the hint's `sid` and each ended session's
  `sid`;
- purge the keys, commit;
- log `security` `end_session.completed` (tenant, user, client, `sid`s, grants), never the hint;
  `session.ended` goes on the audit queue before the purge, only when something ended
  (spec p2/11; a replayed hint emits nothing).

A purge or commit failure answers `503` "Sign-out did not finish. Try again." with
`Retry-After: 1`. Success is a `302` to the URI (plus `state`), or the `200` "Signed out —
Kelta Platform" page (`p#message`, `form-action 'none'`).

Cookies (`logout::clears_cookies`) are cleared only when the session cookie holds an anonymous
id or a session of the hint's `sub`. Then both go: the session cookie (`Max-Age=0`) and the
refresh cookie. Another user's session cookie, an unreadable one or none: no `Set-Cookie`
(finding 12).

### Sign-out confirmation (no `id_token_hint`; P4, C20)

RP-Initiated Logout §2: without a hint the OP asks the user. Nothing ends until this browser
confirms.

- **Checks** (`logout::check`, before any page; each refusal is the `400` page): step 1; a
  `post_logout_redirect_uri` needs a `client_id` (§3: nothing else ties the URI to a client) and
  must pass that client's post-logout rule. A `client_id` alone is not checked.
- **The page** (`logout::ask`): `200` "Sign out — Kelta Platform", `p#message` "Do you want to
  sign out?", one form posting the hidden `logout_request` to `I/connect/logout/confirm`,
  `button#submit` "Sign out", no cancel control. The CSP has `frame-ancestors 'none'` and
  `form-action 'self'`, plus the post-logout URI's origin when there is one (Chromium applies
  `form-action` to the redirect after the post, finding 15).
- **The ticket**: `l.<sha256(ticket)>` in `KN_IDENTITY_TICKETS` (`logout::SignOutTicket`: tenant,
  the browser binding, `client_id`, the checked URI, `state`, `expiresAt`), TTL
  `identity.authorize.pending-ttl-seconds`. The binding is the SHA-256 of the tenant's session
  cookie; a browser without one first gets an anonymous id, as the sign-in form does. An
  anonymous cookie is set again for the ticket's lifetime; a session cookie is left alone. A KV
  failure is `503` "Sign-out did not finish".
- **`POST I/connect/logout/confirm`** (`logout::confirm`): `logout_request` goes straight into a
  `Secret<String>` (`web::take_secret`); the body is never logged. An empty, repeated, unknown,
  used or expired ticket, or another tenant's, is the `400` page "The sign-out request expired or
  is not valid."; a cookie that does not hash to the binding (no cookie: a cross-site post) is
  "This sign-out request belongs to another browser." Neither spends the ticket. Then the ticket
  is taken at the revision read, and a session cookie runs `logout::end` with no `sid` and
  `confirmed: true`: the cookie user's lock, that one session's grants revoked (`sign-out`), its
  key purged, commit, `security` `end_session.completed` with `confirmed=true`. An anonymous
  cookie ends nothing (the same line, without a user). A purge or commit failure is `503`; the
  ticket is already spent, so the user starts again. Success clears both cookies, then `302` to
  the ticket's URI with `state`, or the "Signed out" page.

## Ending access on status changes (`sweeps.rs`)

The rule: a grant or session created before its user's or tenant's last `statusChangedAt` is
dead. `sweeps::end_user(state, tenant, user, cutoff, reason, list_sessions)` applies it for one
user in one `TenantTx` under the user lock:

- revoke `Selector::User` or `Selector::UserCreatedBefore(statusChangedAt)`;
- when `list_sessions`, list the user's keys and purge each one the cutoff names, plus dead
  ones;
- commit through `Revocations::commit`;
- log `security` `session.ended` and count `identity_sessions_ended_total{reason}`.

| Path | Trigger | What ends |
|---|---|---|
| User rule (`sweeps::user_rule`, `apply_user_rule`) | `kn.inval.principal.<userId>` on 09a's durable consumer `kn-identity-claim-links` (`claim::run_revocations`), and the gap sweep | `404` or not `ACTIVE`: everything (`user-inactive`). `ANONYMIZED` (kn-dev spec p9/12 R50): everything (`user-anonymized`), and in the same transaction `sql::erase::anonymized` deletes every credential and capability of the user (below). `ACTIVE`: what predates `statusChangedAt`; the session listing is skipped when the change is older than now − the **platform** `identity.session.max-age-seconds` (finding 21). Then 09a's claim-link rule (`claim::revoke_for_event`). |
| Tenant rule (`sweeps::tenant_rule`) | `kn.config.tenants.>` on the durable work consumer `kn-identity-tenant-sweep` (`sweeps::run_tenant_sweep`, task `tenant sweep`); `/internal/tenants/{id}` read per event | `404` or not `ACTIVE`: everything of every user (`tenant-inactive`). `ACTIVE`: what predates `statusChangedAt`. Users: those with an unrevoked grant the cutoff names (`sql::grant_holders`), plus the users of `u.<tenantId>.>`. One `end_user` per user, under that user's lock. |
| Tenant part (`sweeps::tenant_part`) | a `reloaded` delivery of `tenants`: `wiring::dispatcher` calls `Notify::notify_one` after the registry reloads, and the tenant-sweep task runs it | the tenant rule for every tenant of the registry, from the registry's values |
| Gap sweep (`sweeps::gap_sweep`) | each start of the restartable `claim-link revocations` task (start, reconnect, consumer error); it runs **beside** the invalidation consumer, which is created first (review finding 1) | the tenant rule for every registry tenant; then, for each routable one, the user rule for every user with an unrevoked grant whose `expires_at` is ahead plus every user with a session key, at most 8 principal reads in flight (`PRINCIPAL_READS_IN_FLIGHT`); then 09a's claim-link sweep |

### An anonymized user (kn-dev spec p9/12 R50)

Core's purge anonymizes a user (`status` `ANONYMIZED`, personal attributes null) and enqueues
`kn.inval.principal.<userId>`. The user rule, finding `ANONYMIZED`, ends every grant
(`user-anonymized`, a marker per live access token) and session, and in the same `TenantTx` under
the user lock `sql::erase::anonymized` deletes the user's `password_credential`,
`password_history`, `credential_security`, `mfa_factor` (and so `mfa_recovery_code`),
`federated_identity`, `app_consent`, every `claim_link` (all purposes and states, link-codes
included), every `delivery_intent` and every `delivery_work` (the two name each other; migration
`0040` makes those references deferrable and the erasure defers them to the commit). Kept, for
kn-identity's own retention: the revoked `grant` and `grant_token` rows (`authorization.retention`),
the outbox's markers and the audit queue. KV entries (pending requests, codes, tickets, device
approvals) expire by their TTL, and every redemption re-reads the user from core. One `security`
line `user.credentials_erased` (ids and counts only). Core's sign-in lookup answers only an
`ACTIVE` user with that email, so a sign-in with the old login is an unknown login, with the same
work. The gap sweep reaches an anonymized user whose event was lost only when it still holds a live
grant or a session key (the users it reads). Tests: `it::sweeps::anonymized_user_loses_every_credential`,
`it::sign_in::anonymized_user_is_an_unknown_login`.

Consumers ack a handled event and nak a failed one (`AckKind::Nak(1 s)`, redelivered). A message
that fails the tenant check (`kn_nats::check_tenant`: `X-Tenant-Id` must equal the envelope's
`tenantId`), or that is not a principal or tenant event, is acked and dropped. Every path is
idempotent.

(review finding 1) No sweep stops on one user or one tenant. A user whose rule fails, or a
tenant whose users cannot be listed, is logged with `tenant_id` (and `user_id`) only, counted as
`identity_sweep_runs_total{kind=user|tenant, outcome=failed}`, added to `Swept::failed`, and
left for the next run; the others still run, and a sweep failure never ends the consumer's run.
`claim::run_revocations` polls the gap sweep and the consumer in one `select!`, so an event is
handled while the sweep waits on a lock or a slow call. A tenant event whose rule left a failed
user is nakked: the redelivery runs the idempotent rule again.

(review finding 8) While a tenant event's work runs, `tenant_rule` sends its message
`AckKind::Progress` before the listing and before each user (`sweeps::Progress`), so a large
tenant never outlives the 30 s `ack_wait`. The sweeps pass `&()` (no message).

**Assignments (kn-dev spec p9/02 R29, R30).** After the status part, the user rule runs
`sweeps::assignment_rule` for an `ACTIVE` user: the assignments the user's live grants are bound
to (read under the lock), each read from core with `orgAssignment` (no lock held), then under the
lock every grant bound to a missing one ends (`assignment-removed`) and every grant bound at or
before an assignment's effective cutoff ends (`node-suspended` when the node is suspended now,
else `assignment-suspended`). It reads cutoffs, not statuses, so a resume before the rule runs
still revokes. The node rule (`sweeps::node_rule`) runs on `kn.inval.org-node.<nodeId>` through
its own durable consumer `kn-identity-org-nodes` (in `claim::run_revocations`): core's subtree
(`GET /internal/org-nodes/{t}/{id}/subtree`, node ids and effective cutoffs), the users with a
live grant at one of them, then user by user under the lock `Selector::Nodes` (`node-suspended`).
The gap sweep runs the user rule, whose effective cutoffs include every node's, so it also ends
what a missed node event would have.

Metrics: `identity_sweep_runs_total{kind=user|tenant|gap|node, outcome}`: one per event handled, one
`failed` per user or tenant that failed inside a sweep, one per gap sweep run (`failed` when
anything in it failed), one `tenant`/`ok` per `reloaded` tenant part with no failure.

## Tests

| Spec name | Here |
|---|---|
| `identity_sessions::tests::idle_session_is_no_session`, `touch_is_throttled_to_a_tenth_of_idle`, `touch_never_passes_max_age`, `revision_conflict_retries_once`, `touch_never_recreates_a_purged_session`, `idle_limit_is_read_at_use` | `session::tests::*` (test clock; `idle_limit_is_read_at_use` also at the endpoint in `it::sessions`) |
| `identity_sessions::tests::refresh_never_touches`, `idle_expiry_keeps_the_grants` | `it::sessions::*` (they need the database) |
| `identity_logout::tests::*` (C20: `confirmation_page_headers`, `confirm_needs_the_browser_binding`, `post_logout_uri_without_hint_needs_client_id`) | `oidc::logout::tests::*` |
| `identity_logout::it::*` (C20: `confirm_ends_only_the_cookie_session`), `identity_oidc::it::code_from_an_ended_session_is_invalid_grant`, `redemption_racing_sign_out_leaves_no_live_grant`, `identity_cookie::tests::end_session_clears_it_only_with_the_session_cookie` | `it::logout::*` |
| `identity_sweeps::it::*` | `it::sweeps::*` (`reloaded_applies_the_tenant_rule` and `tenant_reactivated_before_the_event_still_loses_older_grants` run on NATS) |
| (review finding 1) one failing user or tenant never stops a sweep or the consumer | `it::sweeps::one_failing_user_does_not_stop_the_gap_sweep`, `::consumer_runs_beside_a_stuck_or_failing_sweep` (NATS); `store::kv::tests::tenant_listing_has_its_own_bound` |
| (review finding 8) progress acks | `it::sweeps::tenant_rule_reports_progress_per_user` |
| (review finding 5) purges only under the lock | `store::kv::tests::session_is_never_removed_without_the_user_lock`, `it::sessions::dead_session_is_purged_under_the_user_lock` |
| `identity_pages::tests::new_pages_send_the_security_headers` | `pages::tests` |
| `identity_settings::tests::post_logout_uris_are_validated`, `client_schema_post_logout_fields` | `clients::tests` |

## Provider `sid` (kn-dev spec p10/14)

A federated session records the provider's `sid` (capped length) so a back-channel logout token can name it; a session without one is reached only by `sub`. Impersonation tokens are grants, not sessions: see `impersonation.md`.
