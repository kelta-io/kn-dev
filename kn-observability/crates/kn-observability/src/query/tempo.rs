//! The Tempo adapter (kn-dev spec p5/17 C14, C15, C17). **Security path** (rule 10).
//!
//! The request list is one TraceQL search (`most_recent=true`, `spss=1`); the detail first runs
//! the tenant-scoped search of its trace id and fetches the trace only when that matched. Every
//! row and span is checked against the scope's tenant again; the rest are dropped and counted.
use super::render::{self, Condition, Field, Op, Operand};
use super::{
    Backend, Cursor, Http, Listed, Page, QueryError, Range, RequestFilter, RequestRow, SpanRow,
    StatusFilter, Target, TraceDetail, TraceId, dropped,
};
use crate::scope::TenantScope;
use base64::Engine as _;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Entry spans of these routes are kn-observability's own: left out unless `filter[route]`
/// names one (C13), so reading the log does not fill it.
pub const OWN_ROUTE_PREFIX: &str = "module.kn-observability.";

/// The most traces one list call fetches.
const MAX_FETCH: usize = 1_000;

/// A span attribute's value as JSON: OTLP's `{stringValue}`, `{intValue}` (a string or a number),
/// `{boolValue}`, `{doubleValue}`; arrays and maps are left out.
fn any_value(value: &Value) -> Option<Value> {
    if let Some(text) = value.get("stringValue").and_then(Value::as_str) {
        return Some(Value::String(text.to_owned()));
    }
    if let Some(int) = value.get("intValue") {
        return match int {
            Value::String(text) => text.parse::<i64>().ok().map(Value::from),
            Value::Number(_) => Some(int.clone()),
            _ => None,
        };
    }
    if let Some(flag) = value.get("boolValue").and_then(Value::as_bool) {
        return Some(Value::Bool(flag));
    }
    value
        .get("doubleValue")
        .and_then(Value::as_f64)
        .map(Value::from)
}

/// The attributes of an OTLP span (or resource) as a map.
fn attributes(span: &Value) -> BTreeMap<String, Value> {
    span.get("attributes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|attribute| {
            let key = attribute.get("key")?.as_str()?;
            Some((key.to_owned(), any_value(attribute.get("value")?)?))
        })
        .collect()
}

fn text(attributes: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    attributes
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_i64(),
        _ => None,
    }
}

fn nanos(value: Option<&Value>) -> Option<i128> {
    match value? {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_u64().map(i128::from),
        _ => None,
    }
}

/// An id as lower-case hex: 16 or 32 hex digits as they are, else base64 of 8 or 16 bytes (the
/// OTLP JSON encoding Tempo's trace answer uses).
pub fn hex_id(value: &str, bytes: usize) -> Option<String> {
    if value.len() == bytes * 2 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(value.to_ascii_lowercase());
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value)
        .ok()
        .filter(|decoded| decoded.len() == bytes)?;
    Some(decoded.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Whether `attributes` carry the scope's tenant.
fn of_scope(attributes: &BTreeMap<String, Value>, scope: &TenantScope) -> bool {
    text(attributes, kn_telemetry::tenant::ATTRIBUTE).as_deref()
        == Some(scope.tenant_text().as_str())
}

fn row(
    trace_id: &str,
    span_id: String,
    started_at: i128,
    duration_ns: u64,
    attributes: &BTreeMap<String, Value>,
) -> RequestRow {
    RequestRow {
        span_id,
        trace_id: trace_id.to_owned(),
        request_id: text(attributes, render::REQUEST_ID_ATTRIBUTE),
        started_at,
        duration_ns,
        method: text(attributes, render::METHOD_ATTRIBUTE),
        path: text(attributes, render::PATH_ATTRIBUTE),
        route: text(attributes, render::ROUTE_ATTRIBUTE),
        status: int(attributes.get(render::STATUS_ATTRIBUTE)),
        user: text(attributes, render::USER_ATTRIBUTE),
    }
}

/// The TraceQL conditions of `filter`, after the scope's.
pub fn conditions(filter: &RequestFilter) -> Vec<Condition> {
    let mut out = Vec::new();
    if let Some(method) = &filter.method {
        out.push(Condition::new(
            Field::Span(render::METHOD_ATTRIBUTE),
            Op::Eq,
            Operand::Text(method.clone()),
            "filter[method]",
        ));
    }
    match filter.status {
        Some(StatusFilter::Exact(status)) => out.push(Condition::new(
            Field::Span(render::STATUS_ATTRIBUTE),
            Op::Eq,
            Operand::Int(i64::from(status)),
            "filter[status]",
        )),
        Some(StatusFilter::Class(class)) => {
            let low = i64::from(class) * 100;
            out.push(Condition::new(
                Field::Span(render::STATUS_ATTRIBUTE),
                Op::Ge,
                Operand::Int(low),
                "filter[status]",
            ));
            out.push(Condition::new(
                Field::Span(render::STATUS_ATTRIBUTE),
                Op::Lt,
                Operand::Int(low + 100),
                "filter[status]",
            ));
        }
        None => {}
    }
    if let Some(path) = &filter.path {
        out.push(Condition::new(
            Field::Span(render::PATH_ATTRIBUTE),
            Op::Matches,
            Operand::Contains(path.clone()),
            "filter[path]",
        ));
    }
    if let Some(route) = &filter.route {
        out.push(Condition::new(
            Field::Span(render::ROUTE_ATTRIBUTE),
            Op::Eq,
            Operand::Text(route.clone()),
            "filter[route]",
        ));
    }
    if let Some(user) = filter.user {
        out.push(Condition::new(
            Field::Span(render::USER_ATTRIBUTE),
            Op::Eq,
            Operand::Text(user.hyphenated().to_string()),
            "filter[user]",
        ));
    }
    if let Some(request_id) = &filter.request_id {
        out.push(Condition::new(
            Field::Span(render::REQUEST_ID_ATTRIBUTE),
            Op::Eq,
            Operand::Text(request_id.clone()),
            "filter[requestId]",
        ));
    }
    if let Some(us) = filter.min_duration_us {
        out.push(Condition::new(
            Field::Duration,
            Op::Ge,
            Operand::Micros(us),
            "filter[minDurationMs]",
        ));
    }
    out
}

fn seconds_floor(ns: i128) -> i128 {
    ns.div_euclid(1_000_000_000)
}

fn seconds_ceil(ns: i128) -> i128 {
    -(-ns).div_euclid(1_000_000_000)
}

async fn search(
    http: &Http,
    target: &Target,
    query: String,
    limit: usize,
    range: Range,
    end_ns: i128,
) -> Result<Value, QueryError> {
    let start = seconds_floor(range.from.as_nanosecond());
    let end = seconds_ceil(end_ns).max(start + 1);
    let body = http
        .get(
            target,
            target.url("/api/search"),
            &[
                ("q", query),
                ("limit", limit.to_string()),
                ("spss", "1".to_owned()),
                ("start", start.to_string()),
                ("end", end.to_string()),
                ("most_recent", "true".to_owned()),
            ],
        )
        .await?;
    serde_json::from_slice(&body).map_err(|_| QueryError::Failed(Backend::Traces))
}

/// Every matched entry span of a search answer, as `(trace id, span, attributes)`.
fn matched(answer: &Value) -> Vec<(String, &Value, BTreeMap<String, Value>)> {
    let mut out = Vec::new();
    for trace in answer
        .get("traces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(trace_id) = trace.get("traceID").and_then(Value::as_str).and_then(|id| {
            // Tempo trims leading zeros of a trace id in search answers.
            let padded = format!("{id:0>32}");
            hex_id(&padded, 16)
        }) else {
            continue;
        };
        let sets: Vec<&Value> = match trace.get("spanSets").and_then(Value::as_array) {
            Some(sets) => sets.iter().collect(),
            None => trace.get("spanSet").into_iter().collect(),
        };
        let mut seen = BTreeSet::new();
        for set in sets {
            for span in set
                .get("spans")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(id) = span.get("spanID").and_then(Value::as_str) else {
                    continue;
                };
                if seen.insert(id.to_owned()) {
                    out.push((trace_id.clone(), span, attributes(span)));
                }
            }
        }
    }
    out
}

/// `GET /requests` (C13): the scope's entry spans, newest first, then by span id.
///
/// # Errors
/// [`QueryError`].
pub async fn requests(
    http: &Http,
    target: &Target,
    scope: &TenantScope,
    filter: &RequestFilter,
    page: &Page,
) -> Result<Listed<RequestRow>, QueryError> {
    let own_routes = filter
        .route
        .as_deref()
        .is_some_and(|route| route.starts_with(OWN_ROUTE_PREFIX));
    let mut wanted = conditions(filter);
    if !own_routes {
        // C13: the module's own calls are left out by the search itself, so they never fill the
        // fetch below (kn-dev Phase 5 gate diagnostic 1, P10). The check after the search stays.
        wanted.push(Condition::new(
            Field::Span(render::ROUTE_ATTRIBUTE),
            Op::AbsentOrNotMatching,
            Operand::Prefix(OWN_ROUTE_PREFIX),
            "filter[route]",
        ));
    }
    let query = render::traceql(scope, &wanted)?;
    let limit = ((page.size + 1) * 2).min(MAX_FETCH);
    let to = filter.range.to.as_nanosecond();
    let end = page
        .cursor
        .as_ref()
        .map_or(to, |cursor| cursor.t.saturating_add(1).min(to));
    let answer = search(http, target, query, limit, filter.range, end).await?;
    let matched = matched(&answer);
    let fetched = answer
        .get("traces")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let mut foreign = 0;
    let mut rows = Vec::new();
    for (trace_id, span, attributes) in matched {
        if !of_scope(&attributes, scope) {
            foreign += 1;
            continue;
        }
        if !own_routes
            && text(&attributes, render::ROUTE_ATTRIBUTE)
                .is_some_and(|route| route.starts_with(OWN_ROUTE_PREFIX))
        {
            continue;
        }
        let Some(span_id) = span
            .get("spanID")
            .and_then(Value::as_str)
            .and_then(|id| hex_id(&format!("{id:0>16}"), 8))
        else {
            continue;
        };
        let Some(started_at) = nanos(span.get("startTimeUnixNano")) else {
            continue;
        };
        let range = filter.range.from.as_nanosecond()..filter.range.to.as_nanosecond();
        if !range.contains(&started_at) || !page.admits(started_at, &span_id) {
            continue;
        }
        let duration = nanos(span.get("durationNanos"))
            .and_then(|ns| u64::try_from(ns).ok())
            .unwrap_or(0);
        rows.push(row(&trace_id, span_id, started_at, duration, &attributes));
    }
    dropped::count(Backend::Traces, foreign);
    rows.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| b.span_id.cmp(&a.span_id))
    });
    let more = rows.len() > page.size || fetched >= limit;
    rows.truncate(page.size);
    let next = more.then(|| rows.last()).flatten().map(|last| Cursor {
        t: last.started_at,
        id: last.span_id.clone(),
    });
    Ok(Listed { rows, next })
}

fn kind(value: Option<&Value>) -> &'static str {
    match value {
        Some(Value::String(name)) => match name.as_str() {
            "SPAN_KIND_INTERNAL" => "internal",
            "SPAN_KIND_SERVER" => "server",
            "SPAN_KIND_CLIENT" => "client",
            "SPAN_KIND_PRODUCER" => "producer",
            "SPAN_KIND_CONSUMER" => "consumer",
            _ => "unspecified",
        },
        Some(Value::Number(number)) => match number.as_u64() {
            Some(1) => "internal",
            Some(2) => "server",
            Some(3) => "client",
            Some(4) => "producer",
            Some(5) => "consumer",
            _ => "unspecified",
        },
        _ => "unspecified",
    }
}

fn status(value: Option<&Value>) -> &'static str {
    match value.and_then(|status| status.get("code")) {
        Some(Value::String(code)) if code == "STATUS_CODE_OK" => "ok",
        Some(Value::String(code)) if code == "STATUS_CODE_ERROR" => "error",
        Some(Value::Number(number)) if number.as_u64() == Some(1) => "ok",
        Some(Value::Number(number)) if number.as_u64() == Some(2) => "error",
        _ => "unset",
    }
}

/// The resource spans of a trace answer: Tempo's `batches`, OTLP's `resourceSpans`, or v2's
/// `trace.resourceSpans`.
fn resource_spans(answer: &Value) -> Vec<&Value> {
    answer
        .get("batches")
        .or_else(|| answer.get("resourceSpans"))
        .or_else(|| {
            answer
                .get("trace")
                .and_then(|trace| trace.get("resourceSpans"))
        })
        .and_then(Value::as_array)
        .map(|batches| batches.iter().collect())
        .unwrap_or_default()
}

/// How the trace fetch's status maps (C15, C17): Tempo refuses a trace over its own size limit
/// with `422`, which is `TELEMETRY_ANSWER_TOO_LARGE` (Craig, 2026-11-23); a `5xx` is unavailable;
/// any other refusal (a trace that expired between the search and the fetch is `404`) is not found.
fn fetched(status: http::StatusCode) -> Result<(), QueryError> {
    if status.is_success() {
        return Ok(());
    }
    // C17: the status only, never the query or the answer.
    tracing::warn!(
        backend = Backend::Traces.as_str(),
        status = status.as_u16(),
        "the trace store did not return a trace"
    );
    if status.is_server_error() {
        Err(QueryError::Unavailable(Backend::Traces))
    } else if status == http::StatusCode::UNPROCESSABLE_ENTITY {
        Err(QueryError::TooLarge(Backend::Traces))
    } else {
        Err(QueryError::NotFound)
    }
}

/// `GET /requests/{traceId}` (C13, C15): the scoped search first, then the trace, keeping only
/// the scope's spans.
///
/// # Errors
/// [`QueryError::NotFound`] when the trace has no entry span of the scope's tenant (decided
/// before the trace is fetched), [`QueryError::TooLarge`] when Tempo refuses the trace as over
/// its size limit (`422`) or the answer is over the cap, else [`QueryError`].
pub async fn request(
    http: &Http,
    target: &Target,
    scope: &TenantScope,
    trace: &TraceId,
    search_range: Range,
    exposed: &[String],
) -> Result<TraceDetail, QueryError> {
    let query = render::traceql(
        scope,
        &[Condition::new(
            Field::TraceId,
            Op::Eq,
            Operand::Text(trace.as_str().to_owned()),
            "traceId",
        )],
    )?;
    let answer = search(
        http,
        target,
        query,
        1,
        search_range,
        search_range.to.as_nanosecond(),
    )
    .await?;
    let found = matched(&answer)
        .iter()
        .any(|(id, _, attributes)| id == trace.as_str() && of_scope(attributes, scope));
    if !found {
        return Err(QueryError::NotFound);
    }
    let (fetch_status, body) = http
        .fetch(
            target,
            target.url(&format!("/api/traces/{}", trace.as_str())),
            &[],
        )
        .await?;
    fetched(fetch_status)?;
    let answer: Value =
        serde_json::from_slice(&body).map_err(|_| QueryError::Failed(Backend::Traces))?;
    let mut foreign = 0;
    let mut spans = Vec::new();
    let mut entries = Vec::new();
    for batch in resource_spans(&answer) {
        let resource = batch.get("resource").map(attributes).unwrap_or_default();
        let service = text(&resource, "service.name");
        let scopes = batch
            .get("scopeSpans")
            .or_else(|| batch.get("instrumentationLibrarySpans"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        for scope_spans in scopes {
            for span in scope_spans
                .get("spans")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let span_attributes = attributes(span);
                if !of_scope(&span_attributes, scope) {
                    foreign += 1;
                    continue;
                }
                let Some(span_id) = span
                    .get("spanId")
                    .and_then(Value::as_str)
                    .and_then(|id| hex_id(id, 8))
                else {
                    continue;
                };
                let started_at = nanos(span.get("startTimeUnixNano")).unwrap_or(0);
                let ended_at = nanos(span.get("endTimeUnixNano")).unwrap_or(started_at);
                let duration_ns = u64::try_from(ended_at.saturating_sub(started_at)).unwrap_or(0);
                if span_attributes.get(render::ENTRY_ATTRIBUTE) == Some(&Value::Bool(true)) {
                    entries.push(row(
                        trace.as_str(),
                        span_id.clone(),
                        started_at,
                        duration_ns,
                        &span_attributes,
                    ));
                }
                let shown: Map<String, Value> = exposed
                    .iter()
                    .filter_map(|key| {
                        span_attributes
                            .get(key)
                            .map(|value| (key.clone(), value.clone()))
                    })
                    .collect();
                spans.push(SpanRow {
                    span_id,
                    parent_span_id: span
                        .get("parentSpanId")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .and_then(|id| hex_id(id, 8)),
                    name: span
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    service: service.clone(),
                    kind: kind(span.get("kind")),
                    started_at,
                    duration_ns,
                    status: status(span.get("status")),
                    attributes: shown,
                });
            }
        }
    }
    dropped::count(Backend::Traces, foreign);
    let listed: BTreeSet<String> = spans.iter().map(|span| span.span_id.clone()).collect();
    for span in &mut spans {
        if span
            .parent_span_id
            .as_ref()
            .is_some_and(|parent| !listed.contains(parent))
        {
            span.parent_span_id = None;
        }
    }
    spans.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.span_id.cmp(&b.span_id))
    });
    entries.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.span_id.cmp(&b.span_id))
    });
    if entries.is_empty() {
        return Err(QueryError::NotFound);
    }
    Ok(TraceDetail {
        trace_id: trace.as_str().to_owned(),
        entries,
        spans,
    })
}

#[cfg(test)]
mod tests;
