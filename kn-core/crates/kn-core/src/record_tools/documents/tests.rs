#![allow(clippy::unwrap_used)]

use super::*;

/// C29: the parameters and their defaults; a malformed record id is `Document.NotFound`.
#[test]
fn parameters_are_read_and_checked() {
    let bare = Uuid::now_v7();
    let id = kn_wire_id::encode(kn_wire_id::Prefix::parse("inv").unwrap(), bare);
    let read = parameters(&json!({"template": "invoice", "record": id.to_string()})).unwrap();
    assert_eq!(
        (read.template.as_str(), read.record, read.collection),
        ("invoice", id.to_string(), None)
    );
    let read = parameters(&json!({"template": "invoice", "record": id.to_string(), "collection": "invoices"})).unwrap();
    assert_eq!(read.collection.as_deref(), Some("invoices"));
    assert_eq!(
        parameters(&json!({"record": id.to_string()})).err().unwrap().name,
        errors::PARAMETERS_INVALID
    );
    for refused in ["x", &bare.to_string()] {
        let error = parameters(&json!({"template": "t", "record": refused})).err().unwrap();
        assert_eq!(error.name, NOT_FOUND, "{refused}");
    }
}

/// C29: the documents answers by their tool names; a busy render carries its retry time.
#[test]
fn answers_map_to_their_tool_names() {
    let unprocessable = |code: &str| ApiError::new(axum::http::StatusCode::UNPROCESSABLE_ENTITY, code, "x");
    for (code, name) in [
        (codes::TEMPLATE_UNAVAILABLE, TEMPLATE_UNAVAILABLE),
        (codes::FIELD_HIDDEN, FIELD_HIDDEN),
        (codes::RECORD_HIDDEN, RECORD_HIDDEN),
        (codes::TEMPLATE_STALE, TEMPLATE_STALE),
        (codes::DATA_TOO_LARGE, DATA_TOO_LARGE),
        (codes::TOO_LARGE, TOO_LARGE),
        (codes::RENDER_FAILED, RENDER_FAILED),
        (codes::RENDER_LIMIT, RENDER_LIMIT),
        (codes::STORAGE_FULL, STORAGE_FULL),
    ] {
        assert_eq!(refusal(&unprocessable(code)).name, name, "{code}");
    }
    let busy = refusal(&ApiError::new(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        codes::RENDER_BUSY,
        "x",
    ));
    assert_eq!(busy.name, BUSY);
    assert!(busy.retry_after.is_some());
    let limited = refusal(
        &ApiError::new(axum::http::StatusCode::TOO_MANY_REQUESTS, codes::RATE_LIMITED, "x").with_retry_after(7),
    );
    assert_eq!(
        (limited.name.as_str(), limited.retry_after),
        (RATE_LIMITED, Some(Duration::from_secs(7)))
    );
    assert_eq!(refusal(&crate::documents::not_found()).name, NOT_FOUND);
    assert_eq!(refusal(&ApiError::forbidden("generate", "documents")).name, FORBIDDEN);
    assert_eq!(refusal(&ApiError::unauthorized()).name, super::super::ACTOR_UNAVAILABLE);
}

/// C29: every name the tool raises is in its `flow-tools` row's `errors`, and the row's default
/// retry is `Document.Busy`'s.
#[test]
fn the_row_names_every_error() {
    let file: Value =
        serde_json::from_str(include_str!("../../../../../metadata/system/records/flow-tools.json")).unwrap();
    let row = file["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == KEY)
        .unwrap();
    let errors: BTreeSet<&str> = row["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap())
        .collect();
    for name in NAMES.iter().filter(|n| **n != errors::TIMEOUT) {
        assert!(errors.contains(name), "{name}");
    }
    assert_eq!(
        row["retry"],
        json!([{"errorEquals": [BUSY], "maxRetries": 10, "intervalSeconds": 5, "backoffRate": 1.5}])
    );
    assert_eq!(
        (row["timeoutSeconds"].as_u64(), row["maxTimeoutSeconds"].as_u64()),
        (Some(30), Some(30))
    );
}
