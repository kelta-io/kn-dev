//! The module routes (kn-dev spec p5/17 C13, p5/18 C8): `GET /requests`,
//! `GET /requests/{traceId}`, `GET /logs` and `GET /metrics/{summary,series,endpoints}`, answered
//! as JSON:API (rule 2). Every query parameter is parsed into a typed
//! filter here; the port never sees query text, and the tenant is the call's
//! ([`TenantScope::of`]).
pub mod params;

use crate::query::{
    Backend, Counts, EndpointRow, LatencyMs, Listed, LogRow, QueryError, Range, RequestRow,
    SpanRow, TelemetryQuery, TraceDetail, TraceId, encode_cursor, millis, rfc3339,
};
use crate::scope::TenantScope;
use crate::settings::ObservabilitySettings;
use http::StatusCode;
use jiff::Timestamp;
use kn_jsonapi::{Document, ErrorMeta, ErrorObject, Resource, Source};
use kn_module::routes::{RouteAnswer, RouteCall};
use params::{Parsed, Refusal, Sort, SortKey};
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// The route keys of `module-routes.json`.
pub const REQUESTS: &str = "requests";
/// See [`REQUESTS`].
pub const REQUEST: &str = "request";
/// See [`REQUESTS`].
pub const LOGS: &str = "logs";
/// See [`REQUESTS`] (spec p5/18 C8).
pub const METRICS_SUMMARY: &str = "metrics-summary";
/// See [`REQUESTS`].
pub const METRICS_SERIES: &str = "metrics-series";
/// See [`REQUESTS`].
pub const METRICS_ENDPOINTS: &str = "metrics-endpoints";
/// Platform-only aggregated analytics extraction health.
pub const ANALYTICS_DASHBOARD: &str = "analytics-dashboard";
/// `GET /requests/{traceId}/spans`: the trace's spans as resources (kn-dev spec p4/16 C10).
pub const REQUEST_SPANS: &str = "request-spans";
/// `GET /requests/{traceId}/spans/{spanId}`: one span with its attributes (p4/16 C10).
pub const REQUEST_SPAN: &str = "request-span";

/// What the handlers share.
#[derive(Clone)]
pub struct Api {
    query: Arc<dyn TelemetryQuery>,
    settings: ObservabilitySettings,
}

impl Api {
    /// Handlers over `query`, bounded by `settings`.
    pub fn new(query: Arc<dyn TelemetryQuery>, settings: ObservabilitySettings) -> Self {
        Self { query, settings }
    }

    /// The module routes, registered on `builder`.
    pub fn register(self, builder: kn_module::Builder) -> kn_module::Builder {
        let (requests, request, logs) = (self.clone(), self.clone(), self.clone());
        let (summary, series, endpoints) = (self.clone(), self.clone(), self.clone());
        let (spans, span, analytics) = (self.clone(), self.clone(), self);
        builder
            .route(REQUESTS, move |call| {
                let api = requests.clone();
                async move { api.requests(call).await }
            })
            .route(REQUEST, move |call| {
                let api = request.clone();
                async move { api.request(call).await }
            })
            .route(LOGS, move |call| {
                let api = logs.clone();
                async move { api.logs(call).await }
            })
            .route(METRICS_SUMMARY, move |call| {
                let api = summary.clone();
                async move { api.metric_summary(call).await }
            })
            .route(METRICS_SERIES, move |call| {
                let api = series.clone();
                async move { api.metric_series(call).await }
            })
            .route(METRICS_ENDPOINTS, move |call| {
                let api = endpoints.clone();
                async move { api.metric_endpoints(call).await }
            })
            .route(REQUEST_SPANS, move |call| {
                let api = spans.clone();
                async move { api.request_spans(call).await }
            })
            .route(ANALYTICS_DASHBOARD, move |call| {
                let api = analytics.clone();
                async move { api.analytics_dashboard(call).await }
            })
            .route(REQUEST_SPAN, move |call| {
                let api = span.clone();
                async move { api.request_span(call).await }
            })
    }

    async fn analytics_dashboard(&self, call: RouteCall) -> RouteAnswer {
        // Core and edge both require MANAGE_TENANTS for this signed route. A delegated or
        // anonymous call must never be accepted by the module even if misrouted.
        if call.caller().is_none_or(|caller| caller.via.is_some()) {
            return answer(
                StatusCode::FORBIDDEN,
                ErrorObject::new(
                    StatusCode::FORBIDDEN,
                    "FORBIDDEN",
                    "A platform administrator is required.",
                ),
            );
        }
        if let Some((name, _)) = call.query_pairs().first() {
            return answer(
                StatusCode::BAD_REQUEST,
                ErrorObject::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_QUERY",
                    "The analytics dashboard has no query parameters.",
                )
                .with_source(Source::Parameter(name.clone())),
            );
        }
        match self.query.analytics_dashboard().await {
            Ok(rows) => {
                let data = rows
                    .into_iter()
                    .filter_map(|row| {
                        Resource::new("analytics-health", row.id)
                            .attributes(Map::from_iter([
                                ("label".to_owned(), json!(row.label)),
                                ("value".to_owned(), json!(row.value)),
                                ("unit".to_owned(), json!(row.unit)),
                                ("window".to_owned(), json!(row.window)),
                            ]))
                            .build()
                            .ok()
                    })
                    .collect();
                rendered(Document::collection(data).render(StatusCode::OK))
            }
            Err(error) => query_error(&error),
        }
    }

    async fn metric_summary(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        let values = self.settings.platform();
        let filter = match params::metric_summary(
            &call.query_pairs(),
            Timestamp::now(),
            values.metrics_max_range_hours(),
        ) {
            Ok(filter) => filter,
            Err(refusal) => return refused(&refusal),
        };
        match self.query.metric_summary(&scope, &filter).await {
            Ok(summary) => {
                let mut attributes = counts_attributes(&summary.counts);
                attributes.insert("latencyMs".into(), latency_value(&summary.latency));
                let resource = Resource::new("metric-summaries", "summary")
                    .attributes(attributes)
                    .self_link(own_path(&call))
                    .build()
                    .unwrap_or(Value::Null);
                metric_document(
                    Document::resource(resource),
                    summary.range,
                    values.sample_ratio(),
                    None,
                )
            }
            Err(error) => query_error(&error),
        }
    }

    async fn metric_series(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        let values = self.settings.platform();
        let filter = match params::metric_series(
            &call.query_pairs(),
            Timestamp::now(),
            values.metrics_max_range_hours(),
            values.min_step_seconds(),
        ) {
            Ok(filter) => filter,
            Err(refusal) => return refused(&refusal),
        };
        match self.query.metric_series(&scope, &filter).await {
            Ok(answer) => {
                let base = own_path(&call);
                let data = answer
                    .series
                    .iter()
                    .map(|series| {
                        let id = match series.quantile {
                            Some(quantile) => {
                                format!("{}.{}", series.metric.as_str(), quantile.as_str())
                            }
                            None => series.metric.as_str().to_owned(),
                        };
                        let points: Vec<Value> = series
                            .points
                            .iter()
                            .map(|point| json!({"at": seconds(point.at), "value": point.value}))
                            .collect();
                        let mut link = url::form_urlencoded::Serializer::new(String::new());
                        link.append_pair("filter[metric]", series.metric.as_str());
                        if let Some(quantile) = series.quantile {
                            link.append_pair("filter[quantile]", quantile.as_str());
                        }
                        Resource::new("metric-series", id)
                            .self_link(format!("{base}?{}", link.finish()))
                            .attribute("metric", series.metric.as_str())
                            .attribute("quantile", json!(series.quantile.map(|q| q.as_str())))
                            .attribute("unit", series.metric.unit())
                            .attribute("stepSeconds", series.step_seconds)
                            .attribute("points", Value::Array(points))
                            .build()
                            .unwrap_or(Value::Null)
                    })
                    .collect();
                metric_document(
                    Document::collection(data),
                    answer.range,
                    values.sample_ratio(),
                    None,
                )
            }
            Err(error) => query_error(&error),
        }
    }

    async fn metric_endpoints(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        let values = self.settings.platform();
        let parsed = match params::metric_endpoints(
            &call.query_pairs(),
            Timestamp::now(),
            values.metrics_max_range_hours(),
        ) {
            Ok(parsed) => parsed,
            Err(refusal) => return refused(&refusal),
        };
        match self.query.metric_endpoints(&scope, &parsed.filter).await {
            Ok(answer) => {
                let mut rows: Vec<EndpointRow> = answer
                    .rows
                    .into_iter()
                    .filter(|row| !parsed.has_errors || row.counts.errors() > 0)
                    .collect();
                sort_endpoints(&mut rows, parsed.sort);
                let total = rows.len();
                let base = own_path(&call);
                let data = rows
                    .iter()
                    .take(parsed.size)
                    .map(|row| endpoint_resource(row, &base))
                    .collect();
                metric_document(
                    Document::collection(data),
                    answer.range,
                    values.sample_ratio(),
                    Some(total),
                )
            }
            Err(error) => query_error(&error),
        }
    }

    async fn requests(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        let values = self.settings.platform();
        let parsed = match params::requests(
            &call.query_pairs(),
            Timestamp::now(),
            values.max_range_hours(),
        ) {
            Ok(parsed) => parsed,
            Err(refusal) => return refused(&refusal),
        };
        let Parsed { filter, page, next } = parsed;
        match self.query.requests(&scope, &filter, &page).await {
            Ok(listed) => list(
                &call,
                listed,
                request_resource,
                &next,
                &params::request_fingerprint(&filter),
                values.sample_ratio(),
            ),
            Err(error) => query_error(&error),
        }
    }

    async fn request(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        if let Some((name, _)) = call.query_pairs().into_iter().next() {
            return refused(&Refusal::parameter(&name));
        }
        let segments = rest_segments(&call);
        let Some(trace) = trace_of(&segments, 2) else {
            return invalid_trace();
        };
        match self.query.request(&scope, &trace).await {
            Ok(detail) => detail_document(&call, &detail),
            Err(error) => query_error(&error),
        }
    }

    /// The trace's spans, each a `spans` resource, oldest first: the rows of a view's interval
    /// tree (kn-dev spec p4/16 C10). The trace id is the path's, checked as `request`'s.
    async fn request_spans(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        if let Some((name, _)) = call.query_pairs().into_iter().next() {
            return refused(&Refusal::parameter(&name));
        }
        let segments = rest_segments(&call);
        let Some(trace) = trace_of(&segments, 3).filter(|_| segments[2] == "spans") else {
            return invalid_trace();
        };
        match self.query.request(&scope, &trace).await {
            Ok(detail) => {
                let base = own_path(&call);
                let data = detail
                    .spans
                    .iter()
                    .map(|span| span_resource(span, &base))
                    .collect();
                rendered(Document::collection(data).render(StatusCode::OK))
            }
            Err(error) => query_error(&error),
        }
    }

    /// One span of the trace, by its id, with its attributes (kn-dev spec p4/16 C10); a span the
    /// tenant's trace does not hold is `404 SPAN_NOT_FOUND`.
    async fn request_span(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        if let Some((name, _)) = call.query_pairs().into_iter().next() {
            return refused(&Refusal::parameter(&name));
        }
        let segments = rest_segments(&call);
        let Some(trace) = trace_of(&segments, 4).filter(|_| segments[2] == "spans") else {
            return invalid_trace();
        };
        let wanted = segments[3];
        if !span_id(wanted) {
            return answer(
                StatusCode::BAD_REQUEST,
                ErrorObject::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_SPAN_ID",
                    "A span id is 16 hexadecimal digits.",
                )
                .with_title("Bad Request"),
            );
        }
        match self.query.request(&scope, &trace).await {
            Ok(detail) => match detail
                .spans
                .iter()
                .find(|span| span.span_id.eq_ignore_ascii_case(wanted))
            {
                Some(span) => {
                    let base = own_path(&call);
                    let base = base.strip_suffix(&format!("/{wanted}")).unwrap_or(&base);
                    rendered(Document::resource(span_resource(span, base)).render(StatusCode::OK))
                }
                None => answer(
                    StatusCode::NOT_FOUND,
                    ErrorObject::new(
                        StatusCode::NOT_FOUND,
                        "SPAN_NOT_FOUND",
                        "This span is not in the request's trace.",
                    )
                    .with_title("Not Found"),
                ),
            },
            Err(error) => query_error(&error),
        }
    }

    async fn logs(&self, call: RouteCall) -> RouteAnswer {
        let Some(scope) = TenantScope::of(&call) else {
            return not_found();
        };
        let values = self.settings.platform();
        let parsed = match params::logs(
            &call.query_pairs(),
            Timestamp::now(),
            values.max_range_hours(),
        ) {
            Ok(parsed) => parsed,
            Err(refusal) => return refused(&refusal),
        };
        let Parsed { filter, page, next } = parsed;
        match self.query.logs(&scope, &filter, &page).await {
            Ok(listed) => list(
                &call,
                listed,
                log_resource,
                &next,
                &params::log_fingerprint(&filter),
                values.sample_ratio(),
            ),
            Err(error) => query_error(&error),
        }
    }
}

fn rendered(rendered: kn_jsonapi::Rendered) -> RouteAnswer {
    let (status, _, body) = rendered.into_parts();
    RouteAnswer::new(status, kn_jsonapi::MEDIA_TYPE, body)
}

fn answer(status: StatusCode, error: ErrorObject) -> RouteAnswer {
    rendered(kn_jsonapi::errors(status, &[error], &ErrorMeta::default()))
}

fn not_found() -> RouteAnswer {
    // C15: an unknown trace and another tenant's answer the same status, code, title and detail.
    answer(
        StatusCode::NOT_FOUND,
        ErrorObject::new(
            StatusCode::NOT_FOUND,
            "REQUEST_NOT_FOUND",
            "This request is not in the tenant's telemetry.",
        )
        .with_title("Not Found"),
    )
}

fn refused(refusal: &Refusal) -> RouteAnswer {
    let mut error = ErrorObject::new(
        StatusCode::BAD_REQUEST,
        refusal.code,
        refusal.detail.clone(),
    )
    .with_title(refusal.title)
    .with_source(Source::Parameter(refusal.parameter.clone()));
    for (key, value) in &refusal.meta {
        error = error.with_meta(key.clone(), value.clone());
    }
    answer(StatusCode::BAD_REQUEST, error)
}

fn query_error(error: &QueryError) -> RouteAnswer {
    let backend_error = |code: &str, title: &str, detail: &str, backend: Backend| {
        answer(
            StatusCode::FAILED_DEPENDENCY,
            ErrorObject::new(StatusCode::FAILED_DEPENDENCY, code, detail)
                .with_title(title)
                .with_meta("backend", Value::String(backend.as_str().to_owned())),
        )
    };
    match error {
        QueryError::Unavailable(backend) => backend_error(
            "TELEMETRY_UNAVAILABLE",
            "Failed Dependency",
            "Telemetry is unavailable.",
            *backend,
        ),
        QueryError::Failed(backend) => backend_error(
            "TELEMETRY_QUERY_FAILED",
            "Failed Dependency",
            "The telemetry backend refused the query.",
            *backend,
        ),
        QueryError::TooLarge(backend) => backend_error(
            "TELEMETRY_ANSWER_TOO_LARGE",
            "Failed Dependency",
            "The telemetry backend's answer is over the configured maximum; narrow the range or the filters.",
            *backend,
        ),
        QueryError::MetricMissing => answer(
            StatusCode::FAILED_DEPENDENCY,
            ErrorObject::new(
                StatusCode::FAILED_DEPENDENCY,
                "TELEMETRY_QUERY_FAILED",
                "The span metrics are not in the metrics store.",
            )
            .with_title("Failed Dependency")
            .with_meta(
                "backend",
                Value::String(Backend::Metrics.as_str().to_owned()),
            )
            .with_meta("reason", Value::String("metric-missing".to_owned())),
        ),
        QueryError::NotFound => not_found(),
        QueryError::InvalidFilter { parameter } => refused(&Refusal::filter(
            parameter,
            "The value is too long once quoted.",
        )),
    }
}

fn list<T>(
    call: &RouteCall,
    listed: Listed<T>,
    resource: fn(&T, &str) -> Value,
    next_query: &[(String, String)],
    fingerprint: &str,
    sample_ratio: f64,
) -> RouteAnswer {
    let base = own_path(call);
    let data: Vec<Value> = listed.rows.iter().map(|row| resource(row, &base)).collect();
    let mut links = Map::new();
    if let Some(cursor) = &listed.next {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in next_query {
            query.append_pair(name, value);
        }
        query.append_pair("page[cursor]", &encode_cursor(cursor, fingerprint));
        links.insert(
            "next".to_owned(),
            Value::String(format!("{base}?{}", query.finish())),
        );
    }
    let mut document = Document::collection(data).meta("sampleRatio", json!(sample_ratio));
    if !links.is_empty() {
        document = document.links(links);
    }
    rendered(document.render(StatusCode::OK))
}

fn request_attributes(row: &RequestRow) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("traceId".into(), json!(row.trace_id));
    map.insert("spanId".into(), json!(row.span_id));
    map.insert("requestId".into(), json!(row.request_id));
    map.insert("startedAt".into(), json!(rfc3339(row.started_at, 3)));
    map.insert("durationMs".into(), json!(millis(row.duration_ns)));
    map.insert("method".into(), json!(row.method));
    map.insert("path".into(), json!(row.path));
    map.insert("route".into(), json!(row.route));
    map.insert("status".into(), json!(row.status));
    map.insert("user".into(), json!(row.user));
    map
}

/// The call's own path: a link is path-absolute (kn-jsonapi D8), so the route claim's URL less
/// its origin and query.
fn own_path(call: &RouteCall) -> String {
    url::Url::parse(&call.route().url)
        .map(|url| url.path().to_owned())
        .unwrap_or_default()
}

/// `links.self` of a request is its trace's detail (`GET /requests/{traceId}`), which lists
/// this entry span; `base` is the list's path. A trace id is 32 hexadecimal digits, so it needs
/// no encoding.
fn request_resource(row: &RequestRow, base: &str) -> Value {
    Resource::new("requests", row.span_id.clone())
        .attributes(request_attributes(row))
        .self_link(format!("{base}/{}", row.trace_id))
        .build()
        .unwrap_or(Value::Null)
}

/// `links.self` of a log line is the list of its trace's lines, or the list when it has no trace:
/// a record has no route of its own. `base` is the list's path.
fn log_resource(row: &LogRow, base: &str) -> Value {
    // The trace id is the backend's text: only a valid one goes into a link.
    let trace = row
        .trace_id
        .as_deref()
        .filter(|trace| TraceId::parse(trace).is_some());
    let self_link = match trace {
        Some(trace) => format!("{base}?filter%5BtraceId%5D={trace}"),
        None => base.to_owned(),
    };
    Resource::new("logs", row.id.clone())
        .self_link(self_link)
        .attribute("timestamp", rfc3339(row.timestamp, 9))
        .attribute("level", json!(row.level.map(crate::query::Level::as_str)))
        .attribute("service", json!(row.service))
        .attribute("message", row.message.clone())
        .attribute("target", json!(row.target))
        .attribute("traceId", json!(row.trace_id))
        .attribute("spanId", json!(row.span_id))
        .attribute("attributes", Value::Object(row.attributes.clone()))
        .build()
        .unwrap_or(Value::Null)
}

fn span_value(span: &SpanRow) -> Value {
    json!({
        "spanId": span.span_id,
        "parentSpanId": span.parent_span_id,
        "name": span.name,
        "service": span.service,
        "kind": span.kind,
        "startedAt": rfc3339(span.started_at, 3),
        "durationMs": millis(span.duration_ns),
        "status": span.status,
        "attributes": span.attributes,
    })
}

fn detail_document(call: &RouteCall, detail: &TraceDetail) -> RouteAnswer {
    let entries: Vec<Value> = detail
        .entries
        .iter()
        .map(|row| {
            let mut map = request_attributes(row);
            map.insert("id".into(), json!(row.span_id));
            Value::Object(map)
        })
        .collect();
    let spans: Vec<Value> = detail.spans.iter().map(span_value).collect();
    let resource = Resource::new("traces", detail.trace_id.clone())
        .self_link(own_path(call))
        .attribute("entries", Value::Array(entries))
        .attribute("spans", Value::Array(spans))
        .build()
        .unwrap_or(Value::Null);
    rendered(Document::resource(resource).render(StatusCode::OK))
}

/// RFC 3339, UTC, whole seconds (spec p5/18 C8).
/// The segments of the call's path below the module, without the leading `/`.
fn rest_segments(call: &RouteCall) -> Vec<&str> {
    call.rest().trim_start_matches('/').split('/').collect()
}

/// The trace id of `/requests/{traceId}…` when the path has exactly `count` segments.
fn trace_of(segments: &[&str], count: usize) -> Option<TraceId> {
    (segments.len() == count && segments.first() == Some(&"requests"))
        .then(|| segments.get(1).copied().and_then(TraceId::parse))
        .flatten()
}

fn invalid_trace() -> RouteAnswer {
    answer(
        StatusCode::BAD_REQUEST,
        ErrorObject::new(
            StatusCode::BAD_REQUEST,
            "INVALID_TRACE_ID",
            "A trace id is 32 hexadecimal digits, not all zeros.",
        )
        .with_title("Bad Request"),
    )
}

/// A span id: 16 hexadecimal digits.
fn span_id(value: &str) -> bool {
    value.len() == 16 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A span as a `spans` resource: its id is the span id; `base` is the spans path.
fn span_resource(span: &SpanRow, base: &str) -> Value {
    let mut attributes = match span_value(span) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    attributes.remove("spanId");
    Resource::new("spans", span.span_id.clone())
        .attributes(attributes)
        .self_link(format!("{base}/{}", span.span_id))
        .build()
        .unwrap_or(Value::Null)
}

fn seconds(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn metric_document(
    document: Document,
    range: Range,
    sample_ratio: f64,
    total: Option<usize>,
) -> RouteAnswer {
    let mut document = document
        .meta("sampleRatio", json!(sample_ratio))
        .meta("from", json!(seconds(range.from)))
        .meta("to", json!(seconds(range.to)));
    if let Some(total) = total {
        document = document.meta("total", json!(total));
    }
    rendered(document.render(StatusCode::OK))
}

fn counts_attributes(counts: &Counts) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("requests".into(), json!(counts.requests));
    map.insert("clientErrors".into(), json!(counts.client_errors));
    map.insert("serverErrors".into(), json!(counts.server_errors));
    map.insert("errorRate".into(), json!(counts.error_rate()));
    map.insert("authFailures".into(), json!(counts.auth_failures));
    map.insert("rateLimited".into(), json!(counts.rate_limited));
    map
}

fn latency_value(latency: &LatencyMs) -> Value {
    json!({"avg": latency.avg, "p50": latency.p50, "p95": latency.p95, "p99": latency.p99})
}

/// `links.self` of an endpoint is the endpoints list filtered to it; `base` is the list's path.
fn endpoint_resource(row: &EndpointRow, base: &str) -> Value {
    let mut attributes = counts_attributes(&row.counts);
    attributes.remove("authFailures");
    attributes.remove("rateLimited");
    attributes.insert("route".into(), json!(row.route));
    attributes.insert("method".into(), json!(row.method));
    let statuses: Map<String, Value> = row
        .counts
        .statuses
        .iter()
        .map(|(status, n)| (status.to_string(), json!(n)))
        .collect();
    attributes.insert("statuses".into(), Value::Object(statuses));
    attributes.insert("latencyMs".into(), latency_value(&row.latency));
    let id = format!("{} {}", row.method, row.route.as_deref().unwrap_or("-"));
    let mut link = url::form_urlencoded::Serializer::new(String::new());
    if let Some(route) = &row.route {
        link.append_pair("filter[route]", route);
    }
    link.append_pair("filter[method]", &row.method);
    Resource::new("metric-endpoints", id)
        .attributes(attributes)
        .self_link(format!("{base}?{}", link.finish()))
        .build()
        .unwrap_or(Value::Null)
}

/// The column `key` of `row`: a number, or `None` (a latency or rate with no data).
fn sort_value(row: &EndpointRow, key: SortKey) -> Option<f64> {
    #[allow(clippy::cast_precision_loss)]
    match key {
        SortKey::Requests => Some(row.counts.requests as f64),
        SortKey::Errors => Some(row.counts.errors() as f64),
        SortKey::ErrorRate => row.counts.error_rate(),
        SortKey::P50 => row.latency.p50,
        SortKey::P95 => row.latency.p95,
        SortKey::P99 => row.latency.p99,
        SortKey::Avg => row.latency.avg,
        SortKey::Route => None,
    }
}

/// Spec p5/18 C8: by `sort`, a `null` last in both directions, ties by route then method
/// ascending (a row without a route as `-`).
pub(crate) fn sort_endpoints(rows: &mut [EndpointRow], sort: Sort) {
    use std::cmp::Ordering;
    let tie = |a: &EndpointRow, b: &EndpointRow| {
        let route = |row: &EndpointRow| row.route.clone().unwrap_or_else(|| "-".to_owned());
        route(a)
            .cmp(&route(b))
            .then_with(|| a.method.cmp(&b.method))
    };
    rows.sort_by(|a, b| {
        let primary = if sort.key == SortKey::Route {
            let ordering = match (&a.route, &b.route) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            };
            if sort.descending && a.route.is_some() && b.route.is_some() {
                ordering.reverse()
            } else {
                ordering
            }
        } else {
            match (sort_value(a, sort.key), sort_value(b, sort.key)) {
                (Some(x), Some(y)) => {
                    let ordering = x.total_cmp(&y);
                    if sort.descending {
                        ordering.reverse()
                    } else {
                        ordering
                    }
                }
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            }
        };
        primary.then_with(|| tie(a, b))
    });
}

#[cfg(test)]
mod tests;
