# Offboarding a node (kn-dev spec p9/12)

An offboarding freezes a suspended node's subtree, exports it for the requester, and (after the
requester confirms the manifest's digest) purges it. This runbook covers the export; the purge's
entries come with it.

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
