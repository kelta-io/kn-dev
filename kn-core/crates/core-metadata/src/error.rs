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
    /// `403` `FORBIDDEN` with `meta` (kn-dev spec p5/16 C8: `meta.reason` `delegatedTestRun`,
    /// `delegatedRetry`): a write a rule closes to this writer, with why.
    #[error("{detail}")]
    Denied {
        /// The detail.
        detail: String,
        /// The error's `meta`.
        meta: Map<String, Value>,
    },
    /// `405` `METHOD_NOT_ALLOWED`: the collection takes no such write from this writer (kn-dev
    /// spec p3/11 C13: no `DELETE` of an approval row, no `POST` of an assignment). The method.
    #[error("{0} is not allowed")]
    MethodNotAllowed(&'static str),
    /// `403` with its own code (spec p2/31 R49: `DESTRUCTIVE_NEEDS_SESSION`).
    #[error("{detail}")]
    Refused {
        /// The error code.
        code: &'static str,
        /// The detail.
        detail: String,
    },
    /// `400`, one error object per problem (R10).
    #[error("{} validation error(s)", .0.len())]
    Validation(Vec<FieldError>),
    /// A definition save refused, one error object per diagnostic with its own code: a view
    /// (spec p2/29: `413` `VIEW_TOO_LARGE` or `422` `VIEW_INVALID`) or a flow (spec p3/02: `422`
    /// with each problem's `FLOW_*` code).
    #[error("the view was refused")]
    View {
        /// The HTTP status.
        status: u16,
        /// The diagnostics.
        errors: Vec<FieldError>,
    },
    /// `422`, one error object per failed rule of stage 8a (spec p2/26): `VALIDATION_RULE_FAILED`
    /// or `VALIDATION_RULE_ERROR`, in rule name order. A validator that owns a `422` code answers
    /// with it too (`METRIC_INVALID`, kn-dev spec p8/09 R5).
    #[error("{} validation rule(s) failed", .0.len())]
    Rule(Vec<FieldError>),
    /// `422 ROLLUP_OVERFLOW`: a child write would take the named rollup past `numeric(28,10)`
    /// (spec p2/27). Nothing is stored.
    #[error("The rollup value does not fit its field")]
    RollupOverflow(String),
    /// A derivation refused the write (kn-dev spec p8/16): `403 FORBIDDEN` with `meta.reason`
    /// `derivedSourceHidden` (R14), or `422 DERIVED_VALUE_ERROR` (R13, R15). `field` is the derived
    /// field, at whose pointer the error is answered, when the answer may name it.
    #[error("{}", .0.detail)]
    Derived(Box<DerivedError>),
    /// `404` `NOT_FOUND` (R18).
    #[error("not found")]
    NotFound,
    /// `409` `CONFIRMATION_REQUIRED`: a delete guard wants `?confirmDestructive=true`; `meta` holds the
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
    /// `409` with its own code at one member of the document (kn-dev spec p9/02 R1: a second
    /// assignment of a user at a node, `UNIQUE_VIOLATION` at `/data/relationships/user`).
    #[error("{}", .0.detail)]
    ConflictAt(Box<ConflictAt>),
    /// `403` with its own code at one member of the document (kn-dev spec p9/07 R3, R4, R6:
    /// `ORG_NODE_NOT_BELOW`, `NODE_ADMIN_SELF`, `PROFILE_NOT_ASSIGNABLE`), the same payload as
    /// [`WriteError::ConflictAt`].
    #[error("{}", .0.detail)]
    RefusedAt(Box<ConflictAt>),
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
    /// `429` with its own code and `Retry-After` (spec p2/11: `AUDIT_LIMIT_EXCEEDED`).
    #[error("{detail}")]
    Limited {
        /// The error code.
        code: &'static str,
        /// The detail.
        detail: String,
        /// `Retry-After`, in seconds.
        retry_after_secs: u32,
    },
    /// `429` with its own code and `meta`, without `Retry-After` (kn-dev spec p8/19 R12:
    /// `FLOW_LAUNCH_LIMIT`, a cap that only a run's end lifts).
    #[error("{detail}")]
    Capped {
        /// The error code.
        code: &'static str,
        /// The detail.
        detail: String,
        /// The error's `meta`.
        meta: Map<String, Value>,
    },
    /// A module's wasm capability ended the write (kn-dev spec p4/11 → What the client sees):
    /// `422 MODULE_REJECTED`, `409 MODULE_CONFLICT`, `422 MODULE_FAILED` or `503
    /// MODULE_UNAVAILABLE`, one error object per problem.
    #[error("{}", .0.code)]
    Module(Box<crate::extensions::ModuleError>),
    /// A database failure: `500`.
    #[error("database: {0}")]
    Database(sqlx::Error),
    /// A transaction failure: `500`.
    #[error("database: {0}")]
    Db(kn_db::DbError),
    /// An event could not be enqueued: `500` (spec p1/05 C10).
    #[error("event: {0}")]
    Event(#[from] core_outbox::EmitError),
    /// A stored value or definition the pipeline cannot handle: `500`.
    #[error("{0}")]
    Internal(String),
}

/// `409 ORG_NODE_OFFBOARDING` (kn-dev spec p9/12 R25–R27): a write at an org node an offboarding
/// froze.
pub const ORG_NODE_OFFBOARDING: &str = "ORG_NODE_OFFBOARDING";

/// The `idPrefix` of `org-node-offboardings`. A database error names an offboarding by its stored
/// id, where no registry is at hand; `offboarding_prefix_matches_the_package` keeps it equal.
const OFFBOARDING_PREFIX: &str = "ono";

/// The wire id of the offboarding whose stored id is `stored` (kn-dev spec p10/09 R14).
#[must_use]
pub fn offboarding_wire_id(stored: &str) -> String {
    core_model::Prefixes::of([("org-node-offboardings", OFFBOARDING_PREFIX)]).wire("org-node-offboardings", stored)
}

impl WriteError {
    /// `409 ORG_NODE_OFFBOARDING` with `meta.offboarding` the freezing offboarding's wire id, at
    /// `pointer` when the pipeline can name the member (kn-dev spec p9/12 R25, R26).
    pub fn frozen(offboarding: &str, pointer: Option<&str>) -> Self {
        let mut meta = Map::new();
        if !offboarding.is_empty() {
            meta.insert(
                "offboarding".to_owned(),
                Value::String(offboarding_wire_id(offboarding)),
            );
        }
        let detail = "The org node is frozen by an offboarding: nothing at it may be written".to_owned();
        match pointer {
            Some(pointer) => WriteError::ConflictAt(Box::new(ConflictAt {
                code: ORG_NODE_OFFBOARDING,
                detail,
                pointer: pointer.to_owned(),
                meta,
            })),
            None => WriteError::Conflict {
                code: ORG_NODE_OFFBOARDING,
                detail,
                meta,
            },
        }
    }
}

/// `409 LEDGER_APPEND_ONLY` (kn-dev spec p10/04 R3): an entry is never edited or deleted.
pub const LEDGER_APPEND_ONLY: &str = "LEDGER_APPEND_ONLY";
/// `409 LEDGER_UNBALANCED` (kn-dev spec p10/04 R9): a group whose currency sums are not zero.
pub const LEDGER_UNBALANCED: &str = "LEDGER_UNBALANCED";

impl WriteError {
    /// `409 NUMBER_RETAINED` (kn-dev spec p10/04 R27): a record that holds a number of a gapless
    /// series is not deleted; `meta.field` names the series' field.
    pub fn number_retained(field: &str) -> Self {
        WriteError::Conflict {
            code: crate::auto_number::NUMBER_RETAINED,
            detail: "A record that holds a gapless number is never deleted: void it by status".to_owned(),
            meta: Map::from_iter([("field".to_owned(), Value::String(field.to_owned()))]),
        }
    }

    /// `409 RECORD_ON_HOLD` (kn-dev spec p10/08 R31, R32): `meta.hold` is the first matching hold's
    /// name, never its reason.
    pub fn record_on_hold(hold: &str) -> Self {
        WriteError::Conflict {
            code: crate::erasure::RECORD_ON_HOLD,
            detail: "The record is on legal hold".to_owned(),
            meta: Map::from_iter([("hold".to_owned(), Value::String(hold.to_owned()))]),
        }
    }

    /// `409 RECORD_ERASED` (kn-dev spec p10/08 R37): `meta.fields` names the refused fields.
    pub fn record_erased(fields: Vec<String>) -> Self {
        WriteError::Conflict {
            code: crate::erasure::RECORD_ERASED,
            detail: "The personal data of this record was erased; new data is a new record".to_owned(),
            meta: Map::from_iter([("fields".to_owned(), Value::from(fields))]),
        }
    }

    /// `409 LEDGER_APPEND_ONLY` for `collection` (`meta.collection`, no record values); an empty
    /// name when a trigger refused a statement the caller never named.
    pub fn ledger_append_only(collection: &str) -> Self {
        let mut meta = Map::new();
        if !collection.is_empty() {
            meta.insert("collection".to_owned(), Value::String(collection.to_owned()));
        }
        WriteError::Conflict {
            code: LEDGER_APPEND_ONLY,
            detail: "An entry of a ledger is never edited or deleted: post a contrary entry".to_owned(),
            meta,
        }
    }

    /// `409 LEDGER_UNBALANCED`: `group` (the posting key, when known) and the non-zero `imbalance`
    /// (a list of `{currency, amount}` money objects).
    pub fn ledger_unbalanced(group: Option<&str>, imbalance: Vec<Value>) -> Self {
        let mut meta = Map::new();
        if let Some(group) = group {
            meta.insert("group".to_owned(), Value::String(group.to_owned()));
        }
        if !imbalance.is_empty() {
            meta.insert("imbalance".to_owned(), Value::Array(imbalance));
        }
        WriteError::Conflict {
            code: LEDGER_UNBALANCED,
            detail: "The entries of a group do not sum to zero in every currency".to_owned(),
            meta,
        }
    }

    /// The write error of a ledger trigger's refusal.
    pub fn ledger_refusal(refusal: kn_db::LedgerRefusal) -> Self {
        match refusal {
            kn_db::LedgerRefusal::AppendOnly => Self::ledger_append_only(""),
            kn_db::LedgerRefusal::Unbalanced => Self::ledger_unbalanced(None, Vec::new()),
        }
    }
}

/// Kn-dev spec p9/12 R27: the freeze trigger's `KN409` is the write's `409`, however it arrives.
/// Kn-dev spec p10/04 R3: a ledger trigger's `P0001` is `409 LEDGER_APPEND_ONLY` or
/// `LEDGER_UNBALANCED`.
impl From<sqlx::Error> for WriteError {
    fn from(error: sqlx::Error) -> Self {
        if let Some(refusal) = kn_db::ledger_refusal(&error) {
            return WriteError::ledger_refusal(refusal);
        }
        match kn_db::frozen_by(&error) {
            Some(offboarding) => WriteError::frozen(&offboarding, None),
            None => WriteError::Database(error),
        }
    }
}

impl From<kn_db::DbError> for WriteError {
    fn from(error: kn_db::DbError) -> Self {
        match error {
            kn_db::DbError::OrgNodeOffboarding { offboarding } => WriteError::frozen(&offboarding, None),
            kn_db::DbError::Ledger(refusal) => WriteError::ledger_refusal(refusal),
            kn_db::DbError::Database(inner) => WriteError::from(inner),
            other => WriteError::Db(other),
        }
    }
}

/// [`WriteError::Derived`]'s contents (kn-dev spec p8/16), boxed so the error stays small.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedError {
    /// The HTTP status.
    pub status: u16,
    /// The error code.
    pub code: &'static str,
    /// The detail.
    pub detail: String,
    /// The derived field, when the caller may learn its name.
    pub field: Option<String>,
    /// The error's `meta`.
    pub meta: Map<String, Value>,
}

/// A `409` at one member of the document: [`WriteError::ConflictAt`].
#[derive(Debug)]
pub struct ConflictAt {
    /// The error code.
    pub code: &'static str,
    /// The detail.
    pub detail: String,
    /// The JSON pointer of the member, `source.pointer`.
    pub pointer: String,
    /// The error's `meta`.
    pub meta: Map<String, Value>,
}

impl WriteError {
    /// The HTTP status.
    pub fn status(&self) -> u16 {
        match self {
            WriteError::ReadOnly(_)
            | WriteError::Forbidden(_)
            | WriteError::Denied { .. }
            | WriteError::Refused { .. } => 403,
            WriteError::Validation(_) => 400,
            WriteError::MethodNotAllowed(_) => 405,
            WriteError::View { status, .. } => *status,
            WriteError::Module(error) => error.status,
            WriteError::Derived(derived) => derived.status,
            WriteError::Rule(_) | WriteError::RollupOverflow(_) => 422,
            WriteError::NotFound => 404,
            WriteError::RefusedAt(_) => 403,
            WriteError::ConfirmationRequired { .. } | WriteError::Conflict { .. } | WriteError::ConflictAt(_) => 409,
            WriteError::Limited { .. } | WriteError::Capped { .. } => 429,
            WriteError::Unavailable { .. } => 503,
            _ => 500,
        }
    }

    /// Whether the write failed on a database state a retry may clear: a pool timeout, a
    /// deadlock, a serialization failure or a lock timeout. Callers answer `503 DATABASE_BUSY`
    /// with `Retry-After` (spec p1/08 C23).
    pub fn is_busy(&self) -> bool {
        match self {
            WriteError::Db(e) => busy(e),
            WriteError::Database(sqlx::Error::PoolTimedOut) => true,
            WriteError::Database(e) => e
                .as_database_error()
                .and_then(|db| db.code())
                .is_some_and(|code| matches!(code.as_ref(), "40P01" | "40001" | "55P03")),
            _ => false,
        }
    }

    /// The error code of a non-validation error.
    pub fn code(&self) -> &'static str {
        match self {
            WriteError::ReadOnly(_) => "READ_ONLY_COLLECTION",
            WriteError::Forbidden(_) | WriteError::Denied { .. } => "FORBIDDEN",
            WriteError::MethodNotAllowed(_) => "METHOD_NOT_ALLOWED",
            WriteError::Validation(_) => "VALIDATION_FAILED",
            WriteError::View { .. } => "VIEW_INVALID",
            WriteError::Module(error) => error.code,
            WriteError::Derived(derived) => derived.code,
            WriteError::Rule(_) => crate::rules::VALIDATION_RULE_FAILED,
            WriteError::RollupOverflow(_) => "ROLLUP_OVERFLOW",
            WriteError::NotFound => "NOT_FOUND",
            WriteError::ConfirmationRequired { .. } => "CONFIRMATION_REQUIRED",
            WriteError::Conflict { code, .. }
            | WriteError::Refused { code, .. }
            | WriteError::Unavailable { code, .. }
            | WriteError::Limited { code, .. }
            | WriteError::Capped { code, .. } => code,
            WriteError::ConflictAt(conflict) | WriteError::RefusedAt(conflict) => conflict.code,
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

/// Whether `error` may pass on a retry (spec p1/08 C23).
pub fn busy(error: &kn_db::DbError) -> bool {
    use kn_db::DbError;
    matches!(
        error,
        DbError::PoolTimeout | DbError::Deadlock | DbError::SerializationFailure | DbError::LockTimeout
    )
}

#[cfg(test)]
mod tests {
    use kn_db::DbError;

    use super::{OFFBOARDING_PREFIX, WriteError};

    /// Spec p10/09 R14: the constant is the `idPrefix` the core package gives the collection.
    #[test]
    fn offboarding_prefix_matches_the_package() {
        let collection: serde_json::Value = serde_json::from_str(include_str!(
            "../../../metadata/system/collections/org-node-offboardings.json"
        ))
        .expect("the collection is JSON");
        assert_eq!(collection["idPrefix"], OFFBOARDING_PREFIX);
    }

    /// Spec p1/08 C23: a pool timeout, a deadlock, a serialization failure and a lock timeout
    /// are busy; any other failure is not.
    #[test]
    fn transient_failures_are_busy() {
        for error in [
            DbError::PoolTimeout,
            DbError::Deadlock,
            DbError::SerializationFailure,
            DbError::LockTimeout,
        ] {
            assert!(WriteError::Db(error).is_busy());
        }
        assert!(WriteError::Database(sqlx::Error::PoolTimedOut).is_busy());
        assert!(!WriteError::Database(sqlx::Error::RowNotFound).is_busy());
        assert!(!WriteError::NotFound.is_busy());
        assert!(!WriteError::Internal("x".into()).is_busy());
    }
}
