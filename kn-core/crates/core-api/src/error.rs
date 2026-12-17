//! The error envelope (spec p1/08 → Error envelope contract, R31, R32, C26; spec p2/40 rule 7),
//! rendered by kn-jsonapi. Every `detail` comes from [`WORDING`], one table keyed by code: the
//! seed of the Phase 2 `error-messages` catalog.

use std::collections::BTreeSet;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_metadata::{ConflictAt, DerivedError, FieldError, WriteError};
use core_query::{EngineError, QueryError};
use kn_jsonapi::{ErrorMeta, ErrorObject, LinkBuilder, Source};
use kn_service::RequestId;
use serde_json::{Map, Value, json};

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
        "INVALID_PAYLOAD.not_document",
        "Request body must be a JSON:API document with a data object",
    ),
    ("INVALID_PAYLOAD.missing_id", "data.id is required"),
    ("INVALID_PAYLOAD.relationship", "'{field}' is a relationship"),
    (
        "INVALID_PAYLOAD.relationship_type",
        "'{field}' is the type of the relationship '{relationship}': send that relationship",
    ),
    (
        "INVALID_PAYLOAD.linkage",
        "Relationship data must be null or a resource identifier of type '{type}'",
    ),
    ("TYPE_CONFLICT", "Resource type '{sent}' does not match '{expected}'"),
    ("ID_CONFLICT", "Resource id '{sent}' does not match '{expected}'"),
    ("CLIENT_ID_UNSUPPORTED", "Client-generated ids are not supported"),
    (
        "INVALID_PAYLOAD.revert",
        "Request body must be a metadata-reverts document with a version number from 1",
    ),
    ("UNAUTHORIZED", "Authentication required"),
    ("UNAUTHORIZED.no_credential", "Missing Authorization header"),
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
        "UNIQUE_VIOLATION.restricted",
        "Unique constraint violation in collection '{collection}'",
    ),
    // Kn-dev spec p2/48 R9: names no other record's id or values.
    (
        "RANGE_OVERLAP",
        "The period given by '{from}' and '{to}' overlaps another record of collection '{collection}' with the same key",
    ),
    (
        "RANGE_OVERLAP.restricted",
        "The period overlaps another record of collection '{collection}' with the same key",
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
        "INCLUDE_TOO_LARGE",
        "include would return more than {limit} resources; request fewer records or follow the relationship's related link",
    ),
    (
        "AGGREGATE_TOO_LARGE",
        "groupBy would return more than {limit} groups; narrow the filter",
    ),
    ("INTERNAL_ERROR", "An unexpected error occurred"),
    ("QUERY_TIMEOUT", "The request took longer than the allowed time"),
    ("DATABASE_BUSY", "The database is busy; retry shortly"),
    (
        "TENANT_CONCURRENCY_LIMIT",
        "This tenant has too many requests in progress; retry shortly",
    ),
];

/// `ORG_NODE_READ_ONLY`, as the write pipeline's placement answers it (kn-dev spec p9/03 C16).
pub const ORG_NODE_READ_ONLY: &str = core_metadata::placement::ORG_NODE_READ_ONLY;
/// Its detail for a `root-write` collection's shared rows (kn-dev spec p9/05 R25).
pub const ORG_NODE_READ_ONLY_DETAIL: &str = "This collection is read-only at the org node your sign-in is bound to";

/// The codes kn-jsonapi's negotiation words itself (`406`, `415`, a refused parameter).
pub const NEGOTIATION_CODES: &[&str] = &["INVALID_QUERY", "UNSUPPORTED_MEDIA_TYPE", "NOT_ACCEPTABLE"];

/// The codes of [`WORDING`]'s keys.
pub const CODES: &[&str] = &[
    "TENANT_CONCURRENCY_LIMIT",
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
    "RANGE_OVERLAP",
    "REFERENCED_RECORD",
    "CASCADE_TOO_LARGE",
    "PAYLOAD_TOO_LARGE",
    "INCLUDE_TOO_LARGE",
    "AGGREGATE_TOO_LARGE",
    "UNSUPPORTED_MEDIA_TYPE",
    "NOT_ACCEPTABLE",
    "TYPE_CONFLICT",
    "ID_CONFLICT",
    "CLIENT_ID_UNSUPPORTED",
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
    errors: Vec<ErrorObject>,
    retry_after: bool,
    /// An exact `Retry-After` in seconds, over the setting's.
    retry_after_exact: Option<u32>,
}

fn field_error(error: &FieldError) -> ErrorObject {
    ErrorObject::new(StatusCode::BAD_REQUEST, error.code(), error.message.clone())
        .with_title(VALIDATION_TITLE)
        .with_source(Source::Pointer(error.pointer()))
        .with_meta_map(error.meta.clone())
}

/// The title of a rule's refusal.
const RULE_TITLE: &str = "Unprocessable Content";

/// One failed rule (spec p2/26 R2): `422`, at the rule's field or the record.
fn rule_error(error: &FieldError) -> ErrorObject {
    ErrorObject::new(StatusCode::UNPROCESSABLE_ENTITY, error.code(), error.message.clone())
        .with_title(RULE_TITLE)
        .with_source(Source::Pointer(error.pointer()))
        .with_meta_map(error.meta.clone())
}

impl ApiError {
    /// One error with `detail` as given.
    pub fn new(status: StatusCode, code: &str, detail: impl Into<String>) -> Self {
        Self::of(ErrorObject::new(status, code, detail))
    }

    /// One error object (kn-jsonapi's negotiation answers, another crate's error).
    pub fn of(error: ErrorObject) -> Self {
        Self {
            status: error.status(),
            errors: vec![error],
            retry_after: false,
            retry_after_exact: None,
        }
    }

    /// One error whose detail is `key`'s wording.
    pub fn worded(status: StatusCode, key: &str, args: &[(&str, &str)]) -> Self {
        let code = key.split('.').next().unwrap_or(key);
        Self::new(status, code, wording(key, args))
    }

    /// The first error with `source`.
    #[must_use]
    pub fn with_source(mut self, source: Source) -> Self {
        self.errors = self
            .errors
            .into_iter()
            .enumerate()
            .map(|(i, e)| if i == 0 { e.with_source(source.clone()) } else { e })
            .collect();
        self
    }

    /// The first error with `meta` keys of its own.
    #[must_use]
    pub fn with_meta(mut self, meta: Map<String, Value>) -> Self {
        self.errors = self
            .errors
            .into_iter()
            .enumerate()
            .map(|(i, e)| if i == 0 { e.with_meta_map(meta.clone()) } else { e })
            .collect();
        self
    }

    /// The same errors with `source.pointer` `/data/relationships/<f>` in place of
    /// `/data/attributes/<f>` for each reference field `f` (spec p1/07 C22, p2/40 D6: a reference
    /// is only ever a relationship, so its error names that member, sent or missing).
    #[must_use]
    pub fn at_relationships(mut self, relationships: &BTreeSet<String>) -> Self {
        if relationships.is_empty() {
            return self;
        }
        for error in &mut self.errors {
            let Some(Source::Pointer(pointer)) = error.source_mut() else {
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

    /// One `403 FORBIDDEN` per entry of `sources`, in order (spec p2/24 §7): the same detail on
    /// every restricted path the caller sent, or one error without a source when none is given.
    pub fn forbidden_at(action: &str, collection: &str, sources: Vec<Source>) -> Self {
        let error = Self::forbidden(action, collection);
        if sources.is_empty() {
            return error;
        }
        let template = error.errors.first().cloned();
        Self {
            errors: sources
                .into_iter()
                .filter_map(|source| template.clone().map(|object| object.with_source(source)))
                .collect(),
            ..error
        }
    }

    /// The errors of `refused`, one document: every hidden name of a read (spec p2/24 §7 step 3).
    pub fn all(refused: Vec<ApiError>) -> Option<Self> {
        let mut refused = refused.into_iter();
        let mut first = refused.next()?;
        for other in refused {
            first.errors.extend(other.errors);
        }
        Some(first)
    }

    /// `401 UNAUTHORIZED`.
    pub fn unauthorized() -> Self {
        Self::worded(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", &[])
    }

    /// `400 required` at query parameter `parameter`: another parameter needs it.
    pub fn required_parameter(parameter: &str, detail: impl Into<String>) -> Self {
        Self::of(
            ErrorObject::new(StatusCode::BAD_REQUEST, "required", detail)
                .with_source(Source::Parameter(parameter.into())),
        )
    }

    /// `401 UNAUTHORIZED` of a request with no credential: the edge's answer, word for word (spec
    /// p2/25 C11), so a subject-less caller cannot tell which of the two refused it.
    pub fn no_credential() -> Self {
        Self::worded(StatusCode::UNAUTHORIZED, "UNAUTHORIZED.no_credential", &[])
    }

    /// `400 VALIDATION_FAILED` with no pointer: a guest create that cannot succeed, or a reference
    /// it may not use. It names no field and no collection (spec p2/25 C22).
    pub fn guest_refused() -> Self {
        Self::of(
            ErrorObject::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                "The request could not be accepted".to_owned(),
            )
            .with_title(VALIDATION_TITLE),
        )
    }

    /// Whether the access stage said no to this caller, as opposed to failing: `403`, or `401` for
    /// a caller with no user (spec p2/25 → Guest answers).
    pub fn is_denial(&self) -> bool {
        // Kn-dev spec p9/05 A1: a `root` collection refused below the root is unreadable there,
        // as a collection the profile cannot read.
        matches!(
            self.code(),
            "FORBIDDEN" | "UNAUTHORIZED" | core_settings::api::ORG_NODE_NOT_ENFORCED | ORG_NODE_READ_ONLY
        )
    }

    /// `403 FORBIDDEN` with the permission hook's text.
    pub fn forbidden(action: &str, collection: &str) -> Self {
        Self::worded(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            &[("action", action), ("collection", collection)],
        )
    }

    /// `403 ORG_NODE_NOT_ENFORCED` (kn-dev spec p9/03 R35, R36): a route or collection that does
    /// not scope its reads to a node's reach, for a caller bound below the root.
    pub fn org_node_not_enforced() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            core_settings::api::ORG_NODE_NOT_ENFORCED,
            core_settings::api::ORG_NODE_NOT_ENFORCED_DETAIL,
        )
    }

    /// `403 ORG_NODE_READ_ONLY` (kn-dev spec p9/03 C16, p9/05 R25, R26): a write that a binding
    /// below the root may not make, of a `root-write` collection's shared rows.
    pub fn org_node_read_only() -> Self {
        Self::new(StatusCode::FORBIDDEN, ORG_NODE_READ_ONLY, ORG_NODE_READ_ONLY_DETAIL)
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

    /// The same error with an exact `Retry-After` of `seconds` (kn-dev spec p6/09 C5:
    /// `503 BULK_BUSY`, `Retry-After: 2`).
    #[must_use]
    pub fn with_retry_after(mut self, seconds: u32) -> Self {
        self.retry_after = true;
        self.retry_after_exact = Some(seconds);
        self
    }

    /// The exact `Retry-After` seconds [`Self::with_retry_after`] set, if any.
    #[must_use]
    pub fn retry_after_seconds(&self) -> Option<u32> {
        self.retry_after_exact
    }

    /// `503 TENANT_CONCURRENCY_LIMIT` (spec p2/06 R12); its caller sets `Retry-After: 1`.
    pub fn tenant_concurrency() -> Self {
        Self::of(
            ErrorObject::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "TENANT_CONCURRENCY_LIMIT",
                wording("TENANT_CONCURRENCY_LIMIT", &[]),
            )
            .with_title("Too many concurrent requests"),
        )
    }

    /// The status.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The error objects, as the answer renders them.
    pub fn error_objects(&self) -> &[ErrorObject] {
        &self.errors
    }

    /// `errors` as one answer with `status` (an atomic request's: kn-dev spec p10/02 R14).
    pub fn from_objects(status: StatusCode, errors: Vec<ErrorObject>) -> Self {
        Self {
            status,
            errors,
            retry_after: false,
            retry_after_exact: None,
        }
    }

    /// The same error with `Retry-After` set as every retryable `503` has.
    #[must_use]
    pub fn retryable(mut self) -> Self {
        self.retry_after = true;
        self
    }

    /// Whether the answer carries `Retry-After`.
    pub fn is_retryable(&self) -> bool {
        self.retry_after
    }

    /// The first error's code.
    pub fn code(&self) -> &str {
        self.errors.first().map_or("", ErrorObject::code)
    }

    /// The error objects as JSON, without the request's `meta`.
    pub fn errors(&self) -> Vec<Value> {
        self.errors.iter().map(|e| e.to_value(&ErrorMeta::default())).collect()
    }
}

/// A query error names its parameter only (spec p2/40 C15: a `GET` has no request document to
/// point into); the field it is about, when it names one, is `meta.field`.
impl From<QueryError> for ApiError {
    fn from(error: QueryError) -> Self {
        if error.forbidden {
            return Self::of(
                ErrorObject::new(StatusCode::FORBIDDEN, "FORBIDDEN", error.detail)
                    .with_source(Source::Parameter(error.parameter)),
            );
        }
        let mut object = ErrorObject::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", error.detail)
            .with_source(Source::Parameter(error.parameter));
        if let Some(field) = error.field {
            object = object.with_meta("field", Value::String(field));
        }
        if let Some(code) = error.code {
            object = object.with_meta("code", Value::String(code.to_owned()));
        }
        if let Some((reason, expected)) = error.id.map(|boxed| *boxed) {
            object = object.with_meta("reason", Value::String(reason.to_owned()));
            if let Some(expected) = expected {
                object = object.with_meta("expectedPrefix", Value::String(expected));
            }
        }
        Self::of(object)
    }
}

impl From<WriteError> for ApiError {
    fn from(error: WriteError) -> Self {
        let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match error {
            WriteError::Validation(fields) | WriteError::View { errors: fields, .. } => Self {
                status,
                errors: fields.iter().map(field_error).collect(),
                retry_after: false,
                retry_after_exact: None,
            },
            WriteError::Rule(fields) => Self {
                status,
                errors: fields.iter().map(rule_error).collect(),
                retry_after: false,
                retry_after_exact: None,
            },
            // Kn-dev spec p4/11 → What the client sees: one error object per problem.
            WriteError::Module(module) => Self {
                status,
                errors: module
                    .errors
                    .iter()
                    .map(|problem| {
                        let error = ErrorObject::new(status, module.code, problem.detail.clone())
                            .with_meta_map(problem.meta.clone());
                        match &problem.pointer {
                            Some(pointer) => error.with_source(Source::Pointer(pointer.clone())),
                            None => error,
                        }
                    })
                    .collect(),
                retry_after: module.retry_after,
                retry_after_exact: None,
            },
            WriteError::Unavailable { code, detail, .. } => Self {
                retry_after: true,
                ..Self::new(StatusCode::SERVICE_UNAVAILABLE, code, detail)
            },
            WriteError::Limited {
                code,
                detail,
                retry_after_secs,
            } => Self {
                retry_after: true,
                retry_after_exact: Some(retry_after_secs),
                ..Self::new(status, code, detail)
            },
            WriteError::ReadOnly(collection) => Self::worded(
                StatusCode::FORBIDDEN,
                "READ_ONLY_COLLECTION",
                &[("collection", &collection)],
            ),
            WriteError::MethodNotAllowed(method) => Self::method_not_allowed(method),
            WriteError::ConfirmationRequired { detail, meta } => {
                Self::new(status, "CONFIRMATION_REQUIRED", detail).with_meta(meta)
            }
            WriteError::RollupOverflow(field) => {
                let meta = serde_json::Map::from_iter([("field".to_owned(), serde_json::json!(field))]);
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
                Self::new(status, code, detail)
                    .with_source(Source::Pointer(pointer))
                    .with_meta(meta)
            }
            WriteError::Denied { detail, meta } => Self::new(status, "FORBIDDEN", detail).with_meta(meta),
            // Kn-dev spec p8/16 R13–R15: at the derived field's pointer, when it may be named.
            WriteError::Derived(derived) => {
                let DerivedError {
                    code,
                    detail,
                    field,
                    meta,
                    ..
                } = *derived;
                let error = Self::new(status, code, detail).with_meta(meta);
                match field {
                    Some(field) => error.with_source(Source::Pointer(format!("/data/attributes/{field}"))),
                    None => error,
                }
            }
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
            // Kn-dev spec p10/09 R21, R29: an unknown record's answer, with the reason.
            EngineError::RecordIdInvalid {
                collection,
                id,
                reason,
                expected,
            } => {
                let mut meta = Map::new();
                meta.insert("reason".into(), Value::from(reason));
                if let Some(expected) = expected {
                    meta.insert("expectedPrefix".into(), Value::from(expected));
                }
                Self::worded(
                    StatusCode::NOT_FOUND,
                    "NOT_FOUND.record",
                    &[("id", &id), ("collection", &collection)],
                )
                .with_meta(meta)
            }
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
            // Spec p2/24 §7: a key with a restricted member names no field and no value.
            EngineError::UniqueViolation { collection, key } if key.is_empty() => Self::worded(
                StatusCode::CONFLICT,
                "UNIQUE_VIOLATION.restricted",
                &[("collection", &collection)],
            ),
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
                            for object in &mut error.errors {
                                let detail = format!("{} in combination with {}", object.detail(), others.join(", "));
                                *object =
                                    ErrorObject::new(object.status(), object.code(), detail).with_title(object.title());
                            }
                        }
                        error
                            .with_source(Source::Pointer(format!("/data/attributes/{field}")))
                            .with_meta(meta)
                            .errors
                    })
                    .collect();
                Self {
                    status: StatusCode::CONFLICT,
                    errors,
                    retry_after: false,
                    retry_after_exact: None,
                }
            }
            // Kn-dev spec p2/48 R9: one error at `from`'s pointer, a second at `to`'s when the
            // write sets it; `meta.fields` every field of the key, key first. A key with a member
            // the caller may not write names no field (spec p2/24 §7).
            EngineError::RangeOverlap {
                collection,
                fields,
                from,
                to,
                to_sent,
            } => {
                if fields.is_empty() {
                    return Self::worded(
                        StatusCode::CONFLICT,
                        "RANGE_OVERLAP.restricted",
                        &[("collection", &collection)],
                    );
                }
                let mut meta = Map::new();
                meta.insert("fields".into(), json!(fields));
                let pointers = std::iter::once(&from).chain(to_sent.then_some(&to));
                let errors = pointers
                    .flat_map(|field| {
                        Self::worded(
                            StatusCode::CONFLICT,
                            "RANGE_OVERLAP",
                            &[("from", &from), ("to", &to), ("collection", &collection)],
                        )
                        .with_source(Source::Pointer(format!("/data/attributes/{field}")))
                        .with_meta(meta.clone())
                        .errors
                    })
                    .collect();
                Self {
                    status: StatusCode::CONFLICT,
                    errors,
                    retry_after: false,
                    retry_after_exact: None,
                }
            }
            EngineError::ReferencedRecord { collection, id } => Self::worded(
                StatusCode::CONFLICT,
                "REFERENCED_RECORD",
                &[("id", &id), ("collection", &collection)],
            ),
            EngineError::CascadeTooLarge { id, limit, counts } => {
                let mut meta = Map::new();
                if !counts.is_empty() {
                    meta.insert("counts".into(), Value::Object(counts));
                }
                Self::worded(
                    StatusCode::CONFLICT,
                    "CASCADE_TOO_LARGE",
                    &[("id", &id), ("limit", &limit.to_string())],
                )
                .with_meta(meta)
            }
            // Spec p2/03 C7, C15.
            EngineError::IncludeTooLarge { limit } => Self::worded(
                StatusCode::BAD_REQUEST,
                "INCLUDE_TOO_LARGE",
                &[("limit", &limit.to_string())],
            )
            .with_source(Source::Parameter("include".into())),
            EngineError::AggregateTooLarge { limit, parameter } => Self::worded(
                StatusCode::BAD_REQUEST,
                "AGGREGATE_TOO_LARGE",
                &[("limit", &limit.to_string())],
            )
            .with_source(Source::Parameter(parameter.into())),
            EngineError::StaleDefinition(name) => Self::busy(&format!("the definition of {name} changed twice")),
            EngineError::Busy(cause) => Self::busy(&cause),
            EngineError::Timeout => Self::timeout(),
            EngineError::Write(e) => e.into(),
            EngineError::Internal(cause) => Self::internal(&cause),
        }
    }
}

/// What every answer of one request carries: its id (C4), its path as core received it
/// without the tenant prefix, and the tenant's links (spec p2/40 D8). Every answer is
/// `application/vnd.api+json` (spec p2/40 R1).
#[derive(Clone, Debug)]
pub struct Context {
    /// The request id.
    pub request_id: RequestId,
    /// `/api/…`, without the tenant prefix or query string.
    pub path: String,
    /// `/{slug}/api/…` links.
    pub links: LinkBuilder,
    /// `api.retry-after-seconds`.
    pub retry_after_secs: u64,
}

impl Context {
    /// The error answer: `meta.requestId` on every error, `meta.path` on one without `source`
    /// (R31), `Retry-After` on a retryable `503`.
    pub fn error(&self, error: ApiError) -> Response {
        let meta = ErrorMeta {
            request_id: Some(self.request_id.as_str()),
            path: Some(&self.path),
        };
        let mut response = kn_jsonapi::errors(error.status, &error.errors, &meta).into_response();
        if error.retry_after {
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from(error.retry_after_exact.map_or(self.retry_after_secs, u64::from)),
            );
        }
        response
    }

    /// [`Self::error`] with the top-level `meta` members `top` (an atomic request's `skipped` and
    /// `errorsTruncated`, kn-dev spec p10/02 R12).
    pub fn error_with_meta(&self, error: ApiError, top: Map<String, Value>) -> Response {
        let meta = ErrorMeta {
            request_id: Some(self.request_id.as_str()),
            path: Some(&self.path),
        };
        let errors: Vec<Value> = error.errors.iter().map(|e| e.to_value(&meta)).collect();
        let mut document = json!({ "errors": errors });
        if !top.is_empty() {
            document["meta"] = Value::Object(top);
        }
        let mut response = kn_jsonapi::render_owned(error.status, document).into_response();
        if error.retry_after {
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from(error.retry_after_exact.map_or(self.retry_after_secs, u64::from)),
            );
        }
        response
    }

    /// A document answer: `body` is the top-level document without `jsonapi`.
    pub fn document(&self, status: StatusCode, body: &Value) -> Response {
        kn_jsonapi::render(status, body).into_response()
    }

    /// `204 No Content`.
    pub fn no_content(&self) -> Response {
        kn_jsonapi::Rendered::no_content().into_response()
    }
}

#[cfg(test)]
mod tests;
