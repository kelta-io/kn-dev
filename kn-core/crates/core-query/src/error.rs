//! What a record request can fail with, before it is rendered (`core-api` renders it).

use core_metadata::WriteError;
use serde_json::{Map, Value};

/// A list query outside the grammar: `400 INVALID_QUERY` (R12–R18, R14a, C12, C33). `parameter`
/// is the parameter as sent (C14); `pointer` names the field when there is one.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct QueryError {
    /// The detail (today's text, R16).
    pub detail: String,
    /// `source.parameter`: the parameter as sent (`filter[name][eq]`, `sort`, `fields[accounts]`).
    pub parameter: String,
    /// `source.pointer`: `/data/attributes/<field>`, when the error names a field.
    pub pointer: Option<String>,
}

impl QueryError {
    /// An error about `parameter`.
    pub fn new(parameter: &str, detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            parameter: parameter.to_owned(),
            pointer: None,
        }
    }

    /// The same error, naming `field`.
    #[must_use]
    pub fn at(mut self, field: &str) -> Self {
        self.pointer = Some(format!("/data/attributes/{field}"));
        self
    }
}

/// Why a record request did not get its answer.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// `400 INVALID_QUERY`.
    #[error(transparent)]
    Query(#[from] QueryError),
    /// `404 NOT_FOUND` `Collection '<name>' not found` (R2, C1).
    #[error("Collection '{0}' not found")]
    CollectionNotFound(String),
    /// `404 NOT_FOUND` `Record '<id>' not found in collection '<name>'` (R5).
    #[error("Record '{id}' not found in collection '{collection}'")]
    RecordNotFound {
        /// The collection.
        collection: String,
        /// The id as sent.
        id: String,
    },
    /// `404 NOT_FOUND` `Version '<n>' of record '<id>' not found in collection '<name>'` (spec
    /// p1/03 → History contract).
    #[error("Version '{version}' of record '{id}' not found in collection '{collection}'")]
    VersionNotFound {
        /// The collection.
        collection: String,
        /// The record id as sent.
        id: String,
        /// The version number as sent.
        version: String,
    },
    /// `409 STALE_WRITE` (R30).
    #[error("stale write")]
    StaleWrite,
    /// `409 UNIQUE_VIOLATION` (R26): a concurrent write passed the validator first.
    #[error("unique violation on {key:?}")]
    UniqueViolation {
        /// The collection.
        collection: String,
        /// The key's fields in key order, each with the value written, as text: one for a field's
        /// own unique index, the item's fields for a `uniqueConstraints` item (spec p2/05).
        key: Vec<(String, String)>,
    },
    /// `409 REFERENCED_RECORD` (R27).
    #[error("record {id} of {collection} is still referenced")]
    ReferencedRecord {
        /// The collection.
        collection: String,
        /// The record.
        id: String,
    },
    /// `409 CASCADE_TOO_LARGE` (C22, Q12).
    #[error("deleting {id} would delete more than {limit} records")]
    CascadeTooLarge {
        /// The record.
        id: String,
        /// `query.cascade.max-records`.
        limit: u64,
        /// The records collected per collection when the limit was passed.
        counts: Map<String, Value>,
    },
    /// The definition changed under the request (C21): the handler retries once.
    #[error("the definition of {0} changed under the request")]
    StaleDefinition(String),
    /// `503 DATABASE_BUSY` (C23): a pool timeout, a deadlock, a serialization failure, or a
    /// definition that changed twice under one request.
    #[error("database busy: {0}")]
    Busy(String),
    /// `503 QUERY_TIMEOUT` (C23): the statement timeout.
    #[error("statement timeout")]
    Timeout,
    /// The write pipeline refused or failed (its own codes).
    #[error(transparent)]
    Write(WriteError),
    /// `500 INTERNAL_ERROR`, logged as a defect.
    #[error("{0}")]
    Internal(String),
}

impl EngineError {
    /// `500`, logged as a defect where it is rendered.
    pub fn internal(cause: impl std::fmt::Display) -> Self {
        EngineError::Internal(cause.to_string())
    }
}
