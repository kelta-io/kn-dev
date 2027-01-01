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

## A degraded install

An install whose module keeps failing is degraded: its breaker is open, the platform stops calling
it, and a probe checks `GET {baseUrl}/health` until it answers `200 {"status": "ok"}` (kn-dev spec
p4/04 C28–C31; [`../modules.md`](../modules.md) → Invocation). `status` stays `active`.

Read it from the install:

```bash
curl -s -H "Authorization: Bearer $TOKEN" "$BASE/<slug>/api/tenant-modules/<id>" | jq .data.attributes.health
```

`state` `degraded`, `since` when it opened, `retryAt` the next probe, `lastFailure.code` why:
`TIMEOUT`, `UNREACHABLE`, `TLS_FAILED` (the call got no answer), `MODULE_STATUS` (a `5xx`, or a
status other than `200` from `/health`), `MODULE_ANSWER_INVALID` (a `200` whose body is not
`{"status": "ok"}`). The audit log has `tenant-module.degraded` and `tenant-module.recovered`; a
tenant's flow can start on either.

Check it now, without waiting for the probe:

```bash
curl -s -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/vnd.api+json' \
  "$BASE/<slug>/api/tenant-module-health-checks" \
  -d '{"data":{"type":"tenant-module-health-checks","relationships":{"tenantModule":{"data":{"type":"tenant-modules","id":"<id>"}}}}}'
```

A healthy answer closes the breaker at once. If the module is down for long, disable the install
(`PATCH … {"enabled": false}`, which a personal access token may do): that deletes the breaker's
row, and an enable starts closed. The wait between probes doubles from
`modules.breaker.open-seconds` to `modules.breaker.max-open-seconds`. A breaker that opens on a
healthy module means the threshold (`modules.breaker.failure-threshold`) or the deadline is too
low for it. A module's `4xx` never counts.

## Module event deliveries

Each install with subscriptions has its own durable `kn-module-<installId>` on
`KN_MODULE_DELIVERIES` (kn-dev spec p4/05; [`../modules.md`](../modules.md) → Module events). Look
at one install's queue:

```bash
nats consumer info KN_MODULE_DELIVERIES kn-module-<installId>
```

`Num Pending` is what waits; `Ack Pending` is in flight, at most `modules.events.max-in-flight`.
`kn.module.deliveries{outcome}` counts every attempt's outcome (`delivered`, `retried`, `dead_lettered`,
`not_active`, `stale`, `not_readable`, `no_subscription`).

A delivery the module refused (`4xx` other than `408`, `425`, `429`) or that ran out of attempts is
a dead letter. List an install's:

```bash
curl -s -H "Authorization: Bearer $TOKEN" \
  "$BASE/<slug>/api/tenant-module-dead-letters?filter[tenantModule]=<id>" | jq '.data[].attributes'
```

`lastError` is a code (`MODULE_STATUS_400`, `TIMEOUT`, `UNREACHABLE`, …), never the module's body.
Fix the module, then replay (a personal access token with `MANAGE_MODULES` may):

```bash
curl -s -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/vnd.api+json' \
  "$BASE/<slug>/api/tenant-module-dead-letter-replays" \
  -d '{"data":{"type":"tenant-module-dead-letter-replays","relationships":{"deadLetter":{"data":{"type":"tenant-module-dead-letters","id":"<letter>"}}}}}'
```

The replay reaches that install alone, at attempt 1, with the same `Idempotency-Key`, so a module
that already handled it ignores it. `DELETE /api/tenant-module-dead-letters/<letter>` discards one.
A disabled install refuses a replay (`409`); enable it first. Operators can do the same with `kn
events dead list|replay|discard` (runbook [`outbox.md`](outbox.md)).

A module that stops answering opens its breaker: deliveries wait until `retryAt` without calling it
and are not spent meanwhile. A durable that a removed install left behind is deleted at the next
start (startup task `module delivery consumers`).

## A port call that fails

A module's `POST /<slug>/api/port-calls` (kn-dev spec p4/07; [`../modules.md`](../modules.md) →
Ports and the broker) answers an error document whose `code` and `meta` say why. No log line holds
the input or the output.

| Answer | Look at |
|---|---|
| `403 PORT_NOT_DECLARED` | The caller's last apply does not require `meta.port`. Upgrade or re-apply the caller with the port in its manifest's `requires`, and consent. |
| `503 PORT_PROVIDER_UNAVAILABLE` `no-provider` | The tenant has no install of the port's module, or its version provides an older port version. Install or upgrade the provider. |
| `… not-active` | The provider install is disabled or not `active`. Enable it. |
| `… degraded` | The provider's breaker is open: see A degraded install above. `Retry-After` says when. |
| `… unreachable` | The provider could not be reached, or answered `502`/`503`/`504`. Check its health and `kn.module.call.duration{kind="port"}`. |
| `… not-deployed` | A native provider without an address here: add `<module id>=<url>` to `KN_NATIVE_MODULE_URLS` on every core replica (see A native module is not deployed). |
| `422 PORT_OPERATION_UNKNOWN` | The provider's version has no `meta.op` for the port. |
| `504 PORT_TIMEOUT` | The provider did not answer within the least of the operation's and the caller's `timeoutMs`. |
| `502 PORT_ANSWER_INVALID` | The provider answered another status (`meta.status`) or a body of neither shape (`meta.reason`). Fix the provider. |
| `429 RATE_LIMIT_EXCEEDED` | The caller passed `modules.ports.max-calls-per-minute`. |

`kn.module.port_calls{caller_kind, outcome}` counts every call and refusal by outcome. A caller that
retries should send `idempotencyKey`, so the provider sees one `Idempotency-Key` for the repeats.

A system module's `POST /internal/port-calls` (kn-identity's mail) answers `401` with no body when
the internal token or its `Kn-System-Call` is refused: core logs the failed check (`S1`–`S9`,
target `security`), never a claim. `503` with no body means core could not read kn-identity's
JWKS at `KN_IDENTITY_INTERNAL_URL` (`kn-identity's JWKS could not be read`): check kn-identity's
internal listener and the shared `KN_INTERNAL_TOKEN`. `404 TENANT_NOT_FOUND` is a tenant that is
not `ACTIVE`.

## A native module is not deployed

A native module (kn-notify) is reached at its address in `KN_NATIVE_MODULE_URLS` (kn-dev spec p4/07
C16; [`../modules.md`](../modules.md) → Native calls): `kn serve` sets it itself; a split install
sets `<module id>=<url>` on every `kn-core` replica, for example
`kn-notify=http://kn-notify:8081/modules/kn-notify`. A bad value refuses startup (`78`, naming the
entry's position). Without it the module's flow actions fail `Module.Unavailable` (`not deployed`),
its job runs retry with `MODULE_UNAVAILABLE`, its ports answer `503` `not-deployed` and the
credential tests of its types answer `503`. The startup task `module registry seed` warns ("a native
address names a module that no distribution version declares a native capability for") when the
registry has no native version of a listed module yet: run that module's migrate.

## A distribution module changed

Core reads distribution modules outside its own index (kn-notify's, registered by kn-notify's
migrate) from the platform registry once, at startup (kn-dev spec p4/07 D7;
[`../modules.md`](../modules.md) → Distribution modules). After a release of such a module:

1. Run the module's migrate (`kn migrate` in the all-in-one image, `kn-notify migrate` in a split
   install) before core's replicas start: the split stack orders it before `kn-core`, and a
   Kubernetes install orders its Jobs the same way. It registers the version, withdraws the
   module's older one and installs the module's tenant content into every tenant. The migrates of
   several modules may run at the same time, after core's: each waits for the one before it.
2. Restart core's replicas (`kubectl rollout restart deployment/kn-core`). Running replicas keep
   the content they started with until then.

A replica that started while the database was down, or before that migrate ran, is not ready:
its startup task `module registry seed` says "the registry's distribution modules are [...], this
process loaded [...] at start: restart it once `<migrate command>` has run". Restart it.

Another service's own `module registry seed` ("module registry behind: run `<its migrate>`") means
its version is not in the registry yet: run its migrate.
