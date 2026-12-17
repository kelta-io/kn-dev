# Impersonation (kn-dev spec p10/14 R38 to R58)

Staff act as a customer user for support. The staff user's own session is never the credential:
a separate short token is minted, and every request it makes is attributed to both people.

## The mint

`POST I/impersonations` (`impersonation/api.rs`): a code-flow caller of a first-party unnarrowed
client whose grant `auth_time` is younger than `identity.impersonation.max-auth-age-seconds`
(else `403 REAUTHENTICATION_REQUIRED`), core's decision (`core_client::impersonation`, the
`impersonation-checks` route), then the mint under both users' advisory locks: one `identity.grant`
of the reserved client `kn-impersonation` (`source_type` `impersonation`, `actor_user_id` the
staff user), one `grant_token`, no refresh token, `exp` the least of the ask, `max-ttl-seconds`
and the staff grant's end. The token is returned once in `meta.token` and is never stored in clear,
never audited, never logged (`it::impersonation::impersonation_entries_hold_no_token`).

## The notice mail (R52)

After the mint commits, `impersonation/notice.rs` `send` tells the target user, when the setting
`identity.impersonation.notify-user` is true (default true):

- It is **post-commit and its own transaction**: the mint never fails because mail cannot be
  queued. The price is a window: a crash between the two commits loses the notice. The `started`
  audit entry is in the mint's transaction, so the impersonation is never unaudited.
- It is a delivery intent (`delivery/notices.rs`, spec p2/17): `Purpose::ImpersonationNotice`
  (tag 15, template `user.impersonation_notice`, migration `0080` widens the two CHECKs). Its
  variables are `openedAt`, `until` (timestamps) and `mode` (`read-only` or `read-write`); it names
  the time, the end and the mode and **never the staff user, the reason or a link**.
- The fence (`fence::Current::admits`) admits it for an `active_password_user`, which is decided by
  `user_type`, not by credentials, so a federated user is told too.
- A failure (no recipient, not deliverable, core unavailable) writes `impersonation.notice-failed`
  with a closed `reason` in a separate transaction, and the metric `notice-failed`. Nothing
  retries it: the entry is the operator's signal.

## Ends and the sweep

A token ends by the staff user's `DELETE`, its `exp`, the cascade reasons of R53 (the staff
user's grant ending, the target's or the staff user's deactivation, the loss of the permission),
or being superseded beyond `max-concurrent-per-actor`. `impersonation/sweep.rs` re-checks each
open row with core each `identity.impersonation.sweep-seconds` and audits `impersonation.ended`
once through `impersonation_ended_audited_at`.

## The shell

`kn-shell`'s user menu offers `shell.impersonate` to a holder of `IMPERSONATE_USERS`: a dialog asks
for the target's exact email, a reason (10 to 500 characters) and the mode (write only with
`IMPERSONATE_USERS_WRITE`). The token lives in tab memory only (`src/auth/impersonation.ts`);
`createApiSession` answers it to every call, and the shell boots again in place. A `401` drops
the impersonation and keeps the person's own session.
