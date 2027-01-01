# P5.17 — kn-observability: tenant telemetry, the request log and logs

> **Amended by [p4/16](../p4/16-retire-module-code-ui.md) C10** (C21, C22, C26): the pages are
> views of catalog parts; no UI bundle.
>
> **Status:** ✅ Built (2026-11-17, [#643](https://github.com/kelta-io/kn-dev/pull/643)). Spec reviewed (Craig,
> 2026-11-14: "i will accept your recommendations"; Q1 and Q2 decided as recommended, §5). The
> reviewer bot's 15 findings are answered in §9. **Built in the monorepo:** kn-observability is the
> directory `kn-observability/` of kn-dev (spec ops/monorepo), not a repo of its own, so C27's repo,
> C29's workflows and C31's tags and SDK release do not apply: the root `ci.yml` builds, tests and
> conformance-checks it with the other platform crates, its package is read in place from
> kn-protocol `modules/kn-observability/`, and `distribution.yaml` pins its image by commit.
> **Security slice for its spec** (README → Security slices): the reviewer bot reviews this spec
> for tenant isolation of telemetry reads (C11–C17), the stamping rules (C1–C8) and the new
> platform-module host paths (C20–C23). Its review and the dispositions go in §9.
> **Security paths it plans** (CLAUDE.md rule 10):
>
> - **New in kn-observability:** the telemetry query port and its backend adapters
>   (`crates/kn-observability/src/query/`), the tenant scope (`src/scope.rs`), the backend
>   credential's handling (`src/backends/credential.rs`) and the UI bundle (`ui/**`). C30 adds them to rule 10 and to
>   kn-observability's CODEOWNERS.
> - **Changes to existing security paths:** kn-sdk-rust `crates/kn-service/src/assertion.rs` (C3:
>   the verified `tid` stamps the request span) and `crates/kn-module/` (C4); kn-core
>   `crates/core-modules/` and `crates/kn-core/src/module_routes.rs`, `module_routes/` (C20–C22:
>   a distribution platform module's routes for every tenant); kn-core `crates/kn-core/src/vault/`
>   (C18: the generic `module.platform-credential` read capability); kn-edge (C2, C5); kn-dev
>   `kn/src/serve.rs` (C26: the native address and the loopback).
> - **New security paths elsewhere:** kn-sdk-rust `crates/kn-telemetry/src/tenant.rs` (C1: the one
>   place a signal gets its tenant; C7: `tenant_event!`).
>
> Each code PR names the security paths it touches, and none auto-merges (README Q5).
>
> **Repos:** kn-observability (new, C27–C31), kn-sdk-rust (`kn-telemetry`, `kn-service`,
> `kn-module`), kn-edge, kn-core, kn-protocol, kn-dev (`kn/`, the compose overlays,
> `acceptance/platform-modules/`). **Extractor session:** the p5/17 extractor session, 2026-11-14.
> **Implementer session:** the p5/17 implementer session, 2026-11-17.
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows the
> jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`UI/` = `kelta-ui/app/src/pages/`. Short names: `OC` = `W/controller/ObservabilityController.java`,
`OQS` = `W/service/ObservabilityQueryService.java`. kn-acceptance's retired reference suites are read
at `4a163eb` (`api/tests/endpoints/admin-observability.spec.ts`, `ui/tests/admin/monitoring/`).
Kelta Next's own specs are the other source: p1/04 (settings, Appendix A → Observability), p1/08 C4
(the request id), p1/10 (the edge), p3/05 (the vault), and Phase 4's module host: p4/01 (manifests
and the distribution seed), p4/06 (module routes), p4/07 (native modules, the self-seeding module),
p4/08 (module UI), p4/09 (seeded setup pages), p4/10 (`kn-module`). The README's design calls 9 and
11 apply; this spec changes design call 9 in two places (C9, C19) and says why.

## 1. Scope

Inventory rows: `observability.request-log`, `observability.log-viewer`,
`observability.platform-telemetry`.

A tenant admin debugging "what happened to my request" today opens the request log, finds the
request, opens its detail (status, timing, the spans it caused, the log lines it wrote) and reads
the log viewer around it. Today's code does this against Tempo and Loki, but it keeps tenants apart
only on the request list, and even there a filter value can cancel the tenant clause (R13). This
slice makes the job work with tenant isolation by construction:

- **Stamping.** Every span and log line that a tenant's work causes carries that tenant's id as
  `kn.tenant.id`, stamped by the service that resolved the tenant from a verified source, never
  from a header, baggage or a query. Logs leave every service over OTLP beside traces.
- **kn-observability**, a new repo on `kn-module`: a distribution module of tier `platform`, served
  for every tenant without an install. Its telemetry query port reads Tempo and Loki. The port
  builds every backend query itself from typed filters, adds the tenant matcher, and drops any
  result that does not carry the caller's tenant.
- **Three seeded setup pages**: the request log, the request detail and the log viewer, as views
  that place the module's components.

The gate suite it adds is `acceptance/platform-modules/` (`tests/observability.spec.ts`, §6), which
slice 23 lists. Metrics, the dashboards and the module's settings page are slice 18's, through this
slice's port.

### Terms

- **Entry span:** the edge's server span of one HTTP request (`kn.entry = true`). One request log row
  is one entry span.
- **Tenant scope:** the value kn-observability builds from a verified route call's tenant (C11). The
  port takes nothing else as the tenant.
- **Tenant context:** the `kn.tenant.id` that kn-telemetry carries from a span to its descendants and
  log events (C1).
- **The backends:** the platform's trace store (Tempo's HTTP API) and log store (Loki's HTTP API).
  In the test stacks both are the Grafana LGTM image (README design call 11).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant admin lists the tenant's HTTP requests over a time range, newest first, with time, method, path (route), status, duration and trace id. The default range is the last hour. | `OC:40-81`; `OQS:410-451`; `UI/RequestLogPage/RequestLogPage.tsx:246-266` |
| R2 | The list filters by method, status class (`2xx`–`5xx`) or exact status, path, user and trace id. | `OQS:410-451`; `RequestLogPage.tsx:20-21`, `:172-223` |
| R3 | The list pages (50 a page). | `OC:40-81`; `OQS:64`, `:87-92` |
| R4 | The request detail shows one request: its header facts (method, route, status, duration, start, user) and the spans it caused, with their service, name and duration, ordered by start. | `OC:83-102`; `OQS:525-588`; `UI/RequestLogDetailPage/RequestLogDetailPage.tsx:99-113`, `:310-340` |
| R5 | The detail shows the request's log lines (by trace id), with level and message. | `RequestLogDetailPage.tsx:56-60`, `:346+` |
| R6 | The log viewer lists log lines over a time range, newest first, with timestamp, level, service, message and trace id; it filters by text, level, service and trace id. A row's trace id opens the request detail. | `OC:104-140`; `OQS:457-491`, `:619-667`; `UI/LogViewerPage/LogViewerPage.tsx:38-46`, `:257-266` |
| R7 | The time range is chosen from presets (1 h, 6 h, 24 h, 7 d) or explicit bounds. | `RequestLogPage.tsx:14-18`; `LogViewerPage.tsx` |
| R8 | Filters live in the page URL, so a link from elsewhere opens a filtered list. | `RequestLogPage.tsx:28-33` |
| R9 | Only an admin with the setup permission reads these pages and endpoints (`VIEW_SETUP`). | `OC:24`, `:53`, `:87`, `:115`; `kelta-ui/app/src/App.tsx:1288` |
| R10 | The tenant is taken from the platform's tenant resolution, not from the caller's query. | `OC:43`; `G/filter/HeaderTransformationFilter.java:53-71` |
| R11 | Spans and log lines carry the tenant (`kelta.tenant.id`, MDC `tenantId`) and the user (`kelta.user.id`, `userId`). | `G/filter/ObservabilityContextFilter.java:68-80`; `W/interceptor/SpanIdCaptureInterceptor.java:33-41`; `kelta-worker/src/main/resources/logback-spring.xml:3-11` |
| R12 | Each backend call has a deadline (connect 5 s, read 30 s). | `W/config/ObservabilityQueryConfig.java:42-43` |
| R13 | *Reference bug, fixed (C14):* `status` is concatenated into TraceQL unescaped, so `status=200 \|\| true` matches every tenant's spans. | `OQS:425-433` |
| R14 | *Reference bug, fixed (C15):* the detail reads any trace by id with no tenant check. | `OC:89`; `OQS:102-115` |
| R15 | *Reference bug, fixed (C16):* the log viewer's selector has no tenant matcher at all; every tenant's and the platform's lines reach every tenant admin. | `OQS:457-463` |
| R16 | *Reference bug, fixed (C12):* a missing tenant header drops the tenant clause (fail open). | `OQS:413` |
| R17 | *Reference bug, fixed (C17):* a backend failure answers `200` with no rows, so a broken backend looks like a quiet tenant. | `OQS:93-96`, `:111-114`, `:155-158` |

## 3. Deliberate changes

### Stamping (kn-sdk-rust, kn-edge, kn-core)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Tenant context in `kn-telemetry`** (kn-sdk-rust `crates/kn-telemetry/src/tenant.rs`, a new security path). A span field named `kn.tenant.id` (a UUID, recorded once) sets the tenant context of that span and every descendant span in the process. A `tracing` layer in `kn-telemetry`'s subscriber keeps the context in the span's extensions and: (a) adds `kn.tenant.id` as an attribute to every exported descendant span; (b) adds it as an attribute to every log record emitted inside the span; (c) **fails closed on a conflict**: when a span or a descendant records a tenant different from the context it already has, that span and everything below it export no `kn.tenant.id` at all, so no tenant can read them, and the event `kn_telemetry::tenant` logs `warn` with both ids and `kn_telemetry_tenant_conflicts_total` counts it. The one API is `kn_telemetry::tenant::record(&Span, TenantId)`; no other code writes the field, and the layer strips an event or span field named `kn.tenant.id` or `kn_tenant_id` written any other way (a CI check in kn-sdk-rust's template refuses such a literal outside `tenant.rs`). A span with no tenant context exports no `kn.tenant.id`. The context is never read from or written to baggage, `tracestate` or any header. **Long-lived work does not inherit:** a task that outlives the request or unit that started it (a worker loop, a background refresher, a connection pool task) is spawned through `kn_telemetry::spawn_detached`, which starts it under a new root span with no tenant context; `tokio::spawn` with `in_current_span` is used only for work that ends with its unit. | no | One choke point for "which tenant is this signal". A conflict means a bug that would mix tenants, so the signal is hidden from every tenant rather than shown to the first |
| C2 | **The edge stamps the entry span** (kn-edge `crates/kn-edge/src/trace.rs`, `proxy.rs`). The span `edge.request` gets `kn.entry = true`, `kn.request.id` (the request id it sets, spec p1/08 C4), `url.path` (the path only: never the query, spec p4/06 C21), `kn.route` (the route id, today's `route` field renamed), `http.request.method`, `http.response.status_code`, and `kn.tenant.id` through C1 whenever the edge's own route plan resolved a routable tenant for the request (`Plan.tenant`, spec p1/10): from the path's slug on the app origin, and from the issuer path (`/auth/<slug>` all-in-one, `/<slug>` on the issuer origin split). That holds for every answer the edge gives once the tenant is resolved, its own too: a `401`, `403`, `404`, `413` or `429` the edge answers for a tenant's path is in that tenant's request log. When the edge verified a bearer token **whose `tid` is that tenant** (spec p1/10), it adds `kn.user.id` (the token's user); a token of another tenant adds no user. The edge never reads a tenant from a header. **Request latency** (added by the implementer): the edge records every answer, its own and forwarded ones, in the histogram `kn_edge_request_duration_seconds{route,method,status}` (seconds from the request head to the response status; buckets 1 ms to 30 s; `route` the metrics route label, `method` a standard method or `other`, never a tenant, C8). | yes (the request log) | R1, R10, R11. The edge resolves the tenant first and sees every request, its own refusals included, which an admin needs when a client is refused. The histogram is how staging's latency is compared with today's Kelta's, which only per-request spans cannot do cheaply |
| C3 | **Services stamp after the assertion** (kn-sdk-rust `crates/kn-service/src/assertion.rs`, `router.rs`). kn-service's `http.request` span declares `kn.tenant.id`, `kn.user.id` and `http.response.status_code` empty. After the `Kn-Assertion` verifies, the verified `tid` is recorded through C1 and its user (`sub`) as `kn.user.id`. kn-core, kn-identity and kn-notify get this from the SDK, with no code of their own. kn-service also extracts `traceparent` (W3C) on requests whose assertion verified, so a service's spans join the edge's trace; on any other request it starts a new trace. A span takes its parent only before it starts, and the handler that verifies the assertion runs inside the started span, so the listener checks the assertion's signature, issuer and lifetime itself when it creates the span (`AssertionKeys::signed_by_edge`, keys from `Service::trust_trace_context`); the audience, method, target and tenant stay the handler's check. | no | R11. The assertion is the verified source of the tenant on every edge-fronted service; one SDK change covers them all |
| C4 | **`kn-module` stamps route and module calls** (kn-sdk-rust `crates/kn-module/`). After a call's checks M1–M15 pass (specs p4/02, p4/06 C15, p4/07 C15), the call's span records the verified tenant through C1, and `caller.sub` as `kn.user.id` on a route call. The call's `traceparent` is the parent (spec p4/07 C7). **Only the platform's own code exports to the platform's backends:** `OTEL_EXPORTER_OTLP_ENDPOINT` is set by the operator for distribution services and modules only (C33). A module the platform does not run (an `http` module of a tenant or a registered third party) never receives the platform's OTLP endpoint, so its spans never reach a tenant's request log. | no | Same rule for modules: the tenant comes from the signed claim. The stamp is only as trustworthy as whatever can write to the backends (C33) |
| C5 | **Tenant work outside a request is stamped where it starts.** In kn-core: a job run (spec p3/01, the span that runs a claimed job in its `TenantTx`), a consumer delivery (search indexer, flow record and event triggers, module event deliveries), a flow run, the outbox relay's per-row publish, and the realtime hub's per-tenant work record their tenant through C1 on the span that wraps the unit. An `/internal/**` call that names a tenant (in its path or its verified body, behind `KN_INTERNAL_TOKEN` or a system call) records that tenant after its own check passes, on its handler's span; an internal call that names none (settings, JWKS, the route table) has no tenant context. Platform work across tenants (migrate, the claim query, the relay's batch read) has no tenant context; each tenant's unit below it does. kn-identity and kn-notify do the same for their background units (notify's delivery attempts, identity's outbox relay rows). | no | "Every signal of a tenant's work carries the tenant" holds for work no HTTP request started |
| C6 | **OTLP logs.** `kn-telemetry` exports log records over OTLP/HTTP when `OTEL_EXPORTER_OTLP_ENDPOINT` is set, beside traces and metrics, through the `tracing` bridge (`opentelemetry-appender-tracing`). Each record carries its span's trace id and span id, its level as `severity_text`/`severity_number`, its target, and `kn.tenant.id` from C1. Each export carries the process's resource (`service.name`, `service.version`), as its traces do: `filter[service]` (C13) reads it. The stdout JSON lines stay, unchanged but for a `kn.tenant.id` member. The batch processor's queue is bounded (2048 records, oldest dropped, counted by `kn_telemetry_logs_dropped_total`), and the export timeout is the existing 10 s. | no | R6, R11. The request detail needs a request's log lines by trace id; one export path for all three signals needs no node log scraper in any topology |
| C7 | **Nothing secret or personal enters a span or a log record, and a tenant sees only tenant-visible text.** No body, header value, query string, token, cookie or email in any signal (CLAUDE.md, kn-edge `docs/operations.md` → Logs and metrics, spec p4/06 C21). The user is an id. Because a log message or an error description is free text a developer writes, it may hold a value a caller sent or an internal detail (a SQL error, a host name). So a log record is shown to a tenant only when its event sets `kn.visible = true`, through `kn_telemetry::tenant_event!` (a macro whose message is a literal and whose fields are typed ids, codes, counts and durations, never a caller's value). The seeded visible events are: kn-service's request completion line (method, route, status, duration), the edge's refusal reason codes, job and flow run outcomes (spec p3/01, p3/03: id, status, error code), module call outcomes (spec p4/04: outcome code) and outbox dead-letter notices (row id, code). Other records stay in the backends for the platform operator. The reference's body capture (`W/filter/SpanBodyEnrichmentFilter.java:98-115`) is not ported (§4, §5 Q1). | yes | A request log shown to every tenant admin must not become a second, unauthorised read path for record values (the reference's bodies bypassed field security), and discipline across every repo is not a control |
| C8 | **Service metrics get no tenant label.** The services' own instruments keep spec p4/06 C21's rule: no tenant, module or route-key label. Per-tenant request rates, errors and latency are derived from the entry spans (`kn.tenant.id` as a dimension of the trace store's span metrics), which slice 18 reads. | no | Changes README row 17's "and metric": a tenant label on every instrument multiplies series by tenants for each metric. The entry spans already carry the tenant and are the request count |

### The module

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **Identity.** Module id `kn-observability`, `tier: platform`, a **distribution** module: kn-protocol `modules/kn-observability/` holds its `kn-module.json` and `package/`, and kn-observability registers its own version from its migrate step, as kn-notify does (spec p4/07 C27). Its capabilities are `runtime: native` (spec p4/01 C7): core calls it at the address `KN_NATIVE_MODULE_URLS` names (spec p4/07 C16), never through `kn-egress`. It has no `baseUrl`, no install and no consent: C20–C22 serve it for every tenant. It is built on `kn-module` (spec p4/10). | yes | README row 17 and the platform-module table. A platform-tier version cannot be installed by a tenant (spec p4/03 C2) and module routes were per install (spec p4/06 C7); a distribution version is the platform's own code, which is what this module is |
| C10 | **Manifest.** `permissions`: none (it calls no API; its data is the backends). `credentials`: none of the tenant's. No actions, jobs, hooks, subscriptions, ports or events in this slice. The package holds `module-routes.json` (C13), `platform/setting-definitions.json` (C19), the permission row (C24), the profile grant, the setup category and the three pages (C25), and `ui-messages`. | yes | The module reads telemetry, nothing else |

### The telemetry query port

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **The tenant scope.** `TenantScope` (`src/scope.rs`) has one constructor, from a `kn_module::RouteCall` whose checks passed; it holds that call's tenant id. It has no `Deserialize`, `Default` or other constructor, and the port's methods each take one. A route handler cannot pass a tenant from the path, the query or the body. | no | Rule 4's idea applied to telemetry: the type says where the tenant came from |
| C12 | **The port** (`src/query/`): a trait `TelemetryQuery` with `requests(scope, RequestFilter, Page)`, `request(scope, TraceId)` and `logs(scope, LogFilter, Page)`, implemented by the Tempo and Loki adapters. Slice 18 adds metrics to it. Filters are typed values parsed from the route's query (C13); no method takes query text. There is no path where a query runs without a scope, so a missing tenant cannot widen a query (R16). | no | README design call 9 and the row: "the port adds the tenant matcher on the server, so query text never picks the tenant". This slice offers no query language, so there is no tenant id in user input to refuse; a later slice that adds one builds it into the same AST |
| C13 | **`module-routes.json`** (spec p4/06 C1), all `GET`, `auth: required`, permission `KN_OBSERVABILITY__READ` (C24), `timeoutMs` 35000, `kind: http`:<br><br>- `requests`: `GET /requests`<br>- `request`: `GET /requests/{traceId}`<br>- `logs`: `GET /logs`<br><br>Public paths: `/{slug}/modules/kn-observability/requests`, `…/requests/{traceId}`, `…/logs` (spec p4/06 C3). Answers are JSON:API (`application/vnd.api+json`, rule 2).<br><br>**`GET /requests`** lists resources of type `requests`, id the entry span's id (16 hexadecimal digits: one trace may hold several entry spans when a trusted proxy's `traceparent` joins them, spec p1/10). Attributes: `traceId`, `spanId` (the entry span's), `requestId`, `startedAt` (RFC 3339, UTC, ms), `durationMs` (number, ms, 3 decimals), `method`, `path`, `route`, `status` (integer), `user` (UUID or null). Query parameters, all optional:<br>- `filter[from]`, `filter[to]`: RFC 3339 timestamps; default `to` = now, `from` = `to` − 1 h; `from` < `to`, else `400 INVALID_RANGE`; `to − from` ≤ `observability.query.max-range-hours`, else `400 RANGE_TOO_LONG` (`meta.maxHours`).<br>- `filter[method]`: one of `GET HEAD POST PUT PATCH DELETE OPTIONS`.<br>- `filter[status]`: `1xx`–`5xx`, or an integer 100–599.<br>- `filter[path]`: 1–200 characters, matched as a literal substring of `url.path`.<br>- `filter[route]`: a route id, `^[a-z0-9][a-z0-9._-]{0,199}$`, exact.<br>- `filter[user]`: a UUID.<br>- `filter[requestId]`: spec p1/08's request id syntax (1–64 of `[A-Za-z0-9._-]`), exact.<br>- `filter[minDurationMs]`: a number 0–3600000.<br>- `page[size]`: 1–100, default 50; `page[cursor]`: an opaque cursor from `links.next`.<br>A bad value is `400 INVALID_FILTER` with `source.parameter`; any other parameter is `400 INVALID_QUERY` (JSON:API, spec p2/40; corrected by spec p5/18 to the built code). Order is `startedAt` descending, then the entry span id; `sort` with any value but `-startedAt` is `400 INVALID_QUERY` at `sort`. Entry spans of kn-observability's own routes (`kn.route` starting `module.kn-observability.`) are left out unless `filter[route]` names one, so reading the log does not fill it. `links.next` is present when more rows may exist (C17 → paging). `meta.sampleRatio` is the effective `telemetry.traces.sample-ratio`, so a page can say the list is a sample when it is below 1.<br><br>**`GET /requests/{traceId}`**: one `traces` resource, id the trace id, with `entries` (the trace's entry spans of the scope's tenant, each a `GET /requests` row's attributes plus its `id`, by `startedAt`) and `spans`: every span of the trace that carries the scope's tenant (C15), each `{spanId, parentSpanId, name, service, kind, startedAt, durationMs, status: "ok" \| "error" \| "unset", attributes}`, ordered by `startedAt`. `parentSpanId` is null when its parent is not among the listed spans. `attributes` holds only the keys `observability.traces.exposed-attributes` lists. The trace id is 32 hexadecimal digits, either case (answered lower case), not all zeros, else `400 INVALID_TRACE_ID`. A trace with no entry span of the scope's tenant is `404 REQUEST_NOT_FOUND`, decided before the trace is fetched (C15): an unknown trace and another tenant's trace answer the same status, code, title and detail.<br><br>**`GET /logs`** lists resources of type `logs`, id an opaque stable id of the record (its timestamp in ns plus a hash). Attributes: `timestamp` (RFC 3339, UTC, always nine fractional digits, so the strings sort as the times do), `level` (`trace` `debug` `info` `warn` `error`), `service`, `message`, `target`, `traceId` and `spanId` (or null), `attributes` (only the keys `observability.logs.exposed-attributes` lists). Filters: `filter[from]`, `filter[to]` as above; `filter[level]`: one of the five, meaning that level and above; `filter[service]`: `^[a-z0-9][a-z0-9-]{0,63}$`, exact; `filter[traceId]`: C13's trace id syntax; `filter[q]`: 1–200 characters, a literal substring of the message. `page[size]` 1–500, default 100; `page[cursor]`. Order is `timestamp` descending. | yes | R1–R8. JSON:API filters instead of the reference's free parameters, with each value's syntax checked before any backend sees it |
| C14 | **Backend queries are built, never concatenated.** The Tempo adapter renders TraceQL and the Loki adapter LogQL from the typed filter, as a small AST with one renderer per backend:<br><br>- **Requests:** `{ span.kn.entry = true && span.kn.tenant.id = "<tenant>" && <filters> }`. The tenant and `kn.entry` matchers are always the first two conjuncts of the one span selector, and every filter is a further `&&` conjunct of a typed comparison. No `\|\|`, no second selector and no pipeline stage carries a value from the caller.<br>- **Logs:** `<observability.logs.stream-selector> \| kn_tenant_id = "<tenant>" <\| filters>`. The tenant label filter is always the first pipeline stage. Level is `severity_number >= N`; `q` is `\|= "<literal>"`.<br>- **Literals:** every string from a caller is rendered as a double-quoted literal with `\`, `"` and every control character escaped; `filter[path]` is a regex literal (`=~ ".*<escaped>.*"`) with every regex metacharacter escaped first. Integers and durations are rendered from parsed numbers. A filter whose rendered literal would exceed 1024 bytes is `400 INVALID_FILTER`.<br><br>The renderers are unit-tested with a corpus of hostile values (quotes, backslashes, `\|\|`, `}`, `{`, newlines, regex metacharacters, Unicode) checked against the backend's parser, which must yield exactly one selector whose first conjuncts are the tenant's. | yes (R13 is gone) | R13: the reference's injection that cancels the tenant clause |
| C15 | **Results are checked again after the backend answers, and a detail is scoped before it is fetched.** The Tempo adapter first runs the tenant-scoped search `{ trace:id = "<id>" && span.kn.entry = true && span.kn.tenant.id = "<tenant>" }` (C14's renderer, limit 1). No match is `404 REQUEST_NOT_FOUND`, so the size, the failures and the timing of another tenant's trace are never observed. Only then does it fetch `GET /api/traces/{traceId}` (C17's cap applies; *amended, Craig 2026-11-23, after Phase 5 gate diagnostic 3:* Tempo's `422`, its refusal of a trace over its own size limit, is `424 TELEMETRY_ANSWER_TOO_LARGE` with `meta.backend` `traces`, not `404`: the trace is the tenant's and exists, so not found would be a lie; a `404` there, a trace that expired between the search and the fetch, stays `404 REQUEST_NOT_FOUND`, any other `4xx` too, and a `5xx` is `424 TELEMETRY_UNAVAILABLE`) and keep only spans whose `kn.tenant.id` equals the scope's tenant; spans with another tenant or none are dropped. A list row is kept only when its entry span's `kn.tenant.id` equals the scope's. The Loki adapter keeps only records whose `kn_tenant_id` equals the scope's and whose `kn_visible` is true (C7). A dropped row is counted (`kn_observability_rows_dropped_total{backend}`) and never logged with its content. | yes (R14 is gone) | Defence in depth for C14: a matcher bug or a backend that ignores a matcher still cannot show another tenant's signal, and an unknown and a foreign trace are indistinguishable. R14: the detail had no tenant check |
| C16 | **Logs always have the tenant matcher** (C14), so platform log lines with no tenant context are never shown to a tenant. | yes | R15 |
| C17 | **Backend behaviour.**<br><br>- **Errors reach the caller as `424`.** A module route's `5xx` becomes `502 MODULE_ERROR` with no body (spec p4/06 C16), so every backend failure is a `424` JSON:API error, as kn-billing's provider errors are (spec p4/12 C6): `424 TELEMETRY_UNAVAILABLE` (the backend is not configured, unreachable, timed out or answered `5xx`), `424 TELEMETRY_QUERY_FAILED` (it answered `4xx` to a query the port built; the module logs the backend's status at `error`, never the query or its answer) and `424 TELEMETRY_ANSWER_TOO_LARGE`, each with `meta.backend` (`traces` or `logs`). Never an empty `200` (R17).<br>- **Deadline:** each backend call has `observability.query.timeout-ms` (default 10000, 1000–30000) for the whole call, connect included; the route's `timeoutMs` (35000) bounds the route.<br>- **Answer cap:** a backend answer above `observability.query.max-response-bytes` (default 8388608, 1048576–67108864) is cut off: `TELEMETRY_ANSWER_TOO_LARGE`. So is a backend's own refusal of an answer for its size: Tempo's `422` on a trace fetch (C15) and, for the metrics store, spec p5/18 C6's `422`/`errorType: execution`.<br>- **No redirects:** the client follows none; a `3xx` is `TELEMETRY_QUERY_FAILED`.<br>- **Order and paging:** Tempo's search is called with `most_recent=true`, `spss=1`, `limit = page[size] + 1` and `start`/`end` set to the range (Tempo 2.6 or later, the version the pinned LGTM image carries); the adapter sorts what it gets by `startedAt` descending, then span id. `links.next` carries an opaque cursor (versioned base64url JSON: the last row's `startedAt` and id, and a hash of every filter and the range); the next call turns it into a tighter `end` and a tie-break. A cursor that does not parse, or whose hash differs from the call's filters and range, is `400 INVALID_FILTER` on `page[cursor]`. The log list does the same with Loki's `direction=backward` and `limit`.<br>- **Multi-tenant backends:** when `observability.backends.org-id` is set, every call carries `X-Scope-OrgID` with it (one platform org: Kelta Next tenants are not backend tenants).<br>- **Auth to the backends:** C18. | yes | R12, R17. An admin must see "telemetry is unavailable", not "nothing happened" |

### Backends, settings and the credential

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C18 | **The backend credential.** The platform setting `observability.backends.credential` names a platform-scope vault credential of the new type `kn-observability-backend` (spec p3/05; `owner: module:kn-observability`, `scopes: ["platform"]`, `testable: false`), whose secret is `{authorization: string}`: the whole `Authorization` header value, `^(Basic\|Bearer) [A-Za-z0-9._~+/=-]{1,4096}$`. Its properties are `{account?: string}` (1–200 characters), an operator note kn-observability never reads: the vault's catalog needs at least one property member, and a type it refuses empties the whole platform catalog (implementer, 2026-11-17). Unset (the default), backend calls carry no `Authorization`. kn-observability reads it through a new **generic** core read capability `module.platform-credential` (kn-core `crates/kn-core/src/vault/`, a security path): `POST /internal/vault/capabilities/module.platform-credential/reads` on core's internal listener, behind `KN_INTERNAL_TOKEN`, with `{module, credential}`. It answers only a platform-scope credential whose type's `owner` is `module:<module>` and `<module>` a non-withdrawn distribution module; anything else is `404`. No kn-core source names kn-observability. The read has a 5 s deadline and a 64 KiB answer cap (rule 8). The value is a `Secret<String>` (rule 5), never logged, sent only to the two configured backend origins and never across a redirect (C17). It is cached until the vault's `ConfigChanged` for that credential or the setting's (rule 3), and at most 60 s. | no | README design call 9: the backends' credential is a platform vault credential. In-cluster backends usually need none, so it is optional. Generic, so the next distribution module needs no kn-core change |
| C19 | **Settings** (the package's `platform/setting-definitions.json`, `owner: module:kn-observability`, `allowedScopes: ["platform"]`, category `observability`; kn-observability reads them through kn-sdk-rust's settings client and applies changes only from `ConfigChanged`, rule 3):<br><br>- `observability.traces.query-url` and `observability.logs.query-url` (spec p1/04 Appendix A): an absolute `http` or `https` URL with no userinfo, query or fragment, or null (default null: C17's `424 TELEMETRY_UNAVAILABLE`).<br>- `observability.logs.stream-selector`: a LogQL stream selector, `^\{[^{}]{1,512}\}$`, default `{service_name=~".+"}`. It must select only the OTLP streams of C6: a node log scraper shipping the stdout lines into the same store would list each line twice.<br>- `observability.query.timeout-ms`, `observability.query.max-range-hours` (default 168, 1–720), `observability.query.max-response-bytes` (C17).<br>- `observability.traces.exposed-attributes`: a list of 0–64 attribute keys, `^[a-z][a-z0-9._]{0,127}$`, default `["http.request.method", "http.route", "http.response.status_code", "url.path", "kn.route", "kn.module", "kn.request.id", "error.type"]` (no free-text attribute such as `otel.status_description`, C7). `kn.tenant.id` and `kn.user.id` are refused in it (the tenant is implied, the user is the row's).<br>- `observability.logs.exposed-attributes`: the same shape, default `[]`.<br>- `observability.backends.credential`: a credential id or null.<br>- `observability.backends.org-id`: `^[A-Za-z0-9._-]{1,128}$` or null (C17).<br><br>The backend URLs are reached directly, not through `kn-egress`. | no | Rule 1: operator data with seeded defaults. Changes design call 9's "through `kn-egress`": the backends are the platform's own infrastructure, named only by a platform admin, and are almost always private addresses that kn-egress exists to refuse; kn-egress guards destinations a tenant or a module chose |

### Serving a platform module to every tenant (kn-core)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C20 | **A distribution platform module's routes serve every tenant** (kn-core `crates/core-modules/`, `crates/kn-core/src/module_routes.rs`, `module_routes/`, security paths; amends spec p4/06 C2, C7, C8, C13 and C14).<br><br>- **Which routes.** A non-withdrawn distribution version of tier `platform` whose capabilities are all `runtime: native` may hold `module-routes.json` (spec p4/06 C2's `a_distribution_version_holds_no_module_routes` becomes "only such a version"). Every one of its routes must be `auth: required` and `kind: http`; `core_modules::seed::register` refuses the version otherwise (`MODULE_ROUTE_NOT_ALLOWED`, the seed's error, so the module's migrate step fails). A `public` route would be anonymous ingress into every tenant with no consent. *Amended by spec p5/14 C2:* a `tenant`-tier distribution version whose capabilities are all native may hold `module-routes.json` too (any route an install may, `ws` excepted); its routes are written per install at apply, never as platform rows.<br>- **Where they live.** `core_modules::seed::register` (spec p4/07 C27) compiles them as spec p4/06 C3 says and writes them as platform `edge_route` rows (the table its edge routes already use), in the same transaction as the version, and the edge reloads its route table from the `ConfigChanged` that commit already publishes (rule 3). A withdrawal deletes them in its transaction. There is no `tenant_module_route` row; the edge's served set (spec p4/06 C8) is the platform rows plus the tenant's documents.<br>- **The check.** The edge's permission check (spec p4/06 C8–C10) applies unchanged. In core's route check (spec p4/06 C13) step (4) gains a branch: a route of a platform distribution module needs no install, and the caller's tenant is any routable tenant.<br>- **The call.** Native, as spec p4/07 C15's native calls: URL `{native address}/routes{rest}` (the `KN_NATIVE_MODULE_URLS` entry, spec p4/07 C16), then `?` and the raw query; `htu` is that URL; the claims are spec p4/07 C15's (`aud` `kn-native://<module>`, `sub` the module, no `Kn-Access-Token` or `ath`) plus spec p4/06 C14's `route` `{key, url}` and `caller`, and the tenant `tid`. The request headers are spec p4/06 C14's `required` allowlist. It does not go through `kn-egress`. A seeded version with no native address answers spec p4/07 C17's `not-deployed` code.<br>- **No install.** There is nothing for a tenant to install, disable or uninstall: spec p4/03 C2's `422 TIER_NOT_ALLOWED` already refuses an install of a platform version. | yes | One generic mechanism for every module that is the platform's own (kn-mcp in slice 14 can use it), instead of a per-tenant install of the platform's code |
| C21 | **Its package content applies to every tenant** as platform content (spec p4/07 C28): permissions, profile grants, `ui-views`, `ui-routes`, `ui-messages`, `ui-setup-categories` and `components`. | yes | The pages exist in every tenant, as core's own setup pages do (spec p4/09 C1) |
| C22 | **Its UI bundle is in every tenant's UI manifest** (amends spec p4/08 → Scope's Phase 4 limit for distribution platform versions only): `moduleBundles` lists it, served from the app origin under `/ui/modules/kn-observability/{sha}/…` (spec p4/08 C3–C7). | yes | The pages' components need the bundle; a distribution version's code is the platform's, so same-origin serving is spec p4/08 C1's rule |
| C23 | **No route call reaches it before its version is seeded.** Core's startup task `module registry seed` and `kn serve`'s readiness wait for the module's version as for kn-notify's (spec p4/07 C27); until it is seeded its routes are not in the route table, and the edge answers `404`. | yes | The edge never routes to a module whose version core does not hold |

### UI

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **The permission `KN_OBSERVABILITY__READ`** ("Read the tenant's request log and logs"), `setupGrade: true`, in the package's `permissions` rows, granted to the System Administrator profile by its profile grants. It replaces `VIEW_SETUP` for these routes. | yes | R9. Telemetry shows every user's activity in the tenant; a tenant can grant it separately from setup |
| C25 | **Three seeded setup pages** (spec p4/09 C1: a `ui-routes` row of area `setup` targeting a `ui-views` row of the same name; copy as `module.kn-observability.*` messages, spec p4/08 C13), each needing both `KN_OBSERVABILITY__READ` and `VIEW_SETUP` (a route's `permissions` all apply, spec p4/09 C3; the module routes need `KN_OBSERVABILITY__READ` alone, spec p4/06 C1), in the new setup category `monitoring` (`ui-setup-categories`, "Monitoring"):<br><br>- **`kn-observability.requests`** (`/m/kn-observability/requests`): places `kn-observability.request-list`.<br>- **`kn-observability.request`** (`/m/kn-observability/requests/:traceId`): places `kn-observability.request-detail` with `traceId` bound to `$route.traceId`; the descriptor marks `traceId` `x-kn-bindable`, without which the view runtime refuses the binding (`VIEW_BINDING_POSITION`) and the node never loads.<br>- **`kn-observability.logs`** (`/m/kn-observability/logs`): places `kn-observability.log-list`.<br><br>A view's data source is a collection (spec p2/29 R9, R13), so the telemetry is read by the components, each calling the module's own route through `useApi` (spec p4/08 C20). | yes | README row 17: the pages are seeded views. The admin can rearrange or extend the views like any other (admin UI is metadata) |
| C26 | **The components** (kn-observability's UI bundle, `components` rows, `placements: ["view"]`):<br><br>- **`kn-observability.request-list`:** the range presets 1 h, 6 h, 24 h, 7 d and a custom range; filters method, status, path, user and request id; columns Time, Method, Path, Status, Duration, Trace (first 16 digits); rows `data-testid="kn-observability-request-row"`; a Next page button that follows `links.next`; a Refresh button (no timer); a note "sampled at N %" when `meta.sampleRatio` < 1. Range and filters are kept in the URL query (`from`, `to`, `range`, `method`, `status`, `path`, `user`, `requestId`). A row opens `kn-observability.request` by route name.<br>- **`kn-observability.request-detail`:** the header facts (R4) and two tabs. **Spans**: a waterfall, one row per span (`data-testid="kn-observability-span-row"`), indented by parent, its bar placed by start offset and sized by duration, showing service, name and duration, expandable to its exposed attributes. **Logs**: the trace's log lines through `GET /logs?filter[traceId]=…`, level badge and message. A `404` shows "This request is not in the tenant's telemetry" (`data-testid="kn-observability-not-found"`); a `424 TELEMETRY_ANSWER_TOO_LARGE` (C15, Craig 2026-11-23) shows "This request's trace is too large to show" (`data-testid="kn-observability-too-large"`).<br>- **`kn-observability.log-list`:** the same range control; filters text (debounced 400 ms), level and service; columns Timestamp, Level, Service, Message, Trace; rows `data-testid="kn-observability-log-row"`, expanding to the record's attributes; the trace id is a link (`data-testid="kn-observability-trace-link"`) to `kn-observability.request`. Filters in the URL (`q`, `level`, `service`, `traceId`).<br><br>Every list shows `data-testid="kn-observability-empty"` when it has no rows and a `424 TELEMETRY_UNAVAILABLE` as "Telemetry is unavailable" (`data-testid="kn-observability-unavailable"`), distinct from empty. **Every value is rendered as text:** no HTML, Markdown, auto-linking or `dangerouslySetInnerHTML`; an anonymous caller writes `url.path` into any tenant's request log (C2), and the bundle runs on the app origin (spec p4/08 C2). The only links are the module's own route links, built from ids the component validated (32 or 16 hexadecimal digits). Links between pages are by route name (CLAUDE.md → TS CI `route-literal-dirs`). | yes | R1–R8. Today's auto-refresh every 30 s re-queries the backends for every open tab; a button costs nothing when idle |

### Delivery

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C27 | **`kelta-io/kn-observability`**, private, created by the implementer with `gh repo create kelta-io/kn-observability --private` before the first PR, with the org's defaults: default branch `main`, squash merge only, delete branch on merge, **auto-merge off** (rule 10, README Q5). Branch protection requires `ci / Quality Gate` and `conformance / Quality Gate`. Layout as kn-billing's (spec p4/12 C28): a workspace with `crates/kn-observability/` (`config.rs`, `scope.rs`, `routes/`, `query/` with `tempo/` and `loki/` and `render.rs`, `backends/` with `credential.rs`, `settings.rs`, `migrate.rs`, `lib.rs` with `service()`, `main.rs`), `module/` (vendored `kn-module.json`, `kn-package.json` and `SOURCE` from kn-protocol, `scripts/vendor-package.sh`, byte-equal, as kn-notify), `ui/` (the bundle, TypeScript on `@kn/shell-api`, packed by `packModule`, spec p4/08 C22), `kn-conformance.json`, `Dockerfile`, `CLAUDE.md`. | no | README platform-module table: a new repo on `kn-module` |
| C28 | **`service()` and the binary.** `kn_observability::service(bootstrap, config, topology, binary, migrate_command)` as kn-notify's (`SERVICE_NAME` `observability`, `SERVICE_NAMES`, `BUILD`). Bootstrap config (rule 6): `kn-module`'s `ModuleConfig` plus `KN_INTERNAL_TOKEN` and `KN_CORE_INTERNAL_URL` (the settings client and the credential read, as kn-notify holds them; the shared token is an accepted risk, §9 finding 8); any other `KN_OBSERVABILITY_*` name is refused (`78`). `migrate` has no schema: its one step `seed-module` registers the version (C9). The split binary serves the module call listener on 8080 and health on 8081. | no | The kn-notify pattern, so `kn` composes it with no special case |
| C29 | **CI.** `ci.yml` calls `rust-ci.yml` with `image: true`, `image-push: tags` (and `tags: ["v*"]`, `permissions: {contents: read, packages: write}`); `conformance.yml` calls `module-conformance.yml` (spec p4/10 C32) against the image, with Tempo and Loki answers from the kit's fixtures; `KN_DEPLOY_KEYS` holds kn-sdk-rust's and kn-core's read-only deploy keys (kn-core for `module_seed`). The repo's own read-only deploy key joins kn-dev's `KN_DEPLOY_KEYS` for `kn/`. Unit and adapter tests run against `grafana/otel-lgtm` by digest in a deadline-bounded `docker run` helper, `#[ignore]`d and run nightly, plus pure renderer tests on every PR. | no | The Phase 4 module repo template |
| C30 | **Rule 10 and CODEOWNERS.** CLAUDE.md rule 10 gains kn-observability's `src/query/`, `src/scope.rs`, `src/backends/credential.rs` and `ui/**` (it renders values anyone can write, on the app origin); kn-sdk-rust `crates/kn-telemetry/src/tenant.rs`; and kn-core's `module.platform-credential` capability file. kn-observability's CODEOWNERS lists the same paths. | no | README → Security slices: "their PRs add these paths to rule 10" |
| C31 | **Releases.** kn-observability tags `vX.Y.Z` after a merge; the image `ghcr.io/kelta-io/kn-observability:<version>` is what the split stack and `distribution.yaml` pin. kn-sdk-rust's changes (C1, C3, C4, C6) wait for the Phase 4 gate (kn-sdk-rust is frozen at v0.37.2 until it passes) and ship in its next minor release; kn-edge, kn-core and kn-observability then pin it. | no | CLAUDE.md → Phase 2 delivery and releases |
| C32 | **`kn` and the stacks** (kn-dev). `kn` composes `kn_observability::service` like kn-notify: its `config::VARS` in `DECLARED_VARS`, `SERVICE_NAMES` in `SPLIT_BINARIES`, its migrate step after notify's, its routes on the loopback listener, its native URL the loopback's `/modules/kn-observability` (an explicit `KN_NATIVE_MODULE_URLS` stays refused). `compose/lgtm.yaml` (`x-kn-phase: 5`) defines `lgtm` (`grafana/otel-lgtm`, pinned by digest in `distribution.yaml` `infrastructure`; OTLP/HTTP 4318, Tempo 3200, Loki 3100 on the stack's network only, no published port). `compose/overlays/p5.test.yaml` and `compose/overlays/split.p5.test.yaml` include it and set `OTEL_EXPORTER_OTLP_ENDPOINT=http://lgtm:4318` on every platform service; `compose/overlays/split.p5.yaml` adds `kn-observability` (its image variable `KN_OBSERVABILITY_IMAGE`) and its `KN_NATIVE_MODULE_URLS` entry on both `kn-core` replicas. With `KN_PHASE=5`, `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` set the platform values `observability.traces.query-url` = `http://lgtm:3200` and `observability.logs.query-url` = `http://lgtm:3100`, writing nothing when they already hold them. `kn/tests/compose.rs` checks that no other compose file names `lgtm` or sets `OTEL_EXPORTER_OTLP_ENDPOINT`. | no | README → The gate: the LGTM image as the telemetry backends; the Mailpit pattern for the settings |
| C33 | **The ingest trust boundary.** A tenant's request log is only as trustworthy as whatever can write to the backends, so: only the platform's own processes (the distribution's services and modules) get `OTEL_EXPORTER_OTLP_ENDPOINT`; the OTLP ingest endpoint is reachable only from them (the stack's network in compose; a NetworkPolicy or an authenticated collector in Kubernetes); and nothing else writes to the trace or log store. kn-protocol `docs/telemetry.md` and kn-observability's runbook state the rule, and homelab-argo's staging app applies it (spec `specs/ops/homelab-staging.md`). The metrics store's boundary is spec p5/18 C23. | no | A process that can write OTLP can forge `kn.tenant.id`; C15's check cannot tell a forged signal from a real one |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Request and response bodies and headers in spans and log lines (`SpanBodyEnrichmentFilter`, the redactor, the Request and Response tabs, the headers tab) | They bypass field security and encryption (any setup admin read full record bodies), the redaction is a key denylist, and the headers tab was always empty. C7. Product call: §5 Q1 | `W/filter/SpanBodyEnrichmentFilter.java:78-115`; `kelta-platform/runtime/runtime-jsonapi/src/main/java/io/kelta/jsonapi/SensitiveBodyRedactor.java:46-66`; `RequestLogDetailPage.tsx:241-242` |
| The settings `observability.request-log.enabled` and `observability.request-log.max-body-bytes` (spec p1/04 Appendix A) | Nothing to switch or size without body capture; request telemetry is always on, its volume set by `telemetry.traces.sample-ratio` | spec p1/04 rows `kelta.observability.request-logging.*` |
| The user's email on spans and log lines (`kelta.user.email`, MDC `userEmail`) | Personal data in a store with other retention and access rules; the user id is enough to look the user up | `G/filter/ObservabilityContextFilter.java:68-80`; `logback-spring.xml:3-11` |
| The tenant slug on signals (`kelta.tenant.slug`, Loki label `tenantSlug`) | A slug can change; the id cannot. One attribute | `ObservabilityContextFilter.java:68-80` |
| The detail's Audit tab | It showed the latest 100 events, not the request's | `RequestLogDetailPage.tsx:62-72` |
| "View in Tempo" (a Grafana Explore link) | A hostname, datasource uid and org id in code (rule 0); tenants have no access to the platform's Grafana | `RequestLogDetailPage.tsx:20-41` |
| 30-second auto-refresh | C26: a Refresh button | `RequestLogPage.tsx:92`; `LogViewerPage.tsx:64` |
| The hardcoded service list in the log viewer | The service filter is free text checked by syntax | `LogViewerPage.tsx:22` |
| The 30 d range preset | Beyond any backend's retention in the reference (Tempo 168 h); the range cap is the setting `observability.query.max-range-hours` | `RequestLogPage.tsx:14-18` |
| Offset paging (`page`, `size`, `totalHits`) | `totalHits` was the number fetched, not a total; C17's cursor | `OQS:64`, `:87-92` |
| `observability.collector.url` (the browser trace proxy) | `observability.browser-traces` is `later` | spec p1/04 Appendix A |
| Per-tenant OTLP export (`observability.otlp-export.*`, `PerTenantOtlpSpanProcessor`) | `observability.tenant-otlp-export` is `drop`: 0 targets configured; README design call 9 builds it only if a row uses it | inventory row; `W/observability/PerTenantOtlpSpanProcessor.java:23-72` |
| Gateway OTel baggage | Built and never made current; and the tenant is never taken from baggage here (C1) | `G/filter/ObservabilityContextFilter.java:83-87` |
| Legacy monitoring URLs (`/request-log`, `/logs`, …) and `/monitoring/*` paths | `observability.legacy-redirects` is `later`; the pages live under `/m/kn-observability/` (spec p4/08 C13) | inventory rows |

## 5. Open questions

**Decided (Craig, 2026-11-14: "i will accept your recommendations").** Q1 as recommended: request
and response bodies are not captured or shown (C7). Q2 as recommended: the pages and routes need
`KN_OBSERVABILITY__READ`, granted with the System Administrator profile, beside `VIEW_SETUP` on the
setup pages (C24, C25).

- **Q1. Request and response bodies in the request detail?** Today's detail shows JSON bodies up to
  16 KiB with a key denylist. They bypass field security, so any setup admin reads every record any
  user sent or received, encrypted fields included, and the bodies sit in the trace store under its
  retention (§4). *Recommendation:* drop them (C7). A support case uses the request id, status,
  spans and log lines. If a tenant needs a payload, the record's history (spec p2/30) and the audit
  log (spec p2/11) show the change under their own authorization.
- **Q2. A separate permission?** Today the pages need `VIEW_SETUP`. *Recommendation:*
  `KN_OBSERVABILITY__READ` (C24), granted with the System Administrator profile, plus `VIEW_SETUP`
  on the setup routes, so a tenant can give setup without every user's request history, or the
  reverse with a profile that holds both.

Design calls made here (not questions): the distribution-module mechanism C20–C22; the backends
outside `kn-egress` (C19); no metric tenant labels (C8); a port with no query language (C12);
OTLP logs (C6).

## 6. Test map

### Black-box (`acceptance/platform-modules/tests/observability.spec.ts`, `forSlice('p5/17')`)

Tenant A's admin (`API_TOKEN`), member (`MEMBER_TOKEN`), tenant B's admin (`TENANT_B_*`) and a
platform admin (`PLATFORM_*`), on a Phase 5 test stack (C32). Telemetry lands after the export
batch and the backend's ingestion; a case polls up to 90 s for its own request.

| Rule | Test |
|---|---|
| R1, C2, C13 | `P5.17 request log › a request through the edge is listed by its request id`; `› the list is JSON:API` |
| R1, C2 | `› a request the edge refuses for the tenant is listed with its status` |
| R1, C13 | `› rows are newest first` |
| R2, C13 | `› filter[status] takes a class or an exact status`; `› filter[method] lists only that method`; `› a bad filter value is refused with its parameter`; `› an unknown parameter is refused` |
| R13, C14 | `› a status filter cannot add an alternative`; `› filter[path] is a literal, not a pattern`; `› a quoted path filter cannot cancel the tenant matcher` |
| R3, C17 | `› page size is bounded and links.next pages back in time`; `› a cursor is bound to its filters` |
| C13 | `› the module's own calls are left out` |
| R7, C13 | `› the range must be ordered and within the maximum` |
| R10, R16, C2, C15 | `› another tenant's request is never listed` |
| R4, C3, C13 | `P5.17 request detail › the detail holds the request's spans as one tree` |
| R14, C15 | `› another tenant's trace answers as an unknown one`; `› a malformed trace id is refused` |
| C13 | `› the detail lists the trace's entry spans` |
| C7, C19 | `› no query string or token reaches the detail or the logs`; `› span attributes are the exposed list only` |
| C7 | `P5.17 logs › a value a caller sent never appears in a log line` |
| R5, R6, C6, C13 | `P5.17 logs › a request's log lines are listed by its trace id` |
| R15, C16 | `› another tenant's log lines are never listed` |
| C14 | `› filter[q] is a literal` |
| R6, C13 | `› filter[level] means that level and above`; `› page size is bounded` |
| R9, C24 | `P5.17 access › a member without the permission is refused`; `› an anonymous caller is refused` |
| R17, C17, C19 | `P5.17 backends › an unreachable backend answers 424, never an empty list` |
| C25, C26, R1, R4 | `P5.17 pages › (browser) the request log lists requests and opens a request's spans` |
| C26, R5, R6 | `› (browser) the log viewer opens a line's request` |
| C25 | `› (browser) the monitoring pages are in the setup hub` |
| C26 | `› (browser) a hostile path is shown as text` |

### Internal (kn-sdk-rust)

| Rule | Test |
|---|---|
| C1 | `kn_telemetry::tenant::tests::descendants_and_events_inherit_the_tenant`, `::a_descendant_never_entered_exports_the_tenant` (a span only used as a parent, such as `edge.upstream.connect`, starts under its parent's stamp), `::a_conflicted_parent_gives_a_never_entered_child_no_tenant`, `::conflict_exports_no_tenant_and_is_counted`, `::spawned_worker_does_not_inherit`, `::colliding_field_names_are_stripped`, `::no_context_exports_no_attribute`, `::baggage_and_tracestate_never_set_the_tenant`; the template's literal check (`ci-template-selftest.yml`) |
| C3 | `kn_service::assertion::tests::verified_tid_stamps_the_request_span`, `::unverified_request_has_no_tenant`; `kn_service::router::tests::traceparent_is_extracted_only_after_verification` |
| C4 | `kn_module::tests::route_call_span_carries_the_verified_tenant`, `::failed_check_stamps_nothing` |
| C7 | `kn_telemetry::tests::tenant_event_marks_visible_and_takes_only_typed_fields` (with a `compile_fail` doc test: a `String` field is refused); `kn_service::router::tests::request_completion_line_is_visible` |
| C6 | `kn_telemetry::tests::log_records_carry_trace_span_and_tenant`, `::log_queue_is_bounded_and_counted`, `::exporter_has_the_resource_before_its_first_export`, `::otlp_logs_name_their_service`, `::stdout_lines_carry_the_tenant` |

### Internal (kn-edge)

| Rule | Test |
|---|---|
| C2 | `kn_edge_core::pipeline::tests::entry_span_attributes`, `::edge_refusals_carry_the_tenant`, `::unknown_slug_has_no_tenant`, `::header_never_sets_the_tenant`, `::foreign_token_adds_no_user`, `::issuer_paths_are_stamped_all_in_one_and_split` (the pipeline's `Stamp`); `kn_edge::trace::tests::no_query_on_the_span`, `::entry_span_is_exported_with_its_stamp`, `::no_tenant_without_a_resolved_tenant` (the exported span) |
| C2 (latency) | `kn_edge_core::metrics::tests::request_duration_histogram` |

### Internal (kn-core)

| Rule | Test |
|---|---|
| C5 | `kn_core::telemetry_it::job_run_span_carries_its_tenant`, `::consumer_delivery_spans_carry_their_tenant`, `::cross_tenant_loop_stamps_each_unit`, `::internal_call_naming_a_tenant_is_stamped_after_its_check` |
| C8 | `kn_core::modules_it::route_calls::metrics_carry_no_tenant_or_module_label` (existing, unchanged) |
| C18 | `kn_core::vault_it::module_platform_credential_answers_only_the_modules_own_type`, `::tenant_scope_and_non_distribution_modules_are_404`, `::needs_the_internal_token`; `kn_core::vault::capability::tests::read_window_details_pass_the_writers_schema_check` (fix 2026-12-12: the `platform-credential.read` catalog entry took only `kn-*` consumers, so the writer dead-lettered every `module:<module>` read) |
| C20 | `core_modules::seed::tests::only_a_native_platform_distribution_version_holds_module_routes`, `::public_or_streaming_platform_routes_are_refused`, `::register_writes_and_withdraw_deletes_platform_edge_routes`; `kn_core::modules_it::routes::platform_module_routes_serve_every_tenant`, `::platform_module_route_call_is_native_with_its_claims`, `::platform_module_route_checks_the_permission`, `::no_native_address_is_not_deployed`; `kn_core::modules_it::installs::platform_version_install_is_tier_not_allowed` (existing) |
| C21, C22 | `kn_core::modules_it::platform_content::package_ui_reaches_every_tenant`; `kn_core::ui_manifest_it::platform_module_ships_no_ui_code` (p4/16: no bundle) |
| C23 | `kn_core::modules_it::routes::platform_module_routes_wait_for_the_seed` |

### Internal (kn-observability)

| Rule | Test |
|---|---|
| C11 | `kn_observability::scope::tests::only_a_verified_route_call_builds_a_scope` (with a `compile_fail` doc test: no other constructor) |
| C12, C13 | `kn_observability::routes::tests::filters_parse_and_refuse` (every parameter's bounds and codes), `::unknown_parameter_is_refused`, `::sort_other_than_newest_first_is_refused` |
| C14 | `kn_observability::query::render::tests::hostile_corpus_keeps_one_selector_with_the_tenant_first` (TraceQL and LogQL), `::literals_escape_quotes_backslashes_and_controls`, `::path_escapes_regex_metacharacters`, `::oversized_literal_is_refused` |
| C15 | `kn_observability::query::tempo::tests::detail_is_scoped_before_it_is_fetched` (a foreign trace over the cap answers `404`), `::detail_trace_refused_as_too_large_is_too_large` (Tempo `422` is `TooLarge`, `404` not found, `5xx` unavailable), `::detail_drops_other_tenants_spans`, `::list_drops_rows_without_the_tenant`; `::loki::tests::records_without_the_tenant_or_not_visible_are_dropped` |
| C17 | `kn_observability::query::tests::timeout_is_unavailable`, `::backend_5xx_is_unavailable`, `::backend_4xx_is_query_failed`, `::redirect_is_not_followed`, `::oversized_answer_is_too_large`, `::cursor_round_trips_and_bad_cursor_is_refused`, `::cursor_of_other_filters_is_refused`, `::not_configured_is_unavailable`, `::org_id_is_sent_when_set` |
| C18 | `kn_observability::backends::credential::tests::unset_sends_no_authorization`, `::value_is_never_logged`, `::sent_only_to_the_configured_origins`, `::cache_drops_on_config_changed_and_after_60_seconds`, `::read_has_a_deadline_and_a_cap` |
| C19 | `kn_observability::settings::tests::changes_apply_only_from_config_changed`, `::tenant_and_user_are_refused_as_exposed_attributes` |
| C15, C26 | `kn-observability/ui/src/components.test.tsx › request detail › shows too large, not not found, for a 424 TELEMETRY_ANSWER_TOO_LARGE` |
| C14–C16 (live) | `kn_observability::lgtm_it::tenant_matcher_holds_against_the_real_backends` (`#[ignore]`, nightly: two tenants' spans and logs, every hostile filter) |
| C28 | `kn_observability::config::tests::unknown_variable_is_refused` |
| C9, C10, C13 | `kn-conformance` against the image (`conformance / Quality Gate`) |

### Internal (kn-dev)

| Rule | Test |
|---|---|
| C32, C33 | `kn::tests::observability_is_a_split_binary_and_a_service`; `kn/tests/compose.rs › lgtm_and_the_otlp_endpoint_only_in_phase_5_test_overlays`; `kn/tests/modules.rs › observability_routes_answer_through_the_loopback_listener` |

## 7. Contracts touched

- **kn-protocol `modules/kn-observability/`** (new): `kn-module.json` (tier `platform`, native), the
  generated `kn-package.json`, and `package/` (`module-routes.json`, `platform/setting-definitions.json`,
  `records/permissions.json`, `records/profile-system-permissions.json`, `records/credential-types.json`,
  `records/ui-setup-categories.json`, `records/components.json`, `ui-views.json`, `ui-routes.json`,
  `ui-messages.json`); `modules/index.json` does not list it (it seeds itself, spec p4/07 C27).
- **kn-protocol `openapi/modules/kn-observability.yaml`** (new): the three routes, the `requests` and
  `logs` resources, the error codes `INVALID_RANGE`, `RANGE_TOO_LONG`, `INVALID_FILTER`,
  `INVALID_TRACE_ID`, `REQUEST_NOT_FOUND`, `TELEMETRY_UNAVAILABLE`, `TELEMETRY_QUERY_FAILED`,
  `TELEMETRY_ANSWER_TOO_LARGE`.
- **kn-protocol `schemas/module/module-routes.v1.schema.json`**: unchanged; C20 changes where a
  file may appear, which `core_modules` checks.
- **kn-protocol `docs/telemetry.md`** (new): the signal attributes `kn.tenant.id`, `kn.user.id`,
  `kn.entry`, `kn.request.id`, `kn.route`, `url.path`, `kn.visible`, the rule that nothing in C7
  enters a signal, and the ingest boundary (C33).
- **kn-protocol `openapi/internal/vault.yaml`**: the generic read capability `module.platform-credential` (C18).

## 8. Docs to update

- kn-observability `CLAUDE.md` (new) and `docs/runbooks/observability.md` (the backend settings, the
  credential, what a `424 TELEMETRY_UNAVAILABLE` means, the ingest boundary of C33).
- kn-sdk-rust `crates/kn-telemetry` docs: the tenant context and OTLP logs. kn-edge
  `docs/operations.md` → Logs and metrics: the entry span's attributes. kn-core `CLAUDE.md`: C5's
  stamping points, C20–C22.
- kn-dev `CLAUDE.md`: rule 10's paths (C30); All-in-one binary (kn-observability in `kn`); a
  "Phase 5 test stacks" section for `compose/lgtm.yaml`; `acceptance/platform-modules/README.md`.
- Specs p4/06 (C2, C7, C8, C13, C14: the platform route rows, the check branch and the native
  route call) and p4/08 (Scope's platform-tier limit): a note that p5/17 C20–C22 amends them.
- `specs/p5/README.md`: row 17's "and metric" (C8: metrics have no tenant label), and design call 9's
  "refuses a query that names another tenant's id" (C12: no query language) and "through
  `kn-egress`" (C19).
- Inventory: `observability.request-log`, `observability.log-viewer` and
  `observability.platform-telemetry` get the black-box tests above and turn green when this slice is
  built; this status line.

## 9. Review

The reviewer bot reviewed this spec on kelta-io/kn-dev#573 (2 blockers, 7 major, 6 minor). Every
finding is taken, finding 8 in part, with the rest recorded as an accepted risk.

| # | Finding | Resolution |
|---|---|---|
| 1 | blocker: a module `5xx` becomes `502 MODULE_ERROR` (spec p4/06 C16), so `503 TELEMETRY_UNAVAILABLE` never reaches the caller | Backend failures are `424` JSON:API errors with `meta.backend`, as kn-billing's provider errors (C17, C26); the case is `› an unreachable backend answers 424, never an empty list` |
| 2 | blocker: C1's "first value stays" shows a conflicting unit to the first tenant | A conflict exports no tenant for the span and its subtree (fail closed); long-lived tasks start from a new root through `spawn_detached` (C1); tests `::conflict_exports_no_tenant_and_is_counted`, `::spawned_worker_does_not_inherit` |
| 3 | major: C20 cannot be built against p4/06 as written (no `install` claim member, C8/C13/C14 untouched, no reload event, no native route call, public routes) | C20 rewritten: platform `edge_route` rows written and withdrawn by `seed::register` in its transaction and its `ConfigChanged`; C13 step (4) branch; the native route call with p4/07 C15's claims; only `auth: required`, `kind: http` routes of native versions; `TIER_NOT_ALLOWED` covers install; `not-deployed` without an address |
| 4 | major: the detail's size cap and failures apply before the tenant filter, so a foreign trace answers differently from an unknown one | C15 runs a tenant-scoped TraceQL search first and answers `404` before fetching; test `::detail_is_scoped_before_it_is_fetched` |
| 5 | major: log messages and span descriptions are free text that bypasses C7's reason | A tenant sees only `kn.visible` records from `tenant_event!` (literal messages, typed fields) (C7, C15); `otel.status_description` leaves the default list (C19); case `› a value a caller sent never appears in a log line` |
| 6 | major: the ingest trust boundary is not stated | C33: only the distribution's processes get the OTLP endpoint, ingest is network-restricted or authenticated; C4 says third-party modules never get it |
| 7 | major: Tempo search order and limits; several entry spans in one trace | C17 uses `most_recent=true` (Tempo 2.6+, the pinned LGTM) and sorts what it gets; a row's id is the entry span id, and the detail is a `traces` resource with `entries` (C13); case `› the detail lists the trace's entry spans` |
| 8 | major: `KN_INTERNAL_TOKEN` in kn-observability; a kn-core capability named after a module | The capability is generic, `module.platform-credential`, answering only a distribution module's own platform credential types (C18). The shared token stays, as kn-notify holds it, an **accepted risk** until modules get their own internal identity: in `kn` every service is one process, and in split the token is already in core, identity, notify and the edge |
| 9 | major: XSS through `url.path` and messages on the app origin | C26: every value is text, links only from validated ids; `ui/**` joins rule 10 (C30); case `› (browser) a hostile path is shown as text` |
| 10 | minor: redirects, the credential read's deadline and cap, the cache vs rule 3 | C17 follows no redirect; C18's read has 5 s and 64 KiB, and the cache drops on `ConfigChanged` with 60 s as an upper bound |
| 11 | minor: a foreign token's user; the issuer path by topology | C2 adds `kn.user.id` only when the token's `tid` is the tenant, and stamps from the edge's own route plan in both topologies; tests `::foreign_token_adds_no_user`, `::issuer_paths_are_stamped_all_in_one_and_split` |
| 12 | minor: colliding field names; duplicate streams | C1 strips `kn.tenant.id`/`kn_tenant_id` fields written any other way, with a CI literal check; C19 says the selector selects only the OTLP streams |
| 13 | minor: `sort` code, both permissions, cursor bound to its range, the module's own calls | `sort` is `400 INVALID_QUERY` (C13; corrected by spec p5/18); C25 needs both permissions on the pages, the routes `KN_OBSERVABILITY__READ` alone; the cursor carries a hash of filters and range (C17, case `› a cursor is bound to its filters`); the module's own calls are left out (C13, case `› the module's own calls are left out`). `VIEW_SETUP` alone is a page-level check with no fixture user here: kn-core's route permission tests cover it |
| 14 | minor: multi-tenant backends; README updates; whose readiness; no native address | `observability.backends.org-id` (C17, C19); §8 lists the README changes; C23 names core's seed task and `kn serve`; C20 answers `not-deployed` |
| 15 | minor: internal calls carry no assertion | C5 stamps an `/internal/**` call that names a tenant after its own check; test `::internal_call_naming_a_tenant_is_stamped_after_its_check` |

Craig reviewed the spec on 2026-11-14 ("i will accept your recommendations"); no finding changes
Q1 or Q2.
