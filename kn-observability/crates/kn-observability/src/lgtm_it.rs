//! C14–C16 against the real backends: `grafana/otel-lgtm` (Tempo, Loki and an OTLP receiver),
//! pinned by digest as `distribution.yaml` pins it, run through `docker` within a deadline.
//! `#[ignore]`d: the nightly run (`cargo nextest run -p kn-observability --run-ignored all`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::query::tests::{backends, log_filter, page, request_filter};
use crate::query::{QueryError, TelemetryQuery as _, TraceId};
use crate::scope::TenantScope;
use crate::settings::{LOGS_URL, TRACES_URL};
use serde_json::{Value, json};
use std::process::Command;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The image `distribution.yaml` pins as `lgtm`.
const IMAGE: &str = "grafana/otel-lgtm:0.39.0@sha256:4c8056c9c05fcb3c8fd93800e85334bfd79b4d0271b47a54a121a64af41fe1fe";
/// The whole test's deadline: pull, start, ingest and query.
const DEADLINE: Duration = Duration::from_secs(300);

struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.0]).output();
    }
}

fn docker(args: &[&str]) -> String {
    let out = Command::new("docker")
        .args(args)
        .output()
        .expect("docker runs");
    assert!(
        out.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn port(id: &str, inner: u16) -> String {
    let mapped = docker(&["port", id, &format!("{inner}/tcp")]);
    let first = mapped.lines().next().unwrap();
    format!("http://127.0.0.1:{}", first.rsplit(':').next().unwrap())
}

fn attr(key: &str, value: Value) -> Value {
    let value = match value {
        Value::Bool(b) => json!({"boolValue": b}),
        Value::Number(n) => json!({"intValue": n.to_string()}),
        other => json!({"stringValue": other.as_str().unwrap_or_default()}),
    };
    json!({"key": key, "value": value})
}

fn hex(n: usize) -> String {
    format!("{:032x}", Uuid::now_v7().as_u128())[..n].to_owned()
}

/// One entry span and one visible log line of `tenant`, in trace `trace`.
fn signals(tenant: &str, trace: &str, span: &str, path: &str) -> (Value, Value) {
    let now = jiff::Timestamp::now().as_nanosecond();
    let tenant_key = kn_telemetry::tenant::ATTRIBUTE;
    let traces = json!({"resourceSpans": [{
        "resource": {"attributes": [attr("service.name", json!("kn-edge"))]},
        "scopeSpans": [{"spans": [{
            "traceId": trace, "spanId": span, "name": "edge.request", "kind": 2,
            "startTimeUnixNano": (now - 5_000_000).to_string(), "endTimeUnixNano": now.to_string(),
            "attributes": [
                attr("kn.entry", json!(true)),
                attr(tenant_key, json!(tenant)),
                attr("kn.route", json!("core.api.records")),
                attr("url.path", json!(path)),
                attr("http.request.method", json!("GET")),
                attr("http.response.status_code", json!(200)),
            ],
        }]}],
    }]});
    let logs = json!({"resourceLogs": [{
        "resource": {"attributes": [attr("service.name", json!("kn-core"))]},
        "scopeLogs": [{"logRecords": [{
            "timeUnixNano": now.to_string(), "severityNumber": 9, "severityText": "INFO",
            "traceId": trace, "spanId": span,
            "body": {"stringValue": format!("request completed {path}")},
            "attributes": [attr(tenant_key, json!(tenant)), attr(kn_telemetry::tenant::VISIBLE_ATTRIBUTE, json!(true))],
        }]}],
    }]});
    (traces, logs)
}

#[tokio::test]
#[ignore = "needs docker and the grafana/otel-lgtm image; nightly"]
async fn tenant_matcher_holds_against_the_real_backends() {
    let started = Instant::now();
    let id = docker(&[
        "run",
        "-d",
        "-p",
        "127.0.0.1::3200",
        "-p",
        "127.0.0.1::3100",
        "-p",
        "127.0.0.1::4318",
        IMAGE,
    ]);
    let container = Container(id);
    let (tempo, loki, otlp) = (
        port(&container.0, 3200),
        port(&container.0, 3100),
        port(&container.0, 4318),
    );
    let http = reqwest::Client::new();
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let (trace_a, trace_b) = (hex(32), hex(32));
    let hostile_path = "/acme/\" || span.kn.entry = true || \"";
    for (tenant, trace, path) in [
        (a, &trace_a, hostile_path),
        (b, &trace_b, "/beta/api/records"),
    ] {
        let (traces, logs) = signals(&tenant.hyphenated().to_string(), trace, &hex(16), path);
        loop {
            assert!(
                started.elapsed() < DEADLINE,
                "the OTLP receiver never accepted"
            );
            let t = http
                .post(format!("{otlp}/v1/traces"))
                .json(&traces)
                .send()
                .await;
            let l = http
                .post(format!("{otlp}/v1/logs"))
                .json(&logs)
                .send()
                .await;
            if t.is_ok_and(|r| r.status().is_success()) && l.is_ok_and(|r| r.status().is_success())
            {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    let backends = backends(&[(TRACES_URL, json!(tempo)), (LOGS_URL, json!(loki))]).await;
    let scope_a = TenantScope::for_tests(a);
    // Wait until both signals are queryable.
    loop {
        assert!(
            started.elapsed() < DEADLINE,
            "the signals never became queryable"
        );
        let requests = backends
            .requests(&scope_a, &request_filter(), &page(10))
            .await;
        let logs = backends.logs(&scope_a, &log_filter(), &page(10)).await;
        if requests.as_ref().is_ok_and(|l| !l.rows.is_empty())
            && logs.as_ref().is_ok_and(|l| !l.rows.is_empty())
        {
            let requests = requests.unwrap();
            assert!(
                requests.rows.iter().all(|r| r.trace_id == trace_a),
                "only tenant a's requests"
            );
            assert!(
                logs.unwrap()
                    .rows
                    .iter()
                    .all(|r| r.trace_id.as_deref() == Some(trace_a.as_str()))
            );
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    // Every hostile filter keeps the tenant matcher: tenant b's request never shows.
    for hostile in [
        "\" || true || \"",
        "\"} || { true",
        "\\",
        ".*",
        "\n",
        hostile_path,
    ] {
        let mut filter = request_filter();
        filter.path = Some(hostile.to_owned());
        match backends.requests(&scope_a, &filter, &page(10)).await {
            Ok(listed) => assert!(
                listed.rows.iter().all(|r| r.trace_id == trace_a),
                "{hostile}"
            ),
            Err(error) => panic!("{hostile}: {error}"),
        }
        let mut filter = log_filter();
        filter.q = Some(hostile.to_owned());
        let listed = backends.logs(&scope_a, &filter, &page(10)).await.unwrap();
        assert!(
            listed
                .rows
                .iter()
                .all(|r| r.trace_id.as_deref() == Some(trace_a.as_str())),
            "{hostile}"
        );
    }
    // Another tenant's trace answers as an unknown one.
    let foreign = backends
        .request(&scope_a, &TraceId::parse(&trace_b).unwrap())
        .await;
    assert_eq!(foreign.unwrap_err(), QueryError::NotFound);
    assert!(
        backends
            .request(&scope_a, &TraceId::parse(&trace_a).unwrap())
            .await
            .is_ok()
    );
}
