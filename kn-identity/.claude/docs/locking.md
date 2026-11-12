# The user lock

Spec: kn-dev `specs/p1/09b-identity-sessions.md` → Terms ("user lock"), finding 1, Q12. Code:
`store/sql.rs` (`UserLock`, `lock_user`, `user_lock_key`) and the callers below.

## What it is

- `sql::lock_user(&mut tx, user)` runs `pg_advisory_xact_lock(key)`. `key` is the first 8 bytes
  of SHA-256(tenant id ‖ user id), big-endian (`user_lock_key`). The lock is held until the
  transaction ends: commit, rollback, or a dropped `TenantTx` (which rolls back).
- It is taken **first** in the `TenantTx`, before any row lock. Every path therefore locks in the
  same order (user lock, then rows), and no two paths can deadlock on it.
- A `UserLock` value proves the lock is held. Its fields are private and only `lock_user` makes
  one. It records the user and the transaction (`TxId`).

## What takes a `UserLock`

Every grant write and every session purge takes `&UserLock`, and checks at run time that the lock
belongs to the same transaction (`UserLock::check`):

| Function | Also checks |
|---|---|
| `Revocations::revoke` (the revoke procedure, `revocation.md`) | every selector is limited to the lock's user (`user_id = $2`) |
| `sql::insert_grant` | writes the grant for the lock's user |
| `sql::refresh_token_for_update` | the token's grant is the lock's user's |
| `sql::rotate` | — (it follows `refresh_token_for_update` in the same transaction) |
| `sql::change_password` | the credential is the lock's user's |
| `session::purge`, `session::create` | the key is under `u.<tenantId>.<userId>.` of the lock's user |
| `KvStore::purge_session` | — (its one caller is `session::purge`); `KvStore::remove` and `KvStore::take` refuse `Bucket::Sessions`, so no path purges a session without a lock |
| `sql::grant_is_live`, `sql::credential_for_update` | the row is the lock's user's |

Without a lock the code does not compile, and outside `store::sql` a `UserLock` cannot be forged.
Two `compile_fail` doc tests on `UserLock` hold both (`cargo test --doc`). The spec names them
`identity_store::ui::revoke_needs_a_user_lock`, a `trybuild` test; the doc tests replace it, so
no compile-fail harness rebuilds the dev-dependencies. Stable rustdoc does not check a
`compile_fail` test's error code, so a `no_run` example with the same imports and the lock must
compile next to them: a broken import fails that one instead of passing the other two.

## Who takes it

| Path | Code | Under the lock |
|---|---|---|
| Code redemption | `token::redeem` | the session read (the tenant's idle limit), the user check (a dead session is purged here, then the transaction rolls back), `insert_grant` (generation 0), the code's compare-and-swap to `redeemed`, the commit. A reuse or a lost race drops this transaction, then revokes by `Code` in a transaction of its own (`code-reuse`) |
| Authorization endpoint, dead session | `authorize::purge_dead_session` | the purge of a session that failed the user check, in a transaction of its own (only this branch; the read and the touch take no lock) |
| Sign-in (form and direct login) | `signin::check_password` → `Proven` | after the password check: the credential re-read `FOR UPDATE` (a changed hash fails the attempt, counted as nothing), the reset and rehash, the pending request's take, the new session (`session::create`) or direct login's `insert_grant`, the commit (`passwords.md`) |
| Refresh, step 9 | `refresh::run` | `refresh_token_for_update`, the re-check (revoked, rotated, and the idle and family expiry on the database clock), then `rotate`, or a reuse revoke when a concurrent rotation won (`refresh.md`) |
| Refresh, steps 6 and 8 | `refresh::revoke_in_own_tx` | the revoke procedure, in a transaction of its own (`refresh-reuse`, `user-inactive`, `tenant-inactive`) |
| Revocation endpoint | `revocation::run` → `revoke_in_own_tx` | the revoke procedure (`client-revoke`) |
| End-session, and its confirmation without a hint (C20: the cookie session's user, no `sid`) | `logout::end` | the session listing, the revoke by `sid`, the purges, the commit (`sessions.md`) |
| Self-service password change | `password::change` | the caller's grant re-read (`sql::grant_is_live`, revoked since: `401`), the guarded write, the revoke of every grant but the caller's, every session purge (`passwords.md`) |
| Forced change at sign-in | `password::forced` | the guarded write, the ticket, the revoke of every grant, every session purge, the new session (`session::create`) |
| Sweeps | `sweeps::end_user` | the revoke by `User` or `UserCreatedBefore`, the purges (`sessions.md`) |
| Direct login | `direct` | `insert_grant` (no refresh token), in the sign-in's `Proven` transaction |
| Service-token mint | `service_token::mint` | the principal re-read from core, `fresh_now`, the live `kn-module-host` grant `FOR UPDATE` (a stale one revoked, `user-inactive`), `insert_service_grant`, `insert_service_token`, the audit window, the commit (`service-tokens.md`) |

The calls made under the lock are bounded: KV calls by `identity.kv.timeout-ms`, and code
redemption's and the service-token mint's principal reads by `identity.core-call.timeout-ms`. The refresh grant calls core
before it takes the lock (step 8).

## What it prevents

- A code redeemed while end-session or a password change runs cannot add a grant between the
  revoke and the purge. The redemption waits for the lock, then finds the session purged and
  answers `invalid_grant` (Q12).
- A rotation and a revoke of one family run one after the other. Either the revoke sees the new
  generation and marks its access token, or the rotation sees the revoked grant (finding 9).
- Of two rotations of one token, one wins and the other is reuse (C1).

## What does not take it

- Sign-in failure counting: one atomic `UPDATE` of the credential row (`sql::count_failure`), so
  concurrent failures all count.
- Claim-link redemption: it sets a credential and ends no grant or session.
- Reads: userinfo, the refresh lookup (step 4), the revocation endpoint's grant lookup, the
  authorization endpoint's session read and touch (`sessions.md`).
- The password check itself (`check_credential`): the hashing runs before any lock, so a slow
  hash never holds one.

## Tests

| Spec name | Here |
|---|---|
| `identity_store::ui::revoke_needs_a_user_lock` (`trybuild`) | the two `compile_fail` doc tests on `store::sql::UserLock` |
| (the lock is checked at run time) | `it::store::lock_of_another_transaction_is_refused` |
| `identity_oidc::it::redemption_racing_sign_out_leaves_no_live_grant`, `::code_from_an_ended_session_is_invalid_grant` | `it::logout::*` |
| `identity_oidc::it::concurrent_redemptions_one_wins_then_both_end` | `it::concurrent_redemptions_one_wins_then_both_end` |
| C1 `identity_refresh::it::concurrent_rotation_one_wins_the_other_is_reuse`, `::revoke_during_rotation_marks_the_new_token` | `it::refresh::*` (an outside connection holds the advisory lock, by `sql::user_lock_key`, until both callers wait on it) |
| (the key) | `store::sql::tests::user_lock_key_is_stable_and_per_user` |
| (review finding 2) the change re-reads the caller's grant | `it::password::grant_revoked_while_waiting_on_the_lock_is_401` |
| (review finding 3) step 9 re-checks expiry | `it::refresh::expiry_is_rechecked_on_the_database_clock_under_the_lock` |
| (review finding 5) a session is purged only under the lock | `store::kv::tests::session_is_never_removed_without_the_user_lock`, `it::sessions::dead_session_is_purged_under_the_user_lock`, `it::user_check_failure_at_redemption_purges_and_is_invalid_grant` |
| (review finding 7) sign-in re-checks the hash and writes the session under the lock | `it::password::sign_in_racing_a_password_change_fails_like_a_wrong_password` |
| kn-dev spec p4/02 C20 (10): a mint and a suspend's revoke, both orders | `service_token::tests::a_mint_racing_a_suspend_never_outlives_it` |
