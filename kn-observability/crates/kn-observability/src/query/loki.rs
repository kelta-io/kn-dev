//! The Loki adapter (kn-dev spec p5/17 C7, C14–C17). **Security path** (rule 10).
//!
//! One `query_range` (`direction=backward`); Loki merges a record's structured metadata into its
//! stream's labels. A record is kept only when its tenant label (`tenant::LOKI_ATTRIBUTE`) is the scope's tenant and its
//! `kn_visible` is `true` (C7, C15); the rest are dropped and counted.
use super::render::{self, Op, Operand, Stage};
use super::{
    Backend, Cursor, Http, Level, Listed, LogFilter, LogRow, Page, QueryError, Target, dropped,
};
use crate::scope::TenantScope;
use serde_json::{Map, Value};
use sha2::Digest as _;

/// The most records one call fetches.
const MAX_FETCH: usize = 5_000;

/// The LogQL stages of `filter`, after the scope's.
pub fn stages(filter: &LogFilter) -> Vec<Stage> {
    let mut out = Vec::new();
    if let Some(level) = filter.level {
        out.push(Stage::Label {
            label: "severity_number",
            op: Op::Ge,
            value: Operand::Int(i64::from(level.severity_number())),
            parameter: "filter[level]",
        });
    }
    if let Some(service) = &filter.service {
        out.push(Stage::Label {
            label: "service_name",
            op: Op::Eq,
            value: Operand::Text(service.clone()),
            parameter: "filter[service]",
        });
    }
    if let Some(trace) = &filter.trace_id {
        out.push(Stage::Label {
            label: "trace_id",
            op: Op::Eq,
            value: Operand::Text(trace.as_str().to_owned()),
            parameter: "filter[traceId]",
        });
    }
    if let Some(q) = &filter.q {
        out.push(Stage::Contains {
            text: q.clone(),
            parameter: "filter[q]",
        });
    }
    out
}

fn label<'a>(labels: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    labels.get(name).and_then(Value::as_str)
}

fn level(labels: &Map<String, Value>) -> Option<Level> {
    label(labels, "severity_number")
        .and_then(|number| number.parse::<u64>().ok())
        .and_then(Level::of_severity)
        .or_else(|| {
            label(labels, "severity_text")
                .or_else(|| label(labels, "detected_level"))
                .map(str::to_ascii_lowercase)
                .and_then(|text| match text.as_str() {
                    "warning" => Some(Level::Warn),
                    other => Level::parse(other),
                })
        })
}

/// A record's stable id: its timestamp and a hash of its labels and line.
fn record_id(ns: i128, labels: &Map<String, Value>, line: &str) -> String {
    let mut hash = sha2::Sha256::new();
    for (name, value) in labels {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(value.as_str().unwrap_or_default().as_bytes());
        hash.update([0]);
    }
    hash.update(line.as_bytes());
    let digest: String = hash
        .finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{ns}-{digest}")
}

fn hex(value: Option<&str>, digits: usize) -> Option<String> {
    value
        .filter(|id| id.len() == digits && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
}

/// `GET /logs` (C13): the scope's visible records, newest first.
///
/// # Errors
/// [`QueryError`].
pub async fn logs(
    http: &Http,
    target: &Target,
    scope: &TenantScope,
    filter: &LogFilter,
    page: &Page,
    selector: &str,
    exposed: &[String],
) -> Result<Listed<LogRow>, QueryError> {
    let query = render::logql(scope, selector, &stages(filter))?;
    let limit = (page.size + 1).min(MAX_FETCH);
    let to = filter.range.to.as_nanosecond();
    let end = page
        .cursor
        .as_ref()
        .map_or(to, |cursor| cursor.t.saturating_add(1).min(to));
    let body = http
        .get(
            target,
            target.url("/loki/api/v1/query_range"),
            &[
                ("query", query),
                ("limit", limit.to_string()),
                ("start", filter.range.from.as_nanosecond().to_string()),
                ("end", end.to_string()),
                ("direction", "backward".to_owned()),
            ],
        )
        .await?;
    let answer: Value =
        serde_json::from_slice(&body).map_err(|_| QueryError::Failed(Backend::Logs))?;
    let tenant = scope.tenant_text();
    let visible = render::loki_visible();
    let mut fetched = 0;
    let mut foreign = 0;
    let mut rows = Vec::new();
    for stream in answer
        .pointer("/data/result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let labels = stream
            .get("stream")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let of_scope = label(&labels, kn_telemetry::tenant::LOKI_ATTRIBUTE)
            == Some(tenant.as_str())
            && label(&labels, &visible) == Some("true");
        for value in stream
            .get("values")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            fetched += 1;
            if !of_scope {
                foreign += 1;
                continue;
            }
            let (Some(ns), Some(line)) = (
                value
                    .get(0)
                    .and_then(Value::as_str)
                    .and_then(|ns| ns.parse::<i128>().ok()),
                value.get(1).and_then(Value::as_str),
            ) else {
                continue;
            };
            let id = record_id(ns, &labels, line);
            let range = filter.range.from.as_nanosecond()..to;
            if !range.contains(&ns) || !page.admits(ns, &id) {
                continue;
            }
            let attributes: Map<String, Value> = exposed
                .iter()
                .filter_map(|key| {
                    label(&labels, &render::loki_name(key))
                        .map(|value| (key.clone(), Value::String(value.to_owned())))
                })
                .collect();
            rows.push(LogRow {
                id,
                timestamp: ns,
                level: level(&labels),
                service: label(&labels, "service_name").map(str::to_owned),
                message: line.to_owned(),
                target: label(&labels, "target")
                    .or_else(|| label(&labels, "scope_name"))
                    .map(str::to_owned),
                trace_id: hex(label(&labels, "trace_id"), 32),
                span_id: hex(label(&labels, "span_id"), 16),
                attributes,
            });
        }
    }
    dropped::count(Backend::Logs, foreign);
    rows.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));
    let more = rows.len() > page.size || fetched >= limit;
    rows.truncate(page.size);
    let next = more.then(|| rows.last()).flatten().map(|last| Cursor {
        t: last.timestamp,
        id: last.id.clone(),
    });
    Ok(Listed { rows, next })
}

#[cfg(test)]
mod tests;
