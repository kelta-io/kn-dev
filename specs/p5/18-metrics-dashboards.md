# P5.18 — kn-observability: metrics and dashboards

> **Amended by [p4/16](../p4/16-retire-module-code-ui.md) C10** (C15): the pages are views of
> catalog parts; no UI bundle.
>
> **Status:** ✅ Built ([#677](https://github.com/kelta-io/kn-dev/pull/677); implementer, 2026-11-19; the build's departures are §10).
> Spec reviewed (Craig, 2026-11-19: "continue the plan and approve everything for
> me"; Q1–Q3 taken as recommended, §5), given after the reviewer bot's review: its 16 findings
> are answered in §9. **Security slice for its spec:** it adds a tenant read path (the metrics
> queries, C3–C6) to 17's query port, changes kn-edge's entry span (C1) and kn-telemetry's tenant
> strip (C21), and makes the span metrics generator's config decide what a metric's tenant label
> means (C2), so the reviewer bot reviewed this spec for tenant isolation of metric reads, as for
> spec p5/17.
> **Security paths it touches** (CLAUDE.md rule 10, `.github/security-paths.yaml`): kn-observability
> `crates/kn-observability/src/query/` (the Prometheus adapter and the PromQL renderer, C3–C6) and
> `ui/**` (the dashboard components, C15); kn-edge `crates/kn-edge/src/trace.rs` (C1); kn-sdk-rust
> `crates/kn-telemetry/src/tenant.rs` (C21). **New security path:** kn-dev `compose/lgtm/` (the
> generator config, C2), added to `.github/security-paths.yaml` in the PR that adds it; homelab-argo's
> staging Tempo config is reviewed the same way there. Each code PR names the paths it touches and
> waits for Craig's review.
>
> **Repos:** kn-dev only: `kn-observability/`, `kn-edge/`, `kn-sdk-rust/`, `kn-protocol/`, `compose/`, `scripts/`, `.github/`,
> `acceptance/platform-modules/`. **Extractor session:** the p5/18 extractor session, 2026-11-18.
> **Implementer session:** the p5/18 implementer session, 2026-11-19.
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows the
> jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/pages/`. Short names: `MC` =
`W/controller/MetricsController.java`, `OQS` = `W/service/ObservabilityQueryService.java`, `OSC` =
`W/controller/ObservabilitySettingsController.java`, `OV` =
`UI/MonitoringPage/MonitoringOverviewPage.tsx`, `EP` = `UI/EndpointPerformancePage/EndpointPerformancePage.tsx`,
`ED` = `UI/ErrorDashboardPage/ErrorDashboardPage.tsx`. Prod numbers are from today's Kelta's
database, read on 2026-11-18.

Kelta Next's sources are spec p5/17 (the module, its query port, its settings and its pages; every
`17 Cn` below is that spec's), p4/08 (module UI), p4/09 (seeded setup pages), p2/19 (the generic
settings editor) and p1/04 (settings). README design call 9 applies unchanged.

## 1. Scope

Inventory rows: `observability.metrics-api`, `observability.overview`,
`observability.endpoint-performance`, `observability.error-dashboard`, `observability.settings`.

A tenant admin today opens Monitoring to see how the tenant's API is doing: request volume,
latency percentiles, errors, refused sign-ins and rate limiting over a time range, which endpoints
are slow, and which fail. Today's metrics queries carry **no tenant matcher at all** (R11): every
tenant admin sees the whole platform's numbers as their own. This slice does the job per tenant,
with 17's isolation rules:

- **Metrics from the entry spans.** Per-tenant request counts and latency come from the trace
  store's span metrics over the edge's entry spans, with `kn.tenant.id` as a dimension (17 C8: the
  services' own instruments keep no tenant label). The metrics store is any Prometheus-compatible
  API (Mimir in production, the LGTM image's Prometheus in the test stacks).
- **Three metric routes** on 17's module, through 17's port: a summary, time series and an
  endpoint table. The port builds every PromQL query itself, tenant matcher first, and checks
  every answer series again.
- **Three seeded dashboards** (overview, endpoint performance, errors) as views that place four
  new components of the module's UI bundle, which an admin can rearrange like any view.
- **Settings.** The module's settings are platform settings in the generic settings editor;
  `observability_settings` is not ported (C14).

The cases are `acceptance/platform-modules/tests/metrics.spec.ts` (§6), which slice 23 lists with
17's.

### Terms

- **Entry span**, **tenant scope**, **the backends:** as 17 → Terms. The backends gain the
  **metrics store**: a Prometheus HTTP API (`/api/v1/query`, `/api/v1/query_range`).
- **Span metrics:** the counter and latency histogram the trace store's metrics generator derives
  from entry spans and writes to the metrics store (C2).
- **Endpoint:** one `(kn.route, http.request.method)` pair of entry spans. `kn.route` is the edge
  route id (17 C2), so an endpoint is as fine as the route table: all collection calls share
  `core.api` (§5 Q2).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A summary over a range gives total requests, error count and error rate, average latency, auth failures (`401`, `403`) and rate-limited requests (`429`). Today's range is fixed at the last 24 h. | `MC:83-110`; `OQS:369-404`; `OV` tiles |
| R2 | Time series over a range: request rate (req/s), latency p50/p95/p99, errors, auth failures and rate-limited counts per step. | `MC:30-81`, `:177-201`; `OQS:168-243`; `OV` `CHART_CONFIGS` |
| R3 | The step is derived from the range when not given: ≤ 6 h → 60 s, ≤ 24 h → 5 min, ≤ 7 d → 30 min, else 2 h. | `MC:203-214` |
| R4 | Time ranges are chosen from presets 1 h, 6 h, 24 h, 7 d, 30 d; the overview defaults to 24 h. | `OV` `TIME_RANGES`, `useState('24h')` |
| R5 | The overview filters its charts by route. | `OV:167`, `:189-204`, `:290-300` |
| R6 | Endpoint performance lists endpoints with request count, p50, p95, p99 and average latency, sortable by any column, p95 descending by default. | `MC:112-132`; `OQS:296-339`; `EP` |
| R7 | The error dashboard shows error rate, total errors and the number of failing endpoints, and lists endpoints by error count with their status codes; a row opens the request log filtered to it. | `MC:134-154`; `OQS:344-364`; `ED` |
| R8 | The overview shows the top errors and the slowest endpoints, each linking to its full dashboard and to the request log. | `OV:320-420` |
| R9 | An error is a `4xx` or `5xx` answer. | `OQS:197-198`, `:349`, `:376-377` |
| R10 | Only an admin with the setup permission reads the dashboards (`VIEW_SETUP`). | `kelta-ui/app/src/App.tsx:1283-1310` |
| R11 | *Reference bug, fixed (C3):* no metrics query has a tenant matcher (`tenantSlug` is taken and never used), so every tenant reads the whole platform's numbers. | `OQS:168-404` |
| R12 | *Reference bug, fixed (C5):* `step` is concatenated into PromQL unescaped (`…[" + step + "]`), so a caller writes arbitrary PromQL. | `MC:36`, `:53-55`; `OQS:171-172` |
| R13 | *Reference bug, fixed (C6):* a Mimir failure answers `200` with zeros, so a broken backend looks like a quiet tenant. | `OQS:673-704`, `:248-263` |
| R14 | *Reference bug, fixed (C8):* an unknown `metric` silently answers the request rate. | `MC:196-199` |
| R15 | *Reference bug, fixed (C9):* the route filter is accepted and never applied; the error table's `statusCodes` is never filled. | `MC:37`, `:58-59`; `ED:35`, `:115` |
| R16 | *Reference bug, fixed (C7):* `NaN` (no data) is answered as `0`, so "no requests" and "0 ms latency" look alike. | `OQS:258`, `:713` |

## 3. Deliberate changes

### Where per-tenant metrics come from

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The entry span's method is bounded** (kn-edge `crates/kn-edge/src/trace.rs`, a security path). The edge records `http.request.method` on `edge.request` as the request's method when it is one of `GET HEAD POST PUT PATCH DELETE OPTIONS`, else `_OTHER` (OpenTelemetry semantic conventions), through a new span mapping in kn-edge-core beside `method_label` (whose `other` label on `kn_edge_request_duration_seconds` is unchanged). The raw method of an `_OTHER` request is not recorded. 17's request log shows `_OTHER` for such a request, and 17's `filter[method]` accepts `_OTHER` (`routes/params.rs` `METHODS`), so an `_OTHER` endpoint row opens its requests. | yes (17's `method`) | The method becomes a metrics dimension (C2); a raw method would let any anonymous caller create series without bound |
| C2 | **Span metrics over the entry spans, with the tenant as a dimension.** The trace store's metrics generator (Tempo's `span-metrics` processor in the test stacks and in staging) derives, from spans with `kn.entry = true` only (an include filter policy on `span.kn.entry = true`), a call counter and a latency histogram with exactly the dimensions `kn.tenant.id`, `kn.entry`, `kn.route`, `http.request.method`, `http.response.status_code`, read from **span** attributes: every intrinsic dimension (service, span name, span kind, status) off, no dimension mappings, no other dimension. The histogram has 8 buckets (5 ms, 25 ms, 100 ms, 250 ms, 500 ms, 1 s, 2.5 s, 10 s). It writes them to the metrics store. In PromQL the labels are `kn_tenant_id`, `kn_entry`, `kn_route`, `http_request_method`, `http_response_status_code`; the metric names are the settings `observability.metrics.calls-metric` and `observability.metrics.latency-metric` (C13). This is backend configuration, not code: `compose/lgtm.yaml` mounts a Tempo config (`compose/lgtm/tempo.yaml`) that sets it, kn-protocol `docs/telemetry.md` states it as the contract, and kn-observability's runbook and homelab-argo's staging Tempo apply it. A span without `kn.tenant.id` (17 C1: no context, or a conflict) gives series without the label, which no tenant reads. Counts are of exported entry spans: below a `telemetry.traces.sample-ratio` of 1 they are a sample, and every answer carries `meta.sampleRatio` as 17's list does. | no | 17 C8. The entry span is the one record of a request that already carries a verified tenant (17 C2); the series' tenant label has exactly the trust of 17's request log (17 C33). No value a caller picks freely is a label. **Cardinality:** each `(tenant, route, method, status)` is 1 counter plus 11 histogram series (8 buckets, `+Inf`, `_sum`, `_count`). Worst case per tenant: routes × 8 methods × statuses × 12, where an anonymous caller can reach every edge refusal status (about 8) on every route; about 30 core routes give ≈ 23 000 series per tenant. So the generator's `max_active_series` and the metrics store's per-org series limit are set for the platform's tenant count (the runbook gives the formula), and the generator's dropped-series counter has an alert: a dropped series is a tenant's numbers gone missing, which the C22 probe cannot see |

### The metrics queries (the port)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **The port gains three methods** (`src/query.rs`): `metric_summary(scope, MetricFilter)`, `metric_series(scope, SeriesFilter)` and `metric_endpoints(scope, EndpointFilter)`, each taking a `TenantScope` (17 C11) and typed filters parsed from the route's query (C10); none takes query text. A Prometheus adapter (`src/query/prometheus.rs`) implements them over the metrics store with 17's bounded client (17 C17: deadline, answer cap, no redirect, `X-Scope-OrgID`, the credential's `Authorization` sent only to the configured origin, 17 C18). There is no query language. **Load:** a pod runs at most `observability.metrics.max-concurrent-queries` (default 4, 1–32) metrics-store queries per tenant at a time; a query past that waits for a slot within the route's deadline, else `424 TELEMETRY_UNAVAILABLE`. `from` and `to` are aligned down to the step (series) or to the minute (summary, endpoints), and an answer is cached per tenant and rendered query for 15 s, so concurrent and refreshed dashboards repeat no query. Each route runs the fewest queries C4 allows: summary 6, series 1–3, endpoints 6. Module routes are under the edge's rate admission like every tenant route (spec p2/06). | no | 17 C12: "slice 18 adds metrics to it". One grantable permission must not let a tenant load the platform's shared metrics store without limit |
| C4 | **PromQL is built, never concatenated** (`src/query/render.rs`, the one renderer, beside TraceQL and LogQL):<br><br>- **Selectors.** Every vector selector is `<metric>{kn_tenant_id="<tenant>", kn_entry="true", kn_route!~"module\\.kn-observability\\..*", <filters>}`: the tenant and entry matchers are always the first two, and the module's own routes are left out (17 C13's rule) unless `filter[route]` names one of them, which replaces that matcher. Filters are typed matchers: `kn_route="<literal>"`, `http_request_method="<method>"`, and the status classes as `http_response_status_code=~"4.."`, `=~"5.."`, `=~"401\|403"` or `="429"`, written from the parsed class or integer, never from caller text. Every latency selector (`_bucket`, `_sum`, `_count`) also has `http_response_status_code!="101"`: an upgraded connection's entry span (a WebSocket's) lasts as long as the connection is open, which is not a response time. The counts keep those requests.<br>- **Aggregations.** Every aggregation is `sum by (kn_tenant_id, …)` with a fixed label list, so every answer series still carries the tenant; never `without`, `topk`, `or`, `unless`, `on`/`ignoring`, offsets, `@` or subqueries. The only functions are `rate`, `increase` and `histogram_quantile` with a quantile from {0.5, 0.95, 0.99}. **Counts come from one query** per route: `sum by (kn_tenant_id, http_response_status_code) (increase(<calls>{…}[Ns]))` for the summary, `sum by (kn_tenant_id, kn_route, http_request_method, http_response_status_code) (…)` for the endpoints. `requests`, `clientErrors`, `serverErrors`, `authFailures`, `rateLimited` and `statuses` are all sums over that one answer, so `requests` is always the sum of the statuses and `errorRate` ≤ 1. Averages use one `_sum` and one `_count` query, by the same labels. Ratios, averages and sorting are computed by the module, never by PromQL binary operators.<br>- **Values.** Range windows are rendered as integer seconds (`[3600s]`) from parsed numbers; metric names come from the guarded settings (C13) and are checked again against `^[a-zA-Z_:][a-zA-Z0-9_:]{0,199}$` before rendering; every label value goes through 17 C14's `quote`.<br><br>The renderer is unit-tested with 17's hostile corpus, each rendered query parsed by a PromQL parser that must find, in every vector selector, the tenant and entry matchers first, and in every aggregation the `kn_tenant_id` label kept. | no (R11, R12 gone) | R11: today's queries have no tenant at all; R12: today's `step` is PromQL injection |
| C5 | **Answers are checked again.** The adapter keeps only result series whose `kn_tenant_id` label equals the scope's tenant; any other series is dropped and counted (`kn_observability_rows_dropped_total{backend="metrics"}`) and never logged with its content. So is a series whose `kn_route` fails 17's route id syntax, whose method is not one of the eight values of C1, or whose status is not an integer 100–599: no label value reaches a client unchecked. | no | 17 C15's defence in depth: a renderer bug or a backend that ignores a matcher still cannot show another tenant's numbers |
| C6 | **Backend behaviour** is 17 C17's with `meta.backend` `metrics`: `424 TELEMETRY_UNAVAILABLE` (not configured, unreachable, timed out, `5xx`, `429`, or Prometheus `status: "error"` with `errorType` `timeout` or `unavailable`), `424 TELEMETRY_ANSWER_TOO_LARGE` (over the byte cap, or a `422`/`errorType: execution` answer, which is how Prometheus and Mimir refuse a query over their sample or series limits) and `424 TELEMETRY_QUERY_FAILED` (any other `4xx`, a `3xx`, any other `status: "error"`, or an answer whose `resultType` is not the one the query asks for; the module logs the error type at `error`, never the query). The calls of one route run concurrently, each with `observability.query.timeout-ms`; one failing call fails the route. Never an answer of zeros (R13). A Prometheus warning that reports partial or truncated data is `424 TELEMETRY_UNAVAILABLE`; other warnings are ignored. | yes | R13 |
| C7 | **Numbers.** Counts are `increase` results rounded to integers. A latency with no requests in its window, or only upgraded connections (C4), is `null`, never `0` (R16); a count with no series is `0` (span metrics create no series until a request), which C22's probe makes safe: zeros are answered only when the metrics exist. Latency is in milliseconds with 3 decimals. `errorRate` is `(clientErrors + serverErrors) / requests`, a fraction 0–1 with 4 decimals, `null` when `requests` is 0. | yes | R16: "no data" and "zero" differ |

### The routes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **Three module routes** in `module-routes.json` (17 C13's conventions: `GET`, `auth: required`, permission `KN_OBSERVABILITY__READ`, `kind: http`, `timeoutMs` 35000, JSON:API answers):<br><br>- `metrics-summary`: `GET /metrics/summary`<br>- `metrics-series`: `GET /metrics/series`<br>- `metrics-endpoints`: `GET /metrics/endpoints`<br><br>Public paths `/{slug}/modules/kn-observability/metrics/{summary,series,endpoints}`.<br><br>**Common filters** (all optional unless said): `filter[from]`, `filter[to]` as 17 C13 (default `to` = now, `from` = `to` − 1 h; `400 INVALID_RANGE`), with the cap `observability.metrics.max-range-hours` (`400 RANGE_TOO_LONG`, `meta.maxHours`); `filter[route]` (17's route id syntax, exact); `filter[method]` (one of the seven methods or `_OTHER`). A bad value is `400 INVALID_FILTER` with `source.parameter`; any other parameter is `400 INVALID_QUERY`. Every answer's `meta` holds `sampleRatio`, `from` and `to` (RFC 3339, UTC, s).<br><br>**`GET /metrics/summary`**: one `metric-summaries` resource, id `summary`. Attributes: `requests`, `clientErrors` (`4xx`), `serverErrors` (`5xx`), `errorRate`, `authFailures` (`401` and `403`), `rateLimited` (`429`), `latencyMs` `{avg, p50, p95, p99}`.<br><br>**`GET /metrics/series`**: `filter[metric]` (required): `requests` (req/s), `client-errors`, `server-errors`, `auth-failures`, `rate-limited` (counts per step) or `latency` (ms); anything else is `400 INVALID_FILTER` (R14). `filter[quantile]` (latency only): a comma list from `p50,p95,p99`, default all three. `filter[step]`: integer seconds. Answers a list of `metric-series` resources, id the metric (`latency.p95` for a quantile), attributes `metric`, `quantile` (`p50`/`p95`/`p99` or null), `unit` (`requests-per-second`, `count`, `ms`), `stepSeconds`, `points`: `[{at, value}]`, one per step from `from` to `to` aligned to the step, `at` RFC 3339, `value` a number or null (C7).<br>- **Step.** The default is the smallest of 60, 300, 1800, 7200, 21600 and 86400 s that gives at most 360 points (R3's ladder). A given step below `observability.metrics.min-step-seconds` or giving more than 1000 points is `400 STEP_TOO_SMALL` with `meta.minStepSeconds` = `max(min-step-seconds, ceil(range seconds / 1000))`, the smallest step the range allows; above 86400 is `400 INVALID_FILTER`. The window of `rate`/`increase` is the step, so the counts of consecutive points add up.<br><br>**`GET /metrics/endpoints`**: one `metric-endpoints` resource per endpoint with requests in the range, id `<method> <route>` (route `-` when the entry span had none), attributes `route` (or null), `method`, `requests`, `clientErrors`, `serverErrors`, `errorRate`, `statuses` (an object of each `4xx`/`5xx` status with its count, R15), `latencyMs` `{avg, p50, p95, p99}`. `filter[hasErrors]`: `true` lists only endpoints with `clientErrors + serverErrors > 0`. `sort`: one of `requests`, `errors`, `errorRate`, `p50`, `p95`, `p99`, `avg`, `route`, `-` for descending, default `-requests`; a `null` latency sorts last in both directions; ties by `route` then `method` ascending; another value is `400 INVALID_QUERY` at `sort`. `page[size]` 1–100, default 20: the first that many rows; `meta.total` is the number of endpoints. No cursor: it is a ranking, not a log. | yes | R1–R9 as JSON:API, one shape for every number. One endpoints route serves both dashboards (R6, R7) by its `sort` and `filter[hasErrors]`, instead of today's two |
| C9 | **Filters are applied** (R15): `filter[route]` and `filter[method]` restrict every query of the route, and `statuses` is filled from the status label. | yes | R15 |
| C10 | **Parsing.** The routes parse every parameter into C3's typed filters before any backend call (`src/routes/params.rs`, 17's parser), so an invalid value never reaches the renderer; the renderer still quotes every value (C4). | no | 17 C13 |

### Settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **The module's settings are platform settings, edited in the generic settings editor.** kn-observability's `platform/setting-definitions.json` (17 C19) holds every setting the module reads; a platform admin edits them in `core.settings` (spec p2/19 R9) under the category `observability`, and kn-observability applies them only from `ConfigChanged` (rule 3). There is no module settings page and no tenant-scope observability setting; their `platform` exposure keeps them out of a tenant admin's reads (spec p1/04: `404` on `/api/admin/settings/{key}`). The reference's `/monitoring/settings` page and `GET`/`PUT /api/admin/observability-settings` go (C14). | yes | README row 18: the module's settings replace `observability_settings`. The backends and their limits are the platform's, one for every tenant |
| C12 | **17's shared settings cover the metrics store too:** `observability.backends.credential` (sent only to the three configured origins), `observability.backends.org-id` (unless `observability.metrics.org-id` is set, C13), `observability.query.timeout-ms` and `observability.query.max-response-bytes`. | no | One credential and one set of limits for the platform's three backends. The metrics org may differ, because the generator's write org is its own choice (C22) |
| C13 | **New settings** (`owner: module:kn-observability`, `allowedScopes: ["platform"]`, category `observability`):<br><br>Every one has `exposure: "platform"`, as 17's rows do; the URL, org id and metric names are guard settings (a personal access token cannot change them), the limits are not.<br><br>- `observability.metrics.query-url`: the metrics store's Prometheus HTTP API base (`/api/v1/…` is appended; Mimir's is `…/prometheus`), 17 C19's URL schema, default null (`424 TELEMETRY_UNAVAILABLE`, `meta.backend` `metrics`), reached directly, not through `kn-egress`.<br>- `observability.metrics.org-id`: 17's org id syntax or null (default: `observability.backends.org-id` applies). It must be the org the generator writes to.<br>- `observability.metrics.calls-metric`: default `traces_spanmetrics_calls_total`; `observability.metrics.latency-metric`: the histogram's base name, default `traces_spanmetrics_latency` (`_bucket`, `_sum`, `_count` appended). Both `^[a-zA-Z_:][a-zA-Z0-9_:]{0,199}$`, guard settings.<br>- `observability.metrics.max-range-hours`: default 720 (30 d), 1–8784.<br>- `observability.metrics.min-step-seconds`: default 60, 60–3600: at least four times the generator's collection interval (Tempo's default 15 s), so a window always holds samples. An operator whose generator collects more slowly raises it.<br>- `observability.metrics.max-concurrent-queries`: default 4, 1–32 (C3). | no | Rule 1: operator data with seeded defaults. The metric names differ between generators (an OpenTelemetry Collector's span metrics connector names them otherwise), so they are data. Metrics are aggregated, so their range cap is longer than 17's 168 h for traces |
| C14 | **`observability_settings` is not ported.** Its three keys (`trace_retention_days` 30, `log_retention_days` 30, `audit_retention_days` 90) were never read by anything but their own page: retention was meant for OpenSearch ISM policies, which are gone. Prod has 9 rows: the migration's seeds for 3 tenants, none ever edited. Telemetry retention is the backends' own configuration, one for the platform; audit retention is spec p2/11's. The importer (`kn-migrate-from-kelta`) skips the table. | yes | Same job, no dead knobs: a tenant value that changes nothing is a lie in the UI. §5 Q1 |

### UI

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Four new components** in kn-observability's UI bundle (`components` rows, `placements: ["view"]`, version 1.0.0), each calling the module's routes through `useApi` (spec p4/08 C20) and reading the range and filters from the page URL, so components placed on one view share them:<br><br>- **`kn-observability.metric-range`**: the range presets (prop `ranges`, default `["1h", "6h", "24h", "7d", "30d"]`; prop `defaultRange`, default `24h`), each a button labelled with its key and `aria-pressed` when selected, and a custom range, a route select (filled from `GET /metrics/endpoints?page[size]=100`), a method select, and a Refresh button (no timer). URL keys `range`, `from`, `to`, `route`, `method`. A range beyond the cap shows the `RANGE_TOO_LONG` message with its `meta.maxHours`.<br>- **`kn-observability.metric-summary`**: tiles (prop `tiles`, a list of `requests`, `errorRate`, `clientErrors`, `serverErrors`, `authFailures`, `rateLimited`, `avg`, `p50`, `p95`, `p99`), each `data-testid="kn-observability-metric-tile"` with `data-metric`.<br>- **`kn-observability.metric-chart`**: one chart (`data-testid="kn-observability-metric-chart"`, `data-metric`) of `GET /metrics/series` (props `metric`, `quantiles`, `kind` `line`/`area`/`bar`, `title` a message), drawn as inline SVG by the bundle's own code (no chart library), with a `null` point as a gap and the step's values in an accessible table.<br>- **`kn-observability.endpoint-table`**: `GET /metrics/endpoints` (props `sort`, default `-requests`; `hasErrors`, default false; `limit`, default 20; `columns`, default all of Route, Method, Requests, Errors, Error rate, Statuses, P50, P95, P99, Avg). Column headers sort through the route's `sort`; the sort chosen is the component's own state, not a URL key, so two tables on one view sort apart. Rows `data-testid="kn-observability-endpoint-row"`; a row opens `kn-observability.requests` by route name with `route`, `method`, `to`, and `from` clamped to at most 24 h before `to` (the request log's own cap is 17's, shorter than the dashboards'), plus, when the table has `hasErrors`, `status` set to the class (`4xx` or `5xx`) with more errors in the row, `5xx` on a tie (R7, R8). The link is built through the router's route-name API with `URLSearchParams` from values the component checks again (route id syntax, the eight methods), never by string concatenation.<br><br>Each shows `kn-observability-empty` with no data and `kn-observability-unavailable` on a `424`, as 17 C26. Every value is rendered as text (17 C26's rule: route ids and status codes come from the backend), including inside the SVG (text nodes only, no `href` or `xlink:href` from data). The bundle's source test bans `dangerouslySetInnerHTML`, `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `DOMParser` and `createContextualFragment`. Each component's `components` row carries a JSON Schema of its props (enums for `metric`, `kind`, `sort`, `tiles`, `columns` and the range keys; `limit` 1–100), so a view edit with a bad prop is refused at apply (spec p2/41). | yes | R1–R8. A chart library is a dependency of a security path that renders backend data on the app origin; four chart kinds do not need one |
| C16 | **`kn-observability.request-list` 1.1.0** takes `route` in its URL keys and sends it as `filter[route]` (17 C13 already serves it), so an endpoint row opens its requests. | yes | R7, R8 |
| C17 | **Three seeded setup pages** (spec p4/09 C1; `ui-routes` of area `setup` in the category `monitoring`, each needing `KN_OBSERVABILITY__READ` and `VIEW_SETUP` as 17 C25; copy as `module.kn-observability.*` messages):<br><br>- **`kn-observability.overview`** (`/m/kn-observability/overview`, "Overview", sort order 0): a page header, `metric-range`, `metric-summary` (`requests`, `errorRate`, `p95`, `authFailures`, `rateLimited`), charts `requests`, `latency`, `server-errors`, `client-errors`, `auth-failures`, `rate-limited`, then `endpoint-table` "Top errors" (`hasErrors`, `sort` `-errors`, `limit` 5) and "Slowest endpoints" (`sort` `-p95`, `limit` 5), each with a link to its full page.<br>- **`kn-observability.performance`** (`/m/kn-observability/performance`, "Endpoint performance"): header, `metric-range`, chart `latency`, `endpoint-table` (`sort` `-p95`, `limit` 100).<br>- **`kn-observability.errors`** (`/m/kn-observability/errors`, "Errors"): header, `metric-range`, `metric-summary` (`errorRate`, `serverErrors`, `clientErrors`, `authFailures`, `rateLimited`), charts `server-errors` and `client-errors`, `endpoint-table` (`hasErrors`, `sort` `-errors`, `limit` 100).<br><br>Request log and Logs (17) follow Overview in the category. | yes | README row 18: the dashboards are seeded views (admin UI is metadata): a tenant rearranges, removes or adds a chart by editing the view |
| C18 | **The permission's copy** becomes "Read the request log, logs and metrics" (`KN_OBSERVABILITY__READ`, 17 C24), unchanged otherwise. | yes | One permission for the module's reads |

### Delivery

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **The stacks.** `compose/lgtm.yaml` mounts `compose/lgtm/tempo.yaml` over the image's Tempo config with C2's span metrics (and the image's other settings kept), documents the image's Prometheus at `http://lgtm:9090`, and adds Prometheus's `/-/ready` to its healthcheck. `kn/tests/compose.rs` checks the mounted config: C2's dimensions, all intrinsic dimensions off, no dimension mappings, and the `kn.entry` filter policy. With `KN_PHASE=5`, `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` also set `observability.metrics.query-url` = `http://lgtm:9090`, writing nothing when it is already set. | no | 17 C32's pattern |
| C20 | **A new module version** (1.1.0): the package's new routes, settings, components, views, routes and messages, the bundle and its pins, as kn-observability's `CLAUDE.md` says. | no | A changed package is a new version (spec p4/07 C27) |
| C21 | **No tenant from a resource** (kn-sdk-rust `crates/kn-telemetry/src/tenant.rs`, a security path). kn-telemetry refuses `kn.tenant.id` and `kn.entry` as resource attributes (from `OTEL_RESOURCE_ATTRIBUTES` or code): it drops them at startup and logs `warn`, as 17 C1 strips them as fields. | no | A generator that falls back from span to resource attributes would otherwise stamp every span of a process with one tenant |
| C22 | **The metrics must exist before zeros are answered.** Before its first query for a route, the Prometheus adapter checks that the calls metric and the latency `_bucket` metric are known to the store (`GET /api/v1/metadata?metric=<name>`, cached 60 s per name and dropped on a `ConfigChanged` of a metrics setting). Either missing is `424 TELEMETRY_QUERY_FAILED` with `meta.backend` `metrics` and `meta.reason` `metric-missing`. | yes | A misnamed metric, a generator with span metrics off or writing to another org would otherwise answer all-zero dashboards: R13 again |
| C23 | **The metrics store's ingest trust boundary** (17 C33 extended). Only the trace store's generator writes the span metrics series: they live in an org (`observability.metrics.org-id`, or the shared one) that nothing else writes to, and the store's write endpoint is reachable only from the generator (the stack's network in compose; a NetworkPolicy or authentication in Kubernetes). The services' own OTLP metrics go to another org or store. kn-protocol `docs/telemetry.md` and the runbook state it, and homelab-argo's staging applies it. | no | A process that can write to the metrics store can forge `kn_tenant_id`; C5 cannot tell a forged series from a real one |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `observability_settings`, its page and its two endpoints | C14: three retention values that nothing enforced; 9 prod rows, all untouched seeds; inventory: 22 requests in 30 d (page loads) | `OSC`; `V91__add_observability_settings.sql`; `UI/ObservabilitySettingsPage/` |
| Active requests (the overview tile and chart) | The summary always answers `activeRequests: 0`, and the chart multiplied two platform-wide rates; nothing measured in-flight requests | `MC:99`; `OQS:233-243` |
| The metric names `requests_by_route`, `request_rate` and `active_requests` | Aliases of `requests`, and C8's `filter[metric]` refuses unknown names | `MC:180` |
| The free `metric`, `start`, `end`, `step`, `route`, `limit` parameters and the `X-Tenant-Slug` header | C8's JSON:API filters; the tenant is the verified call's (17 C11) | `MC:30-37` |
| Microseconds in the latency answers | One unit, ms (C7) | `OQS:285-290`, `:328-332` |
| Auto-refresh every 30 s / 60 s / 5 min | 17 C26: a Refresh button; idle tabs cost the backends nothing | `OV:185`, `:204`; `EP`; `ED` |
| The `/monitoring` hub layout, its tabs and its index redirect, and `/metrics` → overview | Setup pages in the `monitoring` category (C17); legacy redirects are `observability.legacy-redirects` (`later`) | `App.tsx:1283-1326` |
| Platform-wide numbers for a tenant | R11 | `OQS:168-404` |

## 5. Open questions

**Decided (Craig, 2026-11-19: "continue the plan and approve everything for me"): Q1, Q2 and Q3
are taken as recommended.**

- **Q1. Per-tenant telemetry retention?** Today a tenant admin "sets" trace, log and audit retention,
  and nothing applies it (C14). *Recommendation:* drop it. Retention is the backends' configuration,
  one for the platform. A tenant that needs its own retention is a product feature (per-tenant
  backend retention policies or per-tenant export, README design call 9), not a setting that changes
  nothing.
- **Q2. How fine is an endpoint?** An endpoint is the edge route id plus the method (C2), so every
  collection call is `core.api`. Today's was the span name, equally coarse for its dynamic router.
  *Recommendation:* keep the route id. It is bounded and verified; a finer key (the collection)
  would need kn-core to stamp a bounded name on the entry span's tenant and a second dimension,
  which can be added later through the same renderer. An endpoint row opens the request log
  filtered to it (C15, C16), where the paths are.
- **Q3. Counts when traces are sampled?** Span metrics count exported entry spans (C2), so a
  `telemetry.traces.sample-ratio` below 1 (default 1.0) under-counts. *Recommendation:* report what
  was counted with `meta.sampleRatio`, as 17's request log does, and do not scale: a ratio changed
  inside the range would make any scaling wrong.

Design calls made here (not questions): metrics from span metrics with a tenant label (17 C8,
C2); the bounded method (C1); PromQL built by the one renderer with module-side ratios (C4); one
endpoints route for both dashboards (C8); charts without a library (C15); settings in the generic
editor (C11).

## 6. Test map

### Black-box (`acceptance/platform-modules/tests/metrics.spec.ts`, `forSlice('p5/18')`)

Tenant A's admin (`API_TOKEN`), member (`MEMBER_TOKEN`), tenant B's admin (`TENANT_B_*`) and a
platform admin (`PLATFORM_*`), on a Phase 5 test stack (17 C32, C19). Span metrics land after the
trace export, the generator's collection and its remote write; a case polls up to 150 s for its own
requests.

| Rule | Test |
|---|---|
| R1, C2, C7, C8 | `P5.18 metrics summary › a tenant's requests are counted in its summary`; `› the summary is JSON:API` |
| R1, R9, C8 | `› the edge's refusals count as client errors and auth failures` |
| R4, C8, C13 | `› the range must be ordered and within the maximum` |
| C8, C10 | `› a bad filter value is refused with its parameter`; `› an unknown parameter is refused` |
| R2, R3, C8 | `P5.18 metric series › requests is one point per step across the range`; `› latency has one series per quantile in milliseconds` |
| C8, C13 | `› filter[step] is bounded by the minimum step and the point cap` |
| R14, C8 | `› an unknown metric is refused` |
| R12, C4, C10 | `› a filter value cannot add PromQL` |
| C4, C7 | `P5.18 metric endpoints › a realtime socket is counted and has no latency` |
| R6, C8 | `P5.18 metric endpoints › an endpoint lists its counts and latency`; `› sort orders the rows and an unknown sort is refused`; `› page size is bounded` |
| R7, R15, C8, C9 | `› filter[hasErrors] lists failing endpoints with their statuses`; `› filter[route] restricts the rows` |
| C4 | `› the module's own calls are left out` |
| R11, C2, C4, C5 | `P5.18 metrics isolation › another tenant's requests are never counted`; `› requests to no tenant are never counted` |
| R10, C8 | `› a member without the permission is refused`; `› an anonymous caller is refused` |
| R13, C6, C13 | `P5.18 metrics backend › an unreachable metrics store answers 424, never zeros` |
| C11, C13 | `P5.18 metrics settings › the metrics settings are platform settings` |
| C14 | `› the tenant observability settings route is gone` |
| C15, C17, R1, R2 | `P5.18 dashboards › (browser) the overview shows its tiles and charts` |
| C15, C16, R6 | `› (browser) endpoint performance opens an endpoint's requests` |
| C15, C17, R7 | `› (browser) the error dashboard lists failing endpoints` |
| C15, R4 | `› (browser) a range preset is the range of every part of the page` (p4/16: view state is not in the URL) |
| C17 | `› (browser) the dashboards are in the setup hub` |

### Internal (kn-edge)

| Rule | Test |
|---|---|
| C1 | `kn_edge::trace::tests::entry_span_method_is_standard_or_other`; `kn_observability::routes::tests::other_method_is_a_request_filter` |

### Internal (kn-sdk-rust)

| Rule | Test |
|---|---|
| C21 | `kn_telemetry::tenant::tests::resource_tenant_and_entry_are_dropped` |

### Internal (kn-observability)

| Rule | Test |
|---|---|
| C4 | `kn_observability::query::render::tests::promql_hostile_corpus_keeps_the_tenant_first_in_every_selector`, `::promql_aggregations_keep_the_tenant_label`, `::promql_has_no_binary_set_or_offset_operators`, `::metric_names_are_checked_before_rendering`, `::own_routes_are_left_out_unless_named` |
| C3 | `kn_observability::query::prometheus::tests::per_tenant_concurrency_is_capped`, `::answers_are_cached_per_tenant_and_query`, `::range_is_aligned_to_the_step` |
| C4, C7 | `kn_observability::query::prometheus::tests::counts_come_from_one_query_and_add_up` |
| C5 | `kn_observability::query::prometheus::tests::series_without_the_tenant_are_dropped_and_counted`, `::series_with_invalid_labels_are_dropped` |
| C22 | `kn_observability::query::prometheus::tests::missing_metric_is_query_failed_not_zeros`; `lgtm_it::missing_metric_is_reported` (nightly) |
| C6 | `kn_observability::query::prometheus::tests::error_answers_map_to_424_codes` (`429`, `422`, partial-data warnings, `resultType`), `::one_failing_call_fails_the_route`, `::not_configured_is_unavailable`, `::credential_and_org_id_only_to_the_metrics_origin` |
| C4, C7 | `kn_observability::query::prometheus::tests::upgraded_connections_count_but_have_no_latency`; `kn_observability::query::render::tests::promql_tests::not_upgraded_is_every_status_but_101` |
| C7 | `kn_observability::query::prometheus::tests::nan_latency_is_null_and_missing_counts_are_zero`, `::error_rate_is_null_without_requests` |
| C8, C10 | `kn_observability::routes::tests::metric_filters_parse_and_refuse`, `::default_step_follows_the_ladder`, `::step_too_small_and_too_many_points`, `::endpoint_sort_and_ties` |
| C13 | `kn_observability::settings::tests::metrics_settings_apply_only_from_config_changed` |
| C2–C5 (live) | `kn_observability::lgtm_it::metrics_are_per_tenant_against_the_real_backends` (`#[ignore]`, nightly: two tenants' requests through the generator and Prometheus, every hostile filter) |
| C15, C16 | `ui/src/components.test.tsx` (each component's states, URL keys, text-only rendering); the bundle's source test (no `dangerouslySetInnerHTML`, no chart dependency) |
| C17, C20 | `kn_observability::package::tests` (pins), `kn-conformance` with fixtures for the three new routes |

### Internal (kn-dev)

| Rule | Test |
|---|---|
| C19, C2, C23 | `kn/tests/compose.rs › lgtm_and_the_otlp_endpoint_only_in_phase_5_test_overlays` (extended: the Tempo config mount, its dimensions and filter, Prometheus in the healthcheck) |

## 7. Contracts touched

- **kn-protocol `modules/kn-observability/`**: `kn-module.json` (version 1.1.0, the UI pin),
  `package/module-routes.json` (C8), `package/platform/setting-definitions.json` (C13),
  `package/records/components.json`, `ui-views.json`, `ui-routes.json`, `ui-messages.json`
  (C15–C17), `permissions.json` (C18), the built `ui/`, and the regenerated `kn-package.json`.
- **kn-protocol `openapi/modules/kn-observability.yaml`**: the three routes, the resources
  `metric-summaries`, `metric-series`, `metric-endpoints`, the error code `STEP_TOO_SMALL`, and
  `meta.backend` `metrics`.
- **kn-protocol `errors.yaml`**: `STEP_TOO_SMALL`.
- **kn-protocol `docs/telemetry.md`**: the span metrics contract (C2: source spans, dimensions,
  label names, buckets, the series formula), the bounded method (C1), no tenant from a resource
  (C21) and the metrics store's ingest boundary (C23).
- **kn-protocol `openapi/modules/kn-observability.yaml`**: 17's `filter[method]` gains `_OTHER` (C1).

## 8. Docs to update

- kn-observability `CLAUDE.md` (package map: `query/prometheus.rs`, the PromQL renderer, the new
  components) and `docs/runbooks/observability.md` (the metrics store setting, the generator's
  configuration, a `424` with `meta.backend` `metrics`).
- kn-edge `docs/operations.md` → Logs and metrics: the entry span's bounded method.
- Spec p5/17: C13's unknown-parameter code is `INVALID_QUERY` (as built; 17's case
  `› an unknown parameter is refused` is corrected in this PR), and C33 points at C23 here.
- `.github/security-paths.yaml`: `compose/lgtm/` (spec p5/18 C2), in the implementer's PR.
- `.claude/docs/stacks.md`: the LGTM Tempo config and the metrics URL.
- `acceptance/platform-modules/README.md`: `tests/metrics.spec.ts` and `support/metrics.ts`.
- homelab-argo's staging Tempo and Mimir (spec ops/homelab-staging S12): C2's span metrics, applied
  when the slice is deployed.
- Inventory: the five rows get the black-box tests above and turn green when this slice is built;
  this status line; the README row's Spec column.

## 9. Review

The reviewer bot reviewed this spec on kelta-io/kn-dev#675 (8 major, 8 minor). Every finding is
taken; finding 4's per-backend credential is an accepted risk.

| # | Finding | Resolution |
|---|---|---|
| 1 | major: anonymous callers can grow series per tenant; "bounded" is only finite | C2: 8 buckets, the worst-case formula, `max_active_series` and the store's series limit sized from it, an alert on dropped series. The calls counter and the histogram share one dimension list in Tempo, so the status cannot be dropped from the histogram alone; fewer buckets cut it instead |
| 2 | major: the unknown-parameter code is `INVALID_QUERY` in the code it builds on | C8 and the cases use `INVALID_QUERY`; 17's case and text are corrected in this PR (§8) |
| 3 | major: the metrics store has no ingest trust boundary | C23: one org only the generator writes, a restricted write endpoint, services' OTLP metrics elsewhere, staging applies it |
| 4 | major: a wrong metric name, org or generator setup reads as zeros | C22's metadata probe answers `424 … metric-missing`; `observability.metrics.org-id` (C12, C13). **Accepted risk:** the one backend credential also reaches the metrics origin, all three being the platform's own infrastructure; a per-backend credential is added when an operator needs one |
| 5 | major: unbounded load on the shared store | C3: a per-tenant concurrency cap (a setting), aligned ranges, a 15 s per-tenant answer cache, the fewest queries per route; the edge's rate admission applies to module routes |
| 6 | major: separate count queries make numbers inconsistent | C4: one counts query per route, every count summed from it; C7 rounds once |
| 7 | major: the generator config decides what `kn_tenant_id` means | C2: span attributes only, intrinsic dimensions off, no mappings, the include filter; `compose/lgtm/` becomes a security path; C21 refuses the tenant as a resource attribute; C19's compose test checks the config |
| 8 | minor: label values reach the UI unchecked; links and SVG | C5 drops series with invalid labels; C15 re-validates, builds links with the router and `URLSearchParams`, bans the HTML sinks and data-built `href`s, and gives each component a props schema |
| 9 | minor: `_OTHER` vs `other`; 17's parser refuses `_OTHER` | C1: a separate span mapping (the histogram keeps `other`); 17's `filter[method]` accepts `_OTHER` |
| 10 | minor: Prometheus not in the healthcheck | C19 adds `/-/ready` |
| 11 | minor: null sort order, `minStepSeconds`, the 15 s floor | C8: nulls last, `minStepSeconds` = `max(setting, ceil(range/1000))`; C13's floor is 60 |
| 12 | minor: `429`, `422` and partial-data warnings mapped wrong | C6 maps them to `UNAVAILABLE`, `ANSWER_TOO_LARGE` and `UNAVAILABLE`, and an unexpected `resultType` to `QUERY_FAILED` |
| 13 | minor: the request log's range cap, the status of a mixed row, a shared sort | C15: `from` clamped to 24 h before `to`, the larger error class, sort as component state |
| 14 | minor: exposure, guards, `page[size]` on `/api/admin/settings` | C13 states `exposure: "platform"` and the guards; the case drops `page[size]` |
| 15 | minor: isolation covers one route and direction | The case takes tenant A's count before and after the bursts and reads the series route too; `› requests to no tenant are never counted` sends a burst to an unknown slug |
| 16 | minor: status set before the review | The status records Craig's instruction as given to this session (dated 2026-11-19 there) and that it was applied after this review |

## 10. As built

The build follows the spec; where it had to choose, it chose as follows.

- **The metric probe (C22)** asks `GET /api/v1/label/__name__/values` with `match[]` set to the
  metric, over the metrics max range, not `/api/v1/metadata`: Prometheus keeps no metadata for
  remote-written series, so the metadata endpoint answers empty for span metrics that are there.
  Only a found metric is cached, for 60 s, keyed by URL, org and name, so a settings change or a
  fix of the generator is seen at once.
- **The missing metric's live check** is part of `lgtm_it::metrics_are_per_tenant_against_the_real_backends`
  (it renames `observability.metrics.calls-metric` and expects `424 … metric-missing`), not a test
  of its own: one LGTM container per run.
- **The concurrency slot (C3)** waits at most `observability.query.timeout-ms` for a free slot,
  then answers `424 TELEMETRY_UNAVAILABLE`.
- **Partial data (C6)** is a Prometheus warning that contains `partial` or `truncat` (case
  insensitive); other warnings are ignored.
- **Latency with no requests (C7)**: every latency value, the average included, is `null` when
  the window holds no request.
- **Upgraded connections have no latency (C4, C7; 2027-01-01).** The shell's realtime sockets counted
  as requests minutes long and raised the overview's P95. Every latency query now leaves `101` out,
  by status and not by route; a route with only sockets lists its requests with `null` latencies.
- **The test Tempo config** (`compose/lgtm/tempo.yaml`) runs the `span-metrics` processor only:
  the image's `service-graphs` processor is dropped, since its series carry no tenant label.
- **C23 in the test stack.** The image's Prometheus also takes the services' own OTLP metrics, so
  the test stack has no separate org for span metrics; those series carry no `kn_tenant_id`, so no
  tenant reads them. Staging and production apply C23 in full.
- **The extra test** `query::prometheus::tests::probe_is_cached_once_found` covers the probe cache.
- **The UI.** The endpoint table's links set `range=custom` with the table's `from` and `to`, so
  the request log opens on the same range. The overview's "see all" links are a `kn.section` with
  a `kn.action-button` that opens the full page by route name; the button labels are literal
  English in the view's props, not `module.kn-observability.*` messages. `@kn/shell-api`'s `Navigation` type has
  no `query` member, so the table passes the query through a typed variable; adding `query` to
  `Navigation` is a shell-api change left for its own slice.

