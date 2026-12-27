# Runbook: audit capacity, closed lanes and the storage watermark

Spec p2/11 → Audit capacity, Storage. An action never commits without its audit event, so when audit
capacity runs out the action answers 503 instead. Capacity is per tenant, per source and per lane;
one tenant's closure is never another's.

| Lane | Carries | Limit | Closed means |
|---|---|---|---|
| `ordinary` | tenant entries, and the `containment` entries a user does to their own account | `audit.pending.max-bytes` | the action answers 503 and commits nothing |
| `containment` | an admin's or the platform's revoke, deactivation or reset; refresh reuse | `audit.pending.containment-bytes` | the action answers 503 and commits nothing |
| `intake` | the edge's `access.denied` | `audit.intake.max-pending-bytes` (core only) | the item is dropped and counted |

## Which state is it?

| Signal | Means | Go to |
|---|---|---|
| `kn.audit.pending_bytes` grows, `KN_AUDIT` is full or the audit relay's oldest row is old | delivery stopped | [Delivery stopped](#delivery-stopped) |
| `kn.core.audit.storage_bytes` at a tenant's `audit.storage.max-bytes` | the tenant reached its watermark | [Watermark](#watermark) |
| `kn.audit.pending_malformed` rises; `audit pending record cannot be re-published` in the log | the running version cannot read a pending record | [Unreadable record](#unreadable-record) |
| `429 AUDIT_LIMIT_EXCEEDED` for one member (`kn.audit.member_limited`) | that member is past `audit.member.max-per-minute` | it clears within a minute; raise the value only if the use is genuine |

## Delivery stopped

Lanes close because pending records are not being stored. Nothing is lost: each record stays at its
source until a receipt exists.

1. Check the stream and the writer: `KN_AUDIT` bytes against `audit.queue.max-bytes`, and that the
   consumer `kn-core-audit-writer` is making progress. A full stream with a stopped consumer is a
   writer problem; fix the writer, not the limit.
2. Check the dead letters (`kn-core events dead list`). They do not block the writer, but a burst
   names the bad producer.
3. Once stored, the pending pass deletes the records at its next run (`audit.capacity.refresh-ms`)
   and the lanes reopen by themselves. A record republishes at most once per
   `audit.pending.republish-seconds`, and not at all while a queue head is old.

Raising `audit.queue.max-bytes` needs a `streams sync`. Raising `audit.pending.*` reopens lanes but
hides the cause: do it only to keep a tenant working while delivery is restored.

## Unreadable record

A record written before a payload change is not an audit event to the version that runs now. The pass
keeps it, skips it and reports it once per `audit.pending.republish-seconds`; every other record of
the tenant goes on. Its event is not in the audit log, and it charges its lane until it is gone.

1. The log line names the event id, the tenant (none for `platform_audit_pending`) and the producer.
   Read the record's key names against `audit-event.v1` to see what changed; the payload may hold
   personal data, so do not copy it anywhere.
2. Check `audit_receipt` (or `platform_audit_receipt`) for the event id. With a receipt the next pass
   deletes the record by itself.
3. With no receipt, no pass will ever deliver it. Removing or rewriting it is an operator's decision:
   it is the only copy of the event besides any dead letter (`kn-core events dead list`).

## Watermark

Phase 2 has no retention job and no receipt GC, so stored bytes only grow. The states come in order:

1. `intake` closes at `audit.storage.intake-close-percent` of `audit.storage.max-bytes`. Denials stop
   being recorded; every action still works.
2. `ordinary` closes at the watermark. Every ordinary action of that tenant, sign-in included, answers
   503.
3. `containment` closes past its margin (`audit.pending.containment-bytes` above the watermark).

Recovery is manual: a platform admin raises `audit.storage.max-bytes` for the tenant, or moves it to a
tier with more. The key is `protected`, so a tenant admin cannot. The new value reaches the sources at
the next pending pass, which refreshes every tenant with a closed lane, also with nothing pending.

Check Postgres first: the watermark exists to stop before the disk fills, so raise it only with room
to spare.
