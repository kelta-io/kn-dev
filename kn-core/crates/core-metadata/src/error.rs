//! Write errors and field errors (R9–R11). They map to the JSON:API error envelope in slice
//! p1/08's router.

use serde_json::{Map, Value};

/// One field problem: one error object (R10).
#[derive(Clone, Debug, PartialEq)]
pub struct FieldError {
    /// The field, or `None` for the record as a whole (R11: `/data/attributes/_record`).
    pub field: Option<String>,
    /// The code (`nullable`, `type`, …), or `None` for a hook error without one (R11).
    pub code: Option<String>,
    /// The detail.
    pub message: String,
    /// The error's `meta`, without `requestId` (the router adds it).
    pub meta: Map<String, Value>,
}

/// The code of a hook error that names none (R11).
pub const VALIDATION_FAILED: &str = "VALIDATION_FAILED";

impl FieldError {
    /// An error on `field` with `code` and `message`.
    pub fn new(field: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            field: Some(field.to_owned()),
            code: Some(code.to_owned()),
            message: message.into(),
            meta: Map::new(),
        }
    }

    /// The same error with `meta`.
    #[must_use]
    pub fn with_meta(mut self, meta: Map<String, Value>) -> Self {
        self.meta = meta;
        self
    }

    /// `source.pointer`: `/data/attributes/<field>`, `/data/attributes/_record` without one.
    pub fn pointer(&self) -> String {
        format!("/data/attributes/{}", self.field.as_deref().unwrap_or("_record"))
    }

    /// The code, `VALIDATION_FAILED` without one.
    pub fn code(&self) -> &str {
        self.code.as_deref().unwrap_or(VALIDATION_FAILED)
    }
}

/// Why a write did not happen.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// `403` `READ_ONLY_COLLECTION` (R4).
    #[error("Collection '{0}' is read-only")]
    ReadOnly(String),
    /// `403` `FORBIDDEN` (C23).
    #[error("{0}")]
    Forbidden(String),
    /// `400`, one error object per problem (R10).
    #[error("{} validation error(s)", .0.len())]
    Validation(Vec<FieldError>),
    /// `404` `NOT_FOUND` (R18).
    #[error("not found")]
    NotFound,
    /// `409` `CONFIRMATION_REQUIRED`: a delete guard wants `?force=true`; `meta` holds the
    /// counts (spec p1/07 review 2026-11-01).
    #[error("{detail}")]
    ConfirmationRequired {
        /// The detail.
        detail: String,
        /// The counts.
        meta: Map<String, Value>,
    },
    /// `409` with its own code: a state the write may not move from (spec p1/06:
    /// `INVALID_STATUS_TRANSITION`, `USER_ANONYMIZED`, `LAST_PLATFORM_ADMIN`; spec p1/07:
    /// `COLLECTION_REFERENCED`).
    #[error("{detail}")]
    Conflict {
        /// The error code.
        code: &'static str,
        /// The detail.
        detail: String,
        /// The error's `meta` (empty for most).
        meta: Map<String, Value>,
    },
    /// `503` with its own code and `Retry-After` (spec p1/07: `SCHEMA_BUSY`).
    #[error("{detail}")]
    Unavailable {
        /// The error code.
        code: &'static str,
        /// The detail.
        detail: String,
        /// `Retry-After`, in seconds.
        retry_after_secs: u32,
    },
    /// A database failure: `500`.
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),
    /// A transaction failure: `500`.
    #[error("database: {0}")]
    Db(#[from] kn_db::DbError),
    /// An event could not be enqueued: `500` (spec p1/05 C10).
    #[error("event: {0}")]
    Event(#[from] core_outbox::EmitError),
    /// A stored value or definition the pipeline cannot handle: `500`.
    #[error("{0}")]
    Internal(String),
}

impl WriteError {
    /// The HTTP status.
    pub fn status(&self) -> u16 {
        match self {
            WriteError::ReadOnly(_) | WriteError::Forbidden(_) => 403,
            WriteError::Validation(_) => 400,
            WriteError::NotFound => 404,
            WriteError::ConfirmationRequired { .. } | WriteError::Conflict { .. } => 409,
            WriteError::Unavailable { .. } => 503,
            _ => 500,
        }
    }

    /// The error code of a non-validation error.
    pub fn code(&self) -> &'static str {
        match self {
            WriteError::ReadOnly(_) => "READ_ONLY_COLLECTION",
            WriteError::Forbidden(_) => "FORBIDDEN",
            WriteError::Validation(_) => "VALIDATION_FAILED",
            WriteError::NotFound => "NOT_FOUND",
            WriteError::ConfirmationRequired { .. } => "CONFIRMATION_REQUIRED",
            WriteError::Conflict { code, .. } | WriteError::Unavailable { code, .. } => code,
            _ => "INTERNAL_ERROR",
        }
    }

    /// The constraint a unique violation (`23505`) names, when this is one: a concurrent write
    /// passed the unique check first (spec p1/06: a duplicate is `400` `unique`, never `500`).
    pub fn unique_violation(&self) -> Option<&str> {
        match self {
            WriteError::Database(e) => e
                .as_database_error()
                .filter(|d| d.code().as_deref() == Some("23505"))
                .and_then(|d| d.constraint()),
            _ => None,
        }
    }

    /// One validation error.
    pub fn field(error: FieldError) -> Self {
        WriteError::Validation(vec![error])
    }
}
