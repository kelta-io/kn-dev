# Offboarding a node (kn-dev spec p9/12)

An offboarding freezes a suspended node's subtree, exports it for the requester, and (after the
requester confirms the manifest's digest) purges it. This runbook covers the export and the purge.

## An export that fails with `EXPORT_BUSY`

The export's first step waits until every transaction that held an id when the offboarding started
has ended (R30), for at most `org-tree.offboarding.quiesce-timeout-ms`. The horizon is
**database-wide**: a long or idle-in-transaction session of any tenant, or any service, holds it.
Find the oldest:

```sql
SELECT pid, usename, application_name, state, xact_start, backend_xid, backend_xmin, left(query, 120)
FROM pg_stat_activity
WHERE backend_xid IS NOT NULL OR backend_xmin IS NOT NULL
ORDER BY xact_start NULLS LAST
LIMIT 20;
```

End the culprit (or wait for it), then have the requester retry: `PATCH
/{slug}/api/org-node-offboardings/{id}` with `status` `EXPORTING` restarts the export from nothing.

## An export that fails with `EXPORT_TOO_LARGE`

The tenant's held export parts passed `org-tree.exports.max-tenant-bytes` (R34). The parts of
the failed export are already deleted. Either erase older exports (a purged node's export:
`DELETE …/export` by its requester; an unconfirmed one: cancel it), or raise the tenant's value
(platform admin; the setting is `protected`), then retry.

## An export that fails with `ORG_CONTEXT_ENDED`

The requester lost its root assignment while the export ran (p9/06 R3). Another holder of
`OFFBOARD_ORG_NODES` cancels the offboarding and starts it again as the new requester.

## Expiry and erasure

`core.org-node.export-expiry` (seeded schedule `org-node-export-expiry`, hourly, no dry-run)
cancels offboardings left `EXPORTED` or `EXPORT_FAILED` past `org-tree.offboarding.unconfirmed-days`
(`errorCode` `UNCONFIRMED`), erases purged nodes' exports past `exportExpiresAt`, and drains the
`org_node_purged_record` ledger of every erased export with `records.erased` events (kn-files
deletes those records' attachments). A drain stopped by a failure resumes at the next run: an
erased export whose ledger still has rows is drained again.

## The confirm and the grace period

Only the requester confirms, in a signed-in session (a PAT is `403 OFFBOARDING_NEEDS_SESSION`):
`PATCH /api/org-node-offboardings/{id}` with `status: PURGE_SCHEDULED` and
`confirmExportSha256`, the manifest's SHA-256. A wrong digest is `400 exportNotConfirmed`; an
export with a gap (rows not stored, hidden fields) is `409 EXPORT_INCOMPLETE` with `meta.gaps`; a
reference into the subtree from outside, or a custom domain or host at a node of it, is
`409 ORG_NODE_PURGE_BLOCKED` with `meta.blockers`. The purge waits
`max(org-tree.offboarding.purge-delay-hours, org-tree.offboarding.min-purge-delay-hours)` hours
(at most 720), fixed on the row as `notBefore`; a later setting change moves no scheduled purge.
Until it starts, the requester can cancel it.

## A purge that is `PURGE_BLOCKED`

The job checks the blockers again when it starts and before each page of records. A block at the
start erases nothing. A block partway (a reference written past the freeze, which only a defect
does) stops the purge where it is: `meta.blockers` names what blocks. Remove the reference, then
the requester resumes it in a session with `status: PURGING`; the job checks again first. A
blocked purge is never cancelled: part of it may be gone.

A `keptDocument` blocker is a signed form document the template's `keepDays` still keeps (kn-dev spec
p6/17 R33): `id` is the document, `keepUntil` the first day it may go.
Nothing shortens it: resume on that day.

## What a purge erases and keeps

In order, each step resumable from `phase` and `cursor`: the subtree's work (runs end with
`node-purged`, queued jobs and dead letters go), its runs, bulk jobs, approvals, documents,
invitations and node settings, its records (with their history, search rows and a ledger row per
record; `records.purged` events), the history of records deleted there earlier, its assignments
(their PATs revoked), the accounts that held nothing else (`ANONYMIZED`: personal fields
nulled; a platform admin, the requester and service users are kept), and its nodes (a tombstone
each: id, parent, type and `externalKey`, never the name; the `externalKey` is free again). The
offboarding row, the audit log, the outbox and config history are kept. The export stays the
requester's until `exportExpiresAt` (`org-tree.offboarding.export-retention-days` after the purge).

Every step commits its phase and cursor on the row. One job runs steps for at most two minutes,
then hands the rest to a fresh job; a failed step is retried (10 attempts, from 15 s, doubling),
each time from the row's cursor. A purge whose job is gone (its retries spent, or a stop between a
step and the next job) is `PURGE_SCHEDULED` or `PURGING` with no `core.org-node.purge` job queued:
the hourly `org-node-export-expiry` enqueues it again (its output's `resumed`), and it resumes. The
step is in `phase`, the last error in the job's dead letter. Never edit the row by hand; to resume
at once, run `org-node-export-expiry` now.
