# Telemetry contract

What every platform process writes to the trace and log backends, what the trace store derives
into the metrics store, and what kn-observability reads back for a tenant (kn-dev specs p5/17,
p5/18). Traces, logs and metrics go out over OTLP/HTTP when
`OTEL_EXPORTER_OTLP_ENDPOINT` is set (kn-sdk-rust `kn-telemetry`).

## Attributes

| Attribute | On | Value | Written by |
|---|---|---|---|
| `kn.tenant.id` | spans, log records | the tenant's UUID, hyphenated, lower case | `kn_telemetry::tenant::record` only (C1); every descendant span and every record inside inherits it. A conflict exports no tenant at all. Loki stores it as `kn_tenant_id` |
| `kn.user.id` | spans | the verified caller's user id (C2–C4) | kn-edge (a token of the request's tenant), kn-service (the assertion's `sub`), kn-module (the route call's `caller.sub`) |
| `kn.entry` | spans | `true` on the edge's `edge.request` span | kn-edge (C2). One trace may hold several entry spans |
| `kn.request.id` | entry spans | the request id (spec p1/08 C4) | kn-edge |
| `kn.route` | entry spans | the route id (`core.api.records`, `module.<id>.<key>`) | kn-edge |
| `url.path` | entry spans | the path only, never the query | kn-edge |
| `kn.visible` | log records | `true` on a record a tenant may read (C7) | `kn_telemetry::tenant_event!` only. Loki stores it as `kn_visible` |

`http.request.method` and `http.response.status_code` follow the OpenTelemetry semantic
conventions. On the entry span the method is bounded (p5/18 C1): one of `GET HEAD POST PUT PATCH
DELETE OPTIONS`, else `_OTHER`; the raw method of an `_OTHER` request is never recorded. The
tenant's slug and the user's email are never written.

Every signal carries the process's resource: `service.name` (`OTEL_SERVICE_NAME`, else the binary's
name) and `service.version`. Loki stores a log record's `service.name` as the stream label
`service_name`, which `/logs`' `filter[service]` reads; `unknown_service` there means a sender
without it.

`kn.tenant.id` and `kn.entry` are never resource attributes (p5/18 C21): kn-telemetry drops them
from `OTEL_RESOURCE_ATTRIBUTES` and from code at startup and logs `warn`, so no backend that falls
back from span to resource attributes can stamp a process's every span with one tenant.

## Span metrics (p5/18 C2)

The trace store's metrics generator (Tempo's `span-metrics` processor) derives, from spans with
`kn.entry = true` only (an include filter policy on `span.kn.entry = true`):

- a call counter and a latency histogram with buckets 5 ms, 25 ms, 100 ms, 250 ms, 500 ms, 1 s,
  2.5 s and 10 s;
- with exactly the dimensions `kn.tenant.id`, `kn.entry`, `kn.route`, `http.request.method` and
  `http.response.status_code`, read from **span** attributes. Every intrinsic dimension (service,
  span name, span kind, status) is off, and there are no dimension mappings.

In PromQL the labels are `kn_tenant_id`, `kn_entry`, `kn_route`, `http_request_method` and
`http_response_status_code`. The metric names are the settings `observability.metrics.calls-metric`
(default `traces_spanmetrics_calls_total`) and `observability.metrics.latency-metric` (default
`traces_spanmetrics_latency`, read as `_bucket`, `_sum` and `_count`). A span without
`kn.tenant.id` gives series without the label, which no tenant reads. Counts are of exported entry
spans: below a `telemetry.traces.sample-ratio` of 1 they are a sample (every answer carries
`meta.sampleRatio`).

kn-dev's test stacks apply this in `compose/lgtm/tempo.yaml`; a deployment applies it in its own
trace store's config.

## What a tenant sees (C7)

- No body, header value, query string, token, cookie or email is ever in a signal.
- A span is shown to a tenant only when it carries that tenant's `kn.tenant.id`; its attributes
  only when `observability.traces.exposed-attributes` lists them (never `kn.tenant.id` or
  `kn.user.id`).
- A log record is shown only when it carries the tenant's `kn.tenant.id` **and** `kn.visible =
  true`. A log message is free text a developer writes, so only `tenant_event!` records (a literal
  message, typed fields: ids, codes, counts, durations) are visible: kn-service's request
  completion line, the edge's refusal reason codes, job and flow run outcomes, module call
  outcomes and outbox dead-letter notices. Every other record stays with the platform operator.

kn-observability adds the tenant matcher to every query itself (C14) and checks every row the
backend answers again (C15); a caller's filter can never name or widen the tenant.

## The ingest trust boundary (C33)

A tenant's request log is only as trustworthy as whatever can write to the backends: a process
that can write OTLP can forge `kn.tenant.id`, and the read-side check cannot tell a forged signal
from a real one. So:

1. Only the platform's own processes (the distribution's services and modules) get
   `OTEL_EXPORTER_OTLP_ENDPOINT`. A tenant's or a third party's `http` module never does.
2. The OTLP ingest endpoint is reachable only from them: the stack's network in compose (no
   published port), a NetworkPolicy or an authenticated collector in Kubernetes.
3. Nothing else writes to the trace or log store: no node log scraper ships the same stdout lines
   (they would list each line twice), no other tenant of the backends shares their org.

The metrics store extends the boundary (p5/18 C23): only the trace store's generator writes the
span metrics series. They live in an org (`observability.metrics.org-id`, or the shared one) that
nothing else writes to, and the store's write endpoint is reachable only from the generator. The
services' own OTLP metrics go to another org or store. A process that can write to the metrics
store can forge `kn_tenant_id`, and kn-observability's answer check cannot tell a forged series
from a real one.
