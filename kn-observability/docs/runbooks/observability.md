# kn-observability runbook

kn-observability serves each workspace's request log, request detail and log viewer (kn-dev
spec p5/17) from the platform's trace store (Tempo) and log store (Loki). It is a native platform
module: core calls it at the address `KN_NATIVE_MODULE_URLS` names (split:
`http://kn-observability:8080/modules/kn-observability`; `kn serve` mounts it on its loopback
listener). It needs `KN_CORE_INTERNAL_URL` and `KN_INTERNAL_TOKEN`; every other knob is a
platform setting.

## The ingest boundary (spec C33)

A workspace's request log is only as trustworthy as whatever can write to the backends: a process
that can send OTLP can forge `kn.tenant.id`, and no query can tell a forged signal from a real
one. So:

- Only the platform's own processes (the distribution's services and modules) get
  `OTEL_EXPORTER_OTLP_ENDPOINT`. A tenant's or a third party's `http` module never does.
- The OTLP ingest endpoint is reachable only from them: the stack's network in compose; a
  NetworkPolicy or an authenticated collector in Kubernetes.
- Nothing else writes to the trace or log store: no node log scraper into the streams
  `observability.logs.stream-selector` selects.

## Settings

| Setting | Default | What |
|---|---|---|
| `observability.traces.query-url` | null | Tempo's HTTP API base. Null: the request log answers `424 TELEMETRY_UNAVAILABLE`. |
| `observability.logs.query-url` | null | Loki's HTTP API base. Null: the log viewer answers `424 TELEMETRY_UNAVAILABLE`. |
| `observability.logs.stream-selector` | `{service_name=~".+"}` | The LogQL stream selector every log query starts with; it must select only the platform's OTLP streams. |
| `observability.backends.org-id` | null | When set, sent as `X-Scope-OrgID` on every backend call (a multi-tenant Tempo or Loki with one platform org). |
| `observability.backends.credential` | null | The platform credential (type `kn-observability-backend`) whose `authorization` value is sent as `Authorization`, only to the two configured origins. |
| `observability.query.timeout-ms` | 10000 | One backend call's deadline. |
| `observability.query.max-range-hours` | 168 | The longest range a query may cover (`400 RANGE_TOO_LONG`). |
| `observability.query.max-response-bytes` | 8388608 | A larger backend answer is `424 TELEMETRY_ANSWER_TOO_LARGE`. |
| `observability.traces.exposed-attributes` | the eight request attributes | Span attribute keys the request detail shows; the tenant and user keys are never shown. |
| `observability.logs.exposed-attributes` | `[]` | Log attribute keys the log viewer shows. |

Settings change at runtime: each call reads them, and a change reaches every pod through
`ConfigChanged`.

## The backend credential

Create a platform credential of type `kn-observability-backend` (`/api/admin/platform-credentials`)
whose `authorization` is the whole header value (`Bearer …` or `Basic …`), then name it in
`observability.backends.credential`. kn-observability reads it through core's
`module.platform-credential` capability, keeps it at most 60 s, and drops it at once on a
`platform-credentials` change. It is never logged and never sent to another origin; a redirect
is not followed.

## What the answers mean

| Answer | Meaning | Look at |
|---|---|---|
| `424 TELEMETRY_UNAVAILABLE` (`meta.backend` `traces` or `logs`) | The backend is not configured, did not answer within `observability.query.timeout-ms`, or answered `5xx`. Never an empty list. | the `query-url` setting, the backend's health, the network path from kn-observability |
| `424 TELEMETRY_QUERY_FAILED` | The backend refused the query (`4xx`): a bad credential (`401`/`403`), a wrong org id, a stream selector Loki does not accept. | the credential, `org-id`, `stream-selector` |
| `424 TELEMETRY_ANSWER_TOO_LARGE` | The answer passed `observability.query.max-response-bytes`. | a narrower range or filters; raise the cap |
| `404 REQUEST_NOT_FOUND` | The trace has no entry span of the caller's workspace: unknown, expired, or another workspace's. The three are not told apart. | retention, sampling (`meta.sampleRatio`) |
| an empty list | The backend answered and holds nothing in the range for the workspace. | sampling, the range, whether the services export (`OTEL_EXPORTER_OTLP_ENDPOINT`) |

`kn_observability_rows_dropped_total` counts backend rows dropped because they lacked the
workspace's tenant (or, for logs, the visible mark). It should stay at zero; a rising count means
the tenant matcher and the backend disagree, or something writes signals it should not (the
ingest boundary above).
