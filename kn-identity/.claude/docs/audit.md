# The security audit log: kn-identity's side

Spec: kn-dev `specs/p2/11-security-audit-log.md` (Coalescing, Admission, Capacity, One answer,
Durable transfer), `specs/p1/09b-identity-sessions.md` (refresh step 6). Code: `src/audit/`,
`migrations/0004_audit.sql`, `wiring::{audit_partitions, audit_relay, audit_pending_pass,
audit_window_closer, admission_limits}`, `store::{audit_queue_schema, audit_queue}`.

## Storage

- `identity_audit_queue`: kn-outbox's five tables, partitions 0 to 15. Its own schema, so the
  ordinary relay in `identity` never waits behind it.
- `identity.audit_pending`: one row per unconfirmed event, from kn-audit's `sql/pending.sql`, under
  the tenant policy. A row leaves only when core's receipt says `stored`.
- `identity.audit_window`: the open coalescing windows, one row each. A restart loses nothing.

## Emission

Events are built in `audit::events` and staged in a `Staged`, on the action's own transaction:
`Staged::commit` writes action, pending row and queue row together, and `commit_with` also commits
the ordinary outbox (`store/revoke.rs`, `commit_audited`). A failed write rolls the action back. No
event carries a secret: `details` follow the catalog's schema
(`audit::tests::details_schemas_match_catalog`).

`audit::links` writes link events: `stage_minted` and `stage_revoked`. `stage_revoked` finds this
transaction's revoked links by `xmin`, so one call covers every path that revoked one.
`session.ended` is written only when `end()` ended something, before the purge. Reuse follows
p1/09b step 6: revoke under the user lock, stop if nothing was live, enqueue on `containment`, purge
the session, commit.

Federation (kn-dev spec p5/06 C17) writes `sign-in.succeeded` with `method` `federation`,
`authMethod` and `provider`; `sign-in.failed` with a federation reason (`federation::reasons`),
`provider`, `authMethod`, and `idpError` (an RFC 6749 code or `other`) or `check` (the first failed
ID token check); `federated-identity.linked` (`via`) and `federated-identity.unlinked`
(`sessionsEnded`). No entry holds the IdP's subject, a token, the code, the state, the nonce or
the IdP's `error_description` (`audit::tests::federation_entries_hold_no_secret_or_subject`).
Federation refusals run in the same detached attempt and floor as the password post
(`outcome::settle_federation`), coalesced with `provider`, `authMethod`, `idpError` and `check`
in the window key. A wrong password at the link confirmation is `link-confirm-failed`.

Password policy (kn-dev spec p5/04 C8, C14): an expired sign-in writes only `password.expired`
(anonymous actor, the client as target, `passwordSetAt`), never `sign-in.succeeded` or a failure;
the change form then writes `password.changed` and `sign-in.succeeded` with `forcedChange: true`.
Every admin unlock writes `account.unlocked` (`wasLocked`), its actor the caller
(`Acting::caller`), in the unlock's transaction (`audit::it::an_expired_sign_in_records_password_expired`,
`an_unlock_records_account_unlocked`).

`audit::tests::publish_subjects_cover_exactly_its_entries` keeps `audit::PUBLISH_SUBJECTS` equal to
the catalog: an install's NATS permissions for kn-identity list those subjects.

## Admission and the floor

`sign-in`, direct login, redeem and the change paths run inside `audit::attempt::detach`: a task
owned by `Identity::attempts`, which survives the client's disconnect and which shutdown joins.

- `Attempt::admit` asks `PreAuthAdmission` (`LocalAdmission`: per-process counts by tenant and by
  address, `identity.audit.admission.*`). A full count answers the hash queue's `503`, before any
  SQL, core call or hash. The change paths admit after the caller is authenticated.
- The permit lives in the attempt: it ends with the last clone, so at the floor, or at the end of
  a write that outlasts it.
- `Attempt::decide` is the `ordinary` lane decision, in memory, before the lookup; `decide_member`
  also takes the member limit, once a right password shows who acted (`429`
  `AUDIT_LIMIT_EXCEEDED`, after the hash). A wrong password has no account actor and never meets it.
- `audit::outcome` writes a failure in a task of its own, at the floor: `settle`, `settle_change`,
  `settle_redeem`. The answer comes at `started` + queue wait + `identity.sign-in.min-failure-ms` +
  jitter whatever the kind; a write not finished by then answers `503` and still counts. Inside the
  deadline a fence `Replan` re-reads the subject and tries again; the fence can reclassify the
  outcome (`locked`, `stale-credential`, `no-credential`, `inactive-user`).

## Coalescing

`audit::coalesce::observe` writes each failed attempt in the outcome's transaction: a repeat
adds to `observed`, a new window writes the `first` event, and past
`identity.audit.max-open-windows` the attempt joins the tenant's aggregate window for the type and
reason (no login, no user, no target, no client). Losing the insert race makes the attempt a repeat.
`User-Agent` is never in the key. The `audit window closer` writes each due window's `closed` event
with its repeats in one `TenantTx` per tenant; it draws no lane decision (`decide_window_close`).

`service-token.issued` is coalesced per principal the same way (`observe_service_token`, kn-dev
spec p4/02 C25): the first token of a window writes the `first` event, each further token adds to
`observed` and keeps its `jti` and expiry in the window's `details`, and the closer writes the
`closed` event with them. These windows never count toward the failure windows' cap.
`service-tokens.md` → Audit.

## Capacity

`CapacityView` (kn-audit) holds each tenant's lane levels in memory. `audit pending pass` loops
tenants, one `TenantTx` each: reads the levels (pending bytes plus the open windows' repeats),
republishes rows only while no queue head is old, then, holding no transaction, asks core
`POST /internal/audit-receipts/lookup` and deletes the rows core stored. The lookup's storage states
close and reopen lanes, so an empty lookup after a raised limit reopens them.

Pool sizing: the relay, pass and closer each hold at most one connection at a time, and the attempts
at most `identity.audit.admission.tenant-in-flight` per tenant. Size the database pool for that sum.

## Settings

`audit.` is in `settings::PREFIXES`: core's `audit.*` capacity values are read with
`Values::core_u64`. A value outside its definition's bounds reads as the default, so a test sets a
floor of at least 100 ms and a window cap of at least 10.

## Tests

`audit::it`, `audit::coalesce::it`, `audit::pending::it`, `audit::capacity::{it,tests}`,
`audit::admission::tests`, `audit::tests`, `audit::it::an_expired_sign_in_records_password_expired`, `audit::it::an_unlock_records_account_unlocked`; `it::failure_timing_is_equal`, and the nightly
`it::failure_rate_is_equal`; kn-identity-admin's `bootstrap::tests`.

## Native sign-in events (kn-dev spec p8/03 R24)

`token.dpop-mismatch` (containment, with the revoke), `device-authorization.approved`,
`device-authorization.denied`, `device-session.revoked` (`reason` `user` or `admin`),
`user.signed-out-everywhere` (the counts). Their subjects add `kn.audit.*.device-session.>`,
`kn.audit.*.device-authorization.>` and `kn.audit.*.user.>` (shared with core's user events) to
`PUBLISH_SUBJECTS`. No event holds a token, a code or a thumbprint.
