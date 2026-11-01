//! The JSON:API error envelope of core-authz's routes.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_metadata::WriteError;
use core_settings::api::Refusal;
use core_tenancy::ProvisionError;
use serde_json::{Map, Value, json};

/// The JSON:API media type.
pub const JSON_API: &str = "application/vnd.api+json";

/// One or more JSON:API errors with one status.
#[derive(Clone, Debug)]
pub struct ApiError {
    status: StatusCode,
    errors: Vec<Value>,
}

fn title(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or("Error")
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
        }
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
                errors: fields
                    .iter()
                    .map(|f| {
                        let mut meta = f.meta.clone();
                        if let Some(code) = &f.code {
                            meta.insert("constraint".into(), Value::String(code.clone()));
                        }
                        json!({
                            "status": "400",
                            "code": "VALIDATION_FAILED",
                            "title": "Bad Request",
                            "detail": f.message,
                            "source": { "pointer": f.pointer() },
                            "meta": Value::Object(meta),
                        })
                    })
                    .collect(),
            },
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
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_API));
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
