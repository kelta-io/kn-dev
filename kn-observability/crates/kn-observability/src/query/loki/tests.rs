//! C7, C15: the Loki adapter keeps only the tenant's visible records.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::query::tests::{backends, log_filter, page};
use crate::query::{Level, TelemetryQuery as _};
use crate::settings::{LOGS_EXPOSED, LOGS_URL};
use crate::test_support::Stub;
use http::StatusCode;
use jiff::Timestamp;
use serde_json::json;
use uuid::Uuid;

fn stream(tenant: Option<&str>, visible: Option<&str>, entries: &[(i128, &str)]) -> Value {
    let mut labels = serde_json::Map::new();
    labels.insert("service_name".into(), json!("kn-core"));
    labels.insert("severity_number".into(), json!("13"));
    labels.insert("trace_id".into(), json!("4BF92F3577B34DA6A3CE929D0E0E4736"));
    labels.insert("span_id".into(), json!("00f067aa0ba902b7"));
    labels.insert("http_route".into(), json!("/{slug}/api/{collection}"));
    labels.insert("db_statement".into(), json!("SELECT secret"));
    if let Some(tenant) = tenant {
        labels.insert(kn_telemetry::tenant::LOKI_ATTRIBUTE.into(), json!(tenant));
    }
    if let Some(visible) = visible {
        labels.insert(render::loki_visible(), json!(visible));
    }
    json!({
        "stream": labels,
        "values": entries.iter().map(|(ns, line)| json!([ns.to_string(), line])).collect::<Vec<_>>(),
    })
}

#[tokio::test]
async fn records_without_the_tenant_or_not_visible_are_dropped() {
    let tenant = Uuid::now_v7().hyphenated().to_string();
    let other = Uuid::now_v7().hyphenated().to_string();
    let t = Timestamp::now().as_nanosecond() - 60_000_000_000;
    let answer = json!({"status": "success", "data": {"resultType": "streams", "result": [
        stream(Some(&tenant), Some("true"), &[(t, "request completed"), (t - 2, "older")]),
        stream(Some(&other), Some("true"), &[(t - 1, "another tenant")]),
        stream(None, Some("true"), &[(t - 1, "platform line")]),
        stream(Some(&tenant), Some("false"), &[(t - 1, "invisible")]),
        stream(Some(&tenant), None, &[(t - 1, "no marker")]),
    ]}});
    let stub = Stub::json(StatusCode::OK, answer).await;
    let backends = backends(&[
        (LOGS_URL, json!(stub.url)),
        (LOGS_EXPOSED, json!(["http.route"])),
    ])
    .await;
    let scope = TenantScope::for_tests(Uuid::parse_str(&tenant).unwrap());
    let before = dropped::total(Backend::Logs);
    let listed = backends
        .logs(&scope, &log_filter(), &page(10))
        .await
        .unwrap();
    assert!(dropped::total(Backend::Logs) >= before + 4);
    let messages: Vec<&str> = listed.rows.iter().map(|r| r.message.as_str()).collect();
    assert_eq!(messages, ["request completed", "older"]);
    let row = &listed.rows[0];
    assert_eq!(row.level, Some(Level::Warn));
    assert_eq!(row.service.as_deref(), Some("kn-core"));
    assert_eq!(
        row.trace_id.as_deref(),
        Some("4bf92f3577b34da6a3ce929d0e0e4736")
    );
    assert_eq!(row.attributes.keys().collect::<Vec<_>>(), ["http.route"]);
    assert!(row.id.starts_with(&t.to_string()));

    let received = &stub.received()[0];
    assert_eq!(received.path, "/loki/api/v1/query_range");
    assert_eq!(received.param("direction"), Some("backward"));
    let query = received.param("query").unwrap();
    assert!(
        query.starts_with(&format!(
            "{{service_name=~\".+\"}} | {} = \"{tenant}\" | {} = \"true\"",
            kn_telemetry::tenant::LOKI_ATTRIBUTE,
            render::loki_visible()
        )),
        "{query}"
    );
}

#[test]
fn filters_render_as_stages_after_the_scope() {
    let mut filter = log_filter();
    filter.level = Some(Level::Warn);
    filter.service = Some("kn-core".to_owned());
    filter.q = Some("timeout".to_owned());
    let scope = TenantScope::for_tests(Uuid::now_v7());
    let query = render::logql(&scope, "{a=\"b\"}", &stages(&filter)).unwrap();
    assert!(
        query.ends_with(" | severity_number >= 13 | service_name = \"kn-core\" |= \"timeout\""),
        "{query}"
    );
}
