# Telemetry contract

What every platform process writes to the trace and log backends, and what kn-observability
reads back for a tenant (kn-dev spec p5/17). Traces, logs and metrics go out over OTLP/HTTP when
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
conventions. The tenant's slug and the user's email are never written.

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
