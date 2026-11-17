//! The module routes (kn-dev spec p5/17 C13): `GET /requests`, `GET /requests/{traceId}` and
//! `GET /logs`, answered as JSON:API (rule 2). Every query parameter is parsed into a typed
//! filter here; the port never sees query text, and the tenant is the call's
//! ([`TenantScope::of`]).
pub mod params;

use crate::query::{
    Backend, Listed, LogRow, QueryError, RequestRow, SpanRow, TelemetryQuery, TraceDetail, TraceId,
    encode_cursor, millis, rfc3339,
};
use crate::scope::TenantScope;
use crate::settings::ObservabilitySettings;
use http::StatusCode;
use jiff::Timestamp;
use kn_jsonapi::{Document, ErrorMeta, ErrorObject, Resource, Source};
use kn_module::routes::{RouteAnswer, RouteCall};
use params::{Parsed, Refusal};
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// The route keys of `module-routes.json`.
pub const REQUESTS: &str = "requests";
/// See [`REQUESTS`].
pub const REQUEST: &str = "request";
/// See [`REQUESTS`].
pub const LOGS: &str = "logs";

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

    /// The three routes, registered on `builder`.
    pub fn register(self, builder: kn_module::Builder) -> kn_module::Builder {
        let (requests, request, logs) = (self.clone(), self.clone(), self);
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
        let Some(trace) = call
            .rest()
            .strip_prefix("/requests/")
            .filter(|id| !id.contains('/'))
            .and_then(TraceId::parse)
        else {
            return answer(
                StatusCode::BAD_REQUEST,
                ErrorObject::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_TRACE_ID",
                    "A trace id is 32 hexadecimal digits, not all zeros.",
                )
                .with_title("Bad Request"),
            );
        };
        match self.query.request(&scope, &trace).await {
            Ok(detail) => detail_document(&call, &detail),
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

#[cfg(test)]
mod tests;
