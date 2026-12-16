#![allow(clippy::unwrap_used)]

use axum::http::StatusCode;
use core_metadata::{FieldError, WriteError};
use core_query::{EngineError, QueryError};
use kn_service::RequestId;
use serde_json::{Map, Value, json};

use super::*;

fn ctx() -> Context {
    Context {
        request_id: RequestId::parse("req-1").unwrap(),
        path: "/api/gadgets".into(),
        links: kn_jsonapi::LinkBuilder::new("acme"),
        retry_after_secs: 7,
    }
}

async fn render(error: ApiError) -> (StatusCode, Option<String>, Value) {
    let response = ctx().error(error);
    let status = response.status();
    let retry = response
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
    (status, retry, serde_json::from_slice(&bytes).unwrap())
}

fn every_case() -> Vec<(&'static str, ApiError)> {
    let mut counts = Map::new();
    counts.insert("children".into(), json!(10_001));
    vec![
        (
            "field error",
            WriteError::Validation(vec![FieldError::new("name", "nullable", "Field is required")]).into(),
        ),
        (
            "reference",
            WriteError::Validation(vec![FieldError::new(
                "owner",
                "reference",
                "Referenced record 'x' does not exist",
            )])
            .into(),
        ),
        (
            "not json",
            ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_json", &[]),
        ),
        (
            "not object",
            ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_object", &[]),
        ),
        (
            "invalid query",
            QueryError::new(
                "filter[nope][eq]",
                "Filter field does not exist in collection 'gadgets'",
            )
            .at("nope")
            .into(),
        ),
        ("unauthorized", ApiError::unauthorized()),
        ("forbidden", ApiError::forbidden("edit", "gadgets")),
        ("read only", WriteError::ReadOnly("gadgets".into()).into()),
        ("collection", EngineError::CollectionNotFound("nope".into()).into()),
        (
            "record",
            EngineError::RecordNotFound {
                collection: "gadgets".into(),
                id: "x".into(),
            }
            .into(),
        ),
        ("route", ApiError::no_route("GET", "/api/a/b/c")),
        ("tenant", ApiError::tenant_not_found("nope")),
        ("method", ApiError::method_not_allowed("POST")),
        ("stale", EngineError::StaleWrite.into()),
        (
            "unique",
            EngineError::UniqueViolation {
                collection: "gadgets".into(),
                key: vec![("code".into(), "A1".into())],
            }
            .into(),
        ),
        (
            "unique key",
            EngineError::UniqueViolation {
                collection: "gadgets".into(),
                key: vec![("qty".into(), "5".into()), ("region".into(), "eu".into())],
            }
            .into(),
        ),
        (
            "range overlap",
            EngineError::RangeOverlap {
                collection: "rates".into(),
                fields: vec!["plan".into(), "startsOn".into(), "endsOn".into()],
                from: "startsOn".into(),
                to: "endsOn".into(),
                to_sent: true,
            }
            .into(),
        ),
        (
            "range overlap open",
            EngineError::RangeOverlap {
                collection: "rates".into(),
                fields: vec!["plan".into(), "startsOn".into(), "endsOn".into()],
                from: "startsOn".into(),
                to: "endsOn".into(),
                to_sent: false,
            }
            .into(),
        ),
        (
            "range overlap restricted",
            EngineError::RangeOverlap {
                collection: "rates".into(),
                fields: Vec::new(),
                from: "startsOn".into(),
                to: "endsOn".into(),
                to_sent: true,
            }
            .into(),
        ),
        (
            "referenced",
            EngineError::ReferencedRecord {
                collection: "gadgets".into(),
                id: "x".into(),
            }
            .into(),
        ),
        (
            "cascade",
            EngineError::CascadeTooLarge {
                id: "x".into(),
                limit: 10_000,
                counts,
            }
            .into(),
        ),
        ("payload too large", ApiError::payload_too_large(10_485_760)),
        (
            "type conflict",
            ApiError::worded(
                StatusCode::CONFLICT,
                "TYPE_CONFLICT",
                &[("sent", "x"), ("expected", "gadgets")],
            ),
        ),
        ("internal", EngineError::Internal("secret cause".into()).into()),
        ("timeout", EngineError::Timeout.into()),
        ("busy", EngineError::Busy("deadlock".into()).into()),
        (
            "stale definition",
            EngineError::StaleDefinition("gadgets".into()).into(),
        ),
    ]
}

/// R31, R32; spec p2/40 R1, R5, R13: the envelope of every row of §1's table, a valid JSON:API
/// error document in `application/vnd.api+json`.
#[tokio::test]
async fn envelope_per_code() {
    let mut rendered = Map::new();
    for (name, error) in every_case() {
        let (status, retry, body) = render(error).await;
        rendered.insert(
            name.into(),
            json!({ "status": status.as_u16(), "retryAfter": retry, "body": body }),
        );
        assert!(kn_jsonapi::check::document(&body).is_empty(), "{name}: {body}");
        for e in body["errors"].as_array().unwrap() {
            assert!(!e["detail"].as_str().unwrap().is_empty(), "{name}");
            assert_eq!(e["meta"]["requestId"], "req-1", "{name}");
            assert_eq!(e.get("source").is_none(), e["meta"].get("path").is_some(), "{name}");
        }
    }
    let value = Value::Object(rendered);
    let wire = serde_json::to_string(&value).unwrap();
    assert!(!wire.contains("$serde_json::private::Number"));
    let wire_value: Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(wire_value, value, "wire JSON preserves exact numeric values");
    for entry in wire_value.as_object().unwrap().values() {
        assert!(entry["status"].is_number(), "HTTP status remains a wire number");
    }
    // Insta's intermediate serializer treats arbitrary-precision Number's private token as
    // an object. Compare actual canonical wire JSON against the unchanged snapshot instead.
    insta::assert_snapshot!(core_model::canonical::to_canonical_pretty(&wire_value));
}

/// C26: every code this API answers has its wording, and no wording is unused.
#[test]
fn every_code_has_wording() {
    for code in CODES {
        let worded = WORDING.iter().any(|(key, _)| key.split('.').next() == Some(code));
        assert!(worded || NEGOTIATION_CODES.contains(code), "{code} has no wording");
    }
    for (key, text) in WORDING {
        assert!(CODES.contains(&key.split('.').next().unwrap()), "{key}");
        assert!(!text.is_empty());
    }
}

/// R34: a `500` names no cause.
#[tokio::test]
async fn internal_error_hides_cause() {
    let (status, _, body) = render(EngineError::Internal("relation \"t_x\".\"gadget\" SQL".into()).into()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let text = body.to_string();
    assert!(!text.contains("SQL") && !text.contains("t_x"), "{text}");
    assert_eq!(body["errors"][0]["detail"], "An unexpected error occurred");
}

/// C23 (finding 16): every `503`, `DATABASE_BUSY` and `QUERY_TIMEOUT`, carries `Retry-After`
/// from `api.retry-after-seconds`; no other answer does.
#[tokio::test]
async fn retry_after_from_setting() {
    let (status, retry, _) = render(EngineError::Busy("deadlock".into()).into()).await;
    assert_eq!((status, retry.as_deref()), (StatusCode::SERVICE_UNAVAILABLE, Some("7")));
    let (_, retry, _) = render(EngineError::Timeout.into()).await;
    assert_eq!(retry.as_deref(), Some("7"));
    let (_, retry, _) = render(EngineError::StaleWrite.into()).await;
    assert_eq!(retry, None);
}

/// Spec p1/07 C22: a pointer at an attribute the body sent as a relationship names the
/// relationship; other pointers stay.
#[test]
fn relationship_pointers() {
    let errors = ApiError::from(WriteError::Validation(vec![
        FieldError::new("displayFieldId", "VALIDATION_FAILED", "x"),
        FieldError::new("name", "required", "y"),
    ]));
    let sent: BTreeSet<String> = ["displayFieldId".to_owned()].into();
    let moved = errors.at_relationships(&sent);
    assert_eq!(
        moved.errors()[0]["source"]["pointer"],
        "/data/relationships/displayFieldId"
    );
    assert_eq!(moved.errors()[1]["source"]["pointer"], "/data/attributes/name");
}
