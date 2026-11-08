//! The DDL engine (DDL engine contract): applies a plan in the write's own [`TenantTx`]
//! through one `kn-db` DDL session, so a definition and its table commit together (C1). The
//! session serializes the tenant's DDL and bounds every statement by the lock timeout. Errors
//! map, never leak: the caller turns a [`StorageError`] into its answer, and the whole write
//! rolls back.

use std::time::Duration;

use kn_db::{DbError, DdlOp, ReferenceTarget, TenantTx};
use sqlx::QueryBuilder;

/// Why a plan did not apply. The transaction is unusable afterwards: roll it back.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// `55P03`: the tenant's DDL lock or a table lock was not granted within the lock timeout,
    /// or `40P01`: a DDL statement deadlocked with another transaction (`503` `SCHEMA_BUSY`).
    #[error("The collection's table is busy; retry the change")]
    Busy,
    /// `54011`: the table has reached Postgres's column limit (Q16).
    #[error("the table has reached PostgreSQL's column limit")]
    TooManyColumns,
    /// `23505` while building a unique index: the column holds duplicates (C23).
    #[error("duplicate values in column {column}")]
    Duplicate {
        /// The column.
        column: String,
    },
    /// `23505` while building a unique key's index: rows repeat the key (spec p2/05 → Unique
    /// constraints contract).
    #[error("duplicate values in columns {columns:?}")]
    DuplicateKey {
        /// The key's columns, in order.
        columns: Vec<String>,
    },
    /// `42830`: the target table has no unique `(tenant_id, id)` (Q8).
    #[error("Collection '{0}' cannot be a reference target")]
    NotATarget(String),
    /// Any other failure.
    #[error(transparent)]
    Db(#[from] DbError),
}

fn sqlstate(error: &DbError) -> Option<String> {
    error.sqlstate()
}

/// Whether `error` means the schema is busy: a lock not granted in time, or a deadlock.
fn busy(error: &DbError) -> bool {
    matches!(error, DbError::LockTimeout | DbError::Deadlock)
}

/// The [`StorageError`] of a DDL session that did not open.
fn open_error(error: DbError) -> StorageError {
    if busy(&error) {
        StorageError::Busy
    } else {
        StorageError::Db(error)
    }
}

/// The [`StorageError`] of `error`, raised by `op`.
fn map(error: DbError, op: &DdlOp) -> StorageError {
    if busy(&error) {
        return StorageError::Busy;
    }
    match (sqlstate(&error).as_deref(), op) {
        (Some("54011"), _) => StorageError::TooManyColumns,
        (Some("23505"), DdlOp::CreateIndex { column, .. }) => StorageError::Duplicate { column: column.clone() },
        (Some("23505"), DdlOp::CreateUniqueKey { columns, .. }) => StorageError::DuplicateKey {
            columns: columns.clone(),
        },
        (Some("42830"), DdlOp::AddReference { target, .. }) => StorageError::NotATarget(match target {
            ReferenceTarget::UserTable(t) | ReferenceTarget::PublicTable(t) => t.clone(),
        }),
        _ => StorageError::Db(error),
    }
}

/// Applies `ops` in order in one DDL session on `tx`'s data schema, each statement bounded by
/// `lock_timeout` (`metadata.ddl.lock-timeout-ms`). Nothing to apply opens no session.
pub async fn apply(tx: &mut TenantTx<'_>, lock_timeout: Duration, ops: &[DdlOp]) -> Result<(), StorageError> {
    if ops.is_empty() {
        return Ok(());
    }
    let mut session = tx.ddl(lock_timeout).await.map_err(open_error)?;
    for op in ops {
        session.apply(op).await.map_err(|e| map(e, op))?;
    }
    session.finish().await?;
    Ok(())
}

/// Applies `ops`, the DDL of shared `public` targets (spec p2/31 R30), under the platform lock
/// for such DDL, each statement bounded by `lock_timeout`. Runs last, just before commit: a
/// timeout is [`DbError::LockTimeout`] inside [`StorageError::Db`], and the caller rolls back.
pub async fn apply_public(tx: &mut TenantTx<'_>, lock_timeout: Duration, ops: &[DdlOp]) -> Result<(), StorageError> {
    if ops.is_empty() {
        return Ok(());
    }
    let mut session = tx.ddl(lock_timeout).await.map_err(open_error)?;
    session.lock_public_targets(lock_timeout).await?;
    for op in ops {
        session.apply(op).await.map_err(|e| map(e, op))?;
    }
    session.finish().await?;
    Ok(())
}

/// Takes the tenant's DDL lock in `tx` now, for the rest of the transaction (the advisory lock
/// of spec p1/07 Q4 is transaction-scoped), within `lock_timeout`.
///
/// A definition write takes it before it stores a row (spec p1/07 §9). Every row write of a
/// tenant table holds `ROW SHARE` on `public.tenant` until commit (the table's foreign key), and
/// a user table's `DROP TABLE` needs `ACCESS EXCLUSIVE` there. A definition write that stored
/// its row first, then waited for the DDL lock, could wait for a drop that waits for it.
pub async fn lock(tx: &mut TenantTx<'_>, lock_timeout: Duration) -> Result<(), StorageError> {
    let session = tx.ddl(lock_timeout).await.map_err(open_error)?;
    session.finish().await?;
    Ok(())
}

/// Which of `ids` exist in the user collection `table` of the transaction's tenant (kn-dev spec
/// p2/36 R14: a seed record is created once). The caller asks only of a table that exists.
pub async fn existing_ids(tx: &mut TenantTx<'_>, table: &str, ids: &[uuid::Uuid]) -> Result<Vec<uuid::Uuid>, DbError> {
    let table = tx.user_table(table)?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT t.\"id\" FROM {} AS t WHERE t.\"tenant_id\" = ",
        table.quoted()
    ));
    qb.push_bind(tx.tenant().as_uuid());
    qb.push(" AND t.\"id\" = ANY(");
    qb.push_bind(ids.to_vec());
    qb.push(")");
    Ok(qb.build_query_scalar().fetch_all(tx.conn()).await?)
}

/// How many records of user table `table` the transaction's tenant has; with `columns`, how many
/// hold a value in any of them (C11, C12; spec p2/05: a field and its companions). Reads as the
/// app role, under RLS.
pub async fn count(tx: &mut TenantTx<'_>, table: &str, columns: &[String]) -> Result<i64, DbError> {
    let table = tx.user_table(table)?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT count(*) FROM {} AS t WHERE t.\"tenant_id\" = ",
        table.quoted()
    ));
    qb.push_bind(tx.tenant().as_uuid());
    if !columns.is_empty() {
        let any: Vec<String> = columns
            .iter()
            .map(|c| format!("t.\"{}\" IS NOT NULL", c.replace('"', "\"\"")))
            .collect();
        qb.push(format!(" AND ({})", any.join(" OR ")));
    }
    let n: i64 = qb.build_query_scalar().fetch_one(tx.conn()).await?;
    Ok(n)
}
