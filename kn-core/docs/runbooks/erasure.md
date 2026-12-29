# Erasure, retention and legal hold (kn-dev spec p10/08)

## Restore

A backup cannot be edited, so the erasure tombstones (`record_tombstone` rows with an `erasure_mode`)
are the ledger of what was erased. After restoring a database and **before** it serves traffic:

```
kn erasure reapply [--tenant <slug>]
```

It deletes again the rows a `delete` tombstone names, clears again the fields an `anonymize`
tombstone names (the collection's effective erasure actions now), and removes the record's history
and search rows. It is idempotent and prints counts, never ids. Exit `1` means a tombstone names a
collection or a field that no longer exists (a restore from before a schema change): nothing is
written for that tenant; fix the schema, or restore a later backup, and run it again.

## A request that stays `PARTIAL`

`GET /api/erasure-requests/{id}/items` lists the outcomes: `held` (release the hold), `sealed`
(the seal rule has `allowErasure: false`, or a delete needs a requester who holds the rule's
`overrideBy` permission: the confirmer's permissions are read when the request is confirmed),
`locked` (a pending approval), `blocked-in-use` (a restrict reference from outside the set),
`failed` (a user who holds a platform-admin grant, is a service user or is the requester). Confirm
again from `PARTIAL` to run only those.

## Legal holds

A hold keeps its records from erasure, deletes and (with `freezeUpdates`) updates, keeps their
history versions from `core.history.retention`, and suspends `core.audit.retention` for the tenant
while any active hold has `suspendAuditRetention`. An org-node purge stays `PURGE_BLOCKED` with a
`legalHold` blocker (the hold's name, never its reason) until the hold is released.

## Signed form documents

An erasure leaves a signed form document whose `keepDays` have not passed, with its evidence, and
names it in the request's `surfaces.generatedDocuments.kept` with its `keepUntil` (kn-dev spec p6/17
R33). Run a new request from that day on. A form that is not signed is erased with its record.
