//! The write body (spec p1/08 R20, R33): the content type, then the JSON, then the document.

use axum::http::{HeaderMap, StatusCode, header};
use core_metadata::store::Record;
use serde_json::Value;

use crate::error::ApiError;

/// Whether a content type is JSON: `application/json` or `application/*+json` (R33).
fn is_json(content_type: &str) -> bool {
    let essence = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    essence == "application/json" || (essence.starts_with("application/") && essence.ends_with("+json"))
}

/// Step 8: the content type of a write.
pub fn content_type(headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(value) = headers.get(header::CONTENT_TYPE) else {
        return Err(ApiError::worded(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "UNSUPPORTED_MEDIA_TYPE.missing",
            &[],
        ));
    };
    let text = String::from_utf8_lossy(value.as_bytes());
    if is_json(&text) {
        Ok(())
    } else {
        Err(ApiError::worded(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "UNSUPPORTED_MEDIA_TYPE.unsupported",
            &[("type", &text)],
        ))
    }
}

fn not_object() -> ApiError {
    ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_object", &[])
}

/// Step 9: the attributes a body writes (R20). A body with a top-level `data` object is a
/// JSON:API document: `data.attributes`, then `data.relationships.<f>.data` (`{id}` sets `f`,
/// `null` clears it, an entry without `data` is ignored), which wins over the same attribute.
/// Any other object is the attributes themselves.
pub fn attributes(bytes: &[u8]) -> Result<Record, ApiError> {
    let body: Value = serde_json::from_slice(bytes)
        .map_err(|_| ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_json", &[]))?;
    let Value::Object(mut body) = body else {
        return Err(not_object());
    };
    let Some(data) = body.remove("data") else {
        return Ok(body);
    };
    let Value::Object(mut data) = data else {
        return Err(not_object());
    };
    let mut attributes = match data.remove("attributes") {
        None | Some(Value::Null) => Record::new(),
        Some(Value::Object(map)) => map,
        Some(_) => return Err(not_object()),
    };
    if let Some(Value::Object(relationships)) = data.remove("relationships") {
        for (name, relationship) in relationships {
            let Value::Object(relationship) = relationship else {
                continue;
            };
            match relationship.get("data") {
                None => {}
                Some(Value::Null) => {
                    attributes.insert(name, Value::Null);
                }
                Some(Value::Object(target)) => {
                    if let Some(id) = target.get("id") {
                        attributes.insert(name, id.clone());
                    }
                }
                Some(_) => {}
            }
        }
    }
    Ok(attributes)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use axum::http::HeaderValue;
    use serde_json::json;

    use super::*;

    fn parse(value: &Value) -> Result<Record, ApiError> {
        attributes(value.to_string().as_bytes())
    }

    /// R20: the document and the flat forms; a relationship wins over the same attribute;
    /// `data: null` clears; an entry without `data` is ignored.
    #[test]
    fn forms_and_precedence() {
        let flat = parse(&json!({"name": "a", "size": 1})).unwrap();
        assert_eq!(Value::Object(flat), json!({"name": "a", "size": 1}));
        let document = parse(&json!({"data": {"type": "x", "id": "ignored",
        "attributes": {"name": "a", "owner": "from-attributes", "manager": "m"},
        "relationships": {
            "owner": {"data": {"type": "users", "id": "u1"}},
            "manager": {"data": null},
            "other": {"links": {}}
        }}}))
        .unwrap();
        assert_eq!(
            Value::Object(document),
            json!({"name": "a", "owner": "u1", "manager": null})
        );
    }

    /// R20 (finding 29): a body or a `data` that is no object is `400 INVALID_PAYLOAD`.
    #[test]
    fn non_object_body_is_400() {
        for body in [
            json!([]),
            json!("x"),
            json!(1),
            json!({"data": []}),
            json!({"data": "x"}),
        ] {
            let error = parse(&body).unwrap_err();
            assert_eq!(error.code(), "INVALID_PAYLOAD");
            assert_eq!(error.errors()[0]["detail"], "Request body must be a JSON object");
        }
        let error = attributes(b"{not json").unwrap_err();
        assert_eq!(
            error.errors()[0]["detail"],
            "Request body is missing or could not be parsed as JSON"
        );
        assert!(attributes(b"").is_err());
    }

    /// R20 (finding 29): a top-level `data` object makes a document; a field named `data` is
    /// reachable only through the document form.
    #[test]
    fn top_level_data_object_is_a_document() {
        let record = parse(&json!({"data": {"name": "a"}})).unwrap();
        assert!(record.is_empty());
        let record = parse(&json!({"data": {"attributes": {"data": {"k": 1}}}})).unwrap();
        assert_eq!(Value::Object(record), json!({"data": {"k": 1}}));
    }

    /// R33 (finding 29): JSON content types pass; others and a missing one are `415`.
    #[test]
    fn content_types() {
        let mut headers = HeaderMap::new();
        let error = content_type(&headers).unwrap_err();
        assert_eq!(error.errors()[0]["detail"], "Content-Type is required");
        for ok in [
            "application/json",
            "application/vnd.api+json",
            "application/merge-patch+json; charset=utf-8",
        ] {
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(ok));
            assert!(content_type(&headers).is_ok(), "{ok}");
        }
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        let error = content_type(&headers).unwrap_err();
        assert_eq!(error.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(
            error.errors()[0]["detail"],
            "Content-Type 'text/plain' is not supported"
        );
    }
}
