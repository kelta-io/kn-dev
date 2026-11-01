//! The JSON:API error envelope of core-authz's routes.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_metadata::{FieldError, WriteError};
use core_settings::api::Refusal;
use core_tenancy::ProvisionError;
use serde_json::{Map, Value, json};

/// The JSON:API media type.
pub const JSON_API: &str = "application/vnd.api+json";

/// The title of a field error (spec p1/03 R10).
pub const VALIDATION_TITLE: &str = "Validation Error";

/// One or more JSON:API errors with one status.
#[derive(Clone, Debug)]
pub struct ApiError {
    status: StatusCode,
    errors: Vec<Value>,
    /// `Retry-After`, in seconds (a `503` that may be retried).
    retry_after_secs: Option<u32>,
}

fn title(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or("Error")
}

/// One field error (spec p1/03 R10): code = the constraint (`VALIDATION_FAILED` without one),
/// title `Validation Error`, `source.pointer`, and the error's `meta` when it has one.
fn field_error(error: &FieldError) -> Value {
    let mut object = json!({
        "status": "400",
        "code": error.code(),
        "title": VALIDATION_TITLE,
        "detail": error.message,
        "source": { "pointer": error.pointer() },
    });
    if !error.meta.is_empty()
        && let Value::Object(map) = &mut object
    {
        map.insert("meta".into(), Value::Object(error.meta.clone()));
    }
    object
}

impl ApiError {
    /// One error.
    pub fn new(status: StatusCode, code: &str, detail: impl Into<String>) -> Self {
        Self {
            status,
            errors: vec![json!({
                "status": status.as_str(),
                "code": code,
                "title": title(status),
                "detail": detail.into(),
            })],
            retry_after_secs: None,
        }
    }

    /// The same error with `meta` on its first object (left out when empty).
    #[must_use]
    pub fn with_meta(mut self, meta: Map<String, Value>) -> Self {
        if !meta.is_empty()
            && let Some(Value::Object(first)) = self.errors.first_mut()
        {
            first.insert("meta".into(), Value::Object(meta));
        }
        self
    }

    /// One error with a `source.pointer`.
    pub fn at(status: StatusCode, code: &str, detail: impl Into<String>, pointer: &str) -> Self {
        let mut error = Self::new(status, code, detail);
        if let Some(Value::Object(first)) = error.errors.first_mut() {
            first.insert("source".into(), json!({ "pointer": pointer }));
        }
        error
    }

    /// `401 UNAUTHORIZED`.
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Authentication required")
    }

    /// `403 FORBIDDEN` with `detail`.
    pub fn forbidden(detail: &str) -> Self {
        Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", detail)
    }

    /// `404 NOT_FOUND`.
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", detail)
    }

    /// `404 TENANT_NOT_FOUND` (today's gateway text).
    pub fn tenant_not_found(slug: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "TENANT_NOT_FOUND",
            format!("Tenant not found: {slug}"),
        )
    }

    /// `400 INVALID_PAYLOAD`.
    pub fn invalid(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail)
    }

    /// `500 INTERNAL_ERROR`; the cause is logged, never sent.
    pub fn internal(cause: &dyn std::fmt::Display) -> Self {
        tracing::error!(%cause, "core-authz request failed");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error")
    }

    /// The HTTP status.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The first error's code.
    pub fn code(&self) -> &str {
        self.errors
            .first()
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    /// The error objects.
    pub fn errors(&self) -> &[Value] {
        &self.errors
    }

    /// `Retry-After`, in seconds, when the answer may be retried.
    pub fn retry_after_secs(&self) -> Option<u32> {
        self.retry_after_secs
    }
}

impl From<Refusal> for ApiError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Unauthorized => Self::unauthorized(),
            Refusal::TenantNotFound(slug) => Self::tenant_not_found(&slug),
            Refusal::Unavailable(cause) => Self::internal(&cause),
        }
    }
}

impl From<WriteError> for ApiError {
    fn from(error: WriteError) -> Self {
        let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match error {
            WriteError::Validation(fields) => Self {
                status,
                errors: fields.iter().map(field_error).collect(),
                retry_after_secs: None,
            },
            WriteError::Unavailable {
                code,
                detail,
                retry_after_secs,
            } => Self {
                retry_after_secs: Some(retry_after_secs),
                ..Self::new(StatusCode::SERVICE_UNAVAILABLE, code, detail)
            },
            WriteError::ConfirmationRequired { detail, meta } => {
                Self::new(status, "CONFIRMATION_REQUIRED", detail).with_meta(meta)
            }
            WriteError::Conflict { code, detail, meta } => Self::new(status, code, detail).with_meta(meta),
            e if status.is_server_error() => Self::internal(&e),
            e => Self::new(status, e.code(), e.to_string()),
        }
    }
}

impl From<ProvisionError> for ApiError {
    fn from(error: ProvisionError) -> Self {
        match error {
            ProvisionError::Write(e) => e.into(),
            ProvisionError::PackageNotCurrent => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                core_tenancy::provision::PACKAGE_NOT_CURRENT,
                error.to_string(),
            ),
            e => Self::internal(&e),
        }
    }
}

impl From<kn_db::DbError> for ApiError {
    fn from(error: kn_db::DbError) -> Self {
        Self::internal(&error)
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        Self::internal(&error)
    }
}

impl From<core_tenancy::registry::TenantReadError> for ApiError {
    fn from(error: core_tenancy::registry::TenantReadError) -> Self {
        Self::internal(&error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({ "errors": self.errors });
        let mut response = (self.status, body.to_string()).into_response();
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_API));
        if let Some(seconds) = self.retry_after_secs {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

/// A `200`/`201` JSON:API document.
pub fn document(status: StatusCode, body: Value) -> Response {
    let mut response = (status, body.to_string()).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_API));
    response
}

/// A plain JSON answer (the internal API and `/api/me`, which are not JSON:API).
pub fn json(status: StatusCode, body: Value) -> Response {
    (status, axum::Json(body)).into_response()
}

/// `meta` of a document.
pub fn meta(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Spec p1/03 R10: one object per field error, code = the constraint, title `Validation
    /// Error`, the pointer, and `meta` only when the error has one.
    #[test]
    fn field_errors_carry_their_constraint() {
        let mut meta = Map::new();
        meta.insert("fields".into(), json!(["a"]));
        let error = ApiError::from(WriteError::Validation(vec![
            FieldError::new("fields/3/name", "COLUMN_NAME_CONFLICT", "clash").with_meta(meta.clone()),
            FieldError {
                field: Some("name".into()),
                code: None,
                message: "Collection name is required".into(),
                meta: Map::new(),
            },
        ]));
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            error.errors(),
            [
                json!({"status": "400", "code": "COLUMN_NAME_CONFLICT", "title": "Validation Error",
                       "detail": "clash", "source": {"pointer": "/data/attributes/fields/3/name"},
                       "meta": {"fields": ["a"]}}),
                json!({"status": "400", "code": "VALIDATION_FAILED", "title": "Validation Error",
                       "detail": "Collection name is required",
                       "source": {"pointer": "/data/attributes/name"}}),
            ]
        );
    }

    /// Spec p1/07: `SCHEMA_BUSY` is a `503` with `Retry-After`; a conflict keeps its `meta`.
    #[test]
    fn busy_and_conflict() {
        let busy = ApiError::from(WriteError::Unavailable {
            code: "SCHEMA_BUSY",
            detail: "busy".into(),
            retry_after_secs: 1,
        });
        assert_eq!(
            (busy.status(), busy.code()),
            (StatusCode::SERVICE_UNAVAILABLE, "SCHEMA_BUSY")
        );
        let response = busy.into_response();
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");

        let mut meta = Map::new();
        meta.insert("fields".into(), json!(["f"]));
        let conflict = ApiError::from(WriteError::Conflict {
            code: "COLLECTION_REFERENCED",
            detail: "referenced".into(),
            meta,
        });
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(conflict.errors()[0]["meta"], json!({"fields": ["f"]}));
        assert!(conflict.into_response().headers().get(header::RETRY_AFTER).is_none());
    }
}
