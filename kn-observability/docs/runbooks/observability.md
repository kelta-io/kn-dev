# kn-observability runbook

kn-observability serves each workspace's request log, request detail and log viewer (kn-dev
spec p5/17) from the platform's trace store (Tempo) and log store (Loki), and its metrics and
dashboards (spec p5/18) from the metrics store (Prometheus or Mimir) the trace store's metrics
generator writes. It is a native platform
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

The metrics store extends the boundary (spec p5/18 C23): only the trace store's generator writes
the span metrics series, in an org (`observability.metrics.org-id`, or the shared one) nothing
else writes to, and the store's write endpoint is reachable only from the generator. The
services' own OTLP metrics go to another org or store.

## The span metrics generator (spec p5/18 C2)

The dashboards read span metrics over the edge's entry spans. The trace store's generator must
produce them exactly as kn-protocol `docs/telemetry.md` → Span metrics says: Tempo's
`span-metrics` processor, an include filter on `span.kn.entry = true`, the dimensions `kn.tenant.id`,
`kn.entry`, `kn.route`, `http.request.method`, `http.response.status_code`, every intrinsic
dimension off, no dimension mappings, the 8 buckets 5 ms to 10 s. kn-dev's `compose/lgtm/tempo.yaml`
is a working config.

**Series budget.** Each `(tenant, route, method, status)` is 12 series (1 counter, 8 buckets,
`+Inf`, `_sum`, `_count`). Plan for

    series ≈ tenants × routes × methods × statuses × 12

with about 30 core routes plus the modules' routes, up to 8 methods, and about 8 statuses an
anonymous caller can reach (the edge's refusals): about 23 000 series per tenant at worst. Set the
generator's `max_active_series` and the metrics store's per-org series limit above that, and
alert on the generator's series-limit counter (Tempo: `tempo_metrics_generator_registry_series_limited_total`):
a dropped series is a workspace's numbers gone missing, which the metric probe cannot see.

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

| `observability.metrics.query-url` | null | The metrics store's Prometheus HTTP API base (`/api/v1/…` is appended). Null: the metrics routes answer `424 TELEMETRY_UNAVAILABLE`. |
| `observability.metrics.org-id` | null | `X-Scope-OrgID` for the metrics store; null falls back to `observability.backends.org-id`. |
| `observability.metrics.calls-metric` | `traces_spanmetrics_calls_total` | The span metrics call counter. |
| `observability.metrics.latency-metric` | `traces_spanmetrics_latency` | The latency histogram's base name (`_bucket`, `_sum`, `_count`). |
| `observability.metrics.max-range-hours` | 720 | The longest range a metrics query may cover (`400 RANGE_TOO_LONG`). |
| `observability.metrics.min-step-seconds` | 60 | The smallest series step (`400 STEP_TOO_SMALL`); keep it at least the generator's flush interval. |
| `observability.metrics.max-concurrent-queries` | 4 | Metrics store queries one workspace may run at once; the rest wait up to `observability.query.timeout-ms`. |

The credential is sent to the metrics origin too. Metrics answers are cached 15 s per workspace
and query.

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
| `424 TELEMETRY_UNAVAILABLE` (`meta.backend` `traces`, `logs` or `metrics`) | The backend is not configured, did not answer within `observability.query.timeout-ms`, or answered `5xx` (for metrics also `429`, a Prometheus `timeout` or `unavailable` error, or a partial-data warning). Never an empty list or zeros. | the `query-url` setting, the backend's health, the network path from kn-observability |
| `424 TELEMETRY_QUERY_FAILED` | The backend refused the query (`4xx`): a bad credential (`401`/`403`), a wrong org id, a stream selector Loki does not accept. | the credential, `org-id`, `stream-selector` |
| `424 TELEMETRY_QUERY_FAILED`, `meta.backend` `metrics`, `meta.reason` `metric-missing` | The metrics store has no series of `observability.metrics.calls-metric` or `latency-metric`: the generator is off, writes another name, or writes to another org. Never zeros. | the generator's config, the metric-name settings, `metrics.org-id` |
| `424 TELEMETRY_ANSWER_TOO_LARGE` | The answer passed `observability.query.max-response-bytes`; for a request detail also Tempo's `422` (the trace is over Tempo's own size limit, e.g. `max_bytes_per_trace`; the trace exists); for metrics also a `422` or `errorType: execution` (the store's sample or series limit). | a narrower range or filters; raise the cap; for a trace, why it grew so large (many spans joined into one trace) |
| `404 REQUEST_NOT_FOUND` | The trace has no entry span of the caller's workspace: unknown, expired, or another workspace's. The three are not told apart. | retention, sampling (`meta.sampleRatio`) |
| an empty list | The backend answered and holds nothing in the range for the workspace. | sampling, the range, whether the services export (`OTEL_EXPORTER_OTLP_ENDPOINT`) |

`kn_observability_rows_dropped_total` counts backend rows dropped because they lacked the
workspace's tenant (or, for logs, the visible mark; for metrics, `backend="metrics"`, a series
with a bad route, method or status label). It should stay at zero; a rising count means
the tenant matcher and the backend disagree, or something writes signals it should not (the
ingest boundary above).
