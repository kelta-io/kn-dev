//! The JSON:API error envelope of core-authz's routes, rendered by kn-jsonapi (spec p2/40 R1,
//! R5, R13).

use axum::body::Body;
use axum::extract::Request;
use axum::handler::Handler;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use core_metadata::{ConflictAt, FieldError, WriteError};
use core_settings::api::Refusal;
use core_tenancy::ProvisionError;
use kn_jsonapi::ErrorObject;
use kn_service::RequestId;
use serde_json::{Map, Value, json};

/// The JSON:API media type.
pub const JSON_API: &str = kn_jsonapi::MEDIA_TYPE;

/// The title of a field error (spec p1/03 R10).
pub const VALIDATION_TITLE: &str = "Validation Error";

/// The detail of a delegated request whose install does not hold (kn-dev spec p5/01 C11).
pub const DELEGATION_REFUSED: &str = "The module cannot act for the caller";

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

    /// The reason and expected prefix of a refused wire id (kn-dev spec p10/09 R21, R22).
    pub(crate) fn with_id_problem(self, problem: &core_model::IdProblem) -> Self {
        let mut meta = Map::new();
        meta.insert("reason".into(), Value::from(problem.reason()));
        if let Some(expected) = problem.expected() {
            meta.insert("expectedPrefix".into(), Value::from(expected.to_string()));
        }
        self.with_meta(meta)
    }

    /// Many errors under one status (kn-dev spec p8/17 R12: a refused plan's problems).
    pub(crate) fn many(status: StatusCode, errors: Vec<Value>) -> Self {
        Self {
            status,
            errors,
            retry_after_secs: None,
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

    /// `401` of a request with no credential: the edge's body (spec p2/25 C11).
    pub fn no_credential() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Missing Authorization header")
    }

    /// `403 FORBIDDEN` with `detail`.
    pub fn forbidden(detail: &str) -> Self {
        Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", detail)
    }

    /// `403 READ_ONLY_COLLECTION` (spec p1/08 R25; core-api's wording).
    pub fn read_only(collection: &str) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "READ_ONLY_COLLECTION",
            format!("Collection '{collection}' is read-only"),
        )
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

    /// This error with `Retry-After: secs`.
    pub fn with_retry_after(mut self, secs: u32) -> Self {
        self.retry_after_secs = Some(secs);
        self
    }

    /// `503 DATABASE_BUSY` with `Retry-After` (spec p1/08 C23): a pool-acquire timeout, a
    /// deadlock, a serialization failure or a lock timeout may pass on a retry. The cause is
    /// logged, never sent.
    pub fn busy(cause: &dyn std::fmt::Display) -> Self {
        tracing::warn!(%cause, "core-authz database busy");
        Self {
            retry_after_secs: Some(1),
            ..Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "DATABASE_BUSY",
                "The database is busy; retry shortly",
            )
        }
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
            Refusal::NoCredential => Self::no_credential(),
            Refusal::TenantNotFound(slug) => Self::tenant_not_found(&slug),
            Refusal::Unavailable(cause) => Self::internal(&cause),
            Refusal::Forbidden => Self::forbidden(DELEGATION_REFUSED),
            Refusal::OrgNodeNotEnforced => Self::new(
                StatusCode::FORBIDDEN,
                core_settings::api::ORG_NODE_NOT_ENFORCED,
                core_settings::api::ORG_NODE_NOT_ENFORCED_DETAIL,
            ),
        }
    }
}

impl From<WriteError> for ApiError {
    fn from(error: WriteError) -> Self {
        let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match error {
            WriteError::Validation(fields) | WriteError::View { errors: fields, .. } => Self {
                status,
                errors: fields.iter().map(field_error).collect(),
                retry_after_secs: None,
            },
            WriteError::Rule(fields) => Self {
                status,
                errors: fields
                    .iter()
                    .map(|error| {
                        let mut object = field_error(error);
                        object["status"] = json!("422");
                        object["title"] = json!("Unprocessable Content");
                        object
                    })
                    .collect(),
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
            WriteError::Limited {
                code,
                detail,
                retry_after_secs,
            } => Self {
                retry_after_secs: Some(retry_after_secs),
                ..Self::new(status, code, detail)
            },
            WriteError::ConfirmationRequired { detail, meta } => {
                Self::new(status, "CONFIRMATION_REQUIRED", detail).with_meta(meta)
            }
            WriteError::RollupOverflow(field) => {
                let meta = serde_json::Map::from_iter([("field".to_owned(), json!(field))]);
                Self::new(status, "ROLLUP_OVERFLOW", "The rollup value does not fit its field").with_meta(meta)
            }
            WriteError::Conflict { code, detail, meta } | WriteError::Capped { code, detail, meta } => {
                Self::new(status, code, detail).with_meta(meta)
            }
            WriteError::ConflictAt(conflict) | WriteError::RefusedAt(conflict) => {
                let ConflictAt {
                    code,
                    detail,
                    pointer,
                    meta,
                } = *conflict;
                Self::at(status, code, detail, &pointer).with_meta(meta)
            }
            WriteError::Denied { detail, meta } => Self::new(status, "FORBIDDEN", detail).with_meta(meta),
            // Kn-dev spec p8/16 R13–R15: at the derived field's pointer, when it may be named.
            WriteError::Derived(derived) => match derived.field.clone() {
                Some(field) => Self::at(
                    status,
                    derived.code,
                    derived.detail,
                    &format!("/data/attributes/{field}"),
                )
                .with_meta(derived.meta),
                None => Self::new(status, derived.code, derived.detail).with_meta(derived.meta),
            },
            e if e.is_busy() => Self::busy(&e),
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
        if core_metadata::error::busy(&error) {
            Self::busy(&error)
        } else {
            Self::internal(&error)
        }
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

impl From<ErrorObject> for ApiError {
    fn from(error: ErrorObject) -> Self {
        Self {
            status: error.status(),
            errors: vec![error.to_value(&kn_jsonapi::ErrorMeta::default())],
            retry_after_secs: None,
        }
    }
}

impl From<core_api::ApiError> for ApiError {
    fn from(error: core_api::ApiError) -> Self {
        Self {
            status: error.status(),
            errors: error.errors(),
            retry_after_secs: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = kn_jsonapi::render(self.status, &json!({ "errors": self.errors })).into_response();
        let headers = response.headers_mut();
        if let Some(seconds) = self.retry_after_secs {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response.extensions_mut().insert(Answered(self.errors));
        response
    }
}

/// The error objects of an answer, kept on the response for [`envelope`].
#[derive(Clone, Debug)]
struct Answered(Vec<Value>);

/// The request's `meta` on every error object (spec p1/08 C4, R31): `requestId` always, `path`
/// (the path without the tenant prefix) on an error without `source`. A code's own `meta` keys
/// stay.
fn with_request(errors: &mut [Value], request_id: &str, path: &str) {
    for error in errors {
        let Value::Object(object) = error else { continue };
        let has_source = object.contains_key("source");
        let meta = object.entry("meta").or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(meta) = meta {
            meta.insert("requestId".into(), Value::String(request_id.to_owned()));
            if !has_source {
                meta.insert("path".into(), Value::String(path.to_owned()));
            }
        }
    }
}

/// `path` without its first segment (the tenant's slug): `/<slug>/api/x` is `/api/x`.
fn tenant_relative(path: &str) -> &str {
    path.strip_prefix('/')
        .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or(path)
}

/// The middleware of every `/{slug}/api` route of this crate: re-renders an [`ApiError`] answer
/// with the request's `meta` ([`with_request`]). The request id is `kn-service`'s, set before
/// routing.
pub async fn envelope(request: Request, next: Next) -> Response {
    let request_id = request.extensions().get::<RequestId>().cloned();
    let path = tenant_relative(request.uri().path()).to_owned();
    let mut response = next.run(request).await;
    if response.status().is_client_error() || response.status().is_server_error() {
        response
            .headers_mut()
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
    }
    let (Some(Answered(mut errors)), Some(request_id)) = (response.extensions_mut().remove::<Answered>(), request_id)
    else {
        return response;
    };
    with_request(&mut errors, request_id.as_str(), &path);
    *response.body_mut() =
        Body::from(json!({ "jsonapi": { "version": kn_jsonapi::VERSION }, "errors": errors }).to_string());
    response.headers_mut().remove(header::CONTENT_LENGTH);
    response
}

/// `handler` behind [`envelope`].
pub fn enveloped<H, T, S>(handler: H) -> impl Handler<T, S>
where
    H: Handler<T, S>,
    T: 'static,
    S: Clone + Send + Sync + 'static,
{
    handler.layer(axum::middleware::from_fn(envelope))
}

/// A `200`/`201` JSON:API document (`jsonapi` added).
pub fn document(status: StatusCode, body: Value) -> Response {
    kn_jsonapi::render_owned(status, body).into_response()
}

/// A private, always-revalidated representation. Compute the validator only after authorization
/// and projection, so a permission or configuration change cannot reuse a stale response.
pub(crate) fn metadata_document(head: &core_settings::api::RequestHead, body: Value) -> Response {
    use sha2::{Digest, Sha256};
    let bytes = match serde_json::to_vec(&body) {
        Ok(bytes) => bytes,
        Err(error) => return ApiError::internal(&error).into_response(),
    };
    let tag = format!(
        "\"{}\"",
        Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let etag = match HeaderValue::from_str(&tag) {
        Ok(etag) => etag,
        Err(error) => return ApiError::internal(&error).into_response(),
    };
    let matches = head
        .headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|v| v == "*" || v.trim_start_matches("W/") == tag);
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        document(StatusCode::OK, body)
    };
    let headers = response.headers_mut();
    headers.insert(header::ETAG, etag);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    headers.append(header::VARY, HeaderValue::from_static("Authorization, Cookie"));
    response
}

/// A plain JSON answer (the internal API only, which is not JSON:API).
pub fn json(status: StatusCode, body: Value) -> Response {
    (status, axum::Json(body)).into_response()
}

/// A `201` document with `Location`: the created resource's `links.self` (spec p2/40 A11).
pub fn created(body: Value) -> Response {
    let location = body
        .pointer("/data/links/self")
        .and_then(Value::as_str)
        .and_then(|l| HeaderValue::from_str(l).ok());
    let mut response = document(StatusCode::CREATED, body);
    if let Some(location) = location {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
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
            code: "IN_USE",
            detail: "referenced".into(),
            meta,
        });
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(conflict.errors()[0]["meta"], json!({"fields": ["f"]}));
        assert!(conflict.into_response().headers().get(header::RETRY_AFTER).is_none());
    }

    /// Spec p1/08 C4, R31: every error gets `meta.requestId`; one without `source` also gets
    /// `meta.path`, the path without the tenant prefix; a code's own `meta` stays.
    #[test]
    fn request_meta_on_every_error() {
        let mut meta = Map::new();
        meta.insert("fields".into(), json!(["f"]));
        let mut errors = ApiError::forbidden("no").with_meta(meta).errors().to_vec();
        errors.extend(
            ApiError::at(StatusCode::BAD_REQUEST, "required", "x", "/data/attributes/x")
                .errors()
                .to_vec(),
        );
        with_request(&mut errors, "req-1", tenant_relative("/acme/api/collections/_define"));
        assert_eq!(
            errors[0]["meta"],
            json!({"fields": ["f"], "requestId": "req-1", "path": "/api/collections/_define"})
        );
        assert_eq!(errors[1]["meta"], json!({"requestId": "req-1"}));
        assert_eq!(tenant_relative("/acme"), "/acme");
    }
}
