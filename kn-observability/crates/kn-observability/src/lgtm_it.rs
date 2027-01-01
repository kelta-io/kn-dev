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

/// A started container of [`IMAGE`] with `ports` published, and `files` (a path here, its path
/// there) copied in before it starts. A CI job runs in a pod beside its node's Docker daemon: the
/// daemon cannot see the job's files, so nothing is mounted, and the job reaches a port on the
/// bridge's gateway address, not on its own loopback. A daemon that cannot bind the gateway
/// (Docker Desktop, whose networks live in a VM: it starts the container and publishes nothing)
/// publishes on loopback.
fn start(ports: &[u16], files: &[(&str, &str)]) -> Container {
    let gateway = docker(&[
        "network",
        "inspect",
        "bridge",
        "-f",
        "{{(index .IPAM.Config 0).Gateway}}",
    ]);
    let mut refused = String::new();
    for host in [gateway.as_str(), "127.0.0.1"] {
        let published: Vec<String> = ports.iter().map(|port| format!("{host}::{port}")).collect();
        let mut args = vec!["create"];
        for publish in &published {
            args.extend(["-p", publish]);
        }
        args.push(IMAGE);
        let container = Container(docker(&args));
        for (from, to) in files {
            docker(&["cp", from, &format!("{}:{to}", container.0)]);
        }
        let started = Command::new("docker")
            .args(["start", &container.0])
            .output()
            .expect("docker runs");
        if !started.status.success() {
            refused = String::from_utf8_lossy(&started.stderr).into_owned();
            continue;
        }
        if ports
            .iter()
            .all(|port| mapped(&container.0, *port).is_some())
        {
            return container;
        }
        refused = format!("no port is published on {host}");
    }
    panic!("the container did not start: {refused}");
}

fn port(id: &str, inner: u16) -> String {
    format!(
        "http://{}",
        mapped(id, inner).expect("the port is published")
    )
}

/// The host address and port `inner` is published at.
fn mapped(id: &str, inner: u16) -> Option<String> {
    let out = Command::new("docker")
        .args(["port", id, &format!("{inner}/tcp")])
        .output()
        .expect("docker runs");
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines()
        .next()
        .filter(|_| out.status.success())
        .map(str::to_owned)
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
    let container = start(&[3200, 3100, 4318], &[]);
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
    // `filter[service]` reads the label Loki makes of the resource's `service.name`.
    for (service, found) in [("kn-core", true), ("kn-edge", false)] {
        let mut filter = log_filter();
        filter.service = Some(service.to_owned());
        let rows = backends
            .logs(&scope_a, &filter, &page(10))
            .await
            .unwrap()
            .rows;
        assert_eq!(!rows.is_empty(), found, "{service}");
        assert!(rows.iter().all(|r| r.service.as_deref() == Some(service)));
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

/// One entry span of `tenant` whose `kn.route` is `route`, or absent.
fn routed_span(tenant: &str, span: &str, route: Option<&str>) -> Value {
    let now = jiff::Timestamp::now().as_nanosecond();
    let mut attributes = vec![
        attr("kn.entry", json!(true)),
        attr(kn_telemetry::tenant::ATTRIBUTE, json!(tenant)),
        attr("url.path", json!("/acme/x")),
        attr("http.request.method", json!("GET")),
        attr("http.response.status_code", json!(404)),
    ];
    if let Some(route) = route {
        attributes.push(attr("kn.route", json!(route)));
    }
    json!({"resourceSpans": [{
        "resource": {"attributes": [attr("service.name", json!("kn-edge"))]},
        "scopeSpans": [{"spans": [{
            "traceId": hex(32), "spanId": span, "name": "edge.request", "kind": 2,
            "startTimeUnixNano": (now - 5_000_000).to_string(), "endTimeUnixNano": now.to_string(),
            "attributes": attributes,
        }]}],
    }]})
}

/// Kn-dev Phase 5 gate diagnostic 1, P10: the request search itself leaves the module's own
/// calls out (`kn.route = nil || kn.route !~ …`), and keeps an entry span with no route, as the
/// real Tempo reads the query; `filter[route]` naming an own route lists it.
#[tokio::test]
#[ignore = "needs docker and the grafana/otel-lgtm image; nightly"]
async fn own_calls_are_left_out_by_the_search() {
    let started = Instant::now();
    let container = start(&[3200, 4318], &[]);
    let (tempo, otlp) = (port(&container.0, 3200), port(&container.0, 4318));
    let http = reqwest::Client::new();
    let tenant = Uuid::now_v7();
    // Two ids from one UUIDv7: two `hex(16)` calls in one millisecond share their prefix.
    let id = hex(32);
    let (bare, own) = (format!("{}1", &id[..15]), format!("{}2", &id[..15]));
    for (span, route) in [
        (&bare, None),
        (&own, Some("module.kn-observability.requests")),
    ] {
        let body = routed_span(&tenant.hyphenated().to_string(), span, route);
        loop {
            assert!(
                started.elapsed() < DEADLINE,
                "the OTLP receiver never accepted"
            );
            let sent = http
                .post(format!("{otlp}/v1/traces"))
                .json(&body)
                .send()
                .await;
            if sent.is_ok_and(|r| r.status().is_success()) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    let backends = backends(&[(TRACES_URL, json!(tempo))]).await;
    let scope = TenantScope::for_tests(tenant);
    let mut own_filter = request_filter();
    own_filter.route = Some("module.kn-observability.requests".to_owned());
    loop {
        assert!(
            started.elapsed() < DEADLINE,
            "the spans never became queryable"
        );
        let listed = backends
            .requests(&scope, &request_filter(), &page(10))
            .await
            .unwrap_or_else(|error| panic!("Tempo refused the search: {error}"));
        let named = backends
            .requests(&scope, &own_filter, &page(10))
            .await
            .unwrap();
        if listed.rows.iter().any(|r| r.span_id == bare)
            && named.rows.iter().any(|r| r.span_id == own)
        {
            assert!(
                listed.rows.iter().all(|r| r.span_id != own),
                "own call left out"
            );
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// `compose/lgtm/tempo.yaml`: the span metrics generator config the test stacks mount.
fn tempo_config() -> String {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../compose/lgtm/tempo.yaml");
    path.canonicalize().unwrap().display().to_string()
}

/// One entry span of `tenant` on `route` answered `status`, and one non-entry span.
fn entry_spans(tenant: &str, method: &str, status: i64) -> Value {
    let now = jiff::Timestamp::now().as_nanosecond();
    let span = |entry: bool| {
        let mut attributes = vec![
            attr(kn_telemetry::tenant::ATTRIBUTE, json!(tenant)),
            attr("kn.route", json!("core.api")),
            attr("http.request.method", json!(method)),
            attr("http.response.status_code", json!(status)),
        ];
        if entry {
            attributes.push(attr("kn.entry", json!(true)));
        }
        json!({
            "traceId": hex(32), "spanId": hex(16), "name": "edge.request", "kind": 2,
            "startTimeUnixNano": (now - 20_000_000).to_string(), "endTimeUnixNano": now.to_string(),
            "attributes": attributes,
        })
    };
    json!({"resourceSpans": [{
        "resource": {"attributes": [attr("service.name", json!("kn-edge"))]},
        "scopeSpans": [{"spans": [span(true), span(false)]}],
    }]})
}

/// Spec p5/18 C2–C5 against the real generator and Prometheus: two tenants' entry spans become
/// span metrics, each tenant reads only its own, and no hostile filter reaches the other's.
#[tokio::test]
#[ignore = "needs docker and the grafana/otel-lgtm image; nightly"]
async fn metrics_are_per_tenant_against_the_real_backends() {
    use crate::query::{EndpointFilter, MetricFilter, Range};
    use crate::settings::{CALLS_METRIC, METRICS_URL};
    let started = Instant::now();
    let container = start(
        &[9090, 4318],
        &[(&tempo_config(), "/otel-lgtm/tempo-config.yaml")],
    );
    let (prometheus, otlp) = (port(&container.0, 9090), port(&container.0, 4318));
    let http = reqwest::Client::new();
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let backends = backends(&[(METRICS_URL, json!(prometheus))]).await;
    let (scope_a, scope_b) = (TenantScope::for_tests(a), TenantScope::for_tests(b));
    let filter = || MetricFilter {
        range: Range {
            from: jiff::Timestamp::now()
                .checked_sub(jiff::SignedDuration::from_hours(1))
                .unwrap(),
            to: jiff::Timestamp::now()
                .checked_add(jiff::SignedDuration::from_mins(1))
                .unwrap(),
        },
        route: None,
        method: None,
    };
    // Send both tenants' requests until tenant a's are counted: a GETs answered 200, b POSTs
    // answered 401, so a row of the wrong method or status is the other tenant's.
    loop {
        assert!(
            started.elapsed() < DEADLINE,
            "the span metrics never became queryable"
        );
        for (tenant, method, status) in [(a, "GET", 200), (b, "POST", 401)] {
            let _ = http
                .post(format!("{otlp}/v1/traces"))
                .json(&entry_spans(
                    &tenant.hyphenated().to_string(),
                    method,
                    status,
                ))
                .send()
                .await;
        }
        let summary = backends.metric_summary(&scope_a, &filter()).await;
        let other = backends.metric_summary(&scope_b, &filter()).await;
        if summary.as_ref().is_ok_and(|s| s.counts.requests > 0)
            && other.as_ref().is_ok_and(|s| s.counts.requests > 0)
        {
            let summary = summary.unwrap();
            assert_eq!(
                summary.counts.client_errors, 0,
                "tenant b's 401s are not a's"
            );
            assert!(summary.latency.p50.is_some());
            assert_eq!(
                other.unwrap().counts.auth_failures,
                other_requests(&backends, &scope_b, &filter()).await
            );
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let endpoints = backends
        .metric_endpoints(&scope_a, &EndpointFilter { base: filter() })
        .await
        .unwrap();
    assert!(!endpoints.rows.is_empty());
    assert!(
        endpoints
            .rows
            .iter()
            .all(|row| row.method == "GET" && row.counts.errors() == 0)
    );
    // Every hostile route or method is one literal: it matches nothing, never b's series.
    let negate_tenant = format!("core.api\",{}!=\"", kn_telemetry::tenant::LOKI_ATTRIBUTE);
    for hostile in [
        "core.api\"} or vector(1) #",
        negate_tenant.as_str(),
        "core.api\\",
        ".*",
        "\n",
    ] {
        for (route, method) in [(Some(hostile), None), (None, Some(hostile))] {
            let mut base = filter();
            base.route = route.map(str::to_owned);
            base.method = method.map(str::to_owned);
            let summary = backends.metric_summary(&scope_a, &base).await.unwrap();
            assert_eq!(summary.counts.requests, 0, "{hostile:?}");
            let rows = backends
                .metric_endpoints(&scope_a, &EndpointFilter { base })
                .await
                .unwrap()
                .rows;
            assert!(rows.is_empty(), "{hostile:?}");
        }
    }
    // C22, against the real store: a metric name the generator does not write is reported.
    let renamed = crate::query::tests::backends(&[
        (METRICS_URL, json!(prometheus)),
        (CALLS_METRIC, json!("kn_no_such_calls_total")),
    ])
    .await;
    assert_eq!(
        renamed
            .metric_summary(&scope_a, &filter())
            .await
            .unwrap_err(),
        QueryError::MetricMissing
    );
}

async fn other_requests(
    backends: &crate::query::Backends,
    scope: &TenantScope,
    filter: &crate::query::MetricFilter,
) -> u64 {
    backends
        .metric_summary(scope, filter)
        .await
        .unwrap()
        .counts
        .requests
}
