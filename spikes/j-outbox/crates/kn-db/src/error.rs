/// Errors from the data layer. In the real crate these map onto the JSON:API error envelope.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("invalid tenant id {value:?}: {reason}")]
    InvalidTenantId { value: String, reason: &'static str },

    #[error("invalid {kind} identifier {value:?}: {reason}")]
    InvalidIdentifier {
        kind: &'static str,
        value: String,
        reason: &'static str,
    },

    #[error("field {field:?} maps to reserved system column {column:?}")]
    ReservedColumn { field: String, column: String },

    #[error("two fields map to the same column {0:?}")]
    DuplicateColumn(String),

    #[error("field {field:?} does not exist in collection {collection:?}")]
    UnknownField { collection: String, field: String },

    #[error("field {field:?} expects {expected}, got {got}")]
    TypeMismatch {
        field: String,
        expected: &'static str,
        got: &'static str,
    },

    #[error("operator {op} is not supported on field {field:?}")]
    UnsupportedOperator { op: &'static str, field: String },

    #[error("invalid pagination: {0}")]
    InvalidPagination(String),

    #[error("internal query-builder error: {0}")]
    Builder(String),

    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
}

pub type Result<T, E = DbError> = std::result::Result<T, E>;
