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
    /// `meta.field`: the field the error is about, when it names one (spec p2/40 C15).
    pub field: Option<String>,
    /// Whether this is a hidden name's `403 FORBIDDEN` (spec p2/24 §7), not a `400`.
    pub forbidden: bool,
    /// `meta.code`: the refusal a client can act on (kn-dev spec p10/03 R25 `moneyCurrencyOpen`).
    pub code: Option<&'static str>,
    /// `meta.reason` and `meta.expectedPrefix`: an id value that is no wire id of the position
    /// (kn-dev spec p10/09 R23, R29).
    pub id: Option<Box<(&'static str, Option<String>)>>,
}

impl QueryError {
    /// An error about `parameter`.
    pub fn new(parameter: &str, detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            parameter: parameter.to_owned(),
            field: None,
            forbidden: false,
            code: None,
            id: None,
        }
    }

    /// The same error with the reason an id value was refused and the prefix it should carry.
    #[must_use]
    pub fn bad_id(mut self, reason: &'static str, expected: Option<String>) -> Self {
        self.id = Some(Box::new((reason, expected)));
        self
    }

    /// The same error with a `meta.code`.
    #[must_use]
    pub fn coded(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }

    /// The `403` of `parameter`, which names a field hidden from the caller. It carries no name
    /// beyond the parameter as sent, and no value.
    pub fn hidden(parameter: &str, collection: &str) -> Self {
        Self {
            forbidden: true,
            ..Self::new(parameter, format!("Insufficient permissions for read on {collection}"))
        }
    }

    /// The `400` of a parameter naming anything a guest may not read: one detail, whatever the
    /// name's reason, so an anonymous caller cannot learn field names (spec p2/25 → Guest answers).
    pub fn guest_name(parameter: &str) -> Self {
        Self::new(parameter, "The parameter names something that cannot be used here")
    }

    /// The same error, naming `field`.
    #[must_use]
    pub fn at(mut self, field: &str) -> Self {
        self.field = Some(field.to_owned());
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
    /// `404 NOT_FOUND` for a path id that is no wire id of the collection (kn-dev spec p10/09 R21):
    /// the status of an unknown record, so it never says whether one exists, with `meta.reason`
    /// and `meta.expectedPrefix`.
    #[error("Record '{id}' not found in collection '{collection}'")]
    RecordIdInvalid {
        /// The collection.
        collection: String,
        /// The id as sent.
        id: String,
        /// `malformed`, `wrongIdPrefix` or `bareUuid`.
        reason: &'static str,
        /// The prefix the collection's ids carry.
        expected: Option<String>,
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
    /// `409 RANGE_OVERLAP` (kn-dev spec p2/48 R9): the write's period overlaps another record's
    /// with the same key.
    #[error("range overlap on {from} and {to}")]
    RangeOverlap {
        /// The collection.
        collection: String,
        /// Every field of the range key, key first, then `from`, then `to`; empty when the
        /// caller may not write one of them (spec p2/24 §7).
        fields: Vec<String>,
        /// The field that starts the period.
        from: String,
        /// The field that ends the period.
        to: String,
        /// Whether the write sent `to`: the second error's pointer.
        to_sent: bool,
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
    /// `400 INCLUDE_TOO_LARGE` (spec p2/03 C7): the include would return more than `limit`
    /// readable resources; never a truncated `included`.
    #[error("include would return more than {limit} resources")]
    IncludeTooLarge {
        /// `query.include.max-resources`.
        limit: u64,
    },
    /// `400 AGGREGATE_TOO_LARGE` (spec p2/03 C15): more than `limit` groups.
    #[error("{parameter} would return more than {limit} groups")]
    AggregateTooLarge {
        /// `query.aggregate.max-groups`.
        limit: u64,
        /// `source.parameter`: `groupBy`, or `timeBucket` for a bucketed answer (kn-dev spec
        /// p2/43 R7).
        parameter: &'static str,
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
