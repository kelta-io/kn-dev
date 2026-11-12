# Runbook: module installs

A tenant's module installs are `tenant-modules` rows (table `tenant_module`), changed only by the
apply route (`POST /api/tenant-module-applies`) and `PATCH /api/tenant-modules/{id}` (`enabled`).
Each change of an install with a base URL sends the module a lifecycle notice through the job
queue (kind `modules.lifecycle-notice`). [`../modules.md`](../modules.md) → Installs has the
design; kn-dev spec p4/03 is the contract.

Read an install's state from the API, never from the table by hand:

```bash
curl -s -H "Authorization: Bearer $TOKEN" "$BASE/<slug>/api/tenant-modules/<id>" | jq .data.attributes
```

`status` is derived: `disabled` (`enabled` false), `failed` (`lastError` set), `active` (no base
URL, or `acknowledgedVersion` set) or `pending` (a first install waiting for its `installed`
acknowledgement). `noticeSequence` minus `deliveredSequence` is the number of notices still in
flight.

## A failed install

`status: failed` means the module refused (`MODULE_NOTICE_REFUSED`, `meta.status` is its HTTP
status) or never answered (`MODULE_NOTICE_UNDELIVERED`) the `installed` or `upgraded` notice. The
principal is suspended, the bindings are gone and nothing calls the module. The audit log has
`tenant-module.failed` with the code.

1. Fix the module's side (its `/lifecycle` handler, its TLS, `net.egress.allowed-hosts`).
2. Disable and enable the install (`PATCH {enabled: false}`, then `{enabled: true}` from a signed-in
   session). The enable reruns the tenant checks, resumes the principal and sends the held notice
   again (`installed` if the module never acknowledged a version, `upgraded` if it acknowledged an
   older one).
3. If the version itself is wrong, plan and apply an upgrade to a fixed version, or uninstall.

## A stuck notice

`deliveredSequence` stays below `noticeSequence`.

- A disabled install holds its notices until it is enabled: that is not stuck.
- Otherwise the job is retrying: `modules.notices.max-attempts` attempts, backoff
  `modules.notices.backoff-seconds` doubling, each call bounded by `modules.notices.timeout-ms`.
  Retried answers are `408`, `425`, `429`, `5xx`, a timeout or no connection. The metric
  `kn_module_lifecycle_notices_total{outcome="retried"}` rises while it does.
- A job that exhausted its attempts settles the notice as undelivered (above), so the next notice
  runs. A job in the queue's dead letters (`kn events dead list` does not cover it; check
  `job_queue_dead` with `kind = 'modules.lifecycle-notice'`) means its settle failed: read its last
  error, fix the cause, and enable the install again to re-send.

Notices are one job per install at a time: one stuck notice holds only its install's later notices.

## An uninstall that keeps rows

An uninstall removes only the rows the module created and the tenant never edited. The plan's
`package.kept` lists every other row with its reason: `adopted`, `modified`, `unverifiable`,
`has-data` (a collection or field with records or history, while `removeData` is false) or `in-use`
(a surviving row references it). Kept rows lose their provenance and become the tenant's. To remove
a collection with its data, plan the uninstall with `removeData: true` and apply it with
`allowDestructive: true`; the plan shows each collection's record count to a caller who may read it.
A row kept `in-use` stays until the row that references it is gone; remove that one first, then
remove the kept row as any tenant row.
