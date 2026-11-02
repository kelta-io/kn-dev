//! The error envelope (spec p1/08 → Error envelope contract, R31, R32, C26). Every `detail`
//! comes from [`WORDING`], one table keyed by code with today's text: the seed of the Phase 2
//! `error-messages` catalog.

use std::collections::BTreeSet;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_metadata::{FieldError, WriteError};
use core_query::{EngineError, QueryError};
use kn_service::RequestId;
use serde_json::{Map, Value, json};

use crate::jsonapi::{JSON, JSON_API};

/// The title of a field error (spec p1/03 R10).
pub const VALIDATION_TITLE: &str = "Validation Error";

/// The wording of every code this API answers, by key (`<CODE>` or `<CODE>.<case>`), with
/// `{name}` placeholders (C26).
pub const WORDING: &[(&str, &str)] = &[
    (
        "INVALID_PAYLOAD.not_json",
        "Request body is missing or could not be parsed as JSON",
    ),
    ("INVALID_PAYLOAD.not_object", "Request body must be a JSON object"),
    (
        "INVALID_PAYLOAD.revert",
        "Request body must be a metadata-reverts document with a version number from 1",
    ),
    ("UNAUTHORIZED", "Authentication required"),
    ("FORBIDDEN", "Insufficient permissions for {action} on {collection}"),
    ("READ_ONLY_COLLECTION", "Collection '{collection}' is read-only"),
    ("NOT_FOUND.collection", "Collection '{collection}' not found"),
    (
        "NOT_FOUND.record",
        "Record '{id}' not found in collection '{collection}'",
    ),
    (
        "NOT_FOUND.version",
        "Version '{version}' of record '{id}' not found in collection '{collection}'",
    ),
    ("NOT_FOUND.route", "No handler for {method} {path}"),
    ("TENANT_NOT_FOUND", "Tenant not found: {slug}"),
    (
        "METHOD_NOT_ALLOWED",
        "Method {method} is not supported for this endpoint",
    ),
    ("STALE_WRITE", core_query::engine::STALE_WRITE),
    (
        "UNIQUE_VIOLATION",
        "Unique constraint violation: field '{field}' in collection '{collection}' already has value '{value}'",
    ),
    (
        "REFERENCED_RECORD",
        "Record '{id}' in collection '{collection}' is still referenced by other records and cannot be deleted",
    ),
    (
        "CASCADE_TOO_LARGE",
        "Deleting record '{id}' would delete more than {limit} records",
    ),
    ("PAYLOAD_TOO_LARGE", "The request body is larger than {limit} bytes"),
    (
        "UNSUPPORTED_MEDIA_TYPE.unsupported",
        "Content-Type '{type}' is not supported",
    ),
    ("UNSUPPORTED_MEDIA_TYPE.missing", "Content-Type is required"),
    ("INTERNAL_ERROR", "An unexpected error occurred"),
    ("QUERY_TIMEOUT", "The request took longer than the allowed time"),
    ("DATABASE_BUSY", "The database is busy; retry shortly"),
];

/// The codes of [`WORDING`]'s keys.
pub const CODES: &[&str] = &[
    "INVALID_PAYLOAD",
    "INVALID_QUERY",
    "UNAUTHORIZED",
    "FORBIDDEN",
    "READ_ONLY_COLLECTION",
    "NOT_FOUND",
    "TENANT_NOT_FOUND",
    "METHOD_NOT_ALLOWED",
    "STALE_WRITE",
    "UNIQUE_VIOLATION",
    "REFERENCED_RECORD",
    "CASCADE_TOO_LARGE",
    "PAYLOAD_TOO_LARGE",
    "UNSUPPORTED_MEDIA_TYPE",
    "INTERNAL_ERROR",
    "QUERY_TIMEOUT",
    "DATABASE_BUSY",
];

/// The text of `key` with its placeholders filled.
pub fn wording(key: &str, args: &[(&str, &str)]) -> String {
    let template = WORDING
        .iter()
        .find(|(k, _)| *k == key)
        .map_or("An unexpected error occurred", |(_, t)| *t);
    args.iter().fold(template.to_owned(), |text, (name, value)| {
        text.replace(&format!("{{{name}}}"), value)
    })
}

/// One or more errors with one status, before the request's `meta` is added.
#[derive(Clone, Debug)]
pub struct ApiError {
    status: StatusCode,
    errors: Vec<Value>,
    retry_after: bool,
}

fn title(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or("Error")
}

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
    /// One error with `detail` as given.
    pub fn new(status: StatusCode, code: &str, detail: impl Into<String>) -> Self {
        Self {
            status,
            errors: vec![json!({
                "status": status.as_str(),
                "code": code,
                "title": title(status),
                "detail": detail.into(),
            })],
            retry_after: false,
        }
    }

    /// One error whose detail is `key`'s wording.
    pub fn worded(status: StatusCode, key: &str, args: &[(&str, &str)]) -> Self {
        let code = key.split('.').next().unwrap_or(key);
        Self::new(status, code, wording(key, args))
    }

    /// The first error with `source`.
    #[must_use]
    pub fn with_source(mut self, source: Value) -> Self {
        if let Some(Value::Object(first)) = self.errors.first_mut() {
            first.insert("source".into(), source);
        }
        self
    }

    /// The first error with `meta` keys of its own.
    #[must_use]
    pub fn with_meta(mut self, meta: Map<String, Value>) -> Self {
        if !meta.is_empty()
            && let Some(Value::Object(first)) = self.errors.first_mut()
        {
            first.insert("meta".into(), Value::Object(meta));
        }
        self
    }

    /// The same errors with `source.pointer` `/data/relationships/<f>` in place of
    /// `/data/attributes/<f>` for each `f` the body sent as a relationship (spec p1/07 C22: the
    /// pointer names the member the client wrote).
    #[must_use]
    pub fn at_relationships(mut self, relationships: &BTreeSet<String>) -> Self {
        if relationships.is_empty() {
            return self;
        }
        for error in &mut self.errors {
            let Some(Value::String(pointer)) = error.pointer_mut("/source/pointer") else {
                continue;
            };
            let Some(rest) = pointer.strip_prefix("/data/attributes/") else {
                continue;
            };
            let name = rest.split('/').next().unwrap_or(rest);
            if relationships.contains(name) {
                *pointer = format!("/data/relationships/{rest}");
            }
        }
        self
    }

    /// `401 UNAUTHORIZED`.
    pub fn unauthorized() -> Self {
        Self::worded(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", &[])
    }

    /// `403 FORBIDDEN` with the permission hook's text.
    pub fn forbidden(action: &str, collection: &str) -> Self {
        Self::worded(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            &[("action", action), ("collection", collection)],
        )
    }

    /// `404 TENANT_NOT_FOUND`.
    pub fn tenant_not_found(slug: &str) -> Self {
        Self::worded(StatusCode::NOT_FOUND, "TENANT_NOT_FOUND", &[("slug", slug)])
    }

    /// `404 NOT_FOUND` of a path no route serves (R3).
    pub fn no_route(method: &str, path: &str) -> Self {
        Self::worded(
            StatusCode::NOT_FOUND,
            "NOT_FOUND.route",
            &[("method", method), ("path", path)],
        )
    }

    /// `405 METHOD_NOT_ALLOWED` (R3).
    pub fn method_not_allowed(method: &str) -> Self {
        Self::worded(
            StatusCode::METHOD_NOT_ALLOWED,
            "METHOD_NOT_ALLOWED",
            &[("method", method)],
        )
    }

    /// `413 PAYLOAD_TOO_LARGE`: the body passed core's limit, `edge.request.max-body-bytes`
    /// (spec p1/10 X13), the edge's wording.
    pub fn payload_too_large(limit: u64) -> Self {
        Self::worded(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            &[("limit", &limit.to_string())],
        )
    }

    /// `500 INTERNAL_ERROR`; the cause is logged, never sent (R34).
    pub fn internal(cause: &dyn std::fmt::Display) -> Self {
        tracing::error!(%cause, "record request failed");
        Self::worded(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", &[])
    }

    /// `503 QUERY_TIMEOUT`, with `Retry-After` like every `503` (finding 16).
    pub fn timeout() -> Self {
        Self {
            retry_after: true,
            ..Self::worded(StatusCode::SERVICE_UNAVAILABLE, "QUERY_TIMEOUT", &[])
        }
    }

    /// `503 DATABASE_BUSY`, with `Retry-After`.
    pub fn busy(cause: &str) -> Self {
        tracing::warn!(cause, "database busy");
        Self {
            retry_after: true,
            ..Self::worded(StatusCode::SERVICE_UNAVAILABLE, "DATABASE_BUSY", &[])
        }
    }

    /// The status.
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
}

impl From<QueryError> for ApiError {
    fn from(error: QueryError) -> Self {
        let mut source = Map::new();
        if let Some(pointer) = error.pointer {
            source.insert("pointer".into(), Value::String(pointer));
        }
        source.insert("parameter".into(), Value::String(error.parameter));
        Self::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", error.detail).with_source(Value::Object(source))
    }
}

impl From<WriteError> for ApiError {
    fn from(error: WriteError) -> Self {
        let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match error {
            WriteError::Validation(fields) => Self {
                status,
                errors: fields.iter().map(field_error).collect(),
                retry_after: false,
            },
            WriteError::Unavailable { code, detail, .. } => Self {
                retry_after: true,
                ..Self::new(StatusCode::SERVICE_UNAVAILABLE, code, detail)
            },
            WriteError::ReadOnly(collection) => Self::worded(
                StatusCode::FORBIDDEN,
                "READ_ONLY_COLLECTION",
                &[("collection", &collection)],
            ),
            WriteError::ConfirmationRequired { detail, meta } => {
                Self::new(status, "CONFIRMATION_REQUIRED", detail).with_meta(meta)
            }
            WriteError::Conflict { code, detail, meta } => Self::new(status, code, detail).with_meta(meta),
            e if e.is_busy() => Self::busy(&e.to_string()),
            e if status.is_server_error() => Self::internal(&e),
            e => Self::new(status, e.code(), e.to_string()),
        }
    }
}

impl From<EngineError> for ApiError {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::Query(e) => e.into(),
            EngineError::CollectionNotFound(name) => {
                Self::worded(StatusCode::NOT_FOUND, "NOT_FOUND.collection", &[("collection", &name)])
            }
            EngineError::RecordNotFound { collection, id } => Self::worded(
                StatusCode::NOT_FOUND,
                "NOT_FOUND.record",
                &[("id", &id), ("collection", &collection)],
            ),
            EngineError::VersionNotFound {
                collection,
                id,
                version,
            } => Self::worded(
                StatusCode::NOT_FOUND,
                "NOT_FOUND.version",
                &[("version", &version), ("id", &id), ("collection", &collection)],
            ),
            EngineError::StaleWrite => Self::worded(StatusCode::CONFLICT, "STALE_WRITE", &[]),
            // Spec p2/05: one error per field of the key, in key order; `meta.fields` and the
            // other fields' names only for a key of more than one field.
            EngineError::UniqueViolation { collection, key } => {
                let fields: Vec<&str> = key.iter().map(|(f, _)| f.as_str()).collect();
                let errors = key
                    .iter()
                    .flat_map(|(field, value)| {
                        let others: Vec<String> = fields
                            .iter()
                            .filter(|f| **f != field)
                            .map(|f| format!("'{f}'"))
                            .collect();
                        let mut meta = Map::new();
                        let mut error = Self::worded(
                            StatusCode::CONFLICT,
                            "UNIQUE_VIOLATION",
                            &[("field", field), ("collection", &collection), ("value", value)],
                        );
                        if !others.is_empty() {
                            meta.insert("fields".into(), json!(fields));
                            if let Some(Value::Object(first)) = error.errors.first_mut()
                                && let Some(Value::String(detail)) = first.get_mut("detail")
                            {
                                detail.push_str(&format!(" in combination with {}", others.join(", ")));
                            }
                        }
                        error
                            .with_source(json!({ "pointer": format!("/data/attributes/{field}") }))
                            .with_meta(meta)
                            .errors
                    })
                    .collect();
                Self {
                    status: StatusCode::CONFLICT,
                    errors,
                    retry_after: false,
                }
            }
            EngineError::ReferencedRecord { collection, id } => Self::worded(
                StatusCode::CONFLICT,
                "REFERENCED_RECORD",
                &[("id", &id), ("collection", &collection)],
            ),
            EngineError::CascadeTooLarge { id, limit, counts } => {
                let mut meta = Map::new();
                meta.insert("counts".into(), Value::Object(counts));
                Self::worded(
                    StatusCode::CONFLICT,
                    "CASCADE_TOO_LARGE",
                    &[("id", &id), ("limit", &limit.to_string())],
                )
                .with_meta(meta)
            }
            EngineError::StaleDefinition(name) => Self::busy(&format!("the definition of {name} changed twice")),
            EngineError::Busy(cause) => Self::busy(&cause),
            EngineError::Timeout => Self::timeout(),
            EngineError::Write(e) => e.into(),
            EngineError::Internal(cause) => Self::internal(&cause),
        }
    }
}

/// What every answer of one request carries: its id (C4), its path as core received it
/// without the tenant prefix, and the media type `Accept` asks for (R35, C31).
#[derive(Clone, Debug)]
pub struct Context {
    /// The request id.
    pub request_id: RequestId,
    /// `/api/…`, without the tenant prefix or query string.
    pub path: String,
    /// Whether `Accept` names `application/vnd.api+json`.
    pub json_api: bool,
    /// `api.retry-after-seconds`.
    pub retry_after_secs: u64,
}

impl Context {
    /// The media type of every answer.
    pub fn media_type(&self) -> &'static str {
        if self.json_api { JSON_API } else { JSON }
    }

    /// The error answer: `meta.requestId` on every error, `meta.path` on one without `source`
    /// (R31), `Retry-After` on a retryable `503`.
    pub fn error(&self, error: ApiError) -> Response {
        let errors: Vec<Value> = error
            .errors
            .into_iter()
            .map(|mut e| {
                if let Value::Object(map) = &mut e {
                    let has_source = map.contains_key("source");
                    let meta = map.entry("meta").or_insert_with(|| Value::Object(Map::new()));
                    if let Value::Object(meta) = meta {
                        meta.insert("requestId".into(), Value::String(self.request_id.as_str().to_owned()));
                        if !has_source {
                            meta.insert("path".into(), Value::String(self.path.clone()));
                        }
                    }
                }
                e
            })
            .collect();
        let body = json!({ "errors": errors });
        let mut response = (error.status, body.to_string()).into_response();
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(self.media_type()));
        if error.retry_after {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(self.retry_after_secs));
        }
        response
    }

    /// A document answer.
    pub fn document(&self, status: StatusCode, body: &Value) -> Response {
        let mut response = (status, body.to_string()).into_response();
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(self.media_type()));
        response
    }
}

#[cfg(test)]
mod tests;
