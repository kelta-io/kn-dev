//! C18: the backend credential.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::query::tests::{log_filter, page, request_filter};
use crate::query::{Backends, TelemetryQuery as _};
use crate::scope::TenantScope;
use crate::settings::{CREDENTIAL, LOGS_URL, TRACES_URL};
use crate::test_support::{Recorded, Stub, settings};
use axum::response::IntoResponse;
use http::StatusCode;
use serde_json::json;
use std::sync::Arc;

const SECRET: &str = "Bearer c2VjcmV0LXRva2VuLXZhbHVlLTAxMjM0NTY3ODk";
const TOKEN: &str = "internal-token-0123456789abcdefghij";

fn answer(request: &Recorded) -> axum::response::Response {
    let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
    let authorized = request
        .headers
        .get(http::header::AUTHORIZATION)
        .is_some_and(|v| v == format!("Bearer {TOKEN}").as_str());
    if !authorized {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if body == json!({"module": "kn-observability", "credential": "tempo-auth"}) {
        (
            StatusCode::OK,
            axum::Json(json!({
                "credential": "tempo-auth", "credentialType": "kn-observability-backend",
                "properties": {}, "secret": {"authorization": SECRET},
            })),
        )
            .into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn core() -> Stub {
    Stub::start(answer).await
}

fn reader(core: &Stub) -> CredentialReader {
    CredentialReader::new(
        &Url::parse(&core.url).unwrap(),
        Secret::new(TOKEN.to_owned()),
    )
    .unwrap()
}

#[test]
fn the_answer_parse_is_lenient_about_nesting_and_strict_about_the_value() {
    for body in [
        json!({"secret": {"authorization": SECRET}}),
        json!({"data": {"secret": {"authorization": SECRET}}}),
        json!({"data": {"attributes": {"secret": {"authorization": SECRET}}}}),
    ] {
        let parsed = parse_answer(body.to_string().as_bytes()).unwrap();
        assert_eq!(parsed.expose(), SECRET);
    }
    for bad in [
        "Token abc",
        "Bearer ",
        "Bearer a b",
        "Bearer a\r\nX-Evil: 1",
    ] {
        assert!(
            parse_answer(
                json!({"secret": {"authorization": bad}})
                    .to_string()
                    .as_bytes()
            )
            .is_none()
        );
    }
}

#[tokio::test]
async fn unset_sends_no_authorization() {
    let core = core().await;
    let reader = reader(&core);
    assert!(reader.authorization(None).await.unwrap().is_none());
    assert!(core.received().is_empty(), "no read without a credential");
    let traces = Stub::json(StatusCode::OK, json!({"traces": []})).await;
    let backends = Backends::new(
        settings(&[(TRACES_URL, json!(traces.url))]).await,
        Arc::new(reader),
    )
    .unwrap();
    let scope = TenantScope::for_tests(uuid::Uuid::now_v7());
    backends
        .requests(&scope, &request_filter(), &page(5))
        .await
        .unwrap();
    assert!(
        traces.received()[0]
            .headers
            .get(http::header::AUTHORIZATION)
            .is_none()
    );
}

/// The value is sent to both configured backends, never to a redirect's target, and never
/// reaches a log line or a `Debug` output.
#[tokio::test]
async fn sent_only_to_the_configured_origins() {
    let core = core().await;
    let elsewhere = Stub::json(StatusCode::OK, json!({"traces": []})).await;
    let location = format!("{}/api/search", elsewhere.url);
    let traces = Stub::start(move |_| {
        (
            StatusCode::TEMPORARY_REDIRECT,
            [(http::header::LOCATION, location.clone())],
        )
            .into_response()
    })
    .await;
    let logs = Stub::json(
        StatusCode::OK,
        json!({"status": "success", "data": {"result": []}}),
    )
    .await;
    let backends = Backends::new(
        settings(&[
            (TRACES_URL, json!(traces.url)),
            (LOGS_URL, json!(logs.url)),
            (CREDENTIAL, json!("tempo-auth")),
        ])
        .await,
        Arc::new(reader(&core)),
    )
    .unwrap();
    let scope = TenantScope::for_tests(uuid::Uuid::now_v7());
    assert!(
        backends
            .requests(&scope, &request_filter(), &page(5))
            .await
            .is_err()
    );
    backends
        .logs(&scope, &log_filter(), &page(5))
        .await
        .unwrap();
    for stub in [&traces, &logs] {
        assert_eq!(
            stub.received()[0]
                .headers
                .get(http::header::AUTHORIZATION)
                .unwrap(),
            SECRET
        );
    }
    assert!(elsewhere.received().is_empty());
    assert_eq!(core.received().len(), 1, "read once, then cached");
}

#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn value_is_never_logged() {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let core = core().await;
    // The backend refuses (logged at `error` with its status) and then fails.
    let traces = Stub::json(StatusCode::FORBIDDEN, json!({"echo": SECRET})).await;
    let backends = Backends::new(
        settings(&[
            (TRACES_URL, json!(traces.url)),
            (CREDENTIAL, json!("tempo-auth")),
        ])
        .await,
        Arc::new(reader(&core)),
    )
    .unwrap();
    let scope = TenantScope::for_tests(uuid::Uuid::now_v7());
    assert!(
        backends
            .requests(&scope, &request_filter(), &page(5))
            .await
            .is_err()
    );
    let value = reader(&core)
        .authorization(Some("tempo-auth"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(format!("{value:?}"), "<redacted>");
    let missing = reader(&core)
        .authorization(Some("other"))
        .await
        .unwrap_err();
    assert!(!missing.to_string().contains(SECRET));
    let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("403"), "the status is logged: {logged}");
    assert!(!logged.contains("c2VjcmV0"), "{logged}");
    assert!(!logged.contains(TOKEN), "{logged}");
}

#[tokio::test]
async fn cache_drops_on_config_changed_and_after_60_seconds() {
    let core = core().await;
    let reader = Arc::new(reader(&core));
    for _ in 0..3 {
        reader.authorization(Some("tempo-auth")).await.unwrap();
    }
    assert_eq!(core.received().len(), 1);
    reader.invalidate();
    reader.authorization(Some("tempo-auth")).await.unwrap();
    assert_eq!(core.received().len(), 2, "a vault ConfigChanged drops it");
    reader.age_cache(Duration::from_secs(59));
    reader.authorization(Some("tempo-auth")).await.unwrap();
    assert_eq!(core.received().len(), 2);
    reader.age_cache(Duration::from_secs(2));
    reader.authorization(Some("tempo-auth")).await.unwrap();
    assert_eq!(core.received().len(), 3, "kept at most 60 s");

    // A settings delivery drops it too (the wiring's handler).
    let settings = settings(&[]).await;
    crate::wiring::on_settings(&kn_nats::testing::reloaded_delivery(), &settings, &reader)
        .await
        .unwrap();
    reader.authorization(Some("tempo-auth")).await.unwrap();
    assert_eq!(core.received().len(), 4);
}

#[tokio::test]
async fn read_has_a_deadline_and_a_cap() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let slow = CredentialReader::new(&Url::parse(&silent).unwrap(), Secret::new(TOKEN.to_owned()))
        .unwrap()
        .with_deadline(Duration::from_millis(300));
    let started = std::time::Instant::now();
    assert_eq!(
        slow.authorization(Some("tempo-auth")).await.unwrap_err(),
        CredentialError::Unavailable
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(DEADLINE, Duration::from_secs(5));

    let big = Stub::start(|_| {
        let pad = "x".repeat(MAX_ANSWER_BYTES + 1);
        (
            StatusCode::OK,
            axum::Json(json!({"secret": {"authorization": SECRET}, "pad": pad})),
        )
            .into_response()
    })
    .await;
    assert_eq!(
        reader(&big)
            .authorization(Some("tempo-auth"))
            .await
            .unwrap_err(),
        CredentialError::TooLarge
    );
}
